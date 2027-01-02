//! ODF 1.4 Part 3 §§16.29.29 and 20.191–20.394. The Latin font stands for the cell.
use std::cell::Cell;
use std::num::NonZeroU32;

use eoc_model::{EMU_PER_PT, Script, Underline};

use super::look::{color, known};
use super::styles::{Catalog, Change};
use super::*;
use crate::odf::STYLE;
use crate::odf::slides::scaled_emu;
use crate::odf::text::FO;
pub(in crate::odf::sheet) use crate::sheet::Face;

fn size(value: &str) -> Result<NonZeroU32> {
    let emu = scaled_emu(value, 100)?;
    let point = i128::from(EMU_PER_PT);
    u32::try_from((emu + point / 2).div_euclid(point))
        .ok()
        .filter(|size| *size <= 40_900)
        .and_then(NonZeroU32::new)
        .ok_or(Error::InvalidXml)
}

// A share of the line, or a word before the share of the size.
fn script(value: &str) -> Result<Option<Script>> {
    let first = value
        .split_ascii_whitespace()
        .next()
        .ok_or(Error::InvalidXml)?;
    Ok(match first {
        "super" => Some(Script::Superscript),
        "sub" => Some(Script::Subscript),
        _ => {
            let share = first.strip_suffix('%').ok_or(Error::InvalidXml)?;
            match crate::xml::finite_number(share)? {
                n if n > 0. => Some(Script::Superscript),
                n if n < 0. => Some(Script::Subscript),
                _ => None,
            }
        }
    })
}

/// The weight stays with the grid, so it is not read here.
pub(super) fn read(
    catalog: &Catalog<'_, '_>,
    name: Option<&str>,
    unread: &Cell<bool>,
) -> Result<Face> {
    let text = |ns, key| catalog.text(name, |props| props.attribute((ns, key)));
    let family = catalog.text(name, |props| match props.attribute((STYLE, "font-name")) {
        Some(face) => catalog.face(face),
        None => props
            .attribute((FO, "font-family"))
            .and_then(crate::odf::text::family),
    })?;
    let window = text(STYLE, "use-window-font-color")? == Some("true");
    let rgb = match text(FO, "color")? {
        Some(value) if !window => known(color(value), [0; 3], unread)?,
        _ => [0; 3],
    };
    let size = match text(FO, "font-size")?.map(str::trim) {
        // A share refers to the parent style and is rare in worksheets.
        Some(value) if value.ends_with('%') => known(Err(Error::Unsupported), None, unread)?,
        Some(value) => known(size(value).map(Some), None, unread)?,
        None => None,
    };
    let script = match text(STYLE, "text-position")? {
        Some(value) => known(script(value), None, unread)?,
        None => None,
    };
    // Other styles of line, such as waves, are shown as the plain one.
    let drawn = |value: Option<&str>| value.is_some_and(|style| style != "none");
    let twice = |value: Option<&str>| value == Some("double");
    let underline = if !drawn(text(STYLE, "text-underline-style")?) {
        Underline::None
    } else if twice(text(STYLE, "text-underline-type")?) {
        Underline::Double
    } else {
        Underline::Single
    };
    Ok(Face {
        underline,
        strike: drawn(text(STYLE, "text-line-through-style")?),
        family: family
            .filter(|name| !name.trim().is_empty())
            .map(str::to_owned),
        size,
        bold: false,
        italic: matches!(text(FO, "font-style")?, Some("italic" | "oblique")),
        rgb,
        script,
    })
}

/// Attributes of the text properties that turn the old font into the new one.
pub(super) fn changes(old: &Face, new: &Face) -> Result<Vec<Change>> {
    let mut out: Vec<Change> = Vec::new();
    if old.family != new.family {
        let family = new.family.as_ref().ok_or(Error::Unrepresentable)?;
        if family.contains('\'') {
            return Err(Error::Unrepresentable);
        }
        out.push((STYLE, "font-name", None));
        out.push((FO, "font-family", Some(format!("'{family}'"))));
    }
    if old.size != new.size {
        let size = new.size.ok_or(Error::Unrepresentable)?;
        let points = f64::from(size.get()) / 100.;
        out.push((FO, "font-size", Some(format!("{points}pt"))));
    }
    if old.italic != new.italic {
        let value = if new.italic { "italic" } else { "normal" };
        out.push((FO, "font-style", Some(value.into())));
    }
    if old.rgb != new.rgb {
        let [r, g, b] = new.rgb;
        out.push((STYLE, "use-window-font-color", None));
        out.push((FO, "color", Some(format!("#{r:02x}{g:02x}{b:02x}"))));
    }
    if old.underline != new.underline {
        let (style, kind) = match new.underline {
            Underline::None => ("none", None),
            Underline::Single => ("solid", Some("single")),
            Underline::Double => ("solid", Some("double")),
            _ => return Err(Error::Unrepresentable),
        };
        out.push((STYLE, "text-underline-style", Some(style.into())));
        out.push((STYLE, "text-underline-type", kind.map(str::to_owned)));
        if kind.is_some() {
            out.push((STYLE, "text-underline-width", Some("auto".into())));
            out.push((STYLE, "text-underline-color", Some("font-color".into())));
        }
    }
    if old.strike != new.strike {
        let style = if new.strike { "solid" } else { "none" };
        out.push((STYLE, "text-line-through-style", Some(style.into())));
        if new.strike {
            out.push((STYLE, "text-line-through-type", Some("single".into())));
        }
    }
    if old.script != new.script {
        let value = match new.script {
            Some(Script::Superscript) => "super 58%",
            Some(Script::Subscript) => "sub 58%",
            _ => "0% 100%",
        };
        out.push((STYLE, "text-position", Some(value.into())));
    }
    Ok(out)
}

/// Asian and complex text has properties of its own, which follow the Latin ones.
pub(super) fn scripts((_, key, value): &Change) -> Vec<Change> {
    let names: &[&'static str] = match *key {
        "font-weight" => &["font-weight-asian", "font-weight-complex"],
        "font-style" => &["font-style-asian", "font-style-complex"],
        "font-size" => &["font-size-asian", "font-size-complex"],
        "font-family" => &["font-family-asian", "font-family-complex"],
        "font-name" => &["font-name-asian", "font-name-complex"],
        _ => &[],
    };
    names
        .iter()
        .map(|&name| (STYLE, name, value.clone()))
        .collect()
}

pub(super) fn is_text(key: &str) -> bool {
    matches!(
        key,
        "font-weight"
            | "font-style"
            | "font-size"
            | "font-family"
            | "font-name"
            | "color"
            | "use-window-font-color"
            | "text-position"
            | "text-underline-style"
            | "text-underline-type"
            | "text-underline-width"
            | "text-underline-color"
            | "text-line-through-style"
            | "text-line-through-type"
    )
}

/// Give a workbook without text defaults those of its model.
pub(super) fn write_defaults(before: Option<&Model>, model: &Model, out: &mut Parts) -> Result<()> {
    let none = eoc_model::Format::default();
    let old = before.map_or(&none, Model::default_format);
    let new = model.default_format();
    if old == new {
        return Ok(());
    }
    let [old, new] = [old, new].map(|format| Face::default().with(format));
    let mut attributes = Vec::new();
    for change in changes(&old?, &new?)? {
        attributes.extend(scripts(&change));
        attributes.push(change);
    }
    let props = styles::attributes("text-properties", &attributes)?;
    let style = format!(
        r#"<style:default-style xmlns:style="{STYLE}" style:family="{CELL}">{props}</style:default-style>"#
    );
    let content = parse(out.text(CONTENT)?)?;
    let version = content
        .root_element()
        .attribute((OFFICE, "version"))
        .ok_or(Error::InvalidPackage)?
        .to_owned();
    let group = format!(r#"<office:styles xmlns:office="{OFFICE}">{style}</office:styles>"#);
    let xml = if out.contains(STYLES) {
        let source = crate::odf::styles(out, &version)?;
        let root = source.root_element();
        let mut edits = Edits::default();
        let common = root.children().find(|n| n.has_tag_name((OFFICE, "styles")));
        if let Some(common) = common {
            if common.children().any(|n| {
                n.has_tag_name((STYLE, "default-style"))
                    && n.attribute((STYLE, "family")) == Some(CELL)
            }) {
                return Err(Error::Unrepresentable);
            }
            match common.first_element_child() {
                Some(first) => {
                    let at = first.range().start;
                    edits.replace(at..at, style);
                }
                None => edits.append(common, style)?,
            }
        } else {
            let first = root
                .children()
                .find(|n| n.is_element() && !n.has_tag_name((OFFICE, "font-face-decls")));
            match first {
                Some(first) => {
                    let at = first.range().start;
                    edits.replace(at..at, group);
                }
                None => edits.append(root, group)?,
            }
        }
        edits.apply(root.document().input_text())?
    } else {
        format!(
            r#"<office:document-styles xmlns:office="{OFFICE}" office:version="{version}">{group}</office:document-styles>"#
        )
    };
    crate::odf::add_styles(out, xml)
}
