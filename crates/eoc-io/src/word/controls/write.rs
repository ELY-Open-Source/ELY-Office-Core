use std::collections::BTreeSet;

use eoc_model::{ContentControl, Model, ObjectId};
use roxmltree::{Document, Node};

use super::{entries, metadata, one, simple_run};
use crate::opc::Opc;
use crate::word::{self, Segment, properties};
use crate::xml::{self, Edits};
use crate::{Conformance, Error, MAX_EXPANDED_BYTES, Parts, Result};

struct Plan<'a> {
    index: usize,
    text: &'a str,
    target: &'a [ContentControl],
    insert: Vec<&'a ContentControl>,
}

fn paragraphs<'a, 'i>(doc: &'a Document<'i>, class: Conformance) -> Result<Vec<Node<'a, 'i>>> {
    let body = word::body(doc.root_element(), class)?;
    Ok(word::blocks(body, class.word())
        .filter(|n| n.has_tag_name((class.word(), "p")))
        .collect())
}

fn changed(before: &Model, after: &Model, id: ObjectId) -> bool {
    let Ok(next) = after.paragraph_properties(id) else {
        return false;
    };
    let Ok(old) = before.paragraph_properties(id) else {
        return !next.controls.is_empty();
    };
    old.controls != next.controls
        || (!old.controls.is_empty() && before.object(id) != after.object(id))
}

pub(in crate::word) fn write(
    book: &Opc<'_>,
    before: &Model,
    after: &Model,
    out: &mut Parts,
) -> Result<()> {
    if !after.order().iter().any(|&id| changed(before, after, id)) {
        return Ok(());
    }
    let mut plans = Vec::new();
    for (index, id) in word::paragraph_ids(book, out, after)? {
        if changed(before, after, id) {
            plans.push(Plan {
                index,
                text: word::model_text(after, id)?,
                target: &after.paragraph_properties(id)?.controls,
                insert: Vec::new(),
            });
        }
    }
    let class = book.class;
    let w = class.word();
    let source = out.text(book.main)?;
    let mut budget = MAX_EXPANDED_BYTES;
    let mut edits = Edits::default();
    let mut patched = false;
    {
        let doc = xml::parse(source)?;
        let paragraphs = paragraphs(&doc, class)?;
        for plan in &mut plans {
            let p = *paragraphs.get(plan.index).ok_or(Error::Unrepresentable)?;
            let para = word::collect(p, w)?;
            if para.text != plan.text {
                return Err(Error::Unrepresentable);
            }
            let mut desired = plan.target.iter().peekable();
            for old in entries(p, &para.segments, w)? {
                let key = (old.value.bytes.start, old.value.bytes.end);
                while let Some(next) = desired.next_if(|c| (c.bytes.start, c.bytes.end) < key) {
                    plan.insert.push(next);
                }
                if let Some(next) = desired.next_if(|c| c.bytes == old.value.bytes) {
                    if let Some(pr) = old.pr
                        && let Some(text) = one(pr, w, "text")?
                        && !word::sections::on(text.attribute((w, "multiLine")), false)?
                        && plan.text[next.bytes.clone()].contains('\n')
                    {
                        return Err(Error::Unrepresentable);
                    }
                    if old.value != *next {
                        metadata::change(&old, next, w, &mut edits)?;
                        patched = true;
                    }
                } else {
                    metadata::unwrap(&old, &mut edits)?;
                    patched = true;
                }
            }
            plan.insert.extend(desired);
        }
    }
    let additions = plans.iter().any(|plan| !plan.insert.is_empty());
    if !patched && !additions {
        return Ok(());
    }
    let mut result = if patched {
        edits.apply(source)?
    } else {
        source.to_owned()
    };
    if additions {
        if let Some(split) = split_runs(&result, class, &plans, &mut budget)? {
            result = split;
        }
        result = install(&result, class, &plans, &mut budget)?;
    }
    verify(&result, class, &plans)?;
    out.set(book.main, result)
}

fn split_runs(
    source: &str,
    class: Conformance,
    plans: &[Plan<'_>],
    budget: &mut usize,
) -> Result<Option<String>> {
    let doc = xml::parse(source)?;
    let paragraphs = paragraphs(&doc, class)?;
    let w = class.word();
    let mut edits = Edits::default();
    let mut changed = false;
    for plan in plans.iter().filter(|plan| !plan.insert.is_empty()) {
        let p = *paragraphs.get(plan.index).ok_or(Error::Unrepresentable)?;
        let para = word::collect(p, w)?;
        let mut cuts: Vec<_> = plan
            .insert
            .iter()
            .flat_map(|c| [c.bytes.start, c.bytes.end])
            .collect();
        cuts.dedup();
        for group in para
            .segments
            .chunk_by(|a, b| a.node.parent_element() == b.node.parent_element())
        {
            let first = cuts.partition_point(|&at| at <= group[0].bytes.start);
            let last = cuts.partition_point(|&at| at < group[group.len() - 1].bytes.end);
            if first >= last {
                continue;
            }
            let run = group[0]
                .node
                .parent_element()
                .ok_or(Error::InvalidPackage)?;
            if run.parent_element() != Some(p) || !simple_run(run, w) {
                return Err(Error::Unrepresentable);
            }
            let props = one(run, w, "rPr")?.map_or("", |pr| &source[pr.range()]);
            let mut splits = Vec::new();
            for &at in &cuts[first..last] {
                *budget = budget.checked_sub(props.len()).ok_or(Error::Limit)?;
                splits.push(properties::Split {
                    at,
                    properties: props.to_owned(),
                });
            }
            properties::split_run(run, w, group, &splits, budget, &mut edits)?;
            changed = true;
        }
    }
    changed.then(|| edits.apply(source)).transpose()
}

fn span(
    p: Node<'_, '_>,
    segments: &[Segment<'_, '_>],
    w: &str,
    c: &ContentControl,
) -> Result<Option<std::ops::Range<usize>>> {
    let first = segments.partition_point(|s| s.bytes.end <= c.bytes.start);
    if c.bytes.is_empty() {
        let Some(next) = segments.get(first) else {
            return Ok(None);
        };
        let child = next
            .node
            .ancestors()
            .find(|n| n.parent_element() == Some(p))
            .ok_or(Error::Unrepresentable)?;
        let at = child.range().start;
        return Ok(Some(at..at));
    }
    let end = segments.partition_point(|s| s.bytes.start < c.bytes.end);
    let Some(selected) = segments.get(first..end).filter(|s| !s.is_empty()) else {
        return Err(Error::Unrepresentable);
    };
    let a = &selected[0];
    let b = &selected[selected.len() - 1];
    let start = a.node.parent_element().ok_or(Error::InvalidPackage)?;
    let last = b.node.parent_element().ok_or(Error::InvalidPackage)?;
    if a.bytes.start != c.bytes.start
        || b.bytes.end != c.bytes.end
        || start.parent_element() != Some(p)
        || last.parent_element() != Some(p)
        || !start
            .next_siblings()
            .take_while(|n| n.range().start <= last.range().start)
            .all(|n| word::whitespace(n) || simple_run(n, w))
    {
        return Err(Error::Unrepresentable);
    }
    Ok(Some(start.range().start..last.range().end))
}

fn install(
    source: &str,
    class: Conformance,
    plans: &[Plan<'_>],
    budget: &mut usize,
) -> Result<String> {
    let doc = xml::parse(source)?;
    let paragraphs = paragraphs(&doc, class)?;
    let w = class.word();
    let ids: BTreeSet<_> = doc
        .descendants()
        .filter(|n| {
            n.has_tag_name((w, "id"))
                && n.parent_element()
                    .is_some_and(|pr| pr.has_tag_name((w, "sdtPr")))
        })
        .filter_map(|n| n.attribute((w, "val"))?.trim_ascii().parse::<i32>().ok())
        .collect();
    let mut id = 0i32;
    let mut edits = Edits::default();
    for plan in plans.iter().filter(|plan| !plan.insert.is_empty()) {
        let p = *paragraphs.get(plan.index).ok_or(Error::Unrepresentable)?;
        let para = word::collect(p, w)?;
        let prefix = word::prefix(p, w)?;
        let mut tail = String::new();
        for c in &plan.insert {
            loop {
                id = id.checked_add(1).ok_or(Error::Limit)?;
                if !ids.contains(&id) {
                    break;
                }
            }
            let range = span(p, &para.segments, w, c)?;
            let inner = range.as_ref().map_or("", |r| &source[r.clone()]);
            let wrapper = metadata::wrap(c, w, &prefix, id, inner)?;
            *budget = budget.checked_sub(wrapper.len()).ok_or(Error::Limit)?;
            if let Some(range) = range {
                edits.replace(range, wrapper);
            } else {
                tail.push_str(&wrapper);
            }
        }
        if !tail.is_empty() {
            edits.append(p, tail)?;
        }
    }
    edits.apply(source)
}

fn verify(source: &str, class: Conformance, plans: &[Plan<'_>]) -> Result<()> {
    let doc = xml::parse(source)?;
    let paragraphs = paragraphs(&doc, class)?;
    let w = class.word();
    for plan in plans {
        let p = *paragraphs.get(plan.index).ok_or(Error::Unrepresentable)?;
        let para = word::collect(p, w)?;
        let controls = entries(p, &para.segments, w)?;
        if para.text != plan.text || !controls.iter().map(|old| &old.value).eq(plan.target) {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(())
}
