//! Write tracked changes into the markup of a paragraph. Whatever did not change keeps its bytes.
use std::collections::HashMap;

use eoc_model::{CharacterStyle, ReviewDecision, StyleId, text_change};
use roxmltree::NodeId;

use super::render::{Batch, declaration, format_at};
use super::*;
use crate::word::{content, prefix, runs::Span};

/// Text that takes the properties of one run of the source.
struct Piece<'a, 'i> {
    bytes: Range<usize>,
    run: Node<'a, 'i>,
    format: Format,
    /// The element that holds exactly this text already.
    node: Option<Node<'a, 'i>>,
}

struct Weaver<'a, 'i, 'm, 'b> {
    p: Node<'a, 'i>,
    w: &'static str,
    prefix: String,
    ns: String,
    old: &'m str,
    old_formats: &'m [TextFormat],
    old_revisions: &'m [Revision],
    old_styles: &'m [CharacterStyle],
    text: &'m str,
    formats: &'m [TextFormat],
    revisions: &'m [Revision],
    styles: &'m [CharacterStyle],
    decided: BTreeMap<RevisionId, ReviewDecision>,
    segments: Vec<&'b Segment<'a, 'i>>,
    targets: Vec<Range<usize>>,
    index: HashMap<NodeId, usize>,
    /// The change that each tracked element of the source belongs to.
    bound: HashMap<NodeId, RevisionId>,
    restored: BTreeMap<RevisionId, Range<usize>>,
    used: BTreeSet<RevisionId>,
    batch: &'b mut Batch,
    budget: &'b mut usize,
    out: String,
    cursor: usize,
    near: usize,
    wrapper: Option<(RevisionId, String)>,
    open: Option<(NodeId, String, String)>,
    /// Content of a run that stands before its text, until the run is open.
    waiting: Option<(NodeId, String)>,
}

fn raw<'a>(node: Node<'a, '_>) -> &'a str {
    &node.document().input_text()[node.range()]
}

/// The start tag and the end tag of an element that has content.
fn tags<'a>(node: Node<'a, '_>) -> Result<(&'a str, &'a str)> {
    let source = node.document().input_text();
    let first = node.first_child().ok_or(Error::Unrepresentable)?;
    let last = node.last_child().ok_or(Error::Unrepresentable)?;
    Ok((
        &source[node.range().start..first.range().start],
        &source[last.range().end..node.range().end],
    ))
}

fn inner(xml: &str) -> &str {
    let Some(start) = xml.find('>').filter(|at| !xml[..*at].ends_with('/')) else {
        return "";
    };
    &xml[start + 1..xml.rfind("</").unwrap_or(start + 1)]
}

fn style_at(styles: &[CharacterStyle], at: usize, limit: usize) -> (Option<StyleId>, usize) {
    let index = styles.partition_point(|s| s.bytes.end <= at);
    match styles.get(index) {
        Some(s) if s.bytes.start <= at => (Some(s.style), limit.min(s.bytes.end)),
        Some(s) => (None, limit.min(s.bytes.start)),
        None => (None, limit),
    }
}

fn format_of(formats: &[TextFormat], at: usize) -> Format {
    format_at(formats, at, usize::MAX)
        .0
        .cloned()
        .unwrap_or_default()
}

fn is_range_mark(node: Node<'_, '_>, w: &str) -> bool {
    changes::tracked(node, w) && node.tag_name().name().contains("Range")
}

fn beside<'a, 'i>(mark: Node<'a, 'i>) -> Option<Node<'a, 'i>> {
    if mark.tag_name().name().ends_with("Start") {
        mark.next_sibling_element()
    } else {
        mark.prev_sibling_element()
    }
}

fn hidden(revision: &Revision) -> Option<(&str, &[TextFormat])> {
    match &revision.kind {
        RevisionKind::Deletion { text, formats } | RevisionKind::MoveFrom { text, formats } => {
            Some((text, formats))
        }
        _ => None,
    }
}

/// Assigns the tracked elements to the changes that were read from them, in the same order.
fn bind(
    p: Node<'_, '_>,
    w: &str,
    segments: &[Segment<'_, '_>],
    revisions: &[Revision],
) -> Result<HashMap<NodeId, RevisionId>> {
    let mut bound = HashMap::new();
    let mut next = revisions.iter().peekable();
    for node in p
        .descendants()
        .filter(|n| changes::tracked(*n, w) && !is_range_mark(*n, w))
    {
        let formatting = node.has_tag_name((w, "rPrChange"));
        let bytes = match node.parent_element().and_then(|pr| pr.parent_element()) {
            Some(run) if formatting => span(run, segments),
            _ => span(node, segments),
        };
        if formatting && bytes.is_empty() {
            continue;
        }
        let revision = next.peek().ok_or(Error::Unrepresentable)?;
        if formatting != matches!(revision.kind, RevisionKind::Formatting { .. })
            || bytes.start < revision.bytes.start
            || bytes.end > revision.bytes.end
        {
            return Err(Error::Unrepresentable);
        }
        bound.insert(node.id(), revision.id);
        if bytes.end == revision.bytes.end {
            next.next();
        }
    }
    if next.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    Ok(bound)
}

impl<'a, 'i> Weaver<'a, 'i, '_, '_> {
    fn push(&mut self, xml: &str) -> Result<()> {
        append(&mut self.out, xml, self.budget)
    }

    fn kept(&self, id: RevisionId) -> Option<usize> {
        self.revisions.iter().position(|r| r.id == id)
    }

    fn old_revision(&self, id: RevisionId) -> Result<&Revision> {
        self.old_revisions
            .iter()
            .find(|r| r.id == id)
            .ok_or(Error::Unrepresentable)
    }

    fn close_run(&mut self) -> Result<()> {
        match self.open.take() {
            Some((_, _, tail)) => self.push(&tail),
            None => Ok(()),
        }
    }

    fn close(&mut self) -> Result<()> {
        self.close_run()?;
        match self.wrapper.take() {
            Some((_, tail)) => self.push(&tail),
            None => Ok(()),
        }
    }

    fn source_of(&self, id: RevisionId) -> Option<Node<'a, 'i>> {
        let key = self.bound.iter().find(|(_, bound)| **bound == id)?.0;
        self.p.document().get_node(*key)
    }

    /// Opens the element of an insertion, or leaves the one that is open.
    fn enter(&mut self, id: Option<RevisionId>) -> Result<()> {
        if self.wrapper.as_ref().map(|(open, _)| *open) == id {
            return Ok(());
        }
        self.close()?;
        let Some(id) = id else { return Ok(()) };
        let first = self.used.insert(id);
        let item = &self.revisions[self.kept(id).ok_or(Error::Unrepresentable)?];
        let (head, tail) = match self.source_of(id).filter(|_| first) {
            Some(node) => {
                let (head, tail) = tags(node)?;
                let mark = |mark: Option<Node<'a, 'i>>| {
                    mark.filter(|n| is_range_mark(*n, self.w))
                        .map(raw)
                        .unwrap_or_default()
                };
                if matches!(item.kind, RevisionKind::MoveTo) {
                    (
                        [mark(node.prev_sibling_element()), head].concat(),
                        [tail, mark(node.next_sibling_element())].concat(),
                    )
                } else {
                    (head.to_owned(), tail.to_owned())
                }
            }
            None if !first && matches!(item.kind, RevisionKind::MoveTo) => {
                return Err(Error::Unrepresentable);
            }
            None => self.batch.wrap(item, &self.ns)?,
        };
        self.push(&head)?;
        self.wrapper = Some((id, tail));
        Ok(())
    }

    fn open_run(&mut self, run: Node<'a, 'i>, properties: String) -> Result<()> {
        if self
            .open
            .as_ref()
            .is_none_or(|(id, found, _)| *id != run.id() || *found != properties)
        {
            self.close_run()?;
            let (head, tail) = tags(run)?;
            self.push(head)?;
            self.push(&properties)?;
            self.open = Some((run.id(), properties, tail.to_owned()));
        }
        match self.waiting.take_if(|(id, _)| *id == run.id()) {
            Some((_, xml)) => self.push(&xml),
            None => Ok(()),
        }
    }

    /// The properties of a source run, changed from the format it had to the one that is wanted.
    fn properties(
        &mut self,
        run: Node<'a, 'i>,
        format: &Format,
        target: &Format,
        cover: Option<(&Revision, usize)>,
    ) -> Result<String> {
        let pr = changes::one(run, self.w, "rPr").map_err(|_| Error::Unrepresentable)?;
        let mark = pr.and_then(|pr| {
            pr.children()
                .find(|n| n.has_tag_name((self.w, "rPrChange")))
        });
        let id = mark.and_then(|n| self.bound.get(&n.id())).copied();
        let keep = mark.is_some() && (id.is_none() || id == cover.map(|(r, _)| r.id));
        let rejected = id.is_some_and(|id| self.decided.get(&id) == Some(&ReviewDecision::Reject));
        let prior = mark
            .map(|n| changes::one(n, self.w, "rPr").map_err(|_| Error::Unrepresentable))
            .transpose()?
            .flatten();
        let (base, known) = if rejected {
            let prior = prior.ok_or(Error::Unrepresentable)?;
            let known =
                properties::read_format(prior, self.w).map_err(|_| Error::Unrepresentable)?;
            (Some(prior), known)
        } else {
            (pr, format.clone())
        };
        let build = |target: &Format| -> Result<String> {
            let mut xml = if known == *target {
                base.map(raw).unwrap_or_default().to_owned()
            } else {
                properties::update_format(run, base, self.w, &known, target)?
            };
            if let Some(mark) = mark.filter(|_| !keep && !rejected) {
                xml = xml.replacen(raw(mark), "", 1);
            }
            Ok(xml)
        };
        let mut xml = build(target)?;
        if let Some((revision, at)) = cover
            && Some(revision.id) != id
            && let RevisionKind::Formatting { previous } = &revision.kind
        {
            if keep {
                return Err(Error::Unrepresentable);
            }
            let old = build(&format_of(previous, at - revision.bytes.start))?;
            let prior = self.batch.prior(revision, &self.ns, inner(&old))?;
            let name = &self.prefix;
            xml = format!("<{name}rPr>{}{prior}</{name}rPr>", inner(&xml));
        }
        if inner(&xml).is_empty() && pr.is_none_or(|pr| raw(pr) != xml) {
            xml.clear();
        }
        Ok(xml)
    }

    fn deleted(&self, xml: String) -> String {
        let name = &self.prefix;
        xml.replace(&format!("<{name}t "), &format!("<{name}delText "))
            .replace(&format!("</{name}t>"), &format!("</{name}delText>"))
    }

    fn piece(&mut self, piece: &Piece<'a, 'i>) -> Result<()> {
        if piece.bytes.start != self.cursor {
            return Err(Error::Unrepresentable);
        }
        let mut at = piece.bytes.start;
        while at < piece.bytes.end {
            self.flush(at)?;
            let (target, mut end) = format_at(self.formats, at, piece.bytes.end);
            let target = target.cloned().unwrap_or_default();
            let revisions = self.revisions;
            let index = revisions.partition_point(|r| r.bytes.end <= at);
            let cover = revisions.get(index).filter(|r| r.bytes.start <= at);
            if let Some(next) = revisions.get(index) {
                end = end.min(if cover.is_some() {
                    next.bytes.end
                } else {
                    next.bytes.start
                });
            }
            let mut properties_end = end;
            if let Some(revision) = cover
                && let RevisionKind::Formatting { previous } = &revision.kind
            {
                let start = revision.bytes.start;
                properties_end = start + format_at(previous, at - start, end - start).1;
            }
            end = end.min(properties_end);
            let value = self.text.get(at..end).ok_or(Error::Unrepresentable)?;
            let properties =
                self.properties(piece.run, &piece.format, &target, cover.map(|r| (r, at)))?;
            self.enter(
                cover
                    .filter(|r| !matches!(r.kind, RevisionKind::Formatting { .. }))
                    .map(|r| r.id),
            )?;
            self.open_run(piece.run, properties)?;
            match piece.node.filter(|_| (at..end) == piece.bytes) {
                Some(node) => self.push(raw(node))?,
                None => self.push(&content(&self.prefix, value)?)?,
            }
            at = end;
        }
        self.cursor = at;
        Ok(())
    }

    /// Removed text that stands at this place and has not been written yet.
    fn flush(&mut self, at: usize) -> Result<()> {
        let revisions = self.revisions;
        let first = revisions.partition_point(|r| r.bytes.end < at);
        for revision in revisions[first..]
            .iter()
            .take_while(|r| r.bytes.start <= at)
        {
            let Some((text, formats)) = hidden(revision) else {
                continue;
            };
            if revision.bytes.start != at || !self.used.insert(revision.id) {
                continue;
            }
            self.close()?;
            if let Some(node) = self.source_of(revision.id) {
                let range = if matches!(revision.kind, RevisionKind::MoveFrom { .. }) {
                    let edge = |n: Option<Node<'a, 'i>>| {
                        n.filter(|n| is_range_mark(*n, self.w))
                            .ok_or(Error::Unrepresentable)
                    };
                    edge(node.prev_sibling_element())?.range().start
                        ..edge(node.next_sibling_element())?.range().end
                } else {
                    node.range()
                };
                self.push(&self.p.document().input_text()[range])?;
                continue;
            }
            let (head, tail) = self.batch.wrap(revision, &self.ns)?;
            self.push(&head)?;
            for piece in self.origin(text)? {
                let mut start = piece.bytes.start;
                while start < piece.bytes.end {
                    let (target, end) = format_at(formats, start, piece.bytes.end);
                    let target = target.cloned().unwrap_or_default();
                    let properties = self.properties(piece.run, &piece.format, &target, None)?;
                    self.open_run(piece.run, properties)?;
                    let value = text.get(start..end).ok_or(Error::Unrepresentable)?;
                    let mut xml = content(&self.prefix, value)?;
                    if matches!(revision.kind, RevisionKind::Deletion { .. }) {
                        xml = self.deleted(xml);
                    }
                    self.push(&xml)?;
                    start = end;
                }
            }
            self.close_run()?;
            self.push(&tail)?;
        }
        Ok(())
    }

    /// The source runs of removed text. Text that was typed and removed again follows its neighbour.
    fn origin(&self, text: &str) -> Result<Vec<Piece<'a, 'i>>> {
        let near = *self.segments.get(self.near).ok_or(Error::Unrepresentable)?;
        let target = self.targets[self.near].clone();
        let start = near.bytes.start;
        let changed = text_change(&self.old[near.bytes.clone()], &self.text[target]).0;
        let found = if self.old[start + changed.start..].starts_with(text) {
            Some(start + changed.start)
        } else {
            self.old[start..].find(text).map(|n| start + n)
        };
        let piece = |segment: &Segment<'a, 'i>, bytes| -> Result<Piece<'a, 'i>> {
            Ok(Piece {
                bytes,
                run: segment.node.parent_element().ok_or(Error::InvalidXml)?,
                format: format_of(self.old_formats, segment.bytes.start),
                node: None,
            })
        };
        let Some(found) = found else {
            return Ok(vec![piece(near, 0..text.len())?]);
        };
        let end = found + text.len();
        self.segments
            .iter()
            .filter(|s| s.bytes.start < end && s.bytes.end > found)
            .map(|s| {
                let bytes = s.bytes.start.max(found) - found..s.bytes.end.min(end) - found;
                piece(s, bytes)
            })
            .collect()
    }

    fn segment(&mut self, index: usize) -> Result<()> {
        let segment = self.segments[index];
        let target = self.targets[index].clone();
        let run = segment.node.parent_element().ok_or(Error::InvalidXml)?;
        let same = self.old[segment.bytes.clone()] == self.text[target.clone()];
        self.near = index;
        let style = style_at(self.old_styles, segment.bytes.start, usize::MAX).0;
        let mut at = target.start;
        while at < target.end {
            let (found, end) = style_at(self.styles, at, target.end);
            if found != style {
                return Err(Error::Unrepresentable);
            }
            at = end;
        }
        self.piece(&Piece {
            bytes: target.clone(),
            run,
            format: format_of(self.old_formats, segment.bytes.start),
            node: same.then_some(segment.node),
        })?;
        if same { Ok(()) } else { self.flush(target.end) }
    }

    /// Removed text of the source: still removed, gone for good or back in the paragraph.
    fn removed(&mut self, node: Node<'a, 'i>, id: RevisionId) -> Result<()> {
        if let Some(index) = self.kept(id) {
            if !self.used.contains(&id) {
                if self.revisions[index].bytes.start != self.cursor {
                    return Err(Error::Unrepresentable);
                }
                self.flush(self.cursor)?;
            }
            return Ok(());
        }
        let Some(range) = self.restored.remove(&id) else {
            return Ok(());
        };
        let formats = match hidden(self.old_revision(id)?) {
            Some((_, formats)) => formats.to_vec(),
            None => return Err(Error::Unrepresentable),
        };
        let (w, mut offset) = (self.w, 0);
        for run in node.children().filter(|n| n.has_tag_name((w, "r"))) {
            let text = changes::run_text(run).map_err(|_| Error::Unrepresentable)?;
            let start = range.start + offset;
            self.piece(&Piece {
                bytes: start..start + text.len(),
                run,
                format: format_of(&formats, offset),
                node: None,
            })?;
            offset += text.len();
        }
        if self.cursor != range.end {
            return Err(Error::Unrepresentable);
        }
        Ok(())
    }

    fn run(&mut self, run: Node<'a, 'i>, inside: Option<RevisionId>) -> Result<()> {
        let gone = inside.is_some_and(|id| self.decided.get(&id) == Some(&ReviewDecision::Reject));
        let inside = inside.filter(|id| self.kept(*id).is_some());
        let first = run
            .children()
            .find_map(|n| self.index.get(&n.id()))
            .copied();
        let Some(first) = first else {
            if gone && !run.children().any(|n| comments::mark(n, self.w)) {
                return Ok(());
            }
            self.enter(inside)?;
            self.close_run()?;
            return self.push(raw(run));
        };
        for node in run.children() {
            if let Some(&index) = self.index.get(&node.id()) {
                self.segment(index)?;
            } else if node.has_tag_name((self.w, "rPr")) || gone && !comments::mark(node, self.w) {
                continue;
            } else if self.open.as_ref().is_some_and(|(id, _, _)| *id == run.id()) {
                self.push(raw(node))?;
            } else {
                let waiting = self
                    .waiting
                    .get_or_insert_with(|| (run.id(), String::new()));
                waiting.1.push_str(raw(node));
            }
        }
        if self.waiting.is_none() {
            return Ok(());
        }
        // All text of this run went away, but not what stands beside it.
        let start = self.segments[first].bytes.start;
        let format = format_of(self.old_formats, start);
        let revisions = self.revisions;
        let cover = self.old_revisions.iter().find(|r| {
            r.bytes.contains(&start) && matches!(r.kind, RevisionKind::Formatting { .. })
        });
        let cover = cover.and_then(|old| revisions.iter().find(|r| r.id == old.id));
        let properties =
            self.properties(run, &format, &format, cover.map(|r| (r, r.bytes.start)))?;
        self.enter(inside)?;
        self.open_run(run, properties)
    }

    fn walk(&mut self, parent: Node<'a, 'i>, inside: Option<RevisionId>) -> Result<()> {
        for node in parent.children() {
            if node.has_tag_name((self.w, "r")) {
                self.run(node, inside)?;
                continue;
            }
            if let Some(&id) = self.bound.get(&node.id()) {
                if hidden(self.old_revision(id)?).is_some() {
                    self.removed(node, id)?;
                } else {
                    self.walk(node, Some(id))?;
                }
                continue;
            }
            // The marks of a move are written together with its text.
            if is_range_mark(node, self.w)
                && beside(node).is_some_and(|n| self.bound.contains_key(&n.id()))
            {
                continue;
            }
            if changes::groups_runs(node, self.w) && node.has_children() {
                let (head, tail) = tags(node)?;
                self.close()?;
                self.push(head)?;
                self.walk(node, inside)?;
                self.close()?;
                self.push(tail)?;
                continue;
            }
            self.enter(inside.filter(|id| self.kept(*id).is_some()))?;
            self.close_run()?;
            self.push(raw(node))?;
        }
        Ok(())
    }
}

/// Finds text of rejected deletions at the end of the text before them or at the start of the text after them.
fn restore(
    segments: &[&Segment<'_, '_>],
    targets: &mut [Range<usize>],
    old: &str,
    text: &str,
    gaps: BTreeMap<usize, Vec<(RevisionId, usize, &str)>>,
) -> BTreeMap<RevisionId, Range<usize>> {
    let mut restored = BTreeMap::new();
    for (gap, items) in gaps {
        let all: String = items.iter().map(|(_, _, value)| *value).collect();
        let changed = |i: usize, targets: &[Range<usize>]| {
            old[segments[i].bytes.clone()] != text[targets[i].clone()]
        };
        let found = if gap > 0
            && changed(gap - 1, targets)
            && text[targets[gap - 1].clone()].ends_with(&all)
        {
            let target = &mut targets[gap - 1];
            target.end -= all.len();
            Some(target.end)
        } else if gap < segments.len()
            && changed(gap, targets)
            && text[targets[gap].clone()].starts_with(&all)
        {
            let target = &mut targets[gap];
            target.start += all.len();
            Some(target.start - all.len())
        } else if segments.is_empty() && text.starts_with(&all) {
            Some(0)
        } else {
            None
        };
        let Some(mut at) = found else { continue };
        for (id, _, value) in items {
            restored.insert(id, at..at + value.len());
            at += value.len();
        }
    }
    restored
}

fn targets(
    segments: &[&Segment<'_, '_>],
    spans: Option<&[Span]>,
    length: usize,
) -> Result<Vec<Range<usize>>> {
    match (spans, segments) {
        (Some(spans), _) => {
            if spans.len() != segments.len()
                || spans.iter().zip(segments).any(|(s, n)| s.0 != n.bytes)
            {
                return Err(Error::Unrepresentable);
            }
            Ok(spans.iter().map(|(_, target)| target.clone()).collect())
        }
        (None, []) => Ok(Vec::new()),
        (None, [_]) => Ok(std::iter::once(0..length).collect()),
        _ => Err(Error::Unrepresentable),
    }
}

/// The new content of a paragraph whose tracked changes, text or formats differ from the source.
pub(super) fn paragraph<'a, 'i>(
    p: Node<'a, 'i>,
    w: &'static str,
    parsed: &[Segment<'a, 'i>],
    (before, after): (&Model, &Model),
    id: ObjectId,
    batch: &mut Batch,
    budget: &mut usize,
) -> Result<String> {
    if p.descendants().any(crate::word::wrapper) || p.ancestors().any(crate::word::wrapper) {
        return Err(Error::Unrepresentable);
    }
    let (old, text) = (model_text(before, id)?, model_text(after, id)?);
    let old_revisions = before.revisions(id)?;
    let revisions = after.revisions(id)?;
    let bound = bind(p, w, parsed, old_revisions)?;
    let segments: Vec<_> = parsed.iter().filter(|s| !s.bytes.is_empty()).collect();
    let mut targets = targets(&segments, after.text_edits(id), text.len())?;
    let decided: BTreeMap<_, _> = after.decided_revisions(id)?.iter().copied().collect();
    let mut gaps = BTreeMap::<usize, Vec<_>>::new();
    for (key, change) in &bound {
        if revisions.iter().any(|r| r.id == *change) {
            continue;
        }
        let decision = decided.get(change).ok_or(Error::Unrepresentable)?;
        let revision = old_revisions.iter().find(|r| r.id == *change);
        if *decision == ReviewDecision::Reject
            && let Some((value, _)) = revision.and_then(hidden)
            && let Some(node) = p.document().get_node(*key)
        {
            let at = node.range().start;
            let gap = segments.partition_point(|s| s.node.range().start < at);
            gaps.entry(gap).or_default().push((*change, at, value));
        }
    }
    for items in gaps.values_mut() {
        items.sort_unstable_by_key(|(_, at, _)| *at);
    }
    let restored = restore(&segments, &mut targets, old, text, gaps);
    let index = segments
        .iter()
        .enumerate()
        .map(|(i, s)| (s.node.id(), i))
        .collect();
    let mut weaver = Weaver {
        p,
        w,
        prefix: prefix(p, w)?,
        ns: declaration(p, w),
        old,
        old_formats: before.text_formats(id)?,
        old_revisions,
        old_styles: &before.paragraph_properties(id)?.characters,
        text,
        formats: after.text_formats(id)?,
        revisions,
        styles: &after.paragraph_properties(id)?.characters,
        decided,
        segments,
        targets,
        index,
        bound,
        restored,
        used: BTreeSet::new(),
        batch,
        budget,
        out: String::new(),
        cursor: 0,
        near: 0,
        wrapper: None,
        open: None,
        waiting: None,
    };
    weaver.walk(p, None)?;
    weaver.flush(text.len())?;
    weaver.close()?;
    if weaver.cursor != text.len()
        || revisions
            .iter()
            .any(|r| hidden(r).is_some() && !weaver.used.contains(&r.id))
    {
        return Err(Error::Unrepresentable);
    }
    Ok(weaver.out)
}
