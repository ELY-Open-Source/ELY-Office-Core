use eoc_model::{Field, HeaderFooter, HeaderRun, Section};
use roxmltree::Node;

use super::child;
use crate::odf::{STYLE, TEXT, text};
use crate::{Error, MAX_EXPANDED_BYTES, Result, xml};

fn charge(remaining: &mut usize, count: usize) -> Result<()> {
    *remaining = remaining.checked_sub(count).ok_or(Error::Limit)?;
    Ok(())
}

fn field(node: Node<'_, '_>) -> Result<Option<Field>> {
    if node.tag_name().namespace() != Some(TEXT)
        || matches!(node.attribute((TEXT, "fixed")), Some("true" | "1"))
    {
        return Ok(None);
    }
    Ok(Some(match node.tag_name().name() {
        "page-number" => Field::Page,
        "page-count" => Field::NumPages,
        "date" => Field::Date,
        "bookmark-ref" | "reference-ref" => {
            let name = node
                .attribute((TEXT, "ref-name"))
                .filter(|s| !s.is_empty())
                .ok_or(Error::InvalidPackage)?;
            Field::Reference(name.into())
        }
        _ => return Ok(None),
    }))
}

fn flush(runs: &mut Vec<HeaderRun>, buffer: &mut String, remaining: &mut usize) -> Result<()> {
    if !buffer.is_empty() {
        charge(remaining, size_of::<HeaderRun>())?;
        runs.push(HeaderRun::Text(std::mem::take(buffer)));
    }
    Ok(())
}

fn content(holder: Node<'_, '_>, runs: &mut Vec<HeaderRun>, remaining: &mut usize) -> Result<()> {
    let mut buffer = String::new();
    let mut space = false;
    for item in holder.children() {
        if item.is_text() {
            for c in item.text().unwrap_or_default().chars() {
                if text::whitespace(c) {
                    space = !buffer.is_empty() || !runs.is_empty();
                } else {
                    if space {
                        charge(remaining, 1)?;
                        buffer.push(' ');
                        space = false;
                    }
                    charge(remaining, c.len_utf8())?;
                    buffer.push(c);
                }
            }
            continue;
        }
        if !item.is_element() {
            continue;
        }
        if space {
            charge(remaining, 1)?;
            buffer.push(' ');
            space = false;
        }
        if let Some(value) = field(item)? {
            flush(runs, &mut buffer, remaining)?;
            let cost = match &value {
                Field::Reference(name) => name.len(),
                _ => 0,
            };
            charge(remaining, size_of::<HeaderRun>() + cost)?;
            runs.push(HeaderRun::Field(value));
        } else if item.has_tag_name((TEXT, "s")) {
            let count = item
                .attribute((TEXT, "c"))
                .unwrap_or("1")
                .parse::<usize>()
                .map_err(|_| Error::InvalidPackage)?;
            if count == 0 {
                return Err(Error::InvalidPackage);
            }
            charge(remaining, count)?;
            buffer.try_reserve(count).map_err(|_| Error::Limit)?;
            buffer.extend(std::iter::repeat_n(' ', count));
        } else if item.has_tag_name((TEXT, "tab")) || item.has_tag_name((TEXT, "line-break")) {
            charge(remaining, 1)?;
            buffer.push(if item.has_tag_name((TEXT, "tab")) {
                '\t'
            } else {
                '\n'
            });
        } else if item.has_tag_name((TEXT, "span")) {
            flush(runs, &mut buffer, remaining)?;
            if item.has_children() {
                content(item, runs, remaining)?;
            } else {
                charge(remaining, size_of::<HeaderRun>())?;
                runs.push(HeaderRun::Text(String::new()));
            }
        } else {
            let value = text::read(item, *remaining)?;
            charge(remaining, value.len())?;
            buffer.push_str(&value);
        }
    }
    flush(runs, &mut buffer, remaining)
}

fn slot(master: Node<'_, '_>, tag: &str, remaining: &mut usize) -> Result<Option<Vec<HeaderRun>>> {
    let Some(item) = child(master, STYLE, tag)? else {
        return Ok(None);
    };
    match item.attribute((STYLE, "display")) {
        Some("false" | "0") => return Ok(None),
        Some("true" | "1") | None => {}
        _ => return Err(Error::InvalidPackage),
    }
    let mut runs = Vec::new();
    for (i, p) in item
        .descendants()
        .filter(|n| n.has_tag_name((TEXT, "p")) || n.has_tag_name((TEXT, "h")))
        .enumerate()
    {
        if i != 0 {
            charge(remaining, 1 + size_of::<HeaderRun>())?;
            runs.push(HeaderRun::Text("\n".into()));
        }
        content(p, &mut runs, remaining)?;
    }
    Ok(Some(runs))
}

pub(super) fn read(
    master: Node<'_, '_>,
    section: &mut Section,
    remaining: &mut usize,
) -> Result<()> {
    for (key, part) in [
        ("header", &mut section.header),
        ("footer", &mut section.footer),
    ] {
        let even = format!("{key}-left");
        let first = format!("{key}-first");
        part.odd = slot(master, key, remaining)?;
        part.even = slot(master, &even, remaining)?;
        part.first = slot(master, &first, remaining)?;
        section.different_even |= child(master, STYLE, &even)?.is_some();
        section.different_first |= child(master, STYLE, &first)?.is_some();
    }
    Ok(())
}

fn write_slot(name: &str, runs: Option<&[HeaderRun]>) -> Result<String> {
    let Some(runs) = runs else {
        return Ok(format!(r#"<style:{name} style:display="false"/>"#));
    };
    let mut result = format!("<style:{name}><text:p>");
    for run in runs {
        match run {
            HeaderRun::Text(value) => {
                result.push_str("<text:span>");
                result.push_str(&text::content(value, false)?);
                result.push_str("</text:span>");
            }
            HeaderRun::Field(Field::Page) => {
                result.push_str(r#"<text:page-number text:select-page="current"/>"#);
            }
            HeaderRun::Field(Field::NumPages) => result.push_str("<text:page-count/>"),
            HeaderRun::Field(Field::Date) => result.push_str("<text:date/>"),
            HeaderRun::Field(Field::Reference(name)) => result.push_str(&format!(
                r#"<text:bookmark-ref text:ref-name="{}" text:reference-format="text"/>"#,
                xml::escape(name)?
            )),
        }
        if result.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
    }
    result.push_str(&format!("</text:p></style:{name}>"));
    Ok(result)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Pages {
    All,
    First,
    Rest,
}

fn write_part(key: &str, part: &HeaderFooter, section: &Section, pages: Pages) -> Result<String> {
    if !section.different_even && part.even.is_some()
        || !section.different_first && part.first.is_some()
    {
        return Err(Error::Unrepresentable);
    }
    if pages == Pages::First {
        return match &part.first {
            Some(runs) => write_slot(key, Some(runs)),
            None => Ok(String::new()),
        };
    }
    let first = section.different_first && pages == Pages::All;
    if part.odd.is_none() && !section.different_even && !first {
        return Ok(String::new());
    }
    let mut result = write_slot(key, part.odd.as_deref())?;
    if section.different_even {
        result.push_str(&write_slot(&format!("{key}-left"), part.even.as_deref())?);
    }
    if first {
        result.push_str(&write_slot(&format!("{key}-first"), part.first.as_deref())?);
    }
    Ok(result)
}

pub(super) fn xml(
    section: &Section,
    name: &str,
    layout: &str,
    next: Option<&str>,
    pages: Pages,
) -> Result<String> {
    let following = next
        .map(|n| format!(r#" style:next-style-name="{n}""#))
        .unwrap_or_default();
    Ok(format!(
        r#"<style:master-page xmlns:style="{STYLE}" xmlns:text="{TEXT}" style:name="{name}" style:page-layout-name="{layout}"{following}>{}{}</style:master-page>"#,
        write_part("header", &section.header, section, pages)?,
        write_part("footer", &section.footer, section, pages)?,
    ))
}
