use super::*;
use eoc_model::{Strike, Underline};

#[derive(Clone)]
pub(super) struct Decoder {
    pub class: Conformance,
    pub complete: bool,
    pub theme: Option<Theme>,
    pub mapping: Option<SlideColorMap>,
    pub(super) master_mapping: Option<SlideColorMap>,
    pub(super) effective_mapping: Option<SlideColorMap>,
    pub(super) fills: Arc<BTreeMap<u32, Option<SlidePaint>>>,
    pub(super) styles: Arc<style::Styles>,
    /// The pictures that fills of the current part name.
    pub(super) media: super::pictured::Media,
    /// Width and height of a slide.
    pub(super) page: [u64; 2],
}

/// Attributes of a run that are read and written.
const RUN: &[&str] = &[
    "lang", "altLang", "sz", "b", "i", "u", "strike", "cap", "baseline", "spc", "kern",
];

pub(super) const UNDERLINES: [(&str, Underline); 18] = [
    ("none", Underline::None),
    ("words", Underline::Words),
    ("sng", Underline::Single),
    ("dbl", Underline::Double),
    ("heavy", Underline::Heavy),
    ("dotted", Underline::Dotted),
    ("dottedHeavy", Underline::DottedHeavy),
    ("dash", Underline::Dash),
    ("dashHeavy", Underline::DashHeavy),
    ("dashLong", Underline::DashLong),
    ("dashLongHeavy", Underline::DashLongHeavy),
    ("dotDash", Underline::DotDash),
    ("dotDashHeavy", Underline::DotDashHeavy),
    ("dotDotDash", Underline::DotDotDash),
    ("dotDotDashHeavy", Underline::DotDotDashHeavy),
    ("wavy", Underline::Wavy),
    ("wavyHeavy", Underline::WavyHeavy),
    ("wavyDbl", Underline::WavyDouble),
];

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
            mapping: None,
            master_mapping: None,
            effective_mapping: None,
            fills: Arc::default(),
            styles: Arc::default(),
            media: Default::default(),
            page: [1; 2],
        }
    }

    pub fn color(&mut self, parent: Node<'_, '_>) -> Result<Option<SlidePaint>> {
        let a = self.class.drawing();
        let mut children = xml::children(parent).filter(|n| n.tag_name().namespace() == Some(a));
        let Some(color) = children.next() else {
            return Err(Error::InvalidXml);
        };
        if children.next().is_some() {
            self.complete = false;
            return Ok(None);
        }
        let named = ["srgbClr", "schemeClr"].contains(&color.tag_name().name());
        if !named || xml::children(color).any(|n| n.is_element()) {
            let paint = self.changed(parent)?.map(Fill::Solid).map(SlidePaint::Fill);
            self.complete &= paint.is_some();
            return Ok(paint);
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
                let mapped = self.physical(slot);
                if self
                    .theme
                    .as_ref()
                    .is_some_and(|t| !t.colors.contains_key(&mapped))
                {
                    self.complete = false;
                    return Ok(None);
                }
                SlidePaint::Theme(slot)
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
            (Some(props), None) => self.cover(props, self.page),
            (None, Some(reference)) => self.reference(reference),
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
        for name in ["latin", "ea", "cs"] {
            if let Some(n) = child(props, a, name)? {
                let family = n.attribute("typeface").ok_or(Error::InvalidXml)?;
                if family.trim().is_empty() {
                    self.complete = false;
                    continue;
                }
                let suffix = if name == "latin" { "lt" } else { name };
                let face = match family.split_once('-') {
                    Some(("+mj", s)) if s == suffix => BoxFont::Theme(ThemeFont::Major),
                    Some(("+mn", s)) if s == suffix => BoxFont::Theme(ThemeFont::Minor),
                    _ if family.starts_with('+') => {
                        self.complete = false;
                        continue;
                    }
                    _ => BoxFont::Named(family.to_owned()),
                };
                match name {
                    "ea" => out.east_asian = Some(face),
                    "cs" => out.complex = Some(face),
                    _ => match face {
                        BoxFont::Theme(slot) => out.theme_font = Some(slot),
                        BoxFont::Named(name) => format.font_family = Some(name),
                    },
                }
            }
        }
        self.complete &= child(props, a, "sym")?.is_none();
        self.lines(props, format);
        match self.paint(props)? {
            Some(SlidePaint::Fill(Fill::Solid([r, g, b, alpha]))) => {
                // Text is drawn opaque.
                self.complete &= alpha == 255;
                format.color_rgb = Some([r, g, b]);
            }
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

    /// Underline, strike, capitals, rise and second language. An unknown value is kept unread.
    fn lines(&mut self, props: Node<'_, '_>, format: &mut Format) {
        let mut unknown = false;
        if let Some(name) = props.attribute("u") {
            format.underline = UNDERLINES
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, line)| *line);
            unknown |= format.underline.is_none();
        }
        if let Some(name) = props.attribute("strike") {
            format.strike = match name {
                "noStrike" => Some(Strike::None),
                "sngStrike" => Some(Strike::Single),
                "dblStrike" => Some(Strike::Double),
                _ => None,
            };
            unknown |= format.strike.is_none();
        }
        if let Some(name) = props.attribute("cap") {
            match name {
                "none" | "small" | "all" => {
                    format.caps = Some(name == "all");
                    format.small_caps = Some(name == "small");
                }
                _ => unknown = true,
            }
        }
        if let Some(rise) = props.attribute("baseline") {
            let (sign, size) = match rise.trim().strip_prefix('-') {
                Some(size) => (-1, size),
                None => (1, rise),
            };
            format.baseline = crate::opc::picture::percentage(size)
                .ok()
                .and_then(|value| i32::try_from(value).ok())
                .map(|value| sign * value);
            unknown |= format.baseline.is_none();
        }
        if let Some(tag) = props.attribute("altLang") {
            format.alt_language = (!tag.trim().is_empty()).then(|| tag.to_owned());
        }
        self.complete &= !unknown;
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
        out.rtl_columns = boolean(n, "rtlCol")?;
        out.writing = match n.attribute("vert") {
            Some("horz") => Some(BoxWriting::Horizontal),
            Some("vert") => Some(BoxWriting::Vertical),
            Some("vert270") => Some(BoxWriting::Vertical270),
            Some("eaVert") => Some(BoxWriting::EastAsianVertical),
            Some("mongolianVert") => Some(BoxWriting::MongolianVertical),
            Some("wordArtVert") => Some(BoxWriting::WordArtVertical),
            Some("wordArtVertRtl") => Some(BoxWriting::WordArtVerticalRtl),
            None => None,
            _ => return Err(Error::InvalidXml),
        };
        out.wrap = match n.attribute("wrap") {
            Some("square") => Some(true),
            Some("none") => Some(false),
            None => None,
            _ => return Err(Error::InvalidXml),
        };
        out.vertical_overflow = match n.attribute("vertOverflow") {
            Some("overflow") => Some(BoxOverflow::Visible),
            Some("clip") => Some(BoxOverflow::Clip),
            Some("ellipsis") => {
                self.complete = false;
                Some(BoxOverflow::Ellipsis)
            }
            None => None,
            _ => return Err(Error::InvalidXml),
        };
        out.clip_horizontal = match n.attribute("horzOverflow") {
            Some("overflow") => Some(false),
            Some("clip") => Some(true),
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
        if font.is_some()
            || color.is_some()
            || props.east_asian.is_some()
            || props.complex.is_some()
        {
            if let Some(prev) = out.theme_runs.last_mut()
                && prev.bytes.end == bytes.start
                && prev.font == font
                && prev.east_asian == props.east_asian
                && prev.complex == props.complex
                && prev.color == color
            {
                prev.bytes.end = bytes.end;
            } else {
                out.theme_runs.push(BoxThemeRun {
                    bytes: bytes.clone(),
                    font,
                    east_asian: props.east_asian,
                    complex: props.complex,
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
                    if let Some(style) = child(item, a, "rPr")? {
                        self.run(style, cursor..cursor + 1, &mut out, &mut formats)?;
                    }
                    cursor += 1;
                    index = index.checked_add(1).ok_or(Error::Limit)?;
                    out.soft_breaks.insert(index);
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
                    for _ in value.matches('\n') {
                        index = index.checked_add(1).ok_or(Error::Limit)?;
                        out.soft_breaks.insert(index);
                    }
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
    safe_but(root, class, None, |_, _| false)
}

/// Accepts everything inside `mark`, and the attributes that `kept` names.
pub(super) fn safe_but(
    root: Node<'_, '_>,
    class: Conformance,
    mark: Option<Node<'_, '_>>,
    kept: impl Fn(Node<'_, '_>, &str) -> bool,
) -> bool {
    let a = class.drawing();
    let p = class.presentation();
    let inside = |n: Node<'_, '_>| mark.is_some_and(|m| n.ancestors().any(|up| up.id() == m.id()));
    root.descendants().all(|n| {
        if inside(n) {
            return true;
        }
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
        const MAP: &[&str] = &[
            "tx1", "tx2", "bg1", "bg2", "accent1", "accent2", "accent3", "accent4", "accent5",
            "accent6", "hlink", "folHlink",
        ];
        let attrs: &[&str] = if n.tag_name().namespace() == Some(p) {
            match name {
                "clrMap" => MAP,
                "clrMapOvr" => &[],
                "hf" => &["dt", "hdr", "ftr", "sldNum"],
                "bgRef" => &["idx"],
                "txBody" | "bg" | "bgPr" | "titleStyle" | "bodyStyle" | "otherStyle"
                | "defaultTextStyle" => &[],
                _ => return false,
            }
        } else if n.tag_name().namespace() == Some(a) {
            match name {
                "masterClrMapping" => &[],
                "overrideClrMapping" => MAP,
                "bodyPr" => &[
                    "numCol",
                    "spcCol",
                    "lIns",
                    "rIns",
                    "tIns",
                    "bIns",
                    "rot",
                    "anchor",
                    "wrap",
                    "vert",
                    "rtlCol",
                    "vertOverflow",
                    "horzOverflow",
                ],
                "normAutofit" => &["fontScale", "lnSpcReduction"],
                "defPPr" | "pPr" | "lvl1pPr" | "lvl2pPr" | "lvl3pPr" | "lvl4pPr" | "lvl5pPr"
                | "lvl6pPr" | "lvl7pPr" | "lvl8pPr" | "lvl9pPr" => &[
                    "lvl",
                    "algn",
                    "marL",
                    "marR",
                    "indent",
                    "rtl",
                    "eaLnBrk",
                    "hangingPunct",
                ],
                "rPr" | "defRPr" => RUN,
                "endParaRPr"
                    if n.parent_element().is_some_and(|p| {
                        p.next_siblings().skip(1).any(|s| s.has_tag_name((a, "p")))
                    }) =>
                {
                    RUN
                }
                "endParaRPr" if n.first_element_child().is_none() => &[],
                "latin" | "buFont" | "ea" | "cs" => &["typeface"],
                "br" if n
                    .parent_element()
                    .is_some_and(|parent| parent.has_tag_name((a, "p")))
                    && n.children()
                        .filter(Node::is_element)
                        .all(|c| c.has_tag_name((a, "rPr"))) =>
                {
                    &[]
                }
                "srgbClr" | "schemeClr" | "spcPct" | "spcPts" | "buSzPts" => &["val"],
                "buChar" => &["char"],
                "buAutoNum" => &["type", "startAt"],
                "tab" => &["pos", "algn"],
                "txBody" | "p" | "r" | "t" | "lstStyle" | "buNone" | "buClr" | "tabLst"
                | "spcBef" | "spcAft" | "lnSpc" | "solidFill" | "highlight" | "noFill"
                | "noAutofit" | "spAutoFit" => &[],
                _ => return false,
            }
        } else {
            return false;
        };
        n.attributes().all(|attr| {
            attr.namespace().is_none() && (attrs.contains(&attr.name()) || kept(n, attr.name()))
        })
    })
}
