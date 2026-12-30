//! ODF 1.2 §16.17, 1.3/1.4 §16.19 and ODF 1.4 §§10.2.4, 14.1.
use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    Comment, CommentId, CommentReply, CommentTarget, CommentThread, DiagnosticKind, Location,
    Model, SlideId,
};
use roxmltree::Node;

use super::{PRESENTATION, cm, emu};
use crate::odf::{
    self, CONTENT, DRAW, LOEXT, OFFICE, SVG, TEXT, pages::Names, text, units, word::properties,
};
use crate::xml::{Edits, escape, parse};
use crate::{DocumentApp, Error, MAX_EXPANDED_BYTES, OdfVersion, Parts, Result, timestamp};

mod annotations;
mod notes;
mod save;
#[cfg(test)]
mod tests;

pub(crate) use save::write;

fn check(value: bool) -> Result<()> {
    if value {
        Ok(())
    } else {
        Err(Error::Unrepresentable)
    }
}

fn charge(remaining: &mut usize, cost: usize) -> Result<()> {
    *remaining = remaining.checked_sub(cost).ok_or(Error::Limit)?;
    Ok(())
}

fn append(target: &mut String, piece: &str) -> Result<()> {
    if piece.len() > MAX_EXPANDED_BYTES.saturating_sub(target.len()) {
        return Err(Error::Limit);
    }
    target.try_reserve(piece.len()).map_err(|_| Error::Limit)?;
    target.push_str(piece);
    Ok(())
}

fn flag(token: Option<&str>) -> Result<bool> {
    match token {
        Some("true" | "1") => Ok(true),
        Some("false" | "0") | None => Ok(false),
        _ => Err(Error::Unsupported),
    }
}

fn report(model: &mut Model, slide: SlideId, node: Node<'_, '_>) -> Result<()> {
    Ok(model.report_slide(
        slide,
        DiagnosticKind::UnsupportedObject,
        Location::Source {
            part: CONTENT.into(),
            bytes: node.range(),
            object: None,
        },
    )?)
}

fn paragraphs(container: Node<'_, '_>, remaining: &mut usize) -> Result<String> {
    let mut value = String::new();
    let mut first = true;
    let lines = super::design::paragraphs(container);
    if lines.len()
        != container
            .descendants()
            .filter(|&n| super::paragraph(n))
            .count()
    {
        return Err(Error::Unsupported);
    }
    for paragraph in lines {
        if !paragraph.descendants().skip(1).all(|n| {
            text::plain(n) || n.has_tag_name((TEXT, "span")) || n.has_tag_name((TEXT, "a"))
        }) {
            return Err(Error::Unsupported);
        }
        if !first {
            charge(remaining, 1)?;
            value.push('\n');
        }
        let line = text::read(paragraph, *remaining)?;
        charge(remaining, line.len())?;
        append(&mut value, &line)?;
        first = false;
    }
    Ok(value)
}

fn content(value: &str) -> Result<String> {
    let mut result = String::new();
    for line in value.split('\n') {
        append(&mut result, &text::paragraph(line)?)?;
    }
    Ok(result)
}

fn replace_text(container: Node<'_, '_>, value: &str, edits: &mut Edits) -> Result<()> {
    let lines = super::design::paragraphs(container);
    let breaks = container
        .descendants()
        .filter(|n| n.has_tag_name((TEXT, "line-break")))
        .count();
    let count = value.split('\n').count();
    if lines.len() + breaks == count || lines.len() == count {
        let keep_breaks = lines.len() != count;
        let mut ends = value
            .match_indices('\n')
            .map(|(i, _)| i)
            .chain(std::iter::once(value.len()));
        let mut start = 0;
        for p in lines {
            let old = text::read(p, MAX_EXPANDED_BYTES)?;
            let skip = if keep_breaks {
                old.matches('\n').count()
            } else {
                0
            };
            let end = ends.nth(skip).ok_or(Error::Unrepresentable)?;
            let new = value.get(start..end).ok_or(Error::Unrepresentable)?;
            if old != new {
                text::set(p, new, edits)?;
            }
            start = end + 1;
        }
        return check(ends.next().is_none());
    }
    check(lines.iter().all(|p| {
        p.parent_element() == Some(container)
            && p.has_tag_name((TEXT, "p"))
            && p.attributes().len() == 0
            && p.children().all(text::plain)
    }))?;
    if let Some((first, others)) = lines.split_first() {
        edits.replace(first.range(), content(value)?);
        for other in others {
            edits.replace(other.range(), String::new());
        }
    } else {
        edits.append(container, content(value)?)?;
    }
    Ok(())
}

pub(crate) fn read(parts: &Parts, model: &mut Model, start: usize) -> Result<()> {
    let xml = parts.text(CONTENT)?;
    if !xml.contains("notes") && !xml.contains("annotation") {
        return Ok(());
    }
    let doc = parse(xml)?;
    let root = doc.root_element();
    let version = odf::version(root, parts)?;
    let body = odf::body(root, DocumentApp::Show)?;
    let mut nodes = units(body, DocumentApp::Show).skip(start);
    let mut remaining = MAX_EXPANDED_BYTES;
    for index in 0..model.slides().len() {
        let slide = model.slides()[index];
        let page = nodes.next().ok_or(Error::InvalidSlideIndex)?;
        match notes::parse(page, &mut remaining) {
            Ok(source) => model.set_slide_notes(slide, source.value)?,
            Err(Error::Unsupported) => {
                for n in page
                    .children()
                    .filter(|n| n.has_tag_name((PRESENTATION, "notes")))
                {
                    report(model, slide, n)?;
                }
            }
            Err(e) => return Err(e),
        }
        let parsed = annotations::scan(page, slide, version, &mut remaining)?;
        for node in parsed.unsupported {
            report(model, slide, node)?;
        }
        for item in parsed.threads {
            model.record_comment(item.root, item.thread)?;
        }
    }
    Ok(())
}
