use super::*;

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(in crate::odf::slides) enum Scope {
    Common,
    Content,
    Sheet,
}

type Index<'a, 'i> = BTreeMap<(Scope, &'a str, &'a str), Option<Node<'a, 'i>>>;

pub(in crate::odf::slides) struct Styles<'a, 'i> {
    items: Index<'a, 'i>,
    fonts: text::Fonts<'a, 'i>,
}

pub(super) fn family<'a>(frame: Node<'a, '_>) -> (&'static str, &'static str, Option<&'a str>) {
    if let Some(name) = frame.attribute((PRESENTATION, "style-name")) {
        ("presentation", PRESENTATION, Some(name))
    } else {
        ("graphic", DRAW, frame.attribute((DRAW, "style-name")))
    }
}

pub(super) fn dimension(value: &str) -> Result<u64> {
    let n = emu(value).map_err(|_| Error::Unsupported)?;
    n.try_into().map_err(|_| Error::Unsupported)
}

pub(super) fn flag(value: &str) -> Result<bool> {
    match value {
        "1" | "true" => Ok(true),
        "0" | "false" => Ok(false),
        _ => Err(Error::Unsupported),
    }
}

/// What `style:writing-mode` says about the lines, and whether columns go from right to left.
fn direction(value: &str) -> Option<(BoxWriting, bool)> {
    use BoxWriting::*;
    Some(match value {
        "lr-tb" | "lr" => (Horizontal, false),
        "rl-tb" | "rl" => (Horizontal, true),
        "tb-rl" | "tb" => (EastAsianVertical, false),
        "tb-lr" => (MongolianVertical, false),
        "sideways-rl" => (Vertical, false),
        "sideways-lr" => (Vertical270, false),
        _ => return None,
    })
}

fn graphic(props: Node<'_, '_>, out: &mut BoxProperties) -> Result<()> {
    if let Some(value) = props
        .attribute((STYLE, "writing-mode"))
        .filter(|v| *v != "page")
    {
        let (mode, rtl) = direction(value).ok_or(Error::Unsupported)?;
        out.writing = Some(mode);
        out.rtl_columns = Some(rtl);
    }
    for (margin, name) in out.margins.iter_mut().zip([
        "padding-top",
        "padding-right",
        "padding-bottom",
        "padding-left",
    ]) {
        if let Some(value) = props
            .attribute((FO, name))
            .or_else(|| props.attribute((FO, "padding")))
        {
            *margin = Some(dimension(value)?);
        }
    }
    if let Some(columns) = props
        .children()
        .find(|c| c.has_tag_name((STYLE, "columns")))
    {
        if columns.children().any(|n| n.is_element()) {
            return Err(Error::Unsupported);
        }
        let count = columns
            .attribute((FO, "column-count"))
            .unwrap_or("1")
            .parse::<u16>()
            .map_err(|_| Error::Unsupported)?;
        if !(1..=16).contains(&count) {
            return Err(Error::Unsupported);
        }
        out.columns = Some(count);
        out.column_gap = columns
            .attribute((FO, "column-gap"))
            .map(dimension)
            .transpose()?;
    }
    if let Some(vertical) = props.attribute((DRAW, "textarea-vertical-align")) {
        out.vertical = Some(match vertical {
            "top" => BoxVertical::Top,
            "middle" => BoxVertical::Center,
            "bottom" => BoxVertical::Bottom,
            "justify" => BoxVertical::Justified,
            _ => return Err(Error::Unsupported),
        });
    }
    if let Some(wrap) = props.attribute((FO, "wrap-option")) {
        out.wrap = Some(match wrap {
            "wrap" => true,
            "no-wrap" => false,
            _ => return Err(Error::Unsupported),
        });
    }
    // ODF 1.4 part 3 §20.327. A drawing page has no following page to receive a new frame.
    if props.attribute((STYLE, "overflow-behavior")) == Some("clip") {
        out.vertical_overflow = Some(BoxOverflow::Clip);
        out.clip_horizontal = Some(true);
    }
    let grow = props
        .attribute((DRAW, "auto-grow-height"))
        .map(flag)
        .transpose()?;
    let shrink = props
        .attribute((STYLE, "shrink-to-fit"))
        .map(flag)
        .transpose()?;
    if grow.is_some() || shrink.is_some() {
        let resize = grow.unwrap_or(out.fit == Some(BoxFit::ResizeShape));
        let reduce = shrink.unwrap_or(matches!(out.fit, Some(BoxFit::Shrink { .. })));
        out.fit = Some(match (resize, reduce) {
            (true, true) => return Err(Error::Unsupported),
            (true, false) => BoxFit::ResizeShape,
            (false, true) => BoxFit::Shrink { minimum: 1_000 },
            (false, false) => BoxFit::None,
        });
    }
    Ok(())
}

impl<'a, 'i> Styles<'a, 'i> {
    pub(in crate::odf::slides) fn new(root: Node<'a, 'i>, sheet: Option<Node<'a, 'i>>) -> Self {
        let mut items = Index::new();
        for (source, scope) in sheet
            .into_iter()
            .map(|n| (n, Scope::Sheet))
            .chain([(root, Scope::Content)])
        {
            for group in source.children().filter(Node::is_element) {
                let section = if group.has_tag_name((OFFICE, "styles")) {
                    Scope::Common
                } else if group.has_tag_name((OFFICE, "automatic-styles")) {
                    scope
                } else {
                    continue;
                };
                for item in group.children().filter(Node::is_element) {
                    if let Some(family) = item.attribute((STYLE, "family")) {
                        let key = if item.has_tag_name((STYLE, "default-style")) {
                            ""
                        } else if item.has_tag_name((STYLE, "style"))
                            && let Some(name) =
                                item.attribute((STYLE, "name")).filter(|s| !s.is_empty())
                        {
                            name
                        } else {
                            continue;
                        };
                        items
                            .entry((section, family, key))
                            .and_modify(|v| *v = None)
                            .or_insert(Some(item));
                    }
                }
            }
        }
        Self {
            items,
            fonts: text::Fonts::new(root, sheet),
        }
    }

    pub(super) fn find(&self, scope: Scope, family: &str, key: &str) -> Result<Node<'a, 'i>> {
        self.items
            .get(&(scope, family, key))
            .or_else(|| self.items.get(&(Scope::Common, family, key)))
            .copied()
            .flatten()
            .ok_or(Error::Unsupported)
    }

    pub(in crate::odf::slides) fn chain(
        &self,
        mut scope: Scope,
        family: &str,
        key: &str,
        stop: Option<&str>,
    ) -> Result<Vec<Node<'a, 'i>>> {
        let mut chain = Vec::new();
        let mut name = key;
        loop {
            if stop == Some(name) {
                break;
            }
            if chain.len() >= 64 {
                return Err(Error::Unsupported);
            }
            let style = self.find(scope, family, name)?;
            if chain.contains(&style) {
                return Err(Error::Unsupported);
            }
            chain.push(style);
            let Some(parent) = style.attribute((STYLE, "parent-style-name")) else {
                break;
            };
            scope = Scope::Common;
            name = parent;
        }
        chain.reverse();
        Ok(chain)
    }

    pub(super) fn background(
        &self,
        node: Node<'_, '_>,
        scope: Scope,
    ) -> Result<Option<SlidePaint>> {
        let Some(key) = node.attribute((DRAW, "style-name")) else {
            return Ok(None);
        };
        let (mut fill, mut color) = (None, None);
        for style in self.chain(scope, "drawing-page", key, None)? {
            if let Some(p) = style
                .children()
                .find(|n| n.has_tag_name((STYLE, "drawing-page-properties")))
            {
                fill = p.attribute((DRAW, "fill")).or(fill);
                color = p.attribute((DRAW, "fill-color")).or(color);
            }
        }
        Ok(match fill {
            None => None,
            Some("none") => Some(SlidePaint::None),
            Some("solid") => {
                let [r, g, b] = odf::read_rgb(color.ok_or(Error::Unsupported)?)
                    .map_err(|_| Error::Unsupported)?;
                Some(SlidePaint::Fill(Fill::Solid([r, g, b, 255])))
            }
            _ => return Err(Error::Unsupported),
        })
    }

    fn apply(&self, style: Node<'a, 'i>, value: &mut BoxProperties) -> Result<bool> {
        let mut removable = true;
        for n in style.children().filter(Node::is_element) {
            if n.has_tag_name((STYLE, "graphic-properties")) {
                graphic(n, value)?;
            } else if n.has_tag_name((STYLE, "paragraph-properties")) {
                let mut flow = flow::read_text(n)?;
                // PowerPoint adds no space between scripts, so the setting only stays in the file.
                (flow.auto_space_de, flow.auto_space_dn) = (None, None);
                flow.inherit(&value.paragraph.flow);
                let side = n.attribute((FO, "text-align"));
                value.paragraph.alignment = match (flow.bidi, side) {
                    (Some(true), Some("right")) => Some(Alignment::Start),
                    (Some(true), Some("left")) => Some(Alignment::End),
                    _ => properties::alignment(n).or(value.paragraph.alignment),
                };
                value.paragraph.flow = flow;
                // PowerPoint states the direction of a box in the paragraphs of its graphic style.
                let mode = n.attribute((STYLE, "writing-mode")).and_then(direction);
                if let Some((mode, _)) = mode.filter(|(mode, _)| *mode != BoxWriting::Horizontal)
                    && style.attribute((STYLE, "family")) != Some("paragraph")
                {
                    value.writing = Some(mode);
                    value.rtl_columns = Some(false);
                }
            } else if n.has_tag_name((STYLE, "text-properties")) {
                let (mut format, known) = properties::checked_text(n, true)?;
                removable &= known;
                let named = |key: &str, raw: (&str, &str)| {
                    if let Some(name) = n.attribute((STYLE, key)) {
                        self.fonts.face(name)
                    } else {
                        n.attribute(raw).and_then(text::family)
                    }
                    .filter(|s| !s.trim().is_empty())
                };
                if let Some(name) = named("font-name", (FO, "font-family")) {
                    format.font_family = Some(name.to_owned());
                }
                for (suffix, slot) in [
                    ("asian", &mut value.paragraph.east_asian),
                    ("complex", &mut value.paragraph.complex),
                ] {
                    if let Some(face) = named(
                        &format!("font-name-{suffix}"),
                        (STYLE, &format!("font-family-{suffix}")),
                    ) {
                        *slot = (Some(face) != format.font_family.as_deref() || slot.is_some())
                            .then(|| BoxFont::Named(face.to_owned()));
                    }
                }
                value.paragraph.format.overlay(&format);
            } else {
                removable = false;
            }
        }
        // The sides at which lines of vertical text begin, as `encode::graphic` writes them.
        let side = style
            .children()
            .find(|n| n.has_tag_name((STYLE, "graphic-properties")))
            .and_then(|n| n.attribute((DRAW, "textarea-horizontal-align")));
        if value
            .writing
            .is_some_and(|mode| mode != BoxWriting::Horizontal)
        {
            value.vertical = match side {
                Some("right") => Some(BoxVertical::Top),
                Some("center") => Some(BoxVertical::Center),
                Some("left") => Some(BoxVertical::Bottom),
                _ => value.vertical,
            };
        }
        Ok(removable)
    }

    pub(super) fn defaults(&self) -> Result<BoxProperties> {
        let mut value = BoxProperties::default();
        for family in ["graphic", "paragraph", "text"] {
            if let Ok(style) = self.find(Scope::Common, family, "") {
                self.apply(style, &mut value)?;
            }
        }
        Ok(value)
    }

    pub(super) fn frame(
        &self,
        frame: Node<'_, '_>,
        scope: Scope,
        stop: Option<&str>,
    ) -> Result<BoxProperties> {
        let (kind, _, name) = family(frame);
        let mut result = BoxProperties::default();
        if let Some(name) = name {
            for style in self.chain(scope, kind, name, stop)? {
                self.apply(style, &mut result)?;
            }
        }
        if let Some(name) = frame.attribute((DRAW, "text-style-name")) {
            for style in self.chain(scope, "paragraph", name, None)? {
                self.apply(style, &mut result)?;
            }
        }
        Ok(result)
    }

    fn direct(&self, n: Node<'_, '_>, kind: &str, protected: &mut bool) -> Result<BoxParagraph> {
        let Some(name) = n.attribute((TEXT, "style-name")) else {
            return Ok(BoxParagraph::default());
        };
        let mut value = BoxProperties::default();
        for style in self.chain(Scope::Content, kind, name, None)? {
            if style
                .parent_element()
                .is_some_and(|p| p.has_tag_name((OFFICE, "styles")))
            {
                *protected = true;
            }
            if !self.apply(style, &mut value)? {
                *protected = true;
            }
        }
        Ok(value.paragraph)
    }

    pub(super) fn retained(&self, container: Node<'_, '_>) -> Result<bool> {
        let Ok(Some(p)) = super::super::editable_paragraph(container) else {
            return Ok(false);
        };
        let mut protected = false;
        self.direct(p, "paragraph", &mut protected)?;
        for span in p.descendants().filter(|n| n.has_tag_name((TEXT, "span"))) {
            self.direct(span, "text", &mut protected)?;
        }
        Ok(protected)
    }

    pub(super) fn read_box(
        &self,
        frame: Node<'_, '_>,
        container: Node<'_, '_>,
        lists: &flow::lists::Lists<'_>,
        inherited: Option<&str>,
    ) -> Result<(BoxDesign, Vec<TextFormat>, bool)> {
        let mut design = BoxDesign {
            placeholder: placeholder(frame),
            properties: self.frame(frame, Scope::Content, inherited)?,
            ..BoxDesign::default()
        };
        let mut protected = false;
        let mut formats = Vec::new();
        let mut offset = 0;
        let mut index = 0u32;
        for p in paragraphs(container) {
            let mut paragraph = self.direct(p, "paragraph", &mut protected)?;
            paragraph.flow.numbering = lists.read(p)?;
            let first = formats.len();
            let first_script = design.theme_runs.len();
            let line = text::decode(p, MAX_EXPANDED_BYTES, |node, _, _, bytes| {
                if bytes.is_empty() {
                    return Ok(());
                }
                let spans = node
                    .ancestors()
                    .take_while(|n| *n != p)
                    .filter(|n| n.has_tag_name((TEXT, "span")))
                    .collect::<Vec<_>>();
                let mut format = Format::default();
                let (mut east_asian, mut complex) = (None, None);
                for span in spans.into_iter().rev() {
                    let properties = self.direct(span, "text", &mut protected)?;
                    format.overlay(&properties.format);
                    east_asian = properties.east_asian.or(east_asian);
                    complex = properties.complex.or(complex);
                }
                if east_asian.is_some() || complex.is_some() {
                    design.theme_runs.push(BoxThemeRun {
                        bytes: offset + bytes.start..offset + bytes.end,
                        font: None,
                        color: None,
                        east_asian,
                        complex,
                    });
                }
                if format != Format::default() {
                    formats.push(TextFormat {
                        bytes: offset + bytes.start..offset + bytes.end,
                        format,
                    });
                }
                Ok(())
            })?;
            offset += line.len();
            if formats.len() > first
                && let Some(last) = formats.last_mut()
            {
                last.bytes.end = last.bytes.end.min(offset);
                if last.bytes.is_empty() {
                    formats.pop();
                }
            }
            if design.theme_runs.len() > first_script
                && let Some(last) = design.theme_runs.last_mut()
            {
                last.bytes.end = last.bytes.end.min(offset);
                if last.bytes.is_empty() {
                    design.theme_runs.pop();
                }
            }
            if paragraph != BoxParagraph::default() {
                design.paragraphs.insert(index, paragraph);
            }
            index = next_paragraph(index, &line, &mut design.soft_breaks)?;
            offset += 1;
        }
        Ok((design, formats, protected))
    }
}
