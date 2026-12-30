use std::ops::Range;

use eoc_model::{CellAddress, Model, Object};
use roxmltree::{Document, Node};

use super::{child, children, number, root};
use crate::{Error, MAX_EXPANDED_BYTES, Result, xml};

pub(super) struct Shared<'a, 'i> {
    item: Node<'a, 'i>,
    decoded: Option<String>,
}

pub(super) fn shared_strings<'a, 'i>(
    doc: Option<&'a Document<'i>>,
    ns: &str,
) -> Result<Vec<Shared<'a, 'i>>> {
    let Some(doc) = doc else {
        return Ok(Vec::new());
    };
    let mut items = Vec::new();
    for item in children(root(doc, ns, "sst")?, "si") {
        if items.len() % 512 == 511 {
            crate::stream::checkpoint()?;
        }
        if items.len() == MAX_EXPANDED_BYTES / size_of::<Shared<'_, '_>>() {
            return Err(Error::Limit);
        }
        items.try_reserve(1).map_err(|_| Error::Limit)?;
        items.push(Shared {
            item,
            decoded: None,
        });
    }
    Ok(items)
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

pub(crate) fn decode(mut value: &str) -> Result<String> {
    let mut text = String::new();
    text.try_reserve_exact(value.len())
        .map_err(|_| Error::Limit)?;
    while let Some(at) = value.find("_x") {
        text.push_str(&value[..at]);
        value = &value[at..];
        let Some(high) = unit(value) else {
            text.push('_');
            value = &value[1..];
            continue;
        };
        value = &value[7..];
        let scalar = if (0xd800..=0xdbff).contains(&high) {
            let low = unit(value)
                .filter(|x| (0xdc00..=0xdfff).contains(x))
                .ok_or(Error::InvalidXml)?;
            value = &value[7..];
            0x10000 + (u32::from(high - 0xd800) << 10) + u32::from(low - 0xdc00)
        } else {
            u32::from(high)
        };
        text.push(char::from_u32(scalar).ok_or(Error::InvalidXml)?);
    }
    text.push_str(value);
    Ok(text)
}

fn escaped(ch: char) -> bool {
    matches!(ch, '\0'..='\u{8}' | '\u{b}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}')
}

pub(crate) fn encode(text: &str) -> Result<String> {
    if text.encode_utf16().take(32_768).count() > 32_767 {
        return Err(Error::Unrepresentable);
    }
    let mut value = String::new();
    for (index, ch) in text.char_indices() {
        let literal = ch == '_'
            && hex_prefix(&text[index..]).is_some()
            && text[index + 6..].starts_with(|next| next == '_' || escaped(next));
        if literal || escaped(ch) {
            value.push_str(&format!("_x{:04X}_", u32::from(ch)));
        } else {
            value.push(ch);
        }
    }
    xml::escape(&value)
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

pub(super) fn shared_value(
    shared: &mut [Shared<'_, '_>],
    index: usize,
    remaining: usize,
) -> Result<String> {
    let entry = shared.get_mut(index).ok_or(Error::InvalidPackage)?;
    let text = match &mut entry.decoded {
        Some(text) => text,
        slot => slot.insert(string(entry.item)?),
    };
    if text.len() > remaining {
        return Err(Error::Limit);
    }
    Ok(text.clone())
}

pub(super) fn kind<'a>(cell: Node<'a, '_>) -> &'a str {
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

pub(super) fn font_name<'a>(props: Node<'a, '_>, tag: &'static str) -> Result<Option<&'a str>> {
    if let Some(scheme) = child(props, "scheme")?
        && scheme.attribute("val") != Some("none")
    {
        return Ok(None);
    }
    Ok(child(props, tag)?
        .and_then(|n| n.attribute("val"))
        .filter(|name| !name.trim().is_empty()))
}

pub(super) fn record_fonts(
    model: &mut Model,
    at: CellAddress,
    cell: Node<'_, '_>,
    shared: &[Shared<'_, '_>],
    family: Option<&str>,
    remaining: &mut usize,
) -> Result<()> {
    let mut record = |model: &mut Model, bytes: Range<usize>, family: &str| -> Result<()> {
        *remaining = remaining
            .checked_sub(size_of::<(Range<usize>, &str)>())
            .and_then(|bytes| bytes.checked_sub(family.len()))
            .ok_or(Error::Limit)?;
        model.record_cell_font(at, bytes, family)?;
        Ok(())
    };
    let item = match kind(cell) {
        "s" => child(cell, "v")?
            .map(|node| {
                shared
                    .get(index(node)?)
                    .map(|s| s.item)
                    .ok_or(Error::InvalidPackage)
            })
            .transpose()?,
        "inlineStr" => child(cell, "is")?,
        _ => None,
    };
    if let Some(item) = item
        && children(item, "r").next().is_some()
    {
        let mut start = 0;
        for run in children(item, "r") {
            let len = value(child(run, "t")?.ok_or(Error::InvalidXml)?)?.len();
            let face = if let Some(props) = child(run, "rPr")?
                && (child(props, "rFont")?.is_some() || child(props, "scheme")?.is_some())
            {
                font_name(props, "rFont")?
            } else {
                family
            };
            if len > 0
                && let Some(name) = face
            {
                record(model, start..start + len, name)?;
            }
            start += len;
        }
    } else if let Some(name) = family {
        let Object::Table(table) = model.object(at.table)? else {
            return Err(Error::InvalidPackage);
        };
        let len = table
            .cell(at.row, at.column)
            .ok_or(Error::InvalidPackage)?
            .text
            .len();
        if len > 0 {
            record(model, 0..len, name)?;
        }
    }
    Ok(())
}

pub(crate) fn plain_value(node: Node<'_, '_>) -> bool {
    node.attributes().all(|attr| {
        attr.namespace() == Some("http://www.w3.org/XML/1998/namespace") && attr.name() == "space"
    }) && node.first_element_child().is_none()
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

pub(super) fn editable_value<'a, 'i>(
    cell: Node<'a, 'i>,
    shared: &[Shared<'_, '_>],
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
        if !plain_item(item) {
            return Err(Error::Unrepresentable);
        }
        return Ok(Some(item));
    }
    if let Some(v) = v {
        if !plain_value(v) {
            return Err(Error::Unrepresentable);
        }
        if kind(cell) == "s"
            && !plain_item(shared.get(index(v)?).ok_or(Error::InvalidPackage)?.item)
        {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(v)
}
