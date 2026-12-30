use super::*;

#[derive(Clone)]
pub(super) struct Decoder {
    pub class: Conformance,
    pub complete: bool,
    pub theme: Option<Theme>,
    colors: BTreeMap<ThemeColor, ThemeColor>,
}

fn rgb(node: Node<'_, '_>) -> Result<[u8; 3]> {
    let value = value(node)?;
    if value.len() != 6 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::InvalidXml);
    }
    let n = u32::from_str_radix(value, 16).map_err(|_| Error::InvalidXml)?;
    let [_, r, g, b] = n.to_be_bytes();
    Ok([r, g, b])
}

impl Decoder {
    pub fn new(class: Conformance) -> Self {
        Self {
            class,
            complete: true,
            theme: None,
            colors: identity(),
        }
    }

    pub fn mapping(&mut self, root: Node<'_, '_>) -> Result<()> {
        let p = self.class.presentation();
        let a = self.class.drawing();
        let remap = if let Some(override_node) = child(root, p, "clrMapOvr")? {
            child(override_node, a, "overrideClrMapping")?
        } else {
            child(root, p, "clrMap")?
        };
        if let Some(remap) = remap {
            for attr in remap.attributes().filter(|v| v.namespace().is_none()) {
                if let Some(slot) = color_slot(attr.name()) {
                    let mapped = color_slot(attr.value()).ok_or(Error::InvalidXml)?;
                    self.colors.insert(slot, mapped);
                }
            }
        }
        Ok(())
    }

    pub fn color(&mut self, parent: Node<'_, '_>) -> Result<Option<SlidePaint>> {
        let a = self.class.drawing();
        let mut children = xml::children(parent).filter(|n| n.tag_name().namespace() == Some(a));
        let Some(color) = children.next() else {
            return Err(Error::InvalidXml);
        };
        if children.next().is_some() || xml::children(color).any(|n| n.is_element()) {
            self.complete = false;
            return Ok(None);
        }
        let paint = match color.tag_name().name() {
            "srgbClr" => {
                let [r, g, b] = rgb(color)?;
                SlidePaint::Fill(Fill::Solid([r, g, b, 255]))
            }
            "schemeClr" => {
                let Some(slot) = color_slot(value(color)?) else {
                    self.complete = false;
                    return Ok(None);
                };
                let mapped = self.colors[&slot];
                if self
                    .theme
                    .as_ref()
                    .is_some_and(|t| !t.colors.contains_key(&mapped))
                {
                    self.complete = false;
                    return Ok(None);
                }
                SlidePaint::Theme(mapped)
            }
            _ => {
                self.complete = false;
                return Ok(None);
            }
        };
        Ok(Some(paint))
    }

    pub fn paint(&mut self, node: Node<'_, '_>) -> Result<Option<SlidePaint>> {
        let a = self.class.drawing();
        let mut result = None;
        let mut seen = false;
        for n in xml::children(node).filter(|n| n.tag_name().namespace() == Some(a)) {
            let paint = match n.tag_name().name() {
                "noFill" => Some(SlidePaint::None),
                "solidFill" => self.color(n)?,
                "gradFill" | "blipFill" | "pattFill" | "grpFill" => {
                    self.complete = false;
                    None
                }
                _ => continue,
            };
            if seen {
                return Err(Error::InvalidXml);
            }
            seen = true;
            result = paint;
        }
        Ok(result)
    }

    pub fn background(&mut self, root: Node<'_, '_>) -> Result<Option<SlidePaint>> {
        let p = self.class.presentation();
        let Some(bg) = child(required(root, p, "cSld")?, p, "bg")? else {
            return Ok(None);
        };
        match (child(bg, p, "bgPr")?, child(bg, p, "bgRef")?) {
            (Some(props), None) => self.paint(props),
            (None, Some(_)) => {
                self.complete = false;
                Ok(None)
            }
            _ => Err(Error::InvalidXml),
        }
    }

    pub fn format(&mut self, props: Node<'_, '_>) -> Result<BoxParagraph> {
        let a = self.class.drawing();
        let mut out = BoxParagraph::default();
        let format = &mut out.format;
        format.bold = boolean(props, "b")?;
        format.italic = boolean(props, "i")?;
        format.language = props.attribute("lang").map(str::to_owned);
        if format
            .language
            .as_deref()
            .is_some_and(|s| s.trim().is_empty())
        {
            return Err(Error::InvalidXml);
        }
        if let Some(size) = numeric::<u32>(props, "sz")? {
            if !(100..=400_000).contains(&size) {
                return Err(Error::InvalidXml);
            }
            format.font_size_hundredths_pt = std::num::NonZeroU32::new(size);
        }
        if let Some(kern) = numeric::<u32>(props, "kern")? {
            self.complete &= kern.is_multiple_of(50);
            format.kern = Some((kern / 50) + u32::from(kern % 50 >= 25));
        }
        if let Some(space) = numeric::<i32>(props, "spc")? {
            self.complete &= space % 5 == 0;
            format.spacing = Some(space / 5);
        }
        let mut face = None;
        for name in ["latin", "ea", "cs", "sym"] {
            if let Some(n) = child(props, a, name)? {
                let family = n.attribute("typeface").ok_or(Error::InvalidXml)?;
                if family.trim().is_empty() {
                    self.complete = false;
                    continue;
                }
                if face.is_some_and(|existing| existing != family) {
                    self.complete = false;
                    continue;
                }
                face = Some(family);
                match family {
                    "+mj-lt" | "+mj-ea" | "+mj-cs" => out.theme_font = Some(ThemeFont::Major),
                    "+mn-lt" | "+mn-ea" | "+mn-cs" => out.theme_font = Some(ThemeFont::Minor),
                    _ => format.font_family = Some(family.to_owned()),
                }
            }
        }
        match self.paint(props)? {
            Some(SlidePaint::Fill(Fill::Solid([r, g, b, _]))) => format.color_rgb = Some([r, g, b]),
            Some(SlidePaint::Theme(slot)) => out.theme_color = Some(slot),
            Some(_) => self.complete = false,
            None => {}
        }
        if let Some(node) = child(props, a, "highlight")? {
            if let Some(SlidePaint::Fill(Fill::Solid([r, g, b, _]))) = self.color(node)? {
                format.highlight_rgb = Some([r, g, b]);
            } else {
                self.complete = false;
            }
        }
        Ok(out)
    }

    pub fn levels(&mut self, list: Node<'_, '_>, out: &mut BoxProperties) -> Result<()> {
        let a = self.class.drawing();
        if let Some(node) = child(list, a, "defPPr")? {
            out.paragraph = self.paragraph(node, 0)?;
        }
        for level in 0..9 {
            let name = format!("lvl{}pPr", level + 1);
            if let Some(node) = child(list, a, &name)? {
                let paragraph = self.paragraph(node, level)?;
                if paragraph != BoxParagraph::default() {
                    out.levels.insert(level, paragraph);
                }
            }
        }
        Ok(())
    }

    pub fn properties(&mut self, body: Node<'_, '_>, out: &mut BoxProperties) -> Result<()> {
        let a = self.class.drawing();
        if let Some(list) = child(body, a, "lstStyle")? {
            self.levels(list, out)?;
        }
        let Some(n) = child(body, a, "bodyPr")? else {
            return Ok(());
        };
        for (inset, name) in out.margins.iter_mut().zip(["tIns", "rIns", "bIns", "lIns"]) {
            if let Some(value) = numeric::<i64>(n, name)? {
                if value < 0 {
                    self.complete = false;
                } else {
                    *inset = Some(value as u64);
                }
            }
        }
        out.columns = numeric(n, "numCol")?;
        if out.columns.is_some_and(|n| !(1..=16).contains(&n)) {
            return Err(Error::InvalidXml);
        }
        out.column_gap = numeric(n, "spcCol")?;
        out.rotation = numeric(n, "rot")?;
        out.wrap = match n.attribute("wrap") {
            Some("square") => Some(true),
            Some("none") => Some(false),
            None => None,
            _ => return Err(Error::InvalidXml),
        };
        out.vertical = match n.attribute("anchor") {
            Some("t") => Some(BoxVertical::Top),
            Some("ctr") => Some(BoxVertical::Center),
            Some("b") => Some(BoxVertical::Bottom),
            Some("just") => Some(BoxVertical::Justified),
            Some("dist") => Some(BoxVertical::Distributed),
            None => None,
            _ => return Err(Error::InvalidXml),
        };
        if n.attribute("vert").is_some_and(|s| s != "horz") || boolean(n, "rtlCol")? == Some(true) {
            self.complete = false;
        }
        for node in xml::children(n).filter(|n| n.tag_name().namespace() == Some(a)) {
            let fit = match node.tag_name().name() {
                "noAutofit" => BoxFit::None,
                "spAutoFit" => BoxFit::ResizeShape,
                "normAutofit"
                    if node.attribute("fontScale").is_none()
                        && node.attribute("lnSpcReduction").is_none() =>
                {
                    BoxFit::Shrink { minimum: 1_000 }
                }
                "normAutofit" => BoxFit::Scaled {
                    scale: percentage(node.attribute("fontScale").unwrap_or("100000"))?,
                    line_reduction: percentage(node.attribute("lnSpcReduction").unwrap_or("0"))?,
                },
                _ => continue,
            };
            fit.validate().map_err(|_| Error::InvalidXml)?;
            if out.fit.replace(fit).is_some() {
                return Err(Error::InvalidXml);
            }
        }
        Ok(())
    }

    fn run(
        &mut self,
        props: Node<'_, '_>,
        bytes: std::ops::Range<usize>,
        out: &mut BoxDesign,
        formats: &mut Vec<TextFormat>,
    ) -> Result<()> {
        let props = self.format(props)?;
        let font = props.theme_font;
        let color = props.theme_color;
        if font.is_some() || color.is_some() {
            if let Some(prev) = out.theme_runs.last_mut()
                && prev.bytes.end == bytes.start
                && prev.font == font
                && prev.color == color
            {
                prev.bytes.end = bytes.end;
            } else {
                out.theme_runs.push(BoxThemeRun {
                    bytes: bytes.clone(),
                    font,
                    color,
                });
            }
        }
        if props.format != Format::default() {
            if let Some(prev) = formats.last_mut()
                && prev.bytes.end == bytes.start
                && prev.format == props.format
            {
                prev.bytes.end = bytes.end;
            } else {
                formats.push(TextFormat {
                    bytes,
                    format: props.format,
                });
            }
        }
        Ok(())
    }

    pub fn body(&mut self, body: Node<'_, '_>) -> Result<(BoxDesign, Vec<TextFormat>)> {
        let a = self.class.drawing();
        let mut out = BoxDesign::default();
        self.properties(body, &mut out.properties)?;
        let mut formats: Vec<TextFormat> = Vec::new();
        let mut cursor = 0;
        let mut index = 0_u32;
        let mut ending = None;
        for (ordinal, node) in xml::children(body)
            .filter(|n| n.has_tag_name((a, "p")))
            .enumerate()
        {
            if ordinal != 0 {
                index = index.checked_add(1).ok_or(Error::Limit)?;
                if let Some(props) = ending {
                    self.run(props, cursor..cursor + 1, &mut out, &mut formats)?;
                }
                cursor += 1;
            }
            ending = child(node, a, "endParaRPr")?;
            let props = child(node, a, "pPr")?
                .map(|p| self.paragraph(p, 0))
                .transpose()?;
            if let Some(p) = &props
                && *p != BoxParagraph::default()
            {
                out.paragraphs.insert(index, p.clone());
            }
            for item in xml::children(node).filter(|n| n.tag_name().namespace() == Some(a)) {
                if item.has_tag_name((a, "br")) {
                    cursor += 1;
                    index = index.checked_add(1).ok_or(Error::Limit)?;
                    if let Some(p) = &props {
                        let mut copy = p.clone();
                        copy.flow.suppress_numbering = true;
                        copy.flow.numbering = None;
                        copy.flow.before = Some(0);
                        out.paragraphs.insert(index, copy);
                    }
                    continue;
                }
                if !matches!(item.tag_name().name(), "r" | "fld") {
                    continue;
                }
                let Some(content) = child(item, a, "t")? else {
                    continue;
                };
                let start = cursor;
                for piece in xml::children(content).filter(Node::is_text) {
                    let value = piece.text().ok_or(Error::InvalidXml)?;
                    cursor += value.len();
                    index = index
                        .checked_add(value.matches('\n').count() as u32)
                        .ok_or(Error::Limit)?;
                }
                if start == cursor {
                    continue;
                }
                if let Some(rpr) = child(item, a, "rPr")? {
                    self.run(rpr, start..cursor, &mut out, &mut formats)?;
                }
            }
        }
        Ok((out, formats))
    }
}

pub(super) fn safe(root: Node<'_, '_>, class: Conformance) -> bool {
    let a = class.drawing();
    let p = class.presentation();
    root.descendants().all(|n| {
        if n.is_text() {
            return n
                .parent()
                .is_some_and(|parent| parent.has_tag_name((a, "t")))
                || n.text().is_none_or(|s| s.trim().is_empty());
        }
        if !n.is_element() {
            return false;
        }
        let name = n.tag_name().name();
        let attrs: &[&str] = if n.tag_name().namespace() == Some(p) {
            match name {
                "txBody" | "bg" | "bgPr" | "titleStyle" | "bodyStyle" | "otherStyle"
                | "defaultTextStyle" => &[],
                _ => return false,
            }
        } else if n.tag_name().namespace() == Some(a) {
            match name {
                "bodyPr" => &[
                    "numCol", "spcCol", "lIns", "rIns", "tIns", "bIns", "rot", "anchor", "wrap",
                ],
                "normAutofit" => &["fontScale", "lnSpcReduction"],
                "defPPr" | "pPr" | "lvl1pPr" | "lvl2pPr" | "lvl3pPr" | "lvl4pPr" | "lvl5pPr"
                | "lvl6pPr" | "lvl7pPr" | "lvl8pPr" | "lvl9pPr" => {
                    &["lvl", "algn", "marL", "marR", "indent", "rtl"]
                }
                "rPr" | "defRPr" => &["lang", "sz", "b", "i", "spc", "kern"],
                "endParaRPr"
                    if n.parent_element().is_some_and(|p| {
                        p.next_siblings().skip(1).any(|s| s.has_tag_name((a, "p")))
                    }) =>
                {
                    &["lang", "sz", "b", "i", "spc", "kern"]
                }
                "endParaRPr" if n.first_element_child().is_none() => &[],
                "latin" | "buFont" => &["typeface"],
                "srgbClr" | "schemeClr" | "spcPct" | "spcPts" | "buSzPts" => &["val"],
                "buChar" => &["char"],
                "buAutoNum" => &["type", "startAt"],
                "tab" => &["pos", "algn"],
                "p" | "r" | "t" | "lstStyle" | "buNone" | "buClr" | "tabLst" | "spcBef"
                | "spcAft" | "lnSpc" | "solidFill" | "highlight" | "noFill" | "noAutofit"
                | "spAutoFit" => &[],
                _ => return false,
            }
        } else {
            return false;
        };
        n.attributes()
            .all(|attr| attr.namespace().is_none() && attrs.contains(&attr.name()))
    })
}
