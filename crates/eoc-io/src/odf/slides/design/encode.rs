use super::*;

pub(super) fn role_name(role: Placeholder) -> Result<&'static str> {
    use PlaceholderKind::*;
    check(role.index.is_none())?;
    Ok(match role.kind {
        Title => "title",
        Subtitle => "subtitle",
        Body => "outline",
        Picture => "graphic",
        Object => "object",
        Chart => "chart",
        Table => "table",
        Diagram => "orgchart",
        SlideImage => "page",
        Header => "header",
        Footer => "footer",
        Date => "date-time",
        SlideNumber => "page-number",
        _ => return Err(Error::Unrepresentable),
    })
}

pub(super) fn background(paint: Option<&SlidePaint>) -> Result<String> {
    let value = match paint {
        Some(SlidePaint::None) => r#" draw:fill="none""#.into(),
        Some(SlidePaint::Fill(Fill::Solid([r, g, b, 255]))) => format!(
            r#" draw:fill="solid" draw:fill-color="{}""#,
            odf::write_rgb([*r, *g, *b])
        ),
        None => String::new(),
        _ => return Err(Error::Unrepresentable),
    };
    Ok(format!(
        r#"<style:drawing-page-properties xmlns:style="{STYLE}" xmlns:draw="{DRAW}"{value}/>"#
    ))
}

fn graphic(p: &BoxProperties) -> Result<String> {
    check(p.levels.is_empty() && p.rotation.is_none() && p.fill.is_none())?;
    let mut attrs = String::new();
    for (n, v) in ["top", "right", "bottom", "left"]
        .into_iter()
        .zip(p.margins)
    {
        if let Some(value) = v {
            attrs.push_str(&format!(r#" fo:padding-{n}="{}""#, cm(value.into())));
        }
    }
    if let Some(vertical) = p.vertical {
        let align = match vertical {
            BoxVertical::Top => "top",
            BoxVertical::Center => "middle",
            BoxVertical::Bottom => "bottom",
            BoxVertical::Justified => "justify",
            BoxVertical::Distributed => return Err(Error::Unrepresentable),
        };
        attrs.push_str(&format!(r#" draw:textarea-vertical-align="{align}""#));
    }
    if let Some(wrap) = p.wrap {
        let option = if wrap { "wrap" } else { "no-wrap" };
        attrs.push_str(&format!(r#" fo:wrap-option="{option}""#));
    }
    if let Some(fit) = p.fit {
        let (grow, shrink) = match fit {
            BoxFit::ResizeShape => (true, false),
            BoxFit::None => (false, false),
            BoxFit::Shrink { minimum: 1_000 } => (false, true),
            _ => return Err(Error::Unrepresentable),
        };
        attrs.push_str(&format!(
            r#" draw:auto-grow-height="{grow}" style:shrink-to-fit="{shrink}""#
        ));
    }
    let mut children = String::new();
    if let Some(n) = p.columns {
        let gap = p
            .column_gap
            .map(|v| format!(r#" fo:column-gap="{}""#, cm(v.into())))
            .unwrap_or_default();
        children = format!(
            r#"<style:columns xmlns:style="{STYLE}" xmlns:fo="{FO}" fo:column-count="{n}"{gap}/>"#
        );
    } else {
        check(p.column_gap.is_none())?;
    }
    Ok(format!(
        r#"<style:graphic-properties xmlns:style="{STYLE}" xmlns:fo="{FO}" xmlns:draw="{DRAW}"{attrs}>{children}</style:graphic-properties>"#
    ))
}

fn paragraph(p: &BoxParagraph) -> Result<String> {
    check(
        p.theme_font.is_none()
            && p.theme_color.is_none()
            && p.level
                .is_none_or(|level| p.flow.numbering.as_ref().is_some_and(|n| n.level == level)),
    )?;
    let align = p.alignment.map(properties::align_name).transpose()?;
    Ok(flow::Value::new(&p.flow, align)?.xml())
}

fn font(f: &Format) -> Result<String> {
    let attrs = properties::text_xml_attributes(&properties::text_attributes(f)?)?;
    Ok(format!(
        r#"<style:text-properties xmlns:style="{STYLE}" xmlns:fo="{FO}"{attrs}/>"#
    ))
}

pub(super) fn frame(p: &BoxProperties) -> Result<String> {
    check(p.paragraph.flow.numbering.is_none())?;
    Ok(format!(
        "{}{}{}",
        graphic(p)?,
        paragraph(&p.paragraph)?,
        font(&p.paragraph.format)?
    ))
}

#[derive(Default)]
pub(super) struct Writer {
    reserved: BTreeSet<String>,
    next: usize,
    generated: BTreeMap<(&'static str, String), String>,
    pub(super) automatic: String,
    pub(super) page_styles: String,
}

impl Writer {
    pub(super) fn new(root: Node<'_, '_>, sheet: Option<Node<'_, '_>>) -> Self {
        let reserved = sheet
            .into_iter()
            .chain([root])
            .flat_map(|n| n.descendants())
            .filter_map(|n| n.attribute((STYLE, "name")))
            .map(str::to_owned)
            .collect();
        Self {
            reserved,
            ..Default::default()
        }
    }

    pub(super) fn name(&mut self) -> String {
        loop {
            self.next += 1;
            let name = format!("EOCShow{}", self.next);
            if self.reserved.insert(name.clone()) {
                return name;
            }
        }
    }

    fn add(&mut self, family: &'static str, xml: String) -> Result<String> {
        let key = (family, xml);
        if let Some(name) = self.generated.get(&key) {
            return Ok(name.clone());
        }
        let name = self.name();
        let xml = &key.1;
        if family == "list" {
            self.automatic.push_str(&format!(
                r#"<text:list-style xmlns:style="{STYLE}" xmlns:fo="{FO}" xmlns:text="{TEXT}" style:name="{name}">{xml}</text:list-style>"#
            ));
        } else {
            self.automatic.push_str(&format!(
                r#"<style:style xmlns:style="{STYLE}" style:name="{name}" style:family="{family}">{xml}</style:style>"#
            ));
        }
        if self.automatic.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        self.generated.insert(key, name.clone());
        Ok(name)
    }

    pub(super) fn body(
        &mut self,
        model: &Model,
        id: ObjectId,
        design: &BoxDesign,
        anchors: Option<&[Node<'_, '_>]>,
    ) -> Result<String> {
        check(design.theme_runs.is_empty())?;
        let text = crate::textbox(model, id)?.1;
        let mut direct = model.text_formats(id)?;
        let mut offset = 0;
        let mut xml = String::new();
        let mut index = 0u32;
        loop {
            let p = design.paragraphs.get(&index).cloned().unwrap_or_default();
            let mut end = offset;
            loop {
                end += text[end..].find('\n').unwrap_or(text.len() - end);
                if end == text.len()
                    || !direct
                        .iter()
                        .take_while(|r| r.bytes.start <= end)
                        .any(|r| r.bytes.end > end)
                {
                    break;
                }
                check(anchors.is_none())?;
                let mut next = p.clone();
                next.flow.numbering = None;
                index = index.checked_add(1).ok_or(Error::Limit)?;
                check(next == design.paragraphs.get(&index).cloned().unwrap_or_default())?;
                end += 1;
            }
            if let Some(number) = &p.flow.numbering {
                let mut chars = number.instance.chars();
                check(
                    chars.next().is_some_and(|c| c == '_' || c.is_alphabetic())
                        && chars.all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_')),
                )?;
                if number.restart.is_some() {
                    check(
                        number.levels[usize::from(number.level)].marker
                            != eoc_model::Marker::Bullet,
                    )?;
                }
                let style = self.add("list", flow::levels::xml(&number.levels)?)?;
                let start = number
                    .restart
                    .map(|n| format!(r#" text:start-value="{n}""#))
                    .unwrap_or_default();
                xml.push_str(&format!(
                    r#"<text:numbered-paragraph xmlns:text="{TEXT}" text:list-id="{}" text:level="{}" text:style-name="{style}"{start}>"#,
                    escape(&number.instance)?,number.level+1
                ));
            }
            let mut plain = p.clone();
            plain.flow.numbering = None;
            let attr = if plain != BoxParagraph::default() {
                let style = self.add("paragraph", paragraph(&p)? + &font(&p.format)?)?;
                format!(r#" text:style-name="{style}""#)
            } else {
                String::new()
            };
            let anchor = anchors
                .and_then(|items| items.get(index as usize))
                .and_then(|p| p.attribute((super::super::animation::XML, "id")))
                .map(|id| escape(id).map(|id| format!(r#" xml:id="{id}""#)))
                .transpose()?
                .unwrap_or_default();
            xml.push_str(&format!(r#"<text:p xmlns:text="{TEXT}"{attr}{anchor}>"#));
            while let Some(run) = direct.first().filter(|r| r.bytes.start < end) {
                let style = self.add("text", font(&run.format)?)?;
                let prefix = text
                    .get(offset..run.bytes.start)
                    .ok_or(Error::Unrepresentable)?;
                let data = text.get(run.bytes.clone()).ok_or(Error::Unrepresentable)?;
                xml.push_str(&text::content(prefix, false)?);
                xml.push_str(&format!(
                    r#"<text:span text:style-name="{style}">{}</text:span>"#,
                    text::content(data, false)?
                ));
                offset = run.bytes.end;
                direct = &direct[1..];
            }
            xml.push_str(&text::content(
                text.get(offset..end).ok_or(Error::Unrepresentable)?,
                false,
            )?);
            xml.push_str("</text:p>");
            if p.flow.numbering.is_some() {
                xml.push_str("</text:numbered-paragraph>");
            }
            if xml.len() > MAX_EXPANDED_BYTES {
                return Err(Error::Limit);
            }
            if end == text.len() {
                break;
            }
            offset = end + 1;
            index = index.checked_add(1).ok_or(Error::Limit)?;
        }
        check(direct.is_empty())?;
        check(anchors.is_none_or(|items| items.len() == index as usize + 1))?;
        Ok(xml)
    }
}
