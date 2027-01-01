//! Adding or removing notes in a paragraph whose other markup has to stay as it is.
use super::*;
use crate::word::{Paragraph, content, prefix, wrapper};

/// Positions in `long` of the notes that `short` lacks, when nothing else differs.
fn extra(short: &[TextReference], long: &[TextReference]) -> Option<Vec<usize>> {
    let mut kept = short.iter().peekable();
    let mut found = Vec::new();
    for (index, item) in long.iter().enumerate() {
        if kept.next_if(|other| *other == item).is_some() {
            continue;
        }
        notes::Kind::from_ref(&item.kind)?;
        if !item.bytes.is_empty() {
            return None;
        }
        found.push(index);
    }
    (kept.next().is_none() && !found.is_empty()).then_some(found)
}

fn is_note(reference: &&TextReference) -> bool {
    notes::Kind::from_ref(&reference.kind).is_some()
}

/// A run directly in the paragraph, as the pieces needed to end it and go on in a copy.
struct Run<'a, 'i> {
    node: Node<'a, 'i>,
    close: &'a str,
    reopen: String,
}

impl<'a, 'i> Run<'a, 'i> {
    fn of(child: Node<'a, 'i>, p: Node<'a, 'i>, w: &str) -> Option<Self> {
        let node = child
            .parent_element()
            .filter(|n| n.has_tag_name((w, "r")) && n.parent_element() == Some(p))?;
        let raw = p.document().input_text();
        let range = node.range();
        let mut reopen = raw[range.start..node.first_child()?.range().start].to_owned();
        if let Some(pr) = node
            .first_element_child()
            .filter(|n| n.has_tag_name((w, "rPr")))
        {
            reopen.push_str(&raw[pr.range()]);
        }
        Some(Self {
            node,
            close: &raw[node.last_child()?.range().end..range.end],
            reopen,
        })
    }

    fn content(&self, w: &str) -> impl DoubleEndedIterator<Item = Node<'a, 'i>> {
        let w = w.to_owned();
        self.node
            .children()
            .filter(move |n| !whitespace(*n) && !n.has_tag_name((w.as_str(), "rPr")))
    }

    fn split(&self, marks: &str) -> String {
        format!("{}{marks}{}", self.close, self.reopen)
    }
}

/// What the text node of one segment turns into.
#[derive(Default)]
struct Cut {
    before: String,
    inside: Vec<(usize, String)>,
    after: String,
}

fn insert(
    p: Node<'_, '_>,
    w: &str,
    parsed: &Paragraph<'_, '_>,
    marks: BTreeMap<usize, String>,
    edits: &mut Edits,
) -> Result<bool> {
    let segments = &parsed.segments;
    if segments.is_empty() {
        let Some(last) = p.last_child() else {
            return Ok(false);
        };
        let end = last.range().end;
        edits.replace(end..end, marks.into_values().collect());
        return Ok(true);
    }
    let mut cuts = BTreeMap::<usize, Cut>::new();
    for (at, xml) in marks {
        let next = segments.partition_point(|s| s.bytes.end <= at);
        if segments.get(next).is_some_and(|s| s.bytes.start < at) {
            cuts.entry(next).or_default().inside.push((at, xml));
        } else if next > 0 {
            cuts.entry(next - 1).or_default().after = xml;
        } else {
            cuts.entry(0).or_default().before = xml;
        }
    }
    let mut planned = Edits::default();
    for (index, cut) in cuts {
        let segment = &segments[index];
        let Some(run) = Run::of(segment.node, p, w) else {
            return Ok(false);
        };
        let node = segment.node.range();
        let mut value = String::new();
        if !cut.before.is_empty() {
            if run.content(w).next() == Some(segment.node) {
                let start = run.node.range().start;
                planned.replace(start..start, cut.before);
            } else {
                value.push_str(&run.split(&cut.before));
            }
        }
        if cut.inside.is_empty() {
            value.push_str(&p.document().input_text()[node.clone()]);
        } else {
            let text = &parsed.text[segment.bytes.clone()];
            if !segment.node.has_tag_name((w, "t")) || text.contains(['\n', '\t']) {
                return Ok(false);
            }
            let prefix = prefix(run.node, w)?;
            let mut from = 0;
            for (at, xml) in &cut.inside {
                let to = at - segment.bytes.start;
                let part = text.get(from..to).ok_or(Error::Unrepresentable)?;
                value.push_str(&content(&prefix, part)?);
                value.push_str(&run.split(xml));
                from = to;
            }
            value.push_str(&content(&prefix, &text[from..])?);
        }
        if !cut.after.is_empty() {
            if run.content(w).next_back() == Some(segment.node) {
                let end = run.node.range().end;
                planned.replace(end..end, cut.after);
            } else {
                value.push_str(&run.split(&cut.after));
            }
        }
        if value != p.document().input_text()[node.clone()] {
            planned.replace(node, value);
        }
    }
    edits.extend(planned);
    Ok(true)
}

/// The note marks of the paragraph in order, when each belongs to the reference at its place.
fn stored<'a, 'i>(p: Node<'a, 'i>, w: &str, old: &[TextReference]) -> Option<Vec<Node<'a, 'i>>> {
    let found: Vec<_> = p
        .descendants()
        .filter(|n| note_kind(*n, w).is_some() && xml::selected(*n))
        .collect();
    let expected = old.iter().filter(is_note);
    let kinds = found.iter().map(|n| note_kind(*n, w));
    kinds
        .eq(expected.map(|r| notes::Kind::from_ref(&r.kind).map(|(kind, _)| kind)))
        .then_some(found)
}

fn remove(p: Node<'_, '_>, w: &str, gone: &[Node<'_, '_>], edits: &mut Edits) -> Result<bool> {
    let mut planned = Edits::default();
    for &mark in gone {
        let Some(run) = Run::of(mark, p, w) else {
            return Ok(false);
        };
        let own = |n: Node<'_, '_>| -> Result<bool> { Ok(n == mark || citation(n, w)?) };
        let mut rest = false;
        for n in run.content(w) {
            rest |= !own(n)?;
        }
        if !rest {
            planned.replace(run.node.range(), String::new());
            continue;
        }
        for n in run.content(w) {
            if n == mark || citation(n, w)? && n.prev_sibling_element() == Some(mark) {
                planned.replace(n.range(), String::new());
            }
        }
    }
    edits.extend(planned);
    Ok(true)
}

/// Whether the change consists of added or of removed notes alone and could be made in place.
pub(super) fn write(
    p: Node<'_, '_>,
    w: &str,
    parsed: &Paragraph<'_, '_>,
    (old, new): (&[TextReference], &[TextReference]),
    bindings: &emit::Bindings<'_>,
    edits: &mut Edits,
) -> Result<bool> {
    // The branches of alternate content have to stay equal.
    if p.ancestors().any(wrapper) {
        return Ok(false);
    }
    let removed = extra(new, old);
    let Some(changed) = removed.clone().or_else(|| extra(old, new)) else {
        return Ok(false);
    };
    let Some(stored) = stored(p, w, old) else {
        return Ok(false);
    };
    let note_places = |list: &[TextReference], skipped: bool| -> Vec<usize> {
        let all = list.iter().enumerate().filter(|(_, r)| is_note(r));
        all.map(|(index, _)| index)
            .filter(|index| !skipped || !changed.contains(index))
            .collect()
    };
    let places = note_places(old, false);
    let (gone, stayed): (Vec<_>, Vec<_>) = stored
        .into_iter()
        .zip(places)
        .partition(|(_, index)| removed.is_some() && changed.contains(index));
    for ((node, _), index) in stayed.iter().zip(note_places(new, removed.is_none())) {
        if bindings.notes.get(&index) != Some(&notes::id(*node, w)?) {
            return Ok(false);
        }
    }
    if removed.is_some() {
        let gone: Vec<_> = gone.into_iter().map(|(node, _)| node).collect();
        return remove(p, w, &gone, edits);
    }
    let declaration = emit::declaration(p, w);
    let mut marks = BTreeMap::<usize, String>::new();
    // A note that follows another one at the same place goes behind its mark.
    let mut behind = BTreeMap::<usize, String>::new();
    let mut stayed = stayed.into_iter().map(|(node, _)| node);
    let mut last = None;
    for (index, reference) in new.iter().enumerate() {
        let at = reference.bytes.start;
        if !changed.contains(&index) {
            if is_note(&reference) {
                last = stayed.next().map(|node| (at, node));
            }
            continue;
        }
        let id = bindings.notes.get(&index).ok_or(Error::Unrepresentable)?;
        let xml = emit::note_mark(&declaration, reference, *id)?;
        let Some((_, mark)) = last.filter(|(place, _)| *place == at) else {
            marks.entry(at).or_default().push_str(&xml);
            continue;
        };
        let Some(run) = Run::of(mark, p, w) else {
            return Ok(false);
        };
        let mut rest = run.content(w).skip_while(|n| *n != mark).skip(1);
        if let Some(next) = rest.next()
            && (!citation(next, w)? || rest.next().is_some())
        {
            return Ok(false);
        }
        let end = run.node.range().end;
        behind.entry(end).or_default().push_str(&xml);
    }
    let mut planned = Edits::default();
    if !marks.is_empty() && !insert(p, w, parsed, marks, &mut planned)? {
        return Ok(false);
    }
    for (end, xml) in behind {
        planned.replace(end..end, xml);
    }
    edits.extend(planned);
    Ok(true)
}
