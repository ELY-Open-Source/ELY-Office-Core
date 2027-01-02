use crate::word;
use eoc_model::{Model, ObjectId};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use roxmltree::Node;

use super::Opc;
use crate::xml::{children, parent, parse, selected};
use crate::{Error, Parts, Result};

#[derive(PartialEq, Eq)]
struct Mark<'a> {
    name: &'a str,
    parent: Option<&'a str>,
    paragraph: usize,
    attributes: Vec<(Option<&'a str>, &'a str, &'a str)>,
    instruction: Option<&'a str>,
}

#[derive(Default, PartialEq, Eq)]
struct References<'a> {
    marks: Vec<Mark<'a>>,
    /// What stands between the paragraphs inside of fields, bookmarks and other ranges.
    spans: Vec<&'a str>,
    paragraph_ids: Vec<(&'a str, &'a str)>,
}

fn range(name: &str) -> Option<(&str, bool)> {
    let key = name
        .strip_suffix("Start")
        .or_else(|| name.strip_suffix("End"))?;
    (matches!(key, "bookmark" | "perm") || key.ends_with("Range"))
        .then_some((key, name.ends_with("Start")))
}

fn reference(node: Node<'_, '_>, w: &str) -> bool {
    let name = node.tag_name().name();
    matches!(
        name,
        "commentReference"
            | "footnoteReference"
            | "endnoteReference"
            | "annotationRef"
            | "footnoteRef"
            | "endnoteRef"
            | "numPr"
            | "numId"
            | "ilvl"
            | "numIdMacAtCleanup"
            | "numberingChange"
            | "hyperlink"
            | "fldChar"
            | "fldSimple"
            | "instrText"
            | "delInstrText"
            | "subDoc"
            | "altChunk"
            | "headerReference"
            | "footerReference"
            | "id"
            | "proofErr"
            | "dataBinding"
            | "footnote"
            | "endnote"
            | "comment"
    ) || node.has_attribute((w, "id"))
        || node.has_attribute((w, "anchor"))
}

fn collect<'a>(
    root: Node<'a, '_>,
    w: &str,
    verified: &BTreeSet<usize>,
    lists: &[Range<usize>],
    known: &[Range<usize>],
) -> Result<References<'a>> {
    let body = children(root)
        .find(|n| n.has_tag_name((w, "body")))
        .ok_or(Error::Unrepresentable)?;
    let mut refs = References::default();
    let mut starts = BTreeMap::<_, Vec<usize>>::new();
    let mut fields = Vec::new();
    let mut spans = Vec::new();
    let mut previous = None;
    let mut paragraph = 0;
    let mut loose = known.to_vec();
    for node in body
        .descendants()
        .filter(|n| n.tag_name().namespace() == Some(w) && selected(*n))
    {
        let start = node.range().start;
        if verified.contains(&start) || lists.iter().any(|list| list.contains(&start)) {
            continue;
        }
        let name = node.tag_name().name();
        if name == "p" {
            for attribute in node
                .attributes()
                .filter(|a| matches!(a.name(), "paraId" | "textId"))
            {
                refs.paragraph_ids
                    .push((attribute.name(), attribute.value()));
            }
        }
        let start = if let Some((kind, opening)) = range(name) {
            let stack = starts.entry((kind, node.attribute((w, "id")))).or_default();
            if opening {
                stack.push(node.range().start);
                None
            } else {
                stack.pop()
            }
        } else if name == "fldChar" {
            match node.attribute((w, "fldCharType")) {
                Some("begin") => {
                    fields.push(node.range().start);
                    None
                }
                Some("end") => fields.pop(),
                _ => None,
            }
        } else if reference(node, w) {
            None
        } else {
            continue;
        };
        if let Some(start) = start {
            spans.push(start..node.range().end);
        }
        let owner = node.ancestors().find(|n| n.has_tag_name((w, "p")));
        if owner != previous {
            paragraph += 1;
            previous = owner;
        }
        // Half of a bookmark stays between the paragraphs when the one around it goes.
        let free = matches!(name, "bookmarkStart" | "bookmarkEnd");
        if free {
            loose.push(node.range());
        }
        refs.marks.push(Mark {
            name,
            parent: parent(node).filter(|_| !free).map(|p| p.tag_name().name()),
            paragraph: if free { 0 } else { paragraph },
            attributes: node
                .attributes()
                .map(|a| (a.namespace(), a.name(), a.value()))
                .collect(),
            instruction: match name {
                "instrText" | "delInstrText" => node.text(),
                _ => None,
            },
        });
    }
    refs.paragraph_ids.sort_unstable();
    spans.sort_unstable_by_key(|s| s.start);
    loose.sort_unstable_by_key(|r| r.start);
    let mut reach = 0;
    // Marks inside of a known paragraph are covered by it.
    loose.retain(|r| {
        let new = r.end > reach;
        reach = reach.max(r.end);
        new
    });
    let source = root.document().input_text();
    let mut end = 0;
    for span in spans {
        if span.end <= end {
            continue;
        }
        let mut at = span.start.max(end);
        end = span.end;
        // The model is compared with the paragraphs that it knows.
        let first = loose.partition_point(|p| p.end <= at);
        for p in loose[first..].iter().take_while(|p| p.start < end) {
            let between = source.get(at..p.start).unwrap_or_default();
            refs.spans
                .extend((!between.trim().is_empty()).then_some(between));
            at = at.max(p.end);
        }
        let rest = source.get(at..end).unwrap_or_default();
        refs.spans.extend((!rest.trim().is_empty()).then_some(rest));
    }
    Ok(refs)
}

fn numbering<'a>(
    book: &Opc<'_>,
    parts: &'a Parts,
    body: Node<'a, 'a>,
    model: &Model,
) -> Result<BTreeMap<ObjectId, Node<'a, 'a>>> {
    let mut ids = word::paragraph_ids(book, parts, model)?
        .into_iter()
        .peekable();
    let w = book.class.word();
    let mut values = BTreeMap::new();
    for (i, p) in word::paragraphs(body, w).enumerate() {
        let Some((_, id)) = ids.next_if(|(at, _)| *at == i) else {
            continue;
        };
        let mut candidates = p
            .children()
            .filter(|n| n.has_tag_name((w, "pPr")))
            .flat_map(|n| n.children())
            .filter(|n| word::repeatable_numbering(*n, w));
        if let Some(one) = candidates.next() {
            if candidates.next().is_some() {
                return Err(Error::Unrepresentable);
            }
            values.insert(id, one);
        }
    }
    Ok(values)
}

/// The start and the end mark of each bookmark.
fn bookmarks(body: Node<'_, '_>, w: &str) -> Vec<[Range<usize>; 2]> {
    let mut open = BTreeMap::new();
    let mut found = Vec::new();
    for node in body.descendants().filter(|n| selected(*n)) {
        let id = node.attribute((w, "id"));
        if node.has_tag_name((w, "bookmarkStart")) {
            open.insert(id, node.range());
        } else if node.has_tag_name((w, "bookmarkEnd"))
            && let Some(start) = open.remove(&id)
        {
            found.push([start, node.range()]);
        }
    }
    found
}

/// The paragraphs of the file that the model holds.
fn held(
    book: &Opc<'_>,
    parts: &Parts,
    body: Node<'_, '_>,
    model: &Model,
) -> Result<Vec<Range<usize>>> {
    if model.order().is_empty() {
        return Ok(Vec::new());
    }
    let ids = word::paragraph_ids(book, parts, model)?;
    let held: BTreeSet<_> = ids.into_iter().map(|(index, _)| index).collect();
    let paragraphs = word::paragraphs(body, book.class.word()).enumerate();
    Ok(paragraphs
        .filter(|(index, _)| held.contains(index))
        .map(|(_, p)| p.range())
        .collect())
}

/// Paragraphs of one model that the other does not have, and rows of which nothing is left.
fn other<'a>(
    book: &Opc<'_>,
    parts: &'a Parts,
    body: Node<'a, 'a>,
    [model, without]: [&Model; 2],
) -> Result<Vec<Range<usize>>> {
    if model.walk_text().eq(without.walk_text()) {
        return Ok(Vec::new());
    }
    let mut ids = word::paragraph_ids(book, parts, model)?
        .into_iter()
        .peekable();
    let w = book.class.word();
    let mut found: Vec<Range<usize>> = Vec::new();
    let mut blocks = Vec::new();
    let mut rows = BTreeMap::new();
    for (i, p) in word::paragraphs(body, w).enumerate() {
        let gone =
            (ids.next_if(|(at, _)| *at == i)).is_some_and(|(_, id)| without.object(id).is_err());
        if gone {
            found.push(p.range());
        }
        blocks.push((p.range(), !gone));
        for row in p.ancestors().filter(|n| n.has_tag_name((w, "tr"))) {
            let all = rows.entry(row.range().start);
            all.or_insert((row.range().end, true)).1 &= gone;
        }
    }
    let [stay, go] = word::order::cut_marks(&bookmarks(body, w), &blocks);
    for mark in stay {
        if let Some(at) = found.iter().position(|r| r.contains(&mark.start)) {
            let whole = found[at].clone();
            found[at] = whole.start..mark.start;
            found.push(mark.end..whole.end);
        }
    }
    found.extend(go);
    // A row also holds paragraphs in merged cells that no model has.
    let rows = rows.into_iter().filter(|(_, (_, gone))| *gone);
    found.extend(rows.map(|(start, (end, _))| start..end));
    Ok(found)
}

/// The paragraphs of the file that the edit deleted.
pub(super) fn deleted(book: &Opc<'_>, before: &Model, after: &Model) -> Result<Vec<Range<usize>>> {
    let source = parse(book.xml(book.main)?)?;
    let body = word::body(source.root_element(), book.class)?;
    other(book, book.parts, body, [before, after])
}

pub(super) fn check(book: &Opc<'_>, out: &Parts, source: &Model, target: &Model) -> Result<()> {
    let w = book.class.word();
    let before = parse(book.xml(book.main)?)?;
    let after = parse(out.text(book.main)?)?;
    let mut old = BTreeSet::new();
    let mut new = BTreeSet::new();
    if before.input_text().contains("numPr") && !source.order().is_empty() {
        let origin = numbering(
            book,
            book.parts,
            word::body(before.root_element(), book.class)?,
            source,
        )?;
        let output = numbering(
            book,
            out,
            word::body(after.root_element(), book.class)?,
            target,
        )?;
        let mut known = BTreeMap::new();
        for (id, node) in origin {
            if source.paragraph_properties(id)?.flow.numbering.is_some() {
                known.insert(id, &before.input_text()[node.range()]);
                old.extend(node.descendants().map(|n| n.range().start));
            }
        }
        for id in target.walk_text() {
            let Some(raw) = known
                .get(&id)
                .or_else(|| target.copy_source(id).and_then(|source| known.get(&source)))
            else {
                continue;
            };
            let node = output.get(&id).ok_or(Error::Unrepresentable)?;
            if &after.input_text()[node.range()] != *raw {
                return Err(Error::Unrepresentable);
            }
            new.extend(node.descendants().map(|n| n.range().start));
        }
    }
    let known = [
        held(
            book,
            book.parts,
            word::body(before.root_element(), book.class)?,
            source,
        )?,
        held(
            book,
            out,
            word::body(after.root_element(), book.class)?,
            target,
        )?,
    ];
    let same = |left: &[Range<usize>], right: &[Range<usize>]| -> Result<bool> {
        Ok(collect(before.root_element(), w, &old, left, &known[0])?
            == collect(after.root_element(), w, &new, right, &known[1])?)
    };
    let gone = other(
        book,
        book.parts,
        word::body(before.root_element(), book.class)?,
        [source, target],
    )?;
    let new_ones = other(
        book,
        out,
        word::body(after.root_element(), book.class)?,
        [target, source],
    )?;
    if same(&gone, &new_ones)? {
        return Ok(());
    }
    // A rebuilt contents list has other entries. They are compared with the model once written.
    let left = word::Lists::new(word::body(before.root_element(), book.class)?, w)?;
    let right = word::Lists::new(word::body(after.root_element(), book.class)?, w)?;
    if left.ranges().is_empty()
        || !same(
            &[left.ranges(), &gone].concat(),
            &[right.ranges(), &new_ones].concat(),
        )?
    {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
