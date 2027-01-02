use std::collections::BTreeSet;

use eoc_model::{BodyField, Field, FieldCode, HeaderFooter, HeaderRun, Section};
use roxmltree::Node;

use super::super::references::{encoding_for_version, read_number};
use super::child;
use crate::odf::{DRAW, STYLE, STYLES, TEXT, text};
use crate::word::RunningText;
use crate::xml::{self, Edits};
use crate::{Error, MAX_EXPANDED_BYTES, Parts, Result};

fn charge(remaining: &mut usize, count: usize) -> Result<()> {
    *remaining = remaining.checked_sub(count).ok_or(Error::Limit)?;
    Ok(())
}

fn field(node: Node<'_, '_>, remaining: usize) -> Result<Option<Field>> {
    if node.tag_name().namespace() != Some(TEXT) {
        return Ok(None);
    }
    let tag = node.tag_name().name();
    if !matches!(
        tag,
        "page-number" | "page-count" | "date" | "bookmark-ref" | "reference-ref"
    ) {
        return Ok(None);
    }
    let locked = match node.attribute((TEXT, "fixed")) {
        Some("true" | "1") => true,
        None | Some("false" | "0") => false,
        _ => return Err(Error::InvalidPackage),
    };
    let (default, command) = match tag {
        "page-number" => {
            if !matches!(
                node.attribute((TEXT, "select-page")),
                None | Some("current")
            ) || !matches!(node.attribute((TEXT, "page-adjust")), None | Some("0"))
            {
                return Err(Error::Unsupported);
            }
            (Field::Page, "PAGE")
        }
        "page-count" => (Field::NumPages, "NUMPAGES"),
        "date" => (Field::Date, "DATE"),
        "bookmark-ref" | "reference-ref" => {
            if locked {
                return Ok(None);
            }
            let name = node
                .attribute((TEXT, "ref-name"))
                .filter(|s| !s.is_empty())
                .ok_or(Error::InvalidPackage)?;
            return Ok(Some(Field::Reference(name.into())));
        }
        _ => return Ok(None),
    };
    let mut instruction = command.to_owned();
    if tag != "date" {
        read_number(node, &mut instruction)?;
    }
    if !locked && instruction == command {
        return Ok(Some(default));
    }
    let mut result = String::new();
    for child in node.children() {
        if child.is_element() {
            return Err(Error::Unsupported);
        }
        if child.is_text() {
            let value = child.text().unwrap_or_default();
            if value.len() > remaining - result.len() {
                return Err(Error::Limit);
            }
            result.push_str(value);
        }
    }
    Ok(Some(Field::Stored {
        field: BodyField {
            instruction,
            locked,
            dirty: false,
        },
        result,
        complex: false,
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
        if let Some(value) = field(item, *remaining)? {
            flush(runs, &mut buffer, remaining)?;
            let cost = match &value {
                Field::Reference(name) => name.len(),
                Field::Stored { field, result, .. } => field
                    .instruction
                    .len()
                    .checked_add(result.len())
                    .ok_or(Error::Limit)?,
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

/// Whether this paragraph holds a frame with text and nothing else, as Word writes a page number.
fn only_holds(p: Node<'_, '_>) -> bool {
    let blank = |n: &Node<'_, '_>| n.is_text() && n.text().unwrap_or_default().trim().is_empty();
    let mut all = p.children().filter(|n| !n.is_comment() && !blank(n));
    let (Some(frame), None) = (all.next(), all.next()) else {
        return false;
    };
    let mut inside = frame.children().filter(Node::is_element);
    frame.has_tag_name((DRAW, "frame"))
        && inside.next().is_some_and(|n| {
            n.has_tag_name((DRAW, "text-box"))
                && n.descendants().any(|n| n.has_tag_name((TEXT, "p")))
        })
}

/// The paragraphs of a header or footer that show text or keep a line free.
pub(super) fn paragraphs<'a, 'i>(holder: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    holder
        .descendants()
        .filter(|n| n.has_tag_name((TEXT, "p")) || n.has_tag_name((TEXT, "h")))
        .filter(|p| !only_holds(*p))
}

pub(super) const TAGS: [&str; 6] = [
    "header",
    "header-left",
    "header-first",
    "footer",
    "footer-left",
    "footer-first",
];

pub(super) fn slot(
    master: Node<'_, '_>,
    tag: &str,
    remaining: &mut usize,
) -> Result<Option<Vec<HeaderRun>>> {
    let Some(item) = child(master, STYLE, tag)? else {
        return Ok(None);
    };
    match item.attribute((STYLE, "display")) {
        Some("false" | "0") => return Ok(None),
        Some("true" | "1") | None => {}
        _ => return Err(Error::InvalidPackage),
    }
    let mut runs = Vec::new();
    for (i, p) in paragraphs(item).enumerate() {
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

fn stored(field: &BodyField, result: &str, version: &str) -> Result<String> {
    if field.dirty || !field.locked && field.number_format().is_none() {
        return Err(Error::Unrepresentable);
    }
    let (tag, mut attrs) = match field.code() {
        Some(FieldCode::Page) => ("page-number", r#" text:select-page="current""#.to_owned()),
        Some(FieldCode::NumPages) if !field.locked => ("page-count", String::new()),
        None if field.locked && field.instruction == "DATE" => ("date", String::new()),
        _ => return Err(Error::Unrepresentable),
    };
    if field.locked {
        attrs.push_str(r#" text:fixed="true""#);
    }
    if let Some((format, sync)) = encoding_for_version(field, version)? {
        attrs.push_str(&format!(r#" style:num-format="{format}""#));
        if let Some(sync) = sync {
            attrs.push_str(&format!(r#" style:num-letter-sync="{sync}""#));
        }
    }
    Ok(format!(
        r#"<text:{tag}{attrs}>{}</text:{tag}>"#,
        xml::escape(result)?
    ))
}

/// Whether ODT has this field in a header or footer.
pub(crate) fn holds(field: &Field, version: &str) -> bool {
    match field {
        Field::Page | Field::NumPages | Field::Date | Field::Reference(_) => true,
        Field::Stored {
            field,
            result,
            complex: false,
        } => stored(field, result, version).is_ok(),
        Field::SectionPages | Field::Stored { complex: true, .. } => false,
    }
}

fn write_slot(name: &str, runs: Option<&[HeaderRun]>, version: &str) -> Result<String> {
    let Some(runs) = runs else {
        return Ok(format!(r#"<style:{name} style:display="false"/>"#));
    };
    let mut result = format!("<style:{name}><text:p>");
    for run in runs {
        match run {
            // The reader separates paragraphs with this text. A break inside one is part of more.
            HeaderRun::Text(value) if value == "\n" => result.push_str("</text:p><text:p>"),
            HeaderRun::Text(value) => {
                result.push_str("<text:span>");
                result.push_str(&text::content(value, false)?);
                result.push_str("</text:span>");
            }
            HeaderRun::Field(Field::Page) => {
                result.push_str(r#"<text:page-number text:select-page="current"/>"#);
            }
            HeaderRun::Field(Field::NumPages) => result.push_str("<text:page-count/>"),
            HeaderRun::Field(Field::Stored {
                field,
                result: cached,
                complex: false,
            }) => {
                result.push_str(&stored(field, cached, version)?);
            }
            HeaderRun::Field(Field::SectionPages | Field::Stored { complex: true, .. }) => {
                return Err(Error::Unrepresentable);
            }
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

/// Gives the paragraphs of headers and footers in a new document their styles.
pub(crate) fn write_styles(parts: &mut Parts, texts: &[RunningText]) -> Result<()> {
    if texts.is_empty() {
        return Ok(());
    }
    let source = parts.text(STYLES)?;
    let tree = xml::parse(source)?;
    let known: BTreeSet<_> = tree
        .descendants()
        .filter(|n| {
            n.has_tag_name((STYLE, "style")) && n.attribute((STYLE, "family")) == Some("paragraph")
        })
        .filter_map(|n| n.attribute((STYLE, "name")))
        .collect();
    let mut edits = Edits::default();
    let mut remaining = MAX_EXPANDED_BYTES;
    for master in tree
        .descendants()
        .filter(|n| n.has_tag_name((STYLE, "master-page")))
    {
        for tag in TAGS {
            let Some(runs) = slot(master, tag, &mut remaining)? else {
                continue;
            };
            let footer = tag.starts_with("footer");
            let Some(text) = texts
                .iter()
                .find(|text| text.footer == footer && text.runs == runs)
            else {
                continue;
            };
            let holder = child(master, STYLE, tag)?.ok_or(Error::InvalidPackage)?;
            let paragraphs = holder.children().filter(|n| n.has_tag_name((TEXT, "p")));
            for (p, line) in paragraphs.zip(&text.lines) {
                let style = line.style.as_deref().filter(|name| known.contains(name));
                let change = [("style-name", style)];
                super::super::properties::attributes(p, TEXT, "text", &change, &mut edits)?;
            }
        }
    }
    let styles = edits.apply(source)?;
    parts.set(STYLES, styles)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Pages {
    All,
    First,
    Rest,
}

fn write_part(
    key: &str,
    part: &HeaderFooter,
    section: &Section,
    pages: Pages,
    version: &str,
) -> Result<String> {
    if !section.different_even && part.even.is_some()
        || !section.different_first && part.first.is_some()
    {
        return Err(Error::Unrepresentable);
    }
    if pages == Pages::First {
        return match &part.first {
            Some(runs) => write_slot(key, Some(runs), version),
            None => Ok(String::new()),
        };
    }
    let first = section.different_first && pages == Pages::All;
    if part.odd.is_none() && !section.different_even && !first {
        return Ok(String::new());
    }
    let mut result = write_slot(key, part.odd.as_deref(), version)?;
    if section.different_even {
        result.push_str(&write_slot(
            &format!("{key}-left"),
            part.even.as_deref(),
            version,
        )?);
    }
    if first {
        result.push_str(&write_slot(
            &format!("{key}-first"),
            part.first.as_deref(),
            version,
        )?);
    }
    Ok(result)
}

pub(super) fn xml(
    section: &Section,
    name: &str,
    layout: &str,
    next: Option<&str>,
    pages: Pages,
    version: &str,
) -> Result<String> {
    let following = next
        .map(|n| format!(r#" style:next-style-name="{n}""#))
        .unwrap_or_default();
    Ok(format!(
        r#"<style:master-page xmlns:style="{STYLE}" xmlns:text="{TEXT}" style:name="{name}" style:page-layout-name="{layout}"{following}>{}{}</style:master-page>"#,
        write_part("header", &section.header, section, pages, version)?,
        write_part("footer", &section.footer, section, pages, version)?,
    ))
}
