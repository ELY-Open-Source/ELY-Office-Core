//! ECMA-376-1 §17.16. Keep field controls distinct from their displayed text.
use super::*;
use crate::word::{SPACE, preserves_space, runs, sections, xml_space};

pub(super) fn opening(node: Node<'_, '_>, w: &str) -> bool {
    node.has_tag_name((w, "fldSimple"))
        || node.has_tag_name((w, "fldChar")) && node.attribute((w, "fldCharType")) == Some("begin")
}

pub(super) fn control(reference: &TextReference) -> bool {
    matches!(
        reference.kind,
        ReferenceKind::Field(_) | ReferenceKind::IndexEntry(_)
    )
}

// Insertions at an interior boundary stay with the run on the left, as in the model.
pub(super) fn splice(
    old: &str,
    span: Range<usize>,
    changed: &Range<usize>,
    inserted: &str,
) -> Option<String> {
    if span.is_empty() {
        return None;
    }
    let start = span.start.max(changed.start);
    let end = span.end.min(changed.end);
    let first = if changed.is_empty() {
        span.start < changed.start && changed.start <= span.end
            || span.start == 0 && changed.start == 0
    } else {
        span.contains(&changed.start)
    };
    if start >= end && !first {
        return None;
    }
    let mut replacement = old[span.clone()].to_owned();
    replacement.replace_range(
        start - span.start..end - span.start,
        if first { inserted } else { "" },
    );
    Some(replacement)
}

fn instruction<'a, 'i: 'a>(
    nodes: impl Iterator<Item = Node<'a, 'i>>,
    old: &str,
    new: &str,
    edits: &mut Edits,
) -> Result<()> {
    let (change, insert) = eoc_model::text_change(old, new);
    let mut offset = 0;
    for node in nodes {
        let end = offset
            + node
                .children()
                .filter_map(|n| n.text())
                .map(str::len)
                .sum::<usize>();
        let span = offset..end;
        offset = end;
        let before = old.get(span.clone()).ok_or(Error::Unrepresentable)?;
        let Some(value) = splice(old, span, &change, insert) else {
            continue;
        };
        if runs::patch_text(node, before, &value, edits)? {
            continue;
        }
        if (value.starts_with(xml_space) || value.ends_with(xml_space)) && !preserves_space(node)? {
            if let Some(attr) = node.attribute_node(SPACE) {
                edits.replace(attr.range_value(), "preserve".into());
            } else {
                let raw = &node.document().input_text()[node.range()];
                let pos = raw
                    .find([' ', '\t', '\r', '\n', '/', '>'])
                    .ok_or(Error::InvalidXml)?;
                let at = node.range().start + pos;
                edits.replace(at..at, r#" xml:space="preserve""#.into());
            }
        }
        edits.set_inner(node, xml::escape(&value)?)?;
    }
    if offset != old.len() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

pub(super) fn patch(
    p: Node<'_, '_>,
    w: &str,
    sources: &[Range<usize>],
    (old, new): (&[TextReference], &[TextReference]),
    edits: &mut Edits,
) -> Result<()> {
    let mut nodes = p
        .descendants()
        .filter(|n| n.tag_name().namespace() == Some(w) && xml::selected(*n));
    let pairs = old.iter().zip(new).zip(sources);
    for ((left, right), source) in pairs.filter(|((r, _), _)| control(r)) {
        let start = nodes
            .find(|n| opening(*n, w) && n.range().start == source.start)
            .ok_or(Error::Unrepresentable)?;
        let (ReferenceKind::Field(before), ReferenceKind::Field(after)) = (&left.kind, &right.kind)
        else {
            continue;
        };
        let mut flags = Vec::new();
        for (key, a, b) in [
            ("fldLock", before.locked, after.locked),
            ("dirty", before.dirty, after.dirty),
        ] {
            if a != b {
                flags.push((key, Some(if b { "1" } else { "0" }.to_owned())));
            }
        }
        sections::attributes(start, w, &flags, edits)?;
        if before.instruction == after.instruction {
            continue;
        }
        if start.has_tag_name((w, "fldSimple")) {
            let attr = start
                .attribute_node((w, "instr"))
                .ok_or(Error::Unrepresentable)?;
            edits.replace(attr.range_value(), attribute(&after.instruction)?);
        } else {
            let pieces = nodes
                .by_ref()
                .take_while(|n| !n.has_tag_name((w, "fldChar")))
                .filter(|n| n.has_tag_name((w, "instrText")));
            instruction(pieces, &before.instruction, &after.instruction, edits)?;
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) enum Form<'a> {
    Simple,
    Complex(Option<&'a str>),
}

// A structural edit can keep complete instruction runs between two standalone markers.
fn split_code<'a>(start: Node<'a, '_>, w: &str) -> Option<&'a str> {
    let run = start
        .parent_element()
        .filter(|r| r.has_tag_name((w, "r")))?;
    if !start.next_siblings().skip(1).all(whitespace) {
        return None;
    }
    for sibling in run.next_siblings().skip(1).filter(|n| !whitespace(*n)) {
        if !sibling.has_tag_name((w, "r")) {
            return None;
        }
        let mut code = false;
        for n in sibling
            .children()
            .filter(|n| !whitespace(*n) && !n.has_tag_name((w, "rPr")))
        {
            if !code
                && n.has_tag_name((w, "fldChar"))
                && n.attribute((w, "fldCharType")) == Some("separate")
            {
                let xml = start.document().input_text();
                return Some(&xml[run.range().end..sibling.range().start]);
            }
            if !n.has_tag_name((w, "instrText")) {
                return None;
            }
            code = true;
        }
    }
    None
}

pub(super) fn forms<'a>(
    p: Node<'a, '_>,
    w: &str,
    old: &[TextReference],
    new: &[TextReference],
) -> Result<BTreeMap<usize, Form<'a>>> {
    let mut targets = BTreeMap::<_, std::collections::VecDeque<_>>::new();
    for (i, entry) in new.iter().enumerate() {
        if let ReferenceKind::Field(body) = &entry.kind {
            targets
                .entry(body.instruction.as_str())
                .or_default()
                .push_back(i);
        }
    }
    let mut forms = BTreeMap::new();
    let mut starts = p
        .descendants()
        .filter(|n| opening(*n, w) && xml::selected(*n));
    for entry in old.iter().filter(|r| control(r)) {
        let start = starts.next().ok_or(Error::Unrepresentable)?;
        let ReferenceKind::Field(body) = &entry.kind else {
            continue;
        };
        let Some(i) = targets
            .get_mut(body.instruction.as_str())
            .and_then(|queue| queue.pop_front())
        else {
            continue;
        };
        let form = if start.has_tag_name((w, "fldSimple")) {
            Form::Simple
        } else {
            Form::Complex(split_code(start, w))
        };
        forms.insert(i, form);
    }
    Ok(forms)
}
