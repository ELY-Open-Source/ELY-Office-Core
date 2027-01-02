use std::ops::{Deref, Range};
use std::sync::Arc;

use eoc_model::memory::{self, Category, Charge};
use eoc_model::quota::{self, Quota};
use eoc_model::{Format, Table, TextFormat, halves};
use roxmltree::Node;

use super::styles::{Colors, Face};
use super::{cells, child, children, number, rows_from};
use crate::xml::blocks::{Blocks, List};
use crate::{Error, Result, xml};

/// The fonts of single characters, or None for those that use the font of the cell.
type Runs = Box<[(usize, Option<Arc<Format>>)]>;

/// What the fonts of a string refer to.
pub(super) struct Fonts<'a> {
    pub colors: Colors,
    /// The font of cells without a format.
    pub plain: &'a Face,
}

/// A shared string without its markup. Faults stay with the item and matter only to cells that use it.
pub(super) struct Shared {
    text: Result<Box<str>>,
    runs: Result<Runs>,
    plain: bool,
}

fn runs(item: Node<'_, '_>, fonts: &Fonts<'_>) -> Result<Runs> {
    let mut first = true;
    children(item, "r")
        .map(|run| {
            let len = value(child(run, "t")?.ok_or(Error::InvalidXml)?)?.len();
            let own = child(run, "rPr")?.filter(|n| n.first_element_child().is_some());
            // Excel gives a later run without properties the font of a plain cell, not of its own cell.
            let face = match own {
                Some(props) => Some(Face::read(props, "rFont", &fonts.colors, fonts.plain)?),
                None => (!first).then(|| fonts.plain.clone()),
            };
            first = false;
            Ok((len, face.map(|face| Arc::new(face.absolute()))))
        })
        .collect()
}

/// Shared strings with the memory they were charged for.
#[derive(Default)]
pub(super) struct Strings {
    items: Vec<Shared>,
    room: Charge,
}

impl Deref for Strings {
    type Target = [Shared];

    fn deref(&self) -> &[Shared] {
        &self.items
    }
}

pub(super) fn shared_strings(
    source: Option<&str>,
    ns: &str,
    fonts: Option<&Fonts<'_>>,
) -> Result<Strings> {
    let mut strings = Strings::default();
    let Some(source) = source else {
        return Ok(strings);
    };
    let items = &mut strings.items;
    let blocks = Blocks::split(source, List::Root)?;
    let frame = blocks.frame();
    let doc = blocks.parse(&frame)?;
    let mut remaining = quota::limit(Quota::MemoryBytes) as usize;
    blocks.visit("", doc.root_element(), |root, first, _| {
        if !root.has_tag_name((ns, "sst")) {
            return Err(Error::InvalidXml);
        }
        let before = remaining;
        for item in children(root, "si") {
            if items.len() % 512 == 511 {
                crate::stream::checkpoint()?;
            }
            let text = string(item).map(String::into_boxed_str);
            let size = size_of::<Shared>() + text.as_ref().map_or(0, |text| text.len());
            remaining = remaining
                .checked_sub(size)
                .ok_or_else(|| super::over_memory(Error::Limit))?;
            items.try_reserve(1).map_err(|_| Error::Limit)?;
            items.push(Shared {
                text,
                runs: fonts.map_or_else(|| Ok(Runs::default()), |fonts| runs(item, fonts)),
                plain: plain_item(item) || known_runs(item),
            });
        }
        let size = (before - remaining) as u64;
        strings.room.merge(memory::reserve(Category::Model, size)?);
        Ok(first)
    })?;
    Ok(strings)
}

fn hex_prefix(value: &str) -> Option<u16> {
    let code = value.strip_prefix("_x")?.get(..4)?;
    if code.as_bytes().iter().all(u8::is_ascii_hexdigit) {
        u16::from_str_radix(code, 16).ok()
    } else {
        None
    }
}

fn unit(value: &str) -> Option<u16> {
    hex_prefix(value.get(..7)?.strip_suffix('_')?)
}

/// Excel writes half a character, which its older workbooks can cut off, like a control character.
pub(crate) fn decode(mut value: &str) -> Result<String> {
    let mut text = String::new();
    text.try_reserve_exact(value.len())
        .map_err(|_| Error::Limit)?;
    while let Some(at) = value.find("_x") {
        text.push_str(&value[..at]);
        value = &value[at..];
        let Some(code) = unit(value) else {
            text.push('_');
            value = &value[1..];
            continue;
        };
        value = &value[7..];
        text.push_str(&halves::from_units([code]));
    }
    text.push_str(value);
    Ok(halves::join(text))
}

/// Only texts keep halves of characters, so a number format with one stays an error.
pub(crate) fn decode_format(value: &str) -> Result<String> {
    let code = decode(value)?;
    if halves::has_halves(&code) {
        return Err(Error::InvalidXml);
    }
    Ok(code)
}

fn escaped(ch: char) -> bool {
    matches!(ch, '\0'..='\u{8}' | '\u{b}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}')
}

pub(crate) fn encode(text: &str) -> Result<String> {
    if halves::count(text, false) > 32_767 {
        return Err(Error::Unrepresentable);
    }
    let mut value = String::new();
    if halves::has_halves(text) {
        let pieces = halves::pieces(text);
        for (at, piece) in pieces.iter().enumerate() {
            match piece {
                Ok(part) => encode_part(part, at + 1 < pieces.len(), &mut value),
                Err(unit) => value.push_str(&format!("_x{unit:04X}_")),
            }
        }
    } else {
        encode_part(text, false, &mut value);
    }
    xml::escape(&value)
}

/// `half` tells that half a character follows, whose code starts with an underscore.
fn encode_part(text: &str, half: bool, value: &mut String) {
    for (index, ch) in text.char_indices() {
        let literal = ch == '_'
            && hex_prefix(&text[index..]).is_some()
            && match text[index + 6..].chars().next() {
                Some(next) => next == '_' || escaped(next),
                None => half,
            };
        if literal || escaped(ch) {
            value.push_str(&format!("_x{:04X}_", u32::from(ch)));
        } else {
            value.push(ch);
        }
    }
}

pub(super) fn value(node: Node<'_, '_>) -> Result<String> {
    let mut text = String::new();
    for part in xml::children(node) {
        if part.is_element() {
            return Err(Error::InvalidXml);
        }
        if part.is_text() {
            text.push_str(part.text().ok_or(Error::InvalidXml)?);
        }
    }
    decode(&text)
}

fn string(item: Node<'_, '_>) -> Result<String> {
    let mut runs = children(item, "r");
    if let Some(t) = child(item, "t")? {
        if runs.next().is_some() {
            return Err(Error::InvalidXml);
        }
        return value(t);
    }
    let mut text = String::new();
    for run in runs {
        text.push_str(&value(child(run, "t")?.ok_or(Error::InvalidXml)?)?);
    }
    Ok(text)
}

fn index(v: Node<'_, '_>) -> Result<usize> {
    Ok(number(value(v)?.trim())? as usize)
}

pub(super) fn shared_value(shared: &[Shared], index: usize, remaining: usize) -> Result<String> {
    let text = shared
        .get(index)
        .ok_or(Error::InvalidPackage)?
        .text
        .as_deref()
        .map_err(|&error| error)?;
    if text.len() > remaining {
        return Err(Error::Limit);
    }
    Ok(text.to_owned())
}

pub(crate) fn kind<'a>(cell: Node<'a, '_>) -> &'a str {
    xml::unqualified(cell, "t").map_or("n", |attr| attr.value())
}

pub(super) fn cell_text(
    cell: Node<'_, '_>,
    shared: &mut impl FnMut(usize, usize) -> Result<String>,
    remaining: usize,
) -> Result<String> {
    let kind = kind(cell);
    let v = child(cell, "v")?;
    let inline = child(cell, "is")?;
    if kind == "inlineStr" {
        if v.is_some() || child(cell, "f")?.is_some() {
            return Err(Error::InvalidXml);
        }
        return inline.map_or_else(|| Ok(String::new()), string);
    }
    if inline.is_some() {
        return Err(Error::InvalidXml);
    }
    match (kind, v) {
        ("s", Some(v)) => shared(index(v)?, remaining),
        ("n" | "str" | "d" | "b" | "e", Some(v)) => value(v),
        ("s" | "n" | "str" | "d" | "b" | "e", None) => Ok(String::new()),
        _ => Err(Error::Unsupported),
    }
}

/// Keep the fonts of single characters in one block of rows.
pub(super) fn record_runs(
    (sheet, first): (Node<'_, '_>, u32),
    table: &mut Table,
    shared: &[Shared],
    fonts: &Fonts<'_>,
    remaining: &mut usize,
) -> Result<()> {
    let data = child(sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
    for row in rows_from(data, first) {
        let (r, row) = row?;
        for item in cells(row, r) {
            let (c, cell) = item?;
            let inline;
            let runs: &[_] = match kind(cell) {
                "s" => match child(cell, "v")? {
                    Some(node) => shared
                        .get(index(node)?)
                        .ok_or(Error::InvalidPackage)?
                        .runs
                        .as_deref()
                        .map_err(|&error| error)?,
                    None => continue,
                },
                "inlineStr" => match child(cell, "is")? {
                    Some(item) => {
                        inline = runs(item, fonts)?;
                        &inline
                    }
                    None => continue,
                },
                _ => continue,
            };
            let mut start = 0;
            let mut found: Vec<TextFormat> = Vec::new();
            for (len, format) in runs {
                let bytes = start..start + len;
                start = bytes.end;
                let Some(format) = format.as_ref().filter(|_| !bytes.is_empty()) else {
                    continue;
                };
                if let Some(last) = found.last_mut()
                    && last.bytes.end == bytes.start
                    && last.format == **format
                {
                    last.bytes.end = bytes.end;
                    continue;
                }
                let size =
                    size_of::<TextFormat>() + format.font_family.as_ref().map_or(0, String::len);
                *remaining = remaining.checked_sub(size).ok_or(Error::Limit)?;
                found.push(TextFormat {
                    bytes,
                    format: Format::clone(format),
                });
            }
            if !found.is_empty() {
                table.set_rich_text(r, c, found)?;
            }
        }
    }
    Ok(())
}

/// The body of an inline string. Characters outside the runs get the font of the cell.
pub(super) fn rich(text: &str, runs: &[TextFormat], cell: &Format) -> Result<String> {
    let mut xml = String::new();
    let mut put = |bytes: Range<usize>, format: &Format| -> Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        let text = encode(text.get(bytes).ok_or(Error::Unrepresentable)?)?;
        let props = Face::default().with(format)?.encode("rFont")?;
        xml.push_str(&format!(
            r#"<r><rPr>{props}</rPr><t xml:space="preserve">{text}</t></r>"#
        ));
        Ok(())
    };
    let mut end = 0;
    for run in runs {
        put(end..run.bytes.start, cell)?;
        let mut format = cell.clone();
        format.overlay(&run.format);
        put(run.bytes.clone(), &format)?;
        end = run.bytes.end;
    }
    put(end..text.len(), cell)?;
    Ok(xml)
}

pub(crate) fn plain_value(node: Node<'_, '_>) -> bool {
    node.attributes().all(|attr| xml::is_space(&attr))
        && node.first_element_child().is_none()
        && xml::children(node).all(|part| part.is_text())
}

fn plain_item(item: Node<'_, '_>) -> bool {
    item.attributes().len() == 0
        && xml::children(item).all(|node| {
            (node.is_text() && node.text().is_some_and(|v| v.trim().is_empty()))
                || (node.has_tag_name("t")
                    && node.tag_name().namespace() == item.tag_name().namespace()
                    && plain_value(node))
        })
}

/// Runs with nothing but fonts that the model holds.
fn known_runs(item: Node<'_, '_>) -> bool {
    const PROPERTIES: [&str; 9] = [
        "b",
        "i",
        "vertAlign",
        "sz",
        "color",
        "rFont",
        "family",
        "charset",
        "scheme",
    ];
    let blank = |n: &Node<'_, '_>| n.is_text() && n.text().is_some_and(|v| v.trim().is_empty());
    let ns = item.tag_name().namespace();
    let own = |n: &Node<'_, '_>, name: &str| n.has_tag_name(name) && n.tag_name().namespace() == ns;
    item.attributes().len() == 0
        && xml::children(item).all(|run| {
            blank(&run)
                || own(&run, "r")
                    && run.attributes().len() == 0
                    && xml::children(run).all(|part| {
                        blank(&part)
                            || own(&part, "t") && plain_value(part)
                            || own(&part, "rPr")
                                && xml::children(part).all(|n| {
                                    blank(&n)
                                        || n.tag_name().namespace() == ns
                                            && PROPERTIES.contains(&n.tag_name().name())
                                })
                    })
        })
}

pub(super) fn editable_value<'a, 'i>(
    cell: Node<'a, 'i>,
    shared: &[Shared],
) -> Result<Option<Node<'a, 'i>>> {
    if child(cell, "f")?.is_some() || cell.has_attribute("cm") || cell.has_attribute("vm") {
        return Err(Error::Unrepresentable);
    }
    let item = child(cell, "is")?;
    let v = child(cell, "v")?;
    for sibling in xml::children(cell).filter(Node::is_element) {
        if Some(sibling) == item || Some(sibling) == v {
            continue;
        }
        if !cell.has_attribute("r")
            || item.or(v).is_none_or(|value| value.parent() != Some(cell))
            || sibling.parent() != Some(cell)
            || (sibling.tag_name().namespace() == cell.tag_name().namespace()
                && !sibling.has_tag_name("extLst"))
            || sibling
                .descendants()
                .filter(|n| n.is_element() && xml::selected(*n))
                .any(|n| {
                    n.has_tag_name("f")
                        || n.attributes().any(|a| {
                            matches!(a.name(), "id" | "href" | "ref" | "sqref" | "formula")
                        })
                })
        {
            return Err(Error::Unrepresentable);
        }
    }
    if let Some(item) = item {
        if !plain_item(item) && !known_runs(item) {
            return Err(Error::Unrepresentable);
        }
        return Ok(Some(item));
    }
    if let Some(v) = v {
        if !plain_value(v) {
            return Err(Error::Unrepresentable);
        }
        if kind(cell) == "s" && !shared.get(index(v)?).ok_or(Error::InvalidPackage)?.plain {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(v)
}
