//! ECMA-376-1 §§13.3, 19.3, 19.4 and MS-PPTX §§2.4, 2.16.
use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    Comment, CommentId, CommentReply, CommentTarget, CommentThread, DiagnosticKind, Location,
    Model, SlideId,
};
use roxmltree::Node;

use super::{child, paths, required, tree};
use crate::opc::{Opc, TYPES, attach, declaration, picture::set_attribute, relationship};
use crate::xml::{self, Edits, children, parse};
use crate::{Conformance, Error, Parts, Result, timestamp};

mod classic;
mod modern;
mod notes;
mod parts;
#[cfg(test)]
mod tests;

pub(crate) use parts::{copy_private, private, remove_private};
const MODERN: &str = "http://schemas.microsoft.com/office/2018/10/relationships/comments";
const EOC: &str = "urn:elyoffice:presentation:review:1";

fn ensure(ok: bool) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(Error::Unrepresentable)
    }
}

fn attr<'a>(n: Node<'a, '_>, name: &str) -> Option<&'a str> {
    xml::unqualified(n, name).map(|a| a.value())
}

fn get<'a>(node: Node<'a, '_>, key: &str) -> Result<&'a str> {
    attr(node, key).ok_or(Error::Unsupported)
}

fn number<T: std::str::FromStr>(s: &str) -> Result<T> {
    s.trim().parse().map_err(|_| Error::Unsupported)
}

fn attribute(value: &str) -> Result<String> {
    Ok(xml::escape(value)?
        .replace('\n', "&#10;")
        .replace('\t', "&#9;"))
}

fn time(value: &str) -> Result<i64> {
    let s = value.trim();
    if let Some(decimal) = s.get(19..).and_then(|s| s.strip_prefix('.')) {
        let n = decimal.bytes().take_while(u8::is_ascii_digit).count();
        if n > 3 {
            return timestamp::parse(&format!("{}{}", &s[..23], &decimal[n..]));
        }
    }
    timestamp::parse(s)
}

fn text_xml(text: &str, a: &str) -> Result<String> {
    let mut out = String::new();
    for line in text.split('\n') {
        let text = xml::escape(line)?;
        out.push_str(&format!(
            r#"<a:p xmlns:a="{a}"><a:r><a:t>{text}</a:t></a:r></a:p>"#
        ));
        if out.len() > crate::MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
    }
    Ok(out)
}

fn change_line(paragraph: Node<'_, '_>, a: &str, line: &str, edits: &mut Edits) -> Result<()> {
    let mut nodes = Vec::new();
    let mut old = String::new();
    for run in children(paragraph)
        .filter(Node::is_element)
        .filter(|n| !n.has_tag_name((a, "pPr")) && !n.has_tag_name((a, "endParaRPr")))
    {
        ensure(run.has_tag_name((a, "r")))?;
        let target = required(run, a, "t")?;
        ensure(target.children().all(|n| n.is_text()))?;
        let start = old.len();
        old.extend(target.children().filter_map(|n| n.text()));
        nodes.push((target, start..old.len()));
    }
    if old == line {
        return Ok(());
    }
    if nodes.is_empty() {
        let text = xml::escape(line)?;
        let run = format!(r#"<a:r xmlns:a="{a}"><a:t>{text}</a:t></a:r>"#);
        if let Some(end) = child(paragraph, a, "endParaRPr")? {
            edits.replace(end.range().start..end.range().start, run);
        } else {
            edits.append(paragraph, run)?;
        }
        return Ok(());
    }
    // A single changed run can be recovered without assigning new text to unrelated styles.
    let head = old
        .bytes()
        .zip(line.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    let tail = old
        .bytes()
        .rev()
        .zip(line.bytes().rev())
        .take_while(|(a, b)| a == b)
        .count();
    for (target, bytes) in nodes {
        let suffix = old.len() - bytes.end;
        if bytes.start <= head && suffix <= tail && bytes.start + suffix <= line.len() {
            let text = line
                .get(bytes.start..line.len() - suffix)
                .ok_or(Error::Unrepresentable)?;
            return edits.set_inner(target, xml::escape(text)?);
        }
    }
    Err(Error::Unrepresentable)
}

fn change_text(body: Node<'_, '_>, a: &str, value: &str, edits: &mut Edits) -> Result<()> {
    let alternate = (super::MC, "AlternateContent");
    ensure(
        !body
            .ancestors()
            .chain(body.descendants())
            .any(|n| n.has_tag_name(alternate)),
    )?;
    if !value.contains('\n') && super::text_target(body, a).is_ok() {
        return super::update_run(body, a, value, edits);
    }
    let mut lines = Some(value);
    for paragraph in children(body).filter(|n| n.has_tag_name((a, "p"))) {
        if let Some(rest) = lines {
            let line = if let Some((line, next)) = rest.split_once('\n') {
                lines = Some(next);
                line
            } else {
                lines = None;
                rest
            };
            change_line(paragraph, a, line, edits)?;
        } else {
            ensure(paragraph.descendants().all(|n| {
                n.is_text()
                    || n.tag_name().namespace() == Some(a)
                        && matches!(n.tag_name().name(), "p" | "r" | "t")
                        && n.attributes().len() == 0
            }))?;
            edits.replace(paragraph.range(), String::new());
        }
    }
    if let Some(rest) = lines {
        edits.append(body, text_xml(rest, a)?)?;
    }
    Ok(())
}

type Entry<'a> = (CommentId, &'a Comment, &'a CommentThread);

struct Changes<'a> {
    source: SlideId,
    page: SlideId,
    was: &'a [Entry<'a>],
    now: BTreeMap<CommentId, (&'a Comment, &'a CommentThread)>,
}

impl Changes<'_> {
    fn copied(&self) -> bool {
        self.page != self.source
    }
}

fn move_anchor(old: &Comment, new: &Comment, slide: SlideId) -> Result<bool> {
    let CommentTarget::Slide {
        slide: page,
        x_emu,
        y_emu,
    } = new.target
    else {
        return Err(Error::Unrepresentable);
    };
    let CommentTarget::Slide {
        x_emu: x, y_emu: y, ..
    } = old.target
    else {
        return Err(Error::Unrepresentable);
    };
    ensure(
        page == slide && old.author == new.author && old.created_unix_ms == new.created_unix_ms,
    )?;
    Ok((x, y) != (x_emu, y_emu))
}

fn set_position(node: Node<'_, '_>, x: i64, y: i64, edits: &mut Edits) -> Result<()> {
    set_attribute(node, "x", &x.to_string(), edits)?;
    set_attribute(node, "y", &y.to_string(), edits)
}

fn by_page(model: &Model) -> Result<BTreeMap<SlideId, Vec<Entry<'_>>>> {
    let mut pages = BTreeMap::<_, Vec<_>>::new();
    for (id, comment) in model.comments() {
        if let CommentTarget::Slide { slide, .. } = comment.target {
            pages
                .entry(slide)
                .or_default()
                .push((id, comment, model.comment_thread(id)?));
        }
    }
    Ok(pages)
}

fn report(model: &mut Model, slide: SlideId, path: &str, bytes: usize) -> Result<()> {
    Ok(model.report_slide(
        slide,
        DiagnosticKind::UnsupportedObject,
        Location::Source {
            part: path.into(),
            bytes: 0..bytes,
            object: None,
        },
    )?)
}

fn unreadable(error: Error) -> bool {
    matches!(
        error,
        Error::Unsupported
            | Error::Unrepresentable
            | Error::InvalidXml
            | Error::InvalidPackage
            | Error::Model(
                eoc_model::ModelError::InvalidComment | eoc_model::ModelError::InvalidLocation
            )
    )
}

fn pages(book: &Opc<'_>) -> Result<Vec<(String, u32)>> {
    let names = paths(book)?;
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let doc = parse(book.xml(book.main)?)?;
    let p = book.class.presentation();
    let list = required(doc.root_element(), p, "sldIdLst")?;
    let numbers = children(list).filter(|n| n.has_tag_name((p, "sldId")));
    names
        .into_iter()
        .zip(numbers)
        .map(|(name, n)| Ok((name, number(get(n, "id")?)?)))
        .collect()
}

pub(crate) fn read(parts: &Parts, model: &mut Model, start: usize) -> Result<()> {
    let book = Opc::open(parts)?;
    let pages = pages(&book)?;
    let active = pages
        .get(start..)
        .and_then(|all| all.get(..model.slides().len()))
        .ok_or(Error::InvalidSlideIndex)?;
    let paper = super::design::paper::Master::load(&book, model)?;
    let mut cache = classic::Authors::default();
    let mut modern = modern::Authors::default();
    let mut remaining = crate::MAX_EXPANDED_BYTES;
    for (index, (path, num)) in active.iter().enumerate() {
        let slide = model.slides()[index];
        if let Some(name) = book.single_related(path, "notesSlide")? {
            let source = book.xml(&name)?;
            match notes::read(&book, path, &name, Some((&paper, model, slide))) {
                Ok(value) => {
                    remaining = remaining.checked_sub(value.len()).ok_or(Error::Limit)?;
                    if !value.is_empty() {
                        model.set_slide_notes(slide, value)?;
                    }
                }
                Err(e) if unreadable(e) => report(model, slide, &name, source.len())?,
                Err(e) => return Err(e),
            }
        }
        let plain = book.single_related(path, "comments")?;
        let modern_name = modern::part(&book, path)?;
        if plain.is_some() && modern_name.is_some() {
            report(model, slide, path, book.xml(path)?.len())?;
            continue;
        }
        if let Some(name) = plain.or_else(|| modern_name.clone()) {
            let source = book.xml(&name)?;
            let entries = if modern_name.is_some() {
                modern::read(&book, &name, *num, slide, &mut modern)
            } else {
                classic::read(&book, &name, slide, &mut cache)
            };
            match entries {
                Ok(comments) => {
                    for (comment, thread) in comments {
                        let mut size = size_of::<Comment>()
                            + size_of::<CommentThread>()
                            + comment.author.len()
                            + comment.text.len();
                        for reply in &thread.replies {
                            size = size
                                .checked_add(
                                    size_of::<CommentReply>()
                                        + reply.text.len()
                                        + reply.author.len(),
                                )
                                .ok_or(Error::Limit)?;
                        }
                        remaining = remaining.checked_sub(size).ok_or(Error::Limit)?;
                        if let Err(e) = model.record_comment(comment, thread) {
                            if !unreadable(Error::Model(e)) {
                                return Err(e.into());
                            }
                            report(model, slide, &name, source.len())?;
                        }
                    }
                }
                Err(e) if unreadable(e) => report(model, slide, &name, source.len())?,
                Err(e) => return Err(e),
            }
        }
    }
    Ok(())
}

pub(crate) fn write(out: &mut Parts, before: &Model, after: &Model) -> Result<()> {
    write_changes(out, before, after, &BTreeMap::new())
}

pub(super) fn converted(out: &mut Parts, model: &Model) -> Result<()> {
    let frames = notes::prepare(out, model)?;
    write_changes(out, &Model::default(), model, &frames)
}

fn write_changes(
    out: &mut Parts,
    before: &Model,
    after: &Model,
    frames: &BTreeMap<SlideId, notes::Frames>,
) -> Result<()> {
    let previous = by_page(before)?;
    let mut current = by_page(after)?;
    let original: BTreeSet<_> = before.slides().iter().copied().collect();
    let mut dirty = Vec::new();
    for (index, &page) in after.slides().iter().enumerate() {
        let existed = original.contains(&page);
        let source = if existed {
            Some(page)
        } else {
            after.slide_source(page).filter(|id| original.contains(id))
        };
        let old_notes = source
            .map(|id| before.slide_notes(id))
            .transpose()?
            .unwrap_or_default();
        let new_notes = after.slide_notes(page)?;
        let notes = old_notes != new_notes || frames.contains_key(&page);
        let was = source
            .and_then(|id| previous.get(&id))
            .map_or(&[][..], Vec::as_slice);
        let copy = !existed && source.is_some();
        let entries = current.remove(&page).unwrap_or_default();
        let comments = copy || was != entries;
        if !notes && !comments {
            continue;
        }
        let mut now = BTreeMap::new();
        for (id, comment, thread) in entries {
            let id = if copy {
                after.comment_source(id)?.unwrap_or(id)
            } else {
                id
            };
            ensure(now.insert(id, (comment, thread)).is_none())?;
        }
        let delta = Changes {
            source: source.unwrap_or(page),
            page,
            was,
            now,
        };
        dirty.push((
            index,
            notes,
            old_notes,
            new_notes,
            comments.then_some(delta),
        ));
    }
    if dirty.is_empty() {
        return Ok(());
    }
    let book = Opc::open(out)?;
    let pages = pages(&book)?;
    ensure(pages.len() == after.slides().len())?;
    let mut staged = out.clone();
    let mut classic = classic::Authors::default();
    let mut modern = modern::Authors::default();
    let mut master = book.single_related(book.main, "notesMaster")?;
    for (index, changed, was_notes, now_notes, comments) in dirty {
        let (path, num) = &pages[index];
        if changed {
            let local = frames
                .get(&after.slides()[index])
                .copied()
                .unwrap_or_default();
            notes::write(
                &book,
                &mut staged,
                path,
                &mut master,
                was_notes,
                now_notes,
                local,
            )?;
        }
        if let Some(delta) = comments {
            if let Some(part) = modern::part(&book, path)? {
                ensure(book.single_related(path, "comments")?.is_none())?;
                parts::owned(&book, path, &part)?;
                modern::write(&book, &mut staged, (&part, *num), &mut modern, delta)?;
            } else {
                classic::write(&book, &mut staged, path, &mut classic, delta)?;
            }
        }
    }
    classic.finish(&book, &mut staged)?;
    modern.finish(&mut staged)?;
    *out = staged;
    Ok(())
}
