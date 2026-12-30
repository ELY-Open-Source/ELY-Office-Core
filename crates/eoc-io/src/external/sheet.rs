use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eoc_model::{CellValue, Table, WORKSHEET_COLUMNS, WORKSHEET_ROWS};
use roxmltree::Node;

use super::{Candidate, ExternalKind, Target};
use crate::opc::Opc;
use crate::sheet::{area, cache::error_code, child, children, decode_name};
use crate::xml::{self, Edits, escape, parse};
use crate::{Conformance, Error, MAX_EXPANDED_BYTES, Parts, Result};

const ALTERNATE: (&str, &str) = (
    "http://schemas.openxmlformats.org/markup-compatibility/2006",
    "AlternateContent",
);
const SPACE: (&str, &str) = ("http://www.w3.org/XML/1998/namespace", "space");

#[derive(Eq, PartialEq)]
pub(super) struct Anchor {
    pub(super) index: String,
    class: Conformance,
    reference_id: String,
    path_id: String,
    alternate: bool,
}

fn require(valid: bool) -> Result<()> {
    valid.then_some(()).ok_or(Error::Unrepresentable)
}

fn fields(node: Node<'_, '_>, allowed: &[&str]) -> Result<()> {
    require(
        node.attributes()
            .all(|attr| attr.namespace().is_none() && allowed.contains(&attr.name())),
    )
}

fn elements<'a, 'i>(
    node: Node<'a, 'i>,
    name: &'static str,
) -> impl Iterator<Item = Result<Node<'a, 'i>>> {
    let ns = node.tag_name().namespace();
    xml::children(node)
        .filter(|n| !n.is_text() || n.text().is_none_or(|s| !s.trim_ascii().is_empty()))
        .map(move |n| {
            require(n.has_tag_name(name) && n.tag_name().namespace() == ns)?;
            Ok(n)
        })
}

fn number(node: Node<'_, '_>, name: &str) -> Result<u32> {
    let text = node.attribute(name).ok_or(Error::Unrepresentable)?;
    require(text.bytes().all(|b| b.is_ascii_digit()))?;
    text.parse().map_err(|_| Error::Unrepresentable)
}

fn date(text: &str) -> Result<f64> {
    fn digits(s: &str, len: usize) -> Result<u16> {
        require(s.len() == len && s.bytes().all(|b| b.is_ascii_digit()))?;
        s.parse().map_err(|_| Error::Unrepresentable)
    }
    let (day, time) = text
        .split_once('T')
        .map_or((text, None), |(d, t)| (d, Some(t)));
    let mut fields = day.split('-');
    let year = digits(fields.next().unwrap_or_default(), 4)?;
    let month = digits(fields.next().unwrap_or_default(), 2)?;
    let day = digits(fields.next().unwrap_or_default(), 2)?;
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let last = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    require(
        year > 0
            && (1..=12).contains(&month)
            && (1..=last).contains(&day)
            && fields.next().is_none(),
    )?;
    let serial = eoc_table::format::DateSystem::Excel1900
        .serial(i32::from(year), month as u8, day as u8)
        .map_err(|_| Error::Unrepresentable)?;
    let mut seconds = 0.0;
    if let Some(time) = time {
        let time = time.strip_suffix('Z').unwrap_or(time);
        let clock = if let Some((clock, fraction)) = time.split_once('.') {
            require(!fraction.is_empty() && fraction.bytes().all(|b| b.is_ascii_digit()))?;
            clock
        } else {
            time
        };
        let mut fields = clock.split(':');
        let hours = digits(fields.next().unwrap_or_default(), 2)?;
        let minutes = digits(fields.next().unwrap_or_default(), 2)?;
        require(
            hours < 24
                && minutes < 60
                && digits(fields.next().unwrap_or_default(), 2)? < 60
                && fields.next().is_none(),
        )?;
        let (_, last) = time.rsplit_once(':').ok_or(Error::Unrepresentable)?;
        seconds = f64::from(hours) * 3600.0
            + f64::from(minutes) * 60.0
            + last.parse::<f64>().map_err(|_| Error::Unrepresentable)?;
    }
    Ok(serial as f64 + seconds / 86400.0)
}

fn value(node: Node<'_, '_>, kind: &str, out: &mut String) -> Result<()> {
    if let Some(space) = node.attribute(SPACE) {
        require(node.attributes().len() == 1 && matches!(space, "default" | "preserve"))?;
        out.push_str(&format!(r#"<v xml:space="{space}">"#));
    } else {
        fields(node, &[])?;
        out.push_str("<v>");
    }
    require(node.children().all(|n| n.is_text()))?;
    let text = node.text().unwrap_or_default();
    require(text.len() <= if kind == "str" { 7 * 32_767 } else { 32_767 })?;
    require(match kind {
        "n" => text.parse::<f64>().is_ok_and(f64::is_finite),
        "b" => matches!(text, "0" | "1"),
        "d" => date(text).is_ok(),
        "str" => decode_name(text)?.encode_utf16().count() <= 32_767,
        "e" => error_code(text),
        _ => false,
    })?;
    out.push_str(&escape(text)?);
    out.push_str("</v>");
    Ok(())
}

fn row(node: Node<'_, '_>, previous: &mut u32, out: &mut String) -> Result<bool> {
    fields(node, &["r"])?;
    let index = number(node, "r")?;
    require(index > *previous && index <= 1_048_576)?;
    *previous = index;
    out.push_str(&format!(r#"<row r="{index}">"#));
    let mut populated = false;
    let mut next = 0;
    for cell in elements(node, "cell") {
        let cell = cell?;
        fields(cell, &["r", "t"])?;
        let address = cell.attribute("r").ok_or(Error::Unrepresentable)?;
        require(
            !address.contains(':')
                && !address
                    .trim_start_matches(|c: char| c.is_ascii_uppercase())
                    .starts_with('0'),
        )?;
        let (rows, columns) = area(address)?;
        require(rows.start == index - 1 && columns.start >= next)?;
        next = columns.end;
        let kind = cell.attribute("t").unwrap_or("n");
        require(matches!(kind, "n" | "b" | "d" | "str" | "e"))?;
        out.push_str(&format!(r#"<cell r="{address}" t="{kind}""#));
        let mut values = elements(cell, "v");
        if let Some(v) = values.next() {
            out.push('>');
            value(v?, kind, out)?;
            require(values.next().is_none())?;
            out.push_str("</cell>");
            populated = true;
        } else {
            out.push_str("/>");
        }
        if out.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
    }
    out.push_str("</row>");
    Ok(populated)
}

// Only rebuild the value vocabulary, never splice host XML into an existing part.
fn cache(data: Node<'_, '_>, book: Node<'_, '_>, class: Conformance) -> Result<Option<String>> {
    let ns = class.sheet();
    require(data.has_tag_name((ns, "sheetDataSet")))?;
    fields(data, &[])?;
    let count = child(book, "sheetNames")?.map(|names| children(names, "sheetName").count());
    let mut ids = BTreeSet::new();
    let mut populated = false;
    let mut out = format!(r#"<sheetDataSet xmlns="{ns}">"#);
    for sheet in elements(data, "sheetData") {
        let sheet = sheet?;
        fields(sheet, &["sheetId", "refreshError"])?;
        let id = number(sheet, "sheetId")?;
        require(id <= 65_533 && count.is_none_or(|n| (id as usize) < n) && ids.insert(id))?;
        out.push_str(&format!(r#"<sheetData sheetId="{id}""#));
        if let Some(flag) = sheet.attribute("refreshError") {
            let flag = match flag {
                "0" | "false" => 0,
                "1" | "true" => 1,
                _ => return Err(Error::Unrepresentable),
            };
            out.push_str(&format!(r#" refreshError="{flag}""#));
        }
        out.push('>');
        let mut previous = 0;
        for item in elements(sheet, "row") {
            populated |= row(item?, &mut previous, &mut out)?;
        }
        out.push_str("</sheetData>");
    }
    out.push_str("</sheetDataSet>");
    if out.len() > MAX_EXPANDED_BYTES {
        return Err(Error::Limit);
    }
    Ok(populated.then_some(out))
}

fn external_book<'a, 'i>(root: Node<'a, 'i>, class: Conformance) -> Result<Option<Node<'a, 'i>>> {
    if !root.has_tag_name((class.sheet(), "externalLink"))
        || children(root, "ddeLink").next().is_some()
        || children(root, "oleLink").next().is_some()
    {
        return Ok(None);
    }
    child(root, "externalBook")
}

fn existing(book: Node<'_, '_>, class: Conformance) -> Result<Option<Arc<[u8]>>> {
    let Some(data) = child(book, "sheetDataSet")? else {
        return Ok(None);
    };
    Ok(cache(data, book, class)?.map(|s| Arc::from(s.into_bytes())))
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct WorkbookSource {
    pub(crate) reference_id: String,
    pub(crate) path_id: String,
    pub(crate) part: String,
    pub(crate) target: String,
    pub(crate) alternate: bool,
}

/// Preserve the positional index even for DDE, OLE and unresolved entries.
pub(crate) fn workbook_sources(book: &Opc<'_>) -> Result<Vec<Option<WorkbookSource>>> {
    let class = book.class;
    let main = parse(book.xml(book.main)?)?;
    let mut slots = Vec::<Option<WorkbookSource>>::new();
    let mut resolved = BTreeMap::<String, usize>::new();
    let Some(list) = child(main.root_element(), "externalReferences")? else {
        return Ok(slots);
    };
    let mut budget = MAX_EXPANDED_BYTES;
    for reference in children(list, "externalReference") {
        budget = budget
            .checked_sub(size_of::<Option<WorkbookSource>>())
            .ok_or(Error::Limit)?;
        slots.try_reserve(1).map_err(|_| Error::Limit)?;
        slots.push(None);
        let Some(id) = reference.attribute((class.rel(), "id")) else {
            continue;
        };
        let Some(_) = book
            .links
            .get(book.main)
            .and_then(|rels| rels.get(id))
            .filter(|r| !r.external && r.matches(class, "externalLink"))
        else {
            continue;
        };
        let part = book.related(book.main, id, "externalLink")?;
        if let Some(&previous) = resolved.get(&part) {
            let Some(old) = slots[previous].as_mut() else {
                continue;
            };
            budget = budget
                .checked_sub(part.len() + id.len() + old.path_id.len() + old.target.len())
                .ok_or(Error::Limit)?;
            old.alternate = true;
            let shared = WorkbookSource {
                reference_id: id.into(),
                part,
                path_id: old.path_id.clone(),
                target: old.target.clone(),
                alternate: true,
            };
            *slots.last_mut().ok_or(Error::InvalidXml)? = Some(shared);
            continue;
        }
        resolved.insert(part.clone(), slots.len() - 1);
        let doc = parse(book.xml(&part)?)?;
        let Some(external) = external_book(doc.root_element(), class)? else {
            continue;
        };
        let Some(path_id) = external.attribute((class.rel(), "id")) else {
            continue;
        };
        let Some(path) = book
            .links
            .get(&part)
            .and_then(|rels| rels.get(path_id))
            .filter(|r| r.external && r.matches(class, "externalLinkPath"))
        else {
            continue;
        };
        budget = budget
            .checked_sub(part.len() + id.len() + path_id.len() + path.target.len())
            .ok_or(Error::Limit)?;
        let alternate = reference
            .ancestors()
            .chain(external.ancestors())
            .any(|n| n.has_tag_name(ALTERNATE));
        *slots.last_mut().ok_or(Error::InvalidXml)? = Some(WorkbookSource {
            reference_id: id.into(),
            path_id: path_id.into(),
            part,
            target: path.target.clone(),
            alternate,
        });
    }
    Ok(slots)
}

pub(crate) fn reset_workbook_cache(
    source: &str,
    class: Conformance,
    path_id: &str,
) -> Result<String> {
    let doc = parse(source)?;
    let root = doc.root_element();
    let book = external_book(root, class)?.ok_or(Error::Unrepresentable)?;
    require(
        book.parent() == Some(root)
            && book.attribute((class.rel(), "id")) == Some(path_id)
            && book.attributes().len() == 1
            && !book.descendants().any(|node| node.has_tag_name(ALTERNATE))
            && book.children().filter(Node::is_element).all(|node| {
                node.tag_name().namespace() == Some(class.sheet())
                    && matches!(
                        node.tag_name().name(),
                        "sheetDataSet" | "sheetNames" | "definedNames"
                    )
            }),
    )?;
    let Some(data) = child(book, "sheetDataSet")? else {
        return Ok(source.to_owned());
    };
    cache(data, book, class)?;
    require(
        !data
            .descendants()
            .any(|node| node.is_comment() || node.is_pi()),
    )?;
    let mut edits = Edits::default();
    edits.replace(data.range(), String::new());
    edits.apply(source)
}

pub(super) fn read(parts: &Parts, book: &Opc<'_>, out: &mut Vec<Candidate>) -> Result<()> {
    let class = book.class;
    let mut remaining = MAX_EXPANDED_BYTES;
    let mut seen = BTreeSet::new();
    for (position, source) in workbook_sources(book)?.into_iter().enumerate() {
        let Some(WorkbookSource {
            reference_id,
            path_id,
            part,
            target,
            alternate,
        }) = source
        else {
            continue;
        };
        if !seen.insert(part.clone()) {
            continue;
        }
        let doc = parse(parts.text(&part)?)?;
        let external = external_book(doc.root_element(), class)?.ok_or(Error::InvalidXml)?;
        let cache = match existing(external, class) {
            Ok(cache) => cache,
            Err(code @ (Error::Unrepresentable | Error::InvalidXml)) => {
                eprintln!(
                    "stage=external_cache kind=Workbook index={} code={code:?}",
                    out.len()
                );
                None
            }
            Err(error) => return Err(error),
        };
        let index = (position + 1).to_string();
        Candidate::reserve(
            out,
            &mut remaining,
            &[
                target.len(),
                part.len(),
                reference_id.len(),
                path_id.len(),
                index.len(),
                cache.as_ref().map_or(0, |v| v.len()),
            ],
        )?;
        out.push(Candidate {
            source: target,
            part,
            kind: ExternalKind::Workbook,
            cache,
            target: Target::Sheet(Anchor {
                index,
                class,
                reference_id,
                path_id,
                alternate,
            }),
        });
    }
    Ok(())
}

pub(super) fn inputs(
    parts: &Parts,
    part: &str,
    anchor: &Anchor,
    bytes: &[u8],
) -> Result<Vec<(String, Option<Table>)>> {
    let source = parse(parts.text(part)?)?;
    let book = external_book(source.root_element(), anchor.class)?.ok_or(Error::InvalidXml)?;
    let Some(names) = child(book, "sheetNames")? else {
        return Ok(Vec::new());
    };
    let mut sheets = Vec::new();
    for name in children(names, "sheetName") {
        let title = decode_name(name.attribute("val").ok_or(Error::Unrepresentable)?)?;
        sheets.push((title, None));
    }
    let input = parse(str::from_utf8(bytes).map_err(|_| Error::Unrepresentable)?)?;
    for data in elements(input.root_element(), "sheetData") {
        let data = data?;
        if matches!(data.attribute("refreshError"), Some("1" | "true")) {
            continue;
        }
        let id = number(data, "sheetId")? as usize;
        let entry = sheets.get_mut(id).ok_or(Error::Unrepresentable)?;
        let mut sheet = Table::new(WORKSHEET_ROWS, WORKSHEET_COLUMNS).map_err(|_| Error::Limit)?;
        for row in elements(data, "row") {
            for cell in elements(row?, "cell") {
                let cell = cell?;
                let Some(v) = child(cell, "v")? else {
                    continue;
                };
                let text = v.text().unwrap_or_default();
                let value = match cell.attribute("t").unwrap_or("n") {
                    "n" => CellValue::Number(text.parse().map_err(|_| Error::Unrepresentable)?),
                    "str" => CellValue::Text(decode_name(text)?),
                    "b" => CellValue::Boolean(text == "1"),
                    "d" => CellValue::Number(date(text)?),
                    "e" => CellValue::Error(text.to_owned()),
                    _ => return Err(Error::Unrepresentable),
                };
                let (r, c) = area(cell.attribute("r").ok_or(Error::Unrepresentable)?)?;
                sheet
                    .set_value(r.start, c.start, value)
                    .map_err(|_| Error::Unrepresentable)?;
            }
        }
        entry.1 = Some(sheet);
    }
    Ok(sheets)
}

pub(super) fn write(parts: &mut Parts, part: &str, anchor: &Anchor, value: &[u8]) -> Result<()> {
    require(!anchor.alternate)?;
    let source = parts.text(part)?;
    let doc = parse(source)?;
    let root = doc.root_element();
    let class = anchor.class;
    let book = external_book(root, class)?.ok_or(Error::Unrepresentable)?;
    require(
        book.parent() == Some(root)
            && book.attribute((class.rel(), "id")) == Some(anchor.path_id.as_str())
            && !book.descendants().any(|n| n.has_tag_name(ALTERNATE)),
    )?;
    let input = parse(str::from_utf8(value).map_err(|_| Error::Unrepresentable)?)?;
    let replacement = cache(input.root_element(), book, class)?.ok_or(Error::Unrepresentable)?;
    require(replacement.as_bytes() == value)?;
    let mut edits = Edits::default();
    if let Some(data) = child(book, "sheetDataSet")? {
        cache(data, book, class)?;
        edits.replace(data.range(), replacement);
    } else {
        edits.append(book, replacement)?;
    }
    let updated = edits.apply(source)?;
    parse(&updated)?;
    parts.set(part, updated)
}

#[cfg(test)]
mod tests;
