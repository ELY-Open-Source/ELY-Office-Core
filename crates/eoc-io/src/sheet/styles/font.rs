//! ISO/IEC 29500-1 §18.8.22 and §18.4.7. Gaps are filled as Excel fills them, see tests/excel/look/fonts.tsv.
use std::num::NonZeroU32;

use eoc_model::{Script, Strike, Underline};
use roxmltree::Node;

use super::look::{Colors, OFFICE_FONTS};
use super::*;
use crate::xml::finite_number;

const BLACK: [u8; 3] = [0; 3];

/// Every property that a font record shows. The workbook may leave the family and the size open.
#[derive(Clone, Debug, Default, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct Face {
    pub family: Option<String>,
    pub size: Option<NonZeroU32>,
    pub bold: bool,
    pub italic: bool,
    pub rgb: [u8; 3],
    pub script: Option<Script>,
    /// One of the kinds in `LINES`.
    pub underline: Underline,
    pub strike: bool,
}

const LINES: [(&str, Underline); 5] = [
    ("none", Underline::None),
    ("single", Underline::Single),
    ("double", Underline::Double),
    ("singleAccounting", Underline::Accounting),
    ("doubleAccounting", Underline::DoubleAccounting),
];

fn on(node: Node<'_, '_>, key: &'static str) -> Result<bool> {
    let Some(node) = child(node, key)? else {
        return Ok(false);
    };
    Ok(crate::sheet::constraints::flag(node, "val")?.unwrap_or(true))
}

/// Whether a font record is the one of a new workbook of Excel 16.0.20625. One other value makes it an
/// ordinary font.
pub(in crate::sheet) fn of_new_workbook(node: Node<'_, '_>) -> Result<bool> {
    let known = [
        ("sz", "val", "11"),
        ("color", "theme", "1"),
        ("name", "val", OFFICE_FONTS[1]),
        ("family", "val", "2"),
        ("scheme", "val", "minor"),
    ];
    for (key, attribute, value) in known {
        let found = child(node, key)?;
        let same =
            |n: Node<'_, '_>| n.attribute(attribute) == Some(value) && n.attributes().len() == 1;
        if !found.is_some_and(same) {
            return Ok(false);
        }
    }
    Ok(node.children().filter(Node::is_element).count() == known.len())
}

impl Face {
    pub(in crate::sheet) fn line(node: Node<'_, '_>) -> Result<Underline> {
        let kind = node.attribute("val").unwrap_or("single");
        let known = LINES.iter().find(|(name, _)| *name == kind);
        Ok(known.ok_or(Error::InvalidXml)?.1)
    }

    pub(in crate::sheet) fn crossed(node: Node<'_, '_>) -> Result<Strike> {
        let set = crate::sheet::constraints::flag(node, "val")?;
        Ok(struck(set.unwrap_or(true)))
    }

    /// The lines of a partial font, where an absent one leaves that of the cell.
    pub(in crate::sheet) fn line_elements(format: &eoc_model::Format) -> Result<String> {
        let mut xml = String::new();
        match format.strike {
            None => {}
            Some(Strike::Double) => return Err(Error::Unrepresentable),
            Some(strike) => {
                let set = u8::from(strike == Strike::Single);
                xml.push_str(&format!(r#"<strike val="{set}"/>"#));
            }
        }
        if let Some(line) = format.underline {
            let known = LINES.iter().find(|(_, kind)| *kind == line);
            let (name, _) = known.ok_or(Error::Unrepresentable)?;
            xml.push_str(&format!(r#"<u val="{name}"/>"#));
        }
        Ok(xml)
    }

    /// `name` is the element with the family. `base` fills a missing family or size, never a color.
    pub(in crate::sheet) fn read(
        node: Node<'_, '_>,
        name: &'static str,
        colors: &Colors,
        base: &Self,
    ) -> Result<Self> {
        let scheme = child(node, "scheme")?.and_then(|n| n.attribute("val"));
        let stored = child(node, name)?
            .and_then(|n| n.attribute("val"))
            .filter(|name| !name.trim().is_empty());
        // The theme decides before the stored name.
        let family = match scheme {
            Some("minor") => colors.font(false),
            Some("major") => colors.font(true),
            _ => None,
        };
        let size = match child(node, "sz")?.and_then(|n| n.attribute("val")) {
            Some(value) => {
                let size = (finite_number(value)? * 100.).round();
                if !(1. ..=40_900.).contains(&size) {
                    return Err(Error::InvalidXml);
                }
                NonZeroU32::new(size as u32)
            }
            None => base.size,
        };
        let script = match child(node, "vertAlign")?.and_then(|n| n.attribute("val")) {
            Some("superscript") => Some(Script::Superscript),
            Some("subscript") => Some(Script::Subscript),
            _ => None,
        };
        let underline = child(node, "u")?.map_or(Ok(Underline::None), Self::line)?;
        Ok(Self {
            underline,
            strike: on(node, "strike")?,
            family: family
                .or(stored)
                .map(str::to_owned)
                .or_else(|| base.family.clone()),
            size,
            bold: on(node, "b")?,
            italic: on(node, "i")?,
            rgb: colors.resolve(child(node, "color")?, BLACK)?,
            script,
        })
    }

    /// The text defaults of a workbook whose plain cells use this face. The grid keeps the weight.
    pub(crate) fn defaults(&self) -> eoc_model::Format {
        eoc_model::Format {
            font_family: self.family.clone(),
            font_size_hundredths_pt: self.size,
            italic: self.italic.then_some(true),
            color_rgb: (self.rgb != BLACK).then_some(self.rgb),
            script: self.script,
            underline: (self.underline != Underline::None).then_some(self.underline),
            strike: self.strike.then_some(Strike::Single),
            ..eoc_model::Format::default()
        }
    }

    /// What a cell stores beside the text defaults.
    pub(crate) fn against(&self, base: &Self) -> eoc_model::Format {
        fn other<T: PartialEq + Clone>(value: &T, base: &T) -> Option<T> {
            (value != base).then(|| value.clone())
        }
        eoc_model::Format {
            font_family: other(&self.family, &base.family).flatten(),
            font_size_hundredths_pt: other(&self.size, &base.size).flatten(),
            italic: other(&self.italic, &base.italic),
            color_rgb: other(&self.rgb, &base.rgb),
            script: other(&self.script, &base.script).map(|s| s.unwrap_or(Script::Baseline)),
            underline: other(&self.underline, &base.underline),
            strike: other(&self.strike, &base.strike).map(struck),
            ..eoc_model::Format::default()
        }
    }

    /// The font of single characters, which does not depend on the cell.
    pub(crate) fn absolute(&self) -> eoc_model::Format {
        eoc_model::Format {
            font_family: self.family.clone(),
            font_size_hundredths_pt: self.size,
            bold: Some(self.bold),
            italic: Some(self.italic),
            color_rgb: Some(self.rgb),
            script: Some(self.script.unwrap_or(Script::Baseline)),
            underline: Some(self.underline),
            strike: Some(struck(self.strike)),
            ..eoc_model::Format::default()
        }
    }

    pub(crate) fn with(&self, format: &eoc_model::Format) -> Result<Self> {
        let known = eoc_model::Format {
            font_family: format.font_family.clone(),
            font_size_hundredths_pt: format.font_size_hundredths_pt,
            bold: format.bold,
            italic: format.italic,
            color_rgb: format.color_rgb,
            script: format.script,
            underline: format.underline,
            strike: format.strike,
            ..eoc_model::Format::default()
        };
        let line = known.underline.unwrap_or(self.underline);
        let held = LINES.iter().any(|(_, kind)| *kind == line);
        if known != *format || !held || known.strike == Some(Strike::Double) {
            return Err(Error::Unrepresentable);
        }
        Ok(Self {
            family: known.font_family.or_else(|| self.family.clone()),
            size: known.font_size_hundredths_pt.or(self.size),
            bold: known.bold.unwrap_or(self.bold),
            italic: known.italic.unwrap_or(self.italic),
            rgb: known.color_rgb.unwrap_or(self.rgb),
            script: known
                .script
                .map_or(self.script, |s| (s != Script::Baseline).then_some(s)),
            underline: line,
            strike: known
                .strike
                .map_or(self.strike, |strike| strike != Strike::None),
        })
    }

    fn size_text(&self) -> Option<String> {
        self.size
            .map(|size| (f64::from(size.get()) / 100.).to_string())
    }

    /// The properties of a run, in the order that Excel writes them.
    pub(crate) fn encode(&self, name: &str) -> Result<String> {
        let mut xml = String::new();
        for (key, set) in [
            ("b", self.bold),
            ("i", self.italic),
            ("strike", self.strike),
        ] {
            if set {
                xml.push_str(&format!("<{key}/>"));
            }
        }
        if let Some(value) = line_name(self.underline) {
            xml.push_str(&format!(r#"<u val="{value}"/>"#));
        }
        if let Some(value) = script_name(self.script) {
            xml.push_str(&format!(r#"<vertAlign val="{value}"/>"#));
        }
        if let Some(size) = self.size_text() {
            xml.push_str(&format!(r#"<sz val="{size}"/>"#));
        }
        xml.push_str(&look::color("color", self.rgb));
        if let Some(family) = &self.family {
            let family = crate::xml::escape(family)?;
            xml.push_str(&format!(r#"<{name} val="{family}"/>"#));
        }
        Ok(xml)
    }
}

fn struck(strike: bool) -> Strike {
    if strike { Strike::Single } else { Strike::None }
}

fn line_name(line: Underline) -> Option<&'static str> {
    let mut drawn = LINES.iter().skip(1);
    drawn.find(|(_, kind)| *kind == line).map(|(name, _)| *name)
}

fn script_name(script: Option<Script>) -> Option<&'static str> {
    match script? {
        Script::Superscript => Some("superscript"),
        Script::Subscript => Some("subscript"),
        Script::Baseline => None,
    }
}

// The order in which Excel writes the properties of a font.
const ORDER: [&str; 15] = [
    "b",
    "i",
    "strike",
    "condense",
    "extend",
    "outline",
    "shadow",
    "u",
    "vertAlign",
    "sz",
    "color",
    "name",
    "family",
    "charset",
    "scheme",
];

/// Change only the differing properties of a stored font. Everything else in it stays.
fn change(font: Node<'_, '_>, old: &Face, new: &Face, ns: &str) -> Result<String> {
    let mut edits = Edits::default();
    let mut added = BTreeMap::<usize, String>::new();
    let mut set = |key: &'static str, attributes: Option<String>| -> Result<()> {
        let xml = attributes.map(|text| format!(r#"<{key} xmlns="{ns}"{text}/>"#));
        if let Some(present) = child(font, key)? {
            if present.parent() != Some(font) {
                return Err(Error::Unrepresentable);
            }
            edits.replace(present.range(), xml.unwrap_or_default());
        } else if let Some(xml) = xml {
            let at = ORDER.iter().position(|name| *name == key);
            added.insert(at.ok_or(Error::Unrepresentable)?, xml);
        }
        Ok(())
    };
    let value =
        |text: &str| -> Result<String> { Ok(format!(r#" val="{}""#, crate::xml::escape(text)?)) };
    for (key, before, after) in [
        ("b", old.bold, new.bold),
        ("i", old.italic, new.italic),
        ("strike", old.strike, new.strike),
    ] {
        if before != after {
            set(key, Some(format!(r#" val="{}""#, u8::from(after))))?;
        }
    }
    if old.underline != new.underline {
        set("u", line_name(new.underline).map(value).transpose()?)?;
    }
    if old.script != new.script {
        set("vertAlign", script_name(new.script).map(value).transpose()?)?;
    }
    if old.size != new.size {
        set("sz", new.size_text().as_deref().map(value).transpose()?)?;
    }
    if old.rgb != new.rgb {
        let [r, g, b] = new.rgb;
        set("color", Some(format!(r#" rgb="FF{r:02X}{g:02X}{b:02X}""#)))?;
    }
    if old.family != new.family {
        // The class, character set and theme slot belong to the former name.
        for key in ["family", "charset", "scheme"] {
            set(key, None)?;
        }
        set("name", new.family.as_deref().map(value).transpose()?)?;
    }
    let mut tail = String::new();
    for (index, xml) in added {
        let next = crate::xml::children(font).find(|n| {
            ORDER[index + 1..].contains(&n.tag_name().name()) || n.has_tag_name((ns, "extLst"))
        });
        match next {
            Some(next) if next.parent() == Some(font) => {
                let at = next.range().start;
                edits.replace(at..at, xml);
            }
            Some(_) => return Err(Error::Unrepresentable),
            None => tail.push_str(&xml),
        }
    }
    if !tail.is_empty() {
        edits.append(font, tail)?;
    }
    edits.apply_node(font)
}

pub(super) struct FontList<'a, 'i> {
    container: Option<Node<'a, 'i>>,
    fonts: Vec<Node<'a, 'i>>,
    added: BTreeMap<(u32, Face), u32>,
    extra: String,
}

impl<'a, 'i> FontList<'a, 'i> {
    pub(super) fn read(root: Node<'a, 'i>) -> Result<Self> {
        let container = child(root, "fonts")?;
        let fonts = container
            .into_iter()
            .flat_map(|list| children(list, "font"))
            .collect();
        Ok(Self {
            container,
            fonts,
            added: BTreeMap::new(),
            extra: String::new(),
        })
    }

    pub(super) fn index(&mut self, source: u32, old: &Face, new: &Face, ns: &str) -> Result<u32> {
        let key = (source, new.clone());
        if let Some(&id) = self.added.get(&key) {
            return Ok(id);
        }
        let index = self.fonts.len().max(1) + self.added.len();
        if index >= u16::MAX as usize {
            return Err(Error::Limit);
        }
        let xml = if let Some(&font) = self.fonts.get(source as usize) {
            if font.parent() != self.container {
                return Err(Error::Unrepresentable);
            }
            change(font, old, new, ns)?
        } else if source == 0 && self.fonts.is_empty() {
            let blank = format!(r#"<font xmlns="{ns}"/>"#);
            let doc = parse(&blank)?;
            let xml = change(doc.root_element(), old, new, ns)?;
            if self.added.is_empty() {
                self.extra = blank;
            }
            xml
        } else {
            return Err(Error::Unrepresentable);
        };
        if xml.len() > MAX_EXPANDED_BYTES - self.extra.len() {
            return Err(Error::Limit);
        }
        self.extra.push_str(&xml);
        self.added.insert(key, index as u32);
        Ok(index as u32)
    }

    pub(super) fn append(&self, root: Node<'_, '_>, ns: &str, edits: &mut Edits) -> Result<()> {
        if self.added.is_empty() {
            return Ok(());
        }
        let count = self.fonts.len().max(1) + self.added.len();
        if let Some(list) = self.container {
            if list.parent() != Some(root) {
                return Err(Error::Unrepresentable);
            }
            set_attribute(list, "count", &count.to_string(), edits)?;
            edits.append(list, self.extra.clone())?;
        } else {
            let pos = root
                .children()
                .find(|n| n.is_element() && !n.has_tag_name((ns, "numFmts")))
                .ok_or(Error::InvalidXml)?
                .range()
                .start;
            edits.replace(
                pos..pos,
                format!(
                    r#"<fonts xmlns="{ns}" count="{count}">{}</fonts>"#,
                    self.extra
                ),
            );
        }
        Ok(())
    }
}

/// Change the font of plain cells in a workbook that has no other formats yet.
pub(super) fn set_default(
    source: &str,
    old: &eoc_model::Format,
    new: &eoc_model::Format,
    ns: &str,
) -> Result<String> {
    let doc = parse(source)?;
    let root = doc.root_element();
    let count = |list, item| -> Result<usize> {
        Ok(child(root, list)?.map_or(0, |n| children(n, item).count()))
    };
    if count("cellXfs", "xf")? != 1 || count("fonts", "font")? != 1 {
        return Err(Error::Unrepresentable);
    }
    let font = child(root, "fonts")?
        .and_then(|list| children(list, "font").next())
        .ok_or(Error::Unrepresentable)?;
    let [old, new] = [old, new].map(|format| Face::default().with(format));
    let xml = change(font, &old?, &new?, ns)?;
    let mut edits = Edits::default();
    edits.replace(font.range(), xml);
    edits.apply(source)
}
