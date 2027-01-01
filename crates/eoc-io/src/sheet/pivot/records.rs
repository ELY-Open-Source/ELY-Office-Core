//! Cache records are read event by event. A tree of a million records would not fit its limits.
use std::borrow::Cow;

use eoc_model::{CalculatedValue as Value, PivotCache};
use eoc_table::format::DateSystem;
use quick_xml::escape::unescape;
use quick_xml::events::{BytesStart, Event};
use quick_xml::name::ResolveResult;
use quick_xml::reader::NsReader;

use super::{Field, decode_name, number, spend};
use crate::{Error, Result, stream, xml};

pub(super) const ITEMS: &[&str] = &["m", "n", "b", "d", "s", "e"];

pub(super) fn value(kind: &str, stored: Option<&str>, system: DateSystem) -> Result<Value> {
    if kind == "m" {
        return Ok(Value::Blank);
    }
    let s = stored.ok_or(Error::InvalidXml)?;
    Ok(match kind {
        "s" => Value::Text(decode_name(s)?),
        "e" if !s.is_empty() => Value::Error(decode_name(s)?),
        "n" => Value::Number(xml::finite_number(s)?),
        "b" => match s {
            "1" | "true" => Value::Boolean(true),
            "0" | "false" => Value::Boolean(false),
            _ => return Err(Error::InvalidXml),
        },
        "d" => Value::Number(crate::odf::sheet::dates::date(s, system)?),
        _ => return Err(Error::InvalidXml),
    })
}

struct Records<'a> {
    reader: NsReader<&'a [u8]>,
    space: &'a str,
    /// The elements that are open, the root included.
    depth: usize,
    checkpoint: u64,
}

struct Element<'a> {
    tag: BytesStart<'a>,
    closed: bool,
}

impl<'a> Records<'a> {
    /// The next child at the current depth, or None at the end of the open element.
    fn next(&mut self) -> Result<Option<Element<'a>>> {
        if self.reader.buffer_position() >= self.checkpoint {
            stream::decoded(0)?;
            self.checkpoint = self.reader.buffer_position() + stream::BLOCK as u64;
        }
        loop {
            let (space, event) = self
                .reader
                .read_resolved_event()
                .map_err(|_| Error::InvalidXml)?;
            let known =
                matches!(space, ResolveResult::Bound(ns) if ns.as_ref() == self.space.as_bytes());
            let (tag, closed) = match event {
                Event::Start(tag) => (tag, false),
                Event::Empty(tag) => (tag, true),
                Event::End(_) => {
                    self.depth = self.depth.checked_sub(1).ok_or(Error::InvalidXml)?;
                    return Ok(None);
                }
                Event::Decl(_) | Event::Comment(_) if self.depth == 0 => continue,
                Event::Text(t) if t.trim_ascii().is_empty() => continue,
                Event::Eof | Event::DocType(_) => return Err(Error::InvalidXml),
                _ => return Err(Error::Unsupported),
            };
            if !known {
                return Err(Error::Unsupported);
            }
            self.depth += usize::from(!closed);
            return Ok(Some(Element { tag, closed }));
        }
    }

    /// The only attribute an element may have.
    fn attribute(&self, tag: &BytesStart<'a>, name: &str) -> Result<Option<String>> {
        let mut found = None;
        for attribute in tag.attributes() {
            let attribute = attribute.map_err(|_| Error::InvalidXml)?;
            let key = attribute.key.as_ref();
            if key == b"xmlns" || key.starts_with(b"xmlns:") {
                continue;
            }
            if key != name.as_bytes() {
                return Err(Error::Unsupported);
            }
            let raw = std::str::from_utf8(&attribute.value).map_err(|_| Error::InvalidXml)?;
            let text: Cow<'_, str> = unescape(raw).map_err(|_| Error::InvalidXml)?;
            found = Some(text.into_owned());
        }
        Ok(found)
    }

    fn close(&mut self, element: &Element<'a>) -> Result<()> {
        if !element.closed && self.next()?.is_some() {
            return Err(Error::Unsupported);
        }
        Ok(())
    }
}

pub(super) fn records(
    source: &str,
    space: &str,
    names: Vec<String>,
    fields: &[Field],
    system: DateSystem,
    budget: &mut usize,
) -> Result<PivotCache> {
    let mut input = Records {
        reader: NsReader::from_str(source),
        space,
        depth: 0,
        checkpoint: stream::BLOCK as u64,
    };
    let root = input.next()?.ok_or(Error::InvalidXml)?;
    if root.tag.local_name().as_ref() != b"pivotCacheRecords" {
        return Err(Error::InvalidXml);
    }
    let count = root
        .tag
        .try_get_attribute("count")
        .map_err(|_| Error::InvalidXml)?
        .map(|a| {
            std::str::from_utf8(&a.value)
                .map_err(|_| Error::InvalidXml)
                .and_then(number)
        })
        .transpose()?;
    let rows = match count {
        Some(rows) => rows as usize,
        None => rows_of(source, space)?,
    };
    let width = names.len();
    let size = rows.saturating_mul(width);
    spend(
        budget,
        size.saturating_mul(size_of::<eoc_model::PivotItem>()),
    )?;
    let mut ended = root.closed;
    let cache = PivotCache::from_fn(names, rows, |_, column| {
        if column == 0 {
            let row = input.next()?.filter(|_| !ended).ok_or(Error::InvalidXml)?;
            if row.tag.local_name().as_ref() != b"r" {
                return Err(Error::Unsupported);
            }
            input.attribute(&row.tag, "")?;
            if row.closed {
                return Err(Error::InvalidXml);
            }
        }
        let item = input.next()?.ok_or(Error::InvalidXml)?;
        let name = item.tag.local_name();
        let kind = std::str::from_utf8(name.as_ref()).map_err(|_| Error::InvalidXml)?;
        if kind != "x" && !ITEMS.contains(&kind) {
            return Err(Error::Unsupported);
        }
        let stored = input.attribute(&item.tag, if kind == "m" { "" } else { "v" })?;
        input.close(&item)?;
        if column as usize + 1 == width && input.next()?.is_some() {
            return Err(Error::InvalidXml);
        }
        if kind == "x" {
            let index = number(stored.as_deref().ok_or(Error::InvalidXml)?)?;
            return Ok(fields[column as usize]
                .raw
                .get(index as usize)
                .ok_or(Error::InvalidXml)?
                .value());
        }
        spend(budget, stored.as_ref().map_or(0, String::len))?;
        value(kind, stored.as_deref(), system)
    })?;
    if !ended {
        ended = input.next()?.is_none();
    }
    if !ended {
        return Err(Error::InvalidXml);
    }
    Ok(cache)
}

fn rows_of(source: &str, space: &str) -> Result<usize> {
    let mut input = Records {
        reader: NsReader::from_str(source),
        space,
        depth: 0,
        checkpoint: stream::BLOCK as u64,
    };
    let root = input.next()?.ok_or(Error::InvalidXml)?;
    let mut rows = 0;
    while !root.closed && input.depth > 0 {
        if input
            .next()?
            .is_some_and(|e| e.tag.local_name().as_ref() == b"r")
        {
            rows += 1;
        }
    }
    Ok(rows)
}
