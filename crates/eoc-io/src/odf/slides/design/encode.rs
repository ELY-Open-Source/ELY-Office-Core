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

pub(super) fn background(layer: &SlideLayer) -> Result<String> {
    let mut value = match layer.background.as_ref() {
        Some(SlidePaint::None) => r#" draw:fill="none""#.into(),
        Some(SlidePaint::Fill(Fill::Solid([r, g, b, 255]))) => format!(
            r#" draw:fill="solid" draw:fill-color="{}""#,
            odf::write_rgb([*r, *g, *b])
        ),
        None => String::new(),
        _ => return Err(Error::Unrepresentable),
    };
    for (key, flag) in [
        ("display-page-number", layer.show_slide_number),
        ("display-footer", layer.show_footer),
        ("display-header", layer.show_header),
        ("display-date-time", layer.show_date),
        ("background-objects-visible", layer.show_master_shapes),
    ] {
        if let Some(show) = flag {
            value.push_str(&format!(r#" presentation:{key}="{show}""#));
        }
    }
    Ok(format!(
        r#"<style:drawing-page-properties xmlns:style="{STYLE}" xmlns:draw="{DRAW}" xmlns:presentation="{PRESENTATION}"{value}/>"#
    ))
}

/// The value of `style:writing-mode`.
fn direction(p: &BoxProperties) -> Result<Option<&'static str>> {
    use eoc_model::BoxWriting::*;
    if p.writing.is_none() && p.rtl_columns.is_none() {
        return Ok(None);
    }
    Ok(Some(
        match (
            p.writing.unwrap_or_default(),
            p.rtl_columns.unwrap_or(false),
        ) {
            (Horizontal, true) => "rl-tb",
            (Horizontal, false) => "lr-tb",
            (EastAsianVertical, false) => "tb-rl",
            (MongolianVertical, false) => "tb-lr",
            (Vertical, false) => "sideways-rl",
            (Vertical270, false) => "sideways-lr",
            _ => return Err(Error::Unrepresentable),
        },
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
    if let Some(mode) = direction(p)? {
        attrs.push_str(&format!(r#" style:writing-mode="{mode}""#));
    }
    if let Some(vertical) = p.vertical {
        // Lines of vertical text stand side by side. Microsoft PowerPoint 16.0.20625 then uses these
        // sides for every vertical direction, and another height than the top moves the lines themselves.
        let upright = p.writing.is_some_and(|mode| mode != BoxWriting::Horizontal);
        let (align, side) = match vertical {
            BoxVertical::Top => ("top", "right"),
            BoxVertical::Center if upright => ("top", "center"),
            BoxVertical::Bottom if upright => ("top", "left"),
            BoxVertical::Center => ("middle", ""),
            BoxVertical::Bottom => ("bottom", ""),
            BoxVertical::Justified => ("justify", ""),
            BoxVertical::Distributed => return Err(Error::Unrepresentable),
        };
        attrs.push_str(&format!(r#" draw:textarea-vertical-align="{align}""#));
        if upright && !side.is_empty() {
            attrs.push_str(&format!(r#" draw:textarea-horizontal-align="{side}""#));
        }
    }
    if let Some(wrap) = p.wrap {
        let option = if wrap { "wrap" } else { "no-wrap" };
        attrs.push_str(&format!(r#" fo:wrap-option="{option}""#));
    }
    match (p.vertical_overflow, p.clip_horizontal) {
        (Some(BoxOverflow::Clip), Some(true)) => {
            attrs.push_str(r#" style:overflow-behavior="clip""#);
        }
        // ODF has no value that turns clipping off. save::check_overflow rejects a lost override.
        (None | Some(BoxOverflow::Visible), None | Some(false)) => {}
        _ => return Err(Error::Unrepresentable),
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

fn paragraph(p: &BoxParagraph) -> Result<flow::Value> {
    check(
        p.theme_font.is_none()
            && p.theme_color.is_none()
            && p.level
                .is_none_or(|level| p.flow.numbering.as_ref().is_some_and(|n| n.level == level)),
    )?;
    // Microsoft PowerPoint 16.0.20625 takes the start of every line for its left end.
    let align = match (p.flow.bidi, p.alignment) {
        (Some(true), Some(Alignment::Start)) => Some("right"),
        (Some(true), Some(Alignment::End)) => Some("left"),
        (_, alignment) => alignment.map(properties::align_name).transpose()?,
    };
    flow::Value::text(&p.flow, align)
}

fn font(f: &Format, asian: Option<&BoxFont>, complex: Option<&BoxFont>) -> Result<String> {
    let mut attrs = properties::slide_attributes(f)?;
    for (key, face) in [
        ("style:font-family-asian", asian),
        ("style:font-family-complex", complex),
    ] {
        if let Some(face) = face {
            let BoxFont::Named(family) = face else {
                return Err(Error::Unrepresentable);
            };
            attrs.insert(key.to_owned(), properties::quoted_family(family)?);
        }
    }
    let attrs = properties::text_xml_attributes(&attrs)?;
    Ok(format!(
        r#"<style:text-properties xmlns:style="{STYLE}" xmlns:fo="{FO}"{attrs}/>"#
    ))
}

pub(super) fn frame(p: &BoxProperties) -> Result<String> {
    check(p.paragraph.flow.numbering.is_none())?;
    let mut lines = paragraph(&p.paragraph)?;
    if p.writing.is_some_and(|mode| mode != BoxWriting::Horizontal)
        && let Some(mode) = direction(p)?
    {
        // PowerPoint reads the direction of the whole box here.
        lines = lines.with_direction(mode);
    }
    Ok(format!(
        "{}{}{}",
        graphic(p)?,
        lines.xml(),
        font(
            &p.paragraph.format,
            p.paragraph.east_asian.as_ref(),
            p.paragraph.complex.as_ref()
        )?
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
            .flat_map(|n| {
                [
                    n.attribute((STYLE, "name")),
                    n.attribute((PRESENTATION, "name")),
                ]
                .into_iter()
                .flatten()
            })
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
        let mut scripts = design.theme_runs.as_slice();
        check(
            scripts
                .iter()
                .all(|r| r.font.is_none() && r.color.is_none()),
        )?;
        let plain_format = Format::default();
        let text = crate::textbox(model, id)?.1;
        let mut direct = model.text_formats(id)?;
        let mut offset = 0;
        let mut xml = String::new();
        let mut index = 0u32;
        let mut physical = 0;
        loop {
            let p = design.paragraphs.get(&index).cloned().unwrap_or_default();
            let mut end = offset;
            loop {
                end += text[end..].find('\n').unwrap_or(text.len() - end);
                if end == text.len() {
                    break;
                }
                index = index.checked_add(1).ok_or(Error::Limit)?;
                if !design.soft_breaks.contains(&index) {
                    break;
                }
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
                let style = self.add(
                    "paragraph",
                    paragraph(&p)?.xml()
                        + &font(&p.format, p.east_asian.as_ref(), p.complex.as_ref())?,
                )?;
                format!(r#" text:style-name="{style}""#)
            } else {
                String::new()
            };
            let anchor = anchors
                .and_then(|items| items.get(physical))
                .and_then(|p| p.attribute((super::super::animation::XML, "id")))
                .map(|id| escape(id).map(|id| format!(r#" xml:id="{id}""#)))
                .transpose()?
                .unwrap_or_default();
            xml.push_str(&format!(r#"<text:p xmlns:text="{TEXT}"{attr}{anchor}>"#));
            while offset < end {
                let mut stop = end;
                let mut format = None;
                let (mut asian, mut complex) = (None, None);
                if let Some(run) = direct.first().filter(|r| r.bytes.start < end) {
                    check(run.bytes.end <= end && offset < run.bytes.end)?;
                    if run.bytes.start <= offset {
                        stop = run.bytes.end;
                        format = Some(&run.format);
                    } else {
                        stop = run.bytes.start;
                    }
                }
                if let Some(run) = scripts.first().filter(|r| r.bytes.start < end) {
                    check(run.bytes.end <= end && offset < run.bytes.end)?;
                    if run.bytes.start <= offset {
                        stop = stop.min(run.bytes.end);
                        asian = run.east_asian.as_ref();
                        complex = run.complex.as_ref();
                    } else {
                        stop = stop.min(run.bytes.start);
                    }
                }
                let data =
                    text::content(text.get(offset..stop).ok_or(Error::Unrepresentable)?, false)?;
                if format.is_some() || asian.is_some() || complex.is_some() {
                    let style = self.add(
                        "text",
                        font(format.unwrap_or(&plain_format), asian, complex)?,
                    )?;
                    xml.push_str(&format!(
                        r#"<text:span text:style-name="{style}">{data}</text:span>"#
                    ));
                } else {
                    xml.push_str(&data);
                }
                if direct.first().is_some_and(|r| r.bytes.end == stop) {
                    direct = &direct[1..];
                }
                if scripts.first().is_some_and(|r| r.bytes.end == stop) {
                    scripts = &scripts[1..];
                }
                offset = stop;
            }
            xml.push_str("</text:p>");
            if p.flow.numbering.is_some() {
                xml.push_str("</text:numbered-paragraph>");
            }
            if xml.len() > MAX_EXPANDED_BYTES {
                return Err(Error::Limit);
            }
            physical += 1;
            if end == text.len() {
                break;
            }
            offset = end + 1;
        }
        check(direct.is_empty() && scripts.is_empty())?;
        check(anchors.is_none_or(|items| items.len() == physical))?;
        Ok(xml)
    }
}
