//! Write tracked changes into the markup of a paragraph. Whatever did not change keeps its bytes.
//! The parts that the paragraph has now are written one behind the other. The markup of the source
//! is walked at the same time and gives each part the run that its text came from.
use std::collections::{HashMap, HashSet};

use eoc_model::{CharacterStyle, ReviewDecision, StyleId};
use roxmltree::NodeId;

use super::changes::{Role, Scanned};
use super::render::{Batch, declaration, format_at};
use super::*;
use crate::word::{content, prefix, runs::Span};

/// The insertion that is open in the output.
struct Around<'a, 'i> {
    id: RevisionId,
    /// The element of the source that it was opened from.
    node: Option<Node<'a, 'i>>,
    tail: String,
}

struct Weaver<'a, 'i, 'm, 'b> {
    p: Node<'a, 'i>,
    w: &'static str,
    prefix: String,
    ns: String,
    old: &'m str,
    text: &'m str,
    old_styles: &'m [CharacterStyle],
    styles: &'m [CharacterStyle],
    /// What the paragraph has to hold, and the part that is written next.
    parts: Vec<ReviewPart>,
    next: usize,
    decided: BTreeMap<RevisionId, ReviewDecision>,
    segments: Vec<&'b Segment<'a, 'i>>,
    targets: Vec<Range<usize>>,
    index: HashMap<NodeId, usize>,
    /// The runs of the source with the place of each in its text, removed text included.
    runs: Vec<(Range<usize>, Node<'a, 'i>)>,
    source: String,
    /// How far the source is used up.
    seen: usize,
    /// The change that each tracked element of the source belongs to.
    bound: HashMap<NodeId, RevisionId>,
    /// The elements of insertions and moved text in the order of the source.
    insertions: Vec<(RevisionId, Node<'a, 'i>)>,
    /// Removals that keep their elements, with these elements.
    kept: BTreeMap<RevisionId, Vec<Node<'a, 'i>>>,
    restored: BTreeMap<RevisionId, Range<usize>>,
    used: HashSet<NodeId>,
    batch: &'b mut Batch,
    budget: &'b mut usize,
    out: String,
    cursor: usize,
    around: Option<Around<'a, 'i>>,
    /// The move that is open in the output, with the mark of its end.
    arrived: Option<(RevisionId, String)>,
    /// The marks around moved text that arrived here, if both stand in this paragraph.
    ranges: BTreeMap<RevisionId, (&'a str, &'a str)>,
    /// The changes that the end of the paragraph has to have.
    end: ReviewEnd,
    /// The change of the paragraph's own format that it has to have.
    reformatted: Option<RevisionId>,
    /// Whether the format of its end has to have a change.
    remarked: bool,
    /// The insertion of the source that is walked at the moment.
    inside: Option<Node<'a, 'i>>,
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

fn id_of(mark: &Option<ReviewMark>) -> Option<RevisionId> {
    mark.as_ref().map(|mark| mark.id)
}

/// Assigns the tracked elements to the entries that were read from them.
fn bind(
    p: Node<'_, '_>,
    w: &str,
    scanned: &[Scanned<'_, '_>],
    parts: &[ReviewPart],
    revisions: &[Revision],
) -> Result<HashMap<NodeId, RevisionId>> {
    let mut bound = HashMap::new();
    let (mut index, mut end, mut at) = (0, parts.first().map_or(0, |part| part.text.len()), 0);
    for item in scanned {
        while at >= end {
            index += 1;
            end += parts.get(index).ok_or(Error::Unrepresentable)?.text.len();
        }
        let part = &parts[index];
        let change = part.changed.as_ref().map(|(mark, _)| mark.id);
        for (node, id) in [
            (item.inserted, id_of(&part.inserted)),
            (item.removed, id_of(&part.removed)),
            (item.changed, change),
        ] {
            match (node, id) {
                (Some(node), Some(id)) => {
                    bound.insert(node.id(), id);
                }
                (None, None) => {}
                _ => return Err(Error::Unrepresentable),
            }
        }
        at += item.text.len();
    }
    if at != parts.iter().map(|part| part.text.len()).sum::<usize>() {
        return Err(Error::Unrepresentable);
    }
    for node in p.descendants().filter(|n| changes::tracked(*n, w)) {
        let found = match changes::role(node, p, w).ok_or(Error::Unrepresentable)? {
            Role::Range | Role::Runs | Role::Format(_) => continue,
            Role::Paragraph => revisions
                .iter()
                .find(|r| matches!(r.kind, RevisionKind::Paragraph { .. })),
            Role::End => {
                let inserted = matches!(node.tag_name().name(), "ins" | "moveTo");
                let adds = |kind: &RevisionKind| {
                    matches!(kind, RevisionKind::Insertion | RevisionKind::MoveTo)
                };
                revisions
                    .iter()
                    .find(|r| r.end && adds(&r.kind) == inserted)
            }
            Role::Mark => revisions
                .iter()
                .find(|r| matches!(r.kind, RevisionKind::Formatting { mark: Some(_), .. })),
        };
        bound.insert(node.id(), found.ok_or(Error::Unrepresentable)?.id);
    }
    Ok(bound)
}

/// The marks of each move whose text arrived in this paragraph and nowhere else.
fn ranges<'a>(
    p: Node<'a, '_>,
    w: &str,
    bound: &HashMap<NodeId, RevisionId>,
) -> BTreeMap<RevisionId, (&'a str, &'a str)> {
    let mut found = BTreeMap::new();
    let mut open: Option<(Node<'a, '_>, Option<RevisionId>)> = None;
    for node in p.descendants().filter(|n| changes::tracked(*n, w)) {
        match node.tag_name().name() {
            "moveToRangeStart" => open = Some((node, None)),
            "moveTo" => {
                if let Some((_, id)) = &mut open {
                    *id = id.or_else(|| bound.get(&node.id()).copied());
                }
            }
            "moveToRangeEnd" => {
                if let Some((start, Some(id))) = open.take()
                    && start.attribute((w, "id")) == node.attribute((w, "id"))
                {
                    found.insert(id, (raw(start), raw(node)));
                }
            }
            _ => {}
        }
    }
    found
}

impl<'a, 'i> Weaver<'a, 'i, '_, '_> {
    fn push(&mut self, xml: &str) -> Result<()> {
        append(&mut self.out, xml, self.budget)
    }

    fn close_run(&mut self) -> Result<()> {
        match self.open.take() {
            Some((_, _, tail)) => self.push(&tail),
            None => Ok(()),
        }
    }

    fn close(&mut self) -> Result<()> {
        self.close_run()?;
        match self.around.take() {
            Some(around) => self.push(&around.tail),
            None => Ok(()),
        }
    }

    /// Writes the marks around moved text where it starts and where it ends.
    fn arrive(&mut self, mark: Option<&ReviewMark>) -> Result<()> {
        if self.arrived.as_ref().map(|(id, _)| *id) == mark.map(|mark| mark.id) {
            return Ok(());
        }
        self.close()?;
        if let Some((_, tail)) = self.arrived.take() {
            self.push(&tail)?;
        }
        let Some(mark) = mark else { return Ok(()) };
        let (head, tail) = match self.ranges.get(&mark.id) {
            Some(&(head, tail)) => (head.to_owned(), tail.to_owned()),
            // The marks stand outside and stay where they are.
            None if self.bound.values().any(|id| *id == mark.id) => Default::default(),
            None => self.batch.range(mark, false, &self.ns)?,
        };
        self.push(&head)?;
        self.arrived = Some((mark.id, tail));
        Ok(())
    }

    /// Opens the elements around this text, or leaves those that are open.
    fn enter(&mut self, part: &ReviewPart) -> Result<()> {
        self.arrive(part.arrived())?;
        let Some(mark) = part.inserted.as_ref() else {
            return self.close_around();
        };
        // Text can be written before its insertion is reached. It takes that element already.
        let mut elements = self.insertions.iter().filter(|(id, _)| *id == mark.id);
        let node = self
            .inside
            .filter(|node| self.bound.get(&node.id()) == Some(&mark.id))
            .or_else(|| {
                let unused = elements.find(|(_, node)| !self.used.contains(&node.id()));
                unused.map(|(_, node)| *node)
            });
        if let Some(open) = &self.around
            && open.id == mark.id
            && (self.inside.is_none() || node.is_none() || open.node == node)
        {
            return Ok(());
        }
        self.close()?;
        let first = node.filter(|node| self.used.insert(node.id()));
        let (head, tail) = match first {
            Some(node) => {
                let (head, tail) = tags(node)?;
                (head.to_owned(), tail.to_owned())
            }
            None => self.batch.wrap(mark, false, &self.ns)?,
        };
        self.push(&head)?;
        self.around = Some(Around {
            id: mark.id,
            node,
            tail,
        });
        Ok(())
    }

    fn close_around(&mut self) -> Result<()> {
        if self.around.is_some() {
            self.close()?;
        }
        Ok(())
    }

    /// The insertion that the next text stands in, for markup without text of its own.
    fn enter_inside(&mut self) -> Result<()> {
        let id = self.inside.and_then(|node| self.bound.get(&node.id()));
        let mut parts = self.parts.iter();
        let part = id.and_then(|id| parts.find(|part| id_of(&part.inserted) == Some(*id)));
        if let Some(part) = part.cloned() {
            return self.enter(&part);
        }
        let open = self.arrived.as_ref().map(|(id, _)| *id);
        let mut rest = self.parts[self.next..]
            .iter()
            .filter_map(|part| part.arrived());
        if rest.any(|mark| Some(mark.id) == open) {
            self.close_around()
        } else {
            self.arrive(None)?;
            self.close_around()
        }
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

    /// The change that an earlier format belongs to, and what was decided about it.
    fn fate(&self, mark: Node<'a, 'i>) -> (Option<RevisionId>, Option<ReviewDecision>) {
        let id = self.bound.get(&mark.id()).copied();
        (id, id.and_then(|id| self.decided.get(&id)).copied())
    }

    /// Properties of a run or a paragraph mark after the decision about their change.
    fn settled(&self, pr: Node<'a, 'i>) -> Result<String> {
        let one = |parent: Node<'a, 'i>, tag: &str| {
            changes::one(parent, self.w, tag).map_err(|_| Error::Unrepresentable)
        };
        let Some(change) = one(pr, "rPrChange")? else {
            return Ok(raw(pr).to_owned());
        };
        let text = match self.fate(change).1 {
            Some(ReviewDecision::Accept) => raw(pr).replacen(raw(change), "", 1),
            Some(ReviewDecision::Reject) => {
                raw(one(change, "rPr")?.ok_or(Error::Unrepresentable)?).to_owned()
            }
            None => return Ok(raw(pr).to_owned()),
        };
        Ok(if inner(&text).is_empty() {
            String::new()
        } else {
            text
        })
    }

    /// The elements that say who inserted and who removed the end of the paragraph.
    fn end_elements(&self, mark: Option<Node<'a, 'i>>) -> Vec<Node<'a, 'i>> {
        let children = mark.into_iter().flat_map(|mark| mark.children());
        children
            .filter(|n| changes::tracked(*n, self.w))
            .filter(|n| changes::role(*n, self.p, self.w) == Some(Role::End))
            .collect()
    }

    /// These elements as they have to be now. None when they stay as they are.
    fn end_marks(&mut self, mark: Option<Node<'a, 'i>>) -> Result<Option<String>> {
        let old = self.end_elements(mark);
        let mut xml = String::new();
        let (mut count, mut kept) = (0, 0);
        for (change, tags) in [
            (&self.end.inserted, ["ins", "moveTo"]),
            (&self.end.removed, ["del", "moveFrom"]),
        ] {
            let Some(change) = change else { continue };
            let tag = tags[usize::from(change.moved)];
            count += 1;
            let node = old.iter().find(|n| {
                n.has_tag_name((self.w, tag)) && self.bound.get(&n.id()) == Some(&change.id)
            });
            if let Some(node) = node {
                kept += 1;
                xml.push_str(raw(*node));
            } else {
                xml.push_str(&self.batch.end(change, tag, &self.ns)?);
            }
        }
        Ok((kept != old.len() || kept != count).then_some(xml))
    }

    /// The properties of the paragraph mark after the decisions about them.
    fn mark_properties(&mut self, mark: Option<Node<'a, 'i>>) -> Result<String> {
        let text = mark.map(|mark| self.settled(mark)).transpose()?;
        let mut text = text.unwrap_or_default();
        // Enter at the end takes the change of the end along into the new paragraph.
        let change = mark.map(|mark| changes::one(mark, self.w, "rPrChange"));
        let change = change.transpose().map_err(|_| Error::Unrepresentable)?;
        if let Some(change) = change.flatten()
            && !self.remarked
        {
            text = text.replacen(raw(change), "", 1);
            if inner(&text).is_empty() {
                text.clear();
            }
        }
        let old = self.end_elements(mark);
        let missing = old.iter().any(|node| !text.contains(raw(*node)));
        let marks = match self.end_marks(mark)? {
            Some(marks) => marks,
            // The earlier properties do not name the changes of the end.
            None if missing => old.iter().map(|node| raw(*node)).collect(),
            None => return Ok(text),
        };
        for node in old {
            text = text.replacen(raw(node), "", 1);
        }
        let rest = inner(&text);
        if marks.is_empty() && rest.is_empty() {
            return Ok(String::new());
        }
        let ns = &self.ns;
        Ok(match mark.filter(|mark| mark.has_children()) {
            Some(mark) => {
                let (head, tail) = tags(mark)?;
                [head, &marks, rest, tail].concat()
            }
            None => format!("<w:rPr{ns}>{marks}</w:rPr>"),
        })
    }

    /// The properties of the paragraph after the decisions about them.
    fn paragraph_properties(&mut self, pr: Node<'a, 'i>) -> Result<String> {
        let w = self.w;
        let child = |parent: Node<'a, 'i>, tag: &str| {
            changes::one(parent, w, tag).map_err(|_| Error::Unrepresentable)
        };
        let mark = child(pr, "rPr")?;
        let text = self.mark_properties(mark)?;
        let change = child(pr, "pPrChange")?;
        let decision = change.and_then(|n| self.fate(n).1);
        let xml = if let Some(change) = change
            && decision == Some(ReviewDecision::Reject)
        {
            // The earlier properties leave out the mark and the section, which did not change.
            let (head, tail) = tags(pr)?;
            let section = child(pr, "sectPr")?.map(raw).unwrap_or_default();
            let earlier = child(change, "pPr")?.ok_or(Error::Unrepresentable)?;
            [head, inner(raw(earlier)), &text, section, tail].concat()
        } else {
            let mut edits = Edits::default();
            match mark {
                Some(mark) if raw(mark) != text => edits.replace(mark.range(), text),
                None if !text.is_empty() => match child(pr, "sectPr")?.or(change) {
                    Some(next) => edits.replace(next.range().start..next.range().start, text),
                    None => edits.append(pr, text)?,
                },
                _ => {}
            }
            // Another author can have changed the format again. That entry is written later.
            let gone = |change: &Node<'a, 'i>| {
                decision.is_some() || self.bound.get(&change.id()).copied() != self.reformatted
            };
            if let Some(change) = change.filter(gone) {
                edits.replace(change.range(), String::new());
            }
            edits.apply_node(pr)?
        };
        Ok(if inner(&xml).is_empty() && xml != raw(pr) {
            String::new()
        } else {
            xml
        })
    }

    fn run_properties(&self, run: Node<'a, 'i>) -> Result<Option<Node<'a, 'i>>> {
        changes::one(run, self.w, "rPr").map_err(|_| Error::Unrepresentable)
    }

    /// The properties of a source run for text that has this format and this change of format.
    fn properties(
        &mut self,
        run: Node<'a, 'i>,
        target: &Format,
        change: Option<(&ReviewMark, &Format)>,
    ) -> Result<String> {
        let pr = self.run_properties(run)?;
        let mark = match pr {
            Some(pr) => {
                changes::one(pr, self.w, "rPrChange").map_err(|_| Error::Unrepresentable)?
            }
            None => None,
        };
        let (id, decision) = mark.map(|n| self.fate(n)).unwrap_or_default();
        let keep = mark.is_some() && id.is_some() && id == change.map(|(mark, _)| mark.id);
        let rejected = decision == Some(ReviewDecision::Reject);
        let base = match mark.filter(|_| rejected) {
            Some(mark) => Some(
                changes::one(mark, self.w, "rPr")
                    .map_err(|_| Error::Unrepresentable)?
                    .ok_or(Error::Unrepresentable)?,
            ),
            None => pr,
        };
        let known = match base {
            Some(pr) => properties::read_format(pr, self.w).map_err(|_| Error::Unrepresentable)?,
            None => Format::default(),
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
        if let Some((mark, previous)) = change
            && !keep
        {
            let old = build(previous)?;
            let prior = self.batch.prior(mark, &self.ns, inner(&old))?;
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

    /// Divides the next part so that its first text has one format, now and before.
    fn even(&mut self, limit: usize) -> Result<ReviewPart> {
        let part = self
            .parts
            .get_mut(self.next)
            .ok_or(Error::Unrepresentable)?;
        let mut len = format_at(&part.formats, 0, part.text.len().min(limit)).1;
        if let Some((_, previous)) = &part.changed {
            len = format_at(previous, 0, len).1;
        }
        if len == 0 {
            return Err(Error::Unrepresentable);
        }
        if len < part.text.len() {
            let rest = part.split(len);
            self.parts.insert(self.next + 1, rest);
        }
        self.next += 1;
        Ok(self.parts[self.next - 1].clone())
    }

    /// Writes text of one part with the properties of a source run.
    fn text(
        &mut self,
        run: Node<'a, 'i>,
        part: &ReviewPart,
        node: Option<Node<'a, 'i>>,
    ) -> Result<()> {
        let first =
            |formats: &[TextFormat]| format_at(formats, 0, 1).0.cloned().unwrap_or_default();
        let previous = part.changed.as_ref().map(|(mark, old)| (mark, first(old)));
        let change = previous.as_ref().map(|(mark, format)| (*mark, format));
        let properties = self.properties(run, &first(&part.formats), change)?;
        self.open_run(run, properties)?;
        if let Some(node) = node {
            return self.push(raw(node));
        }
        let mut xml = content(&self.prefix, &part.text)?;
        if part.removed.is_some() {
            xml = self.deleted(xml);
        }
        self.push(&xml)
    }

    /// Writes `bytes` of the final text from one run. `node` holds exactly this text already.
    fn piece(
        &mut self,
        bytes: &Range<usize>,
        run: Node<'a, 'i>,
        node: Option<Node<'a, 'i>>,
    ) -> Result<()> {
        if bytes.start != self.cursor {
            return Err(Error::Unrepresentable);
        }
        while self.cursor < bytes.end {
            self.removed(true)?;
            let part = self.even(bytes.end - self.cursor)?;
            self.enter(&part)?;
            let node = node.filter(|_| part.text.len() == bytes.len());
            self.text(run, &part, node)?;
            self.cursor += part.text.len();
            if self.source[self.seen..].starts_with(&part.text) {
                self.seen += part.text.len();
            }
        }
        Ok(())
    }

    /// Writes the removed text that stands before the next kept text. Removals that keep their
    /// elements wait for them unless `all` is set.
    fn removed(&mut self, all: bool) -> Result<()> {
        while let Some(part) = self.parts.get(self.next)
            && let Some(id) = id_of(&part.removed)
        {
            match self.kept.contains_key(&id) {
                true if all => self.keep_removal(id)?,
                true => break,
                false => self.write_removal(id)?,
            }
        }
        Ok(())
    }

    /// A removal whose elements stay as they are, apart from decided changes of format.
    fn keep_removal(&mut self, id: RevisionId) -> Result<()> {
        for node in self.kept.get(&id).cloned().unwrap_or_default() {
            let runs = node.children().filter(|n| n.has_tag_name((self.w, "r")));
            let texts = runs.map(|run| changes::run_text(run).map_err(|_| Error::Unrepresentable));
            let mut len = texts.collect::<Result<String>>()?.len();
            let part = self.parts.get(self.next).ok_or(Error::Unrepresentable)?;
            let first = part.clone();
            self.seen += len;
            while len > 0 {
                let part = self.parts.get(self.next).ok_or(Error::Unrepresentable)?;
                len = len
                    .checked_sub(part.text.len())
                    .ok_or(Error::Unrepresentable)?;
                self.next += 1;
            }
            self.close_run()?;
            self.enter(&first)?;
            let edge = |n: Option<Node<'a, 'i>>, end: &str| {
                let name = ["moveFromRange", end].concat();
                n.filter(|n| n.has_tag_name((self.w, name.as_str())))
            };
            let mut range = node.range();
            if node.has_tag_name((self.w, "moveFrom")) {
                if let Some(mark) = edge(node.prev_sibling_element(), "Start") {
                    range.start = mark.range().start;
                }
                if let Some(mark) = edge(node.next_sibling_element(), "End") {
                    range.end = mark.range().end;
                }
            }
            let xml = self.removed_markup(node, range)?;
            self.push(&xml)?;
        }
        Ok(())
    }

    /// New elements for removed text. It can lie partly in insertions.
    fn write_removal(&mut self, id: RevisionId) -> Result<()> {
        let mut open: Option<(Option<RevisionId>, String)> = None;
        while let Some(part) = self.parts.get(self.next)
            && id_of(&part.removed) == Some(id)
        {
            let (run, len) = self.origin()?;
            let part = self.even(len)?;
            let mark = part.removed.as_ref().ok_or(Error::Unrepresentable)?;
            if mark.moved {
                return Err(Error::Unrepresentable);
            }
            let inserted = id_of(&part.inserted);
            if open.as_ref().is_none_or(|(known, _)| *known != inserted) {
                self.close_run()?;
                if let Some((_, tail)) = open.take() {
                    self.push(&tail)?;
                }
                self.enter(&part)?;
                let (head, tail) = self.batch.wrap(mark, true, &self.ns)?;
                self.push(&head)?;
                open = Some((inserted, tail));
            }
            self.text(run, &part, None)?;
        }
        self.close_run()?;
        match open {
            Some((_, tail)) => self.push(&tail),
            None => Ok(()),
        }
    }

    /// The source run of the next removed text, and how much of the text comes from it.
    /// Text that was typed and removed again follows its neighbour.
    fn origin(&mut self) -> Result<(Node<'a, 'i>, usize)> {
        // The whole removal is looked up, because a few letters alone could be found too early.
        let id = id_of(&self.parts[self.next].removed);
        let rest: String = self.parts[self.next..]
            .iter()
            .take_while(|part| id_of(&part.removed) == id)
            .map(|part| part.text.as_str())
            .collect();
        let ahead = &self.source[self.seen..];
        let own = self.parts[self.next].text.as_str();
        let found = ahead.find(&rest).or_else(|| ahead.find(own));
        let at = self.seen + found.unwrap_or(0);
        let index = self.runs.partition_point(|(bytes, _)| bytes.end <= at);
        let near = self.runs.get(index).or(self.runs.last());
        let (bytes, run) = near.ok_or(Error::Unrepresentable)?;
        let (bytes, run) = (bytes.clone(), *run);
        if found.is_none() {
            return Ok((run, own.len()));
        }
        let len = own.len().min(bytes.end - at);
        self.seen = at + len;
        Ok((run, len))
    }

    /// Text that stays removed, with the decided changes of its format.
    fn removed_markup(&self, node: Node<'a, 'i>, range: Range<usize>) -> Result<String> {
        let mut edits = Edits::default();
        for run in node.children().filter(|n| n.has_tag_name((self.w, "r"))) {
            let pr = changes::one(run, self.w, "rPr").map_err(|_| Error::Unrepresentable)?;
            if let Some(pr) = pr {
                let text = self.settled(pr)?;
                if text != raw(pr) {
                    edits.replace(pr.range(), text);
                }
            }
        }
        let source = self.p.document().input_text();
        let own = node.range();
        let xml = edits.apply_node(node)?;
        Ok([
            &source[range.start..own.start],
            &xml,
            &source[own.end..range.end],
        ]
        .concat())
    }

    fn segment(&mut self, index: usize) -> Result<()> {
        let segment = self.segments[index];
        let target = self.targets[index].clone();
        let run = segment.node.parent_element().ok_or(Error::InvalidXml)?;
        let same = self.old[segment.bytes.clone()] == self.text[target.clone()];
        let style = style_at(self.old_styles, segment.bytes.start, usize::MAX).0;
        let mut at = target.start;
        while at < target.end {
            let (found, end) = style_at(self.styles, at, target.end);
            if found != style {
                return Err(Error::Unrepresentable);
            }
            at = end;
        }
        self.piece(&target, run, same.then_some(segment.node))?;
        if same { Ok(()) } else { self.removed(false) }
    }

    /// An element with removed text: still removed, gone for good or back in the paragraph.
    fn removal(&mut self, node: Node<'a, 'i>, id: RevisionId) -> Result<()> {
        if self.parts[self.next..]
            .iter()
            .any(|part| id_of(&part.removed) == Some(id))
        {
            return self.removed(true);
        }
        // Text that was inserted and removed again goes away with a rejected insertion.
        let around = self.inside.and_then(|node| self.bound.get(&node.id()));
        if around.is_some_and(|id| self.decided.get(id) == Some(&ReviewDecision::Reject)) {
            return Ok(());
        }
        let Some(range) = self.restored.get(&id).cloned() else {
            return Ok(());
        };
        let (w, mut start) = (self.w, range.start);
        for run in node.children().filter(|n| n.has_tag_name((w, "r"))) {
            let text = changes::run_text(run).map_err(|_| Error::Unrepresentable)?;
            self.piece(&(start..start + text.len()), run, None)?;
            start += text.len();
        }
        // One removal can have several elements.
        self.restored.insert(id, start..range.end);
        Ok(())
    }

    /// The marks of comments that stood in a removal, which is written anew or gone.
    fn marks(&mut self, node: Node<'a, 'i>) -> Result<()> {
        for child in node.children().filter(Node::is_element) {
            let reference = child.has_tag_name((self.w, "r"))
                && child.children().any(|n| comments::mark(n, self.w));
            if reference || comments::mark(child, self.w) {
                self.enter_inside()?;
                self.close_run()?;
                self.push(raw(child))?;
            }
        }
        Ok(())
    }

    fn run(&mut self, run: Node<'a, 'i>) -> Result<()> {
        let id = self.inside.and_then(|node| self.bound.get(&node.id()));
        let gone = id.is_some_and(|id| self.decided.get(id) == Some(&ReviewDecision::Reject));
        if !run.children().any(|n| self.index.contains_key(&n.id())) {
            if gone && !run.children().any(|n| comments::mark(n, self.w)) {
                return Ok(());
            }
            self.enter_inside()?;
            self.close_run()?;
            return self.push(raw(run));
        }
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
        let properties = match self.run_properties(run)? {
            Some(pr) => self.settled(pr)?,
            None => String::new(),
        };
        self.enter_inside()?;
        self.open_run(run, properties)
    }

    fn walk(&mut self, parent: Node<'a, 'i>) -> Result<()> {
        for node in parent.children() {
            if node.has_tag_name((self.w, "r")) {
                self.run(node)?;
                continue;
            }
            if node.has_tag_name((self.w, "pPr")) && parent == self.p {
                let xml = self.paragraph_properties(node)?;
                self.push(&xml)?;
                continue;
            }
            if let Some(&id) = self.bound.get(&node.id()) {
                if node.has_tag_name((self.w, "del")) || node.has_tag_name((self.w, "moveFrom")) {
                    let whole = self.kept.contains_key(&id);
                    self.removal(node, id)?;
                    if !whole {
                        self.marks(node)?;
                    }
                } else {
                    let outer = self.inside.replace(node);
                    self.walk(node)?;
                    self.inside = outer;
                }
                continue;
            }
            // The marks of a move are written together with its text.
            let tag = node.tag_name().name();
            if is_range_mark(node, self.w) {
                let written = if tag.starts_with("moveTo") {
                    self.ranges
                        .values()
                        .any(|(start, end)| [*start, *end].contains(&raw(node)))
                } else {
                    beside(node).is_some_and(|n| self.bound.contains_key(&n.id()))
                };
                if written {
                    continue;
                }
            }
            if changes::groups_runs(node, self.w) && node.has_children() {
                let (head, tail) = tags(node)?;
                self.close()?;
                self.push(head)?;
                self.walk(node)?;
                self.close()?;
                self.push(tail)?;
                continue;
            }
            self.enter_inside()?;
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
            let range = restored.entry(id).or_insert(at..at);
            at += value.len();
            range.end = at;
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

/// Removals that are the same as in the source, apart from decisions about other changes on them.
fn unchanged(
    before: &[ReviewPart],
    after: &[ReviewPart],
    decided: &BTreeMap<RevisionId, ReviewDecision>,
    elements: BTreeMap<RevisionId, Vec<Node<'_, '_>>>,
) -> BTreeSet<RevisionId> {
    let moved = |parts: &[ReviewPart], id| {
        let mut marks = parts.iter().filter_map(|part| part.removed.as_ref());
        marks.any(|mark| mark.id == id && mark.moved)
    };
    let of = |parts: &[ReviewPart], id| -> (String, Vec<TextFormat>, BTreeSet<RevisionId>) {
        let (mut text, mut formats) = (String::new(), Vec::new());
        let mut changes = BTreeSet::new();
        for part in parts.iter().filter(|p| id_of(&p.removed) == Some(id)) {
            let at = text.len();
            formats.extend(part.formats.iter().map(|run| TextFormat {
                bytes: at + run.bytes.start..at + run.bytes.end,
                format: run.format.clone(),
            }));
            changes.extend(part.changed.iter().map(|(mark, _)| mark.id));
            text.push_str(&part.text);
        }
        (text, formats, changes)
    };
    elements
        .into_keys()
        .filter(|&id| {
            let (old, new) = (of(before, id), of(after, id));
            let gone = old.2.difference(&new.2).all(|id| decided.contains_key(id));
            let settled = old.2.iter().any(|id| decided.contains_key(id));
            moved(before, id) == moved(after, id)
                && old.0 == new.0
                && new.2.is_subset(&old.2)
                && gone
                && (old.1 == new.1 || settled)
        })
        .collect()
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
    let unsupported = |error| match error {
        Error::Unsupported => Error::Unrepresentable,
        other => other,
    };
    let scanned = changes::scan(p, w, parsed, old, budget).map_err(unsupported)?;
    let earlier = review_parts(old, before.text_formats(id)?, before.revisions(id)?);
    let parts = review_parts(text, after.text_formats(id)?, after.revisions(id)?);
    let bound = bind(p, w, &scanned, &earlier, before.revisions(id)?)?;
    let decided: BTreeMap<_, _> = after.decided_revisions(id)?.iter().copied().collect();
    let segments: Vec<_> = parsed.iter().filter(|s| !s.bytes.is_empty()).collect();
    let mut targets = targets(&segments, after.text_edits(id), text.len())?;
    let (mut source, mut runs) = (String::new(), Vec::new());
    let mut elements = BTreeMap::<RevisionId, Vec<Node<'a, 'i>>>::new();
    let mut insertions: Vec<(RevisionId, Node<'a, 'i>)> = Vec::new();
    // Text of rejected removals, by the text before which it stood.
    let mut gaps = BTreeMap::<usize, Vec<(RevisionId, usize, &str)>>::new();
    for item in &scanned {
        let start = source.len();
        source.push_str(&item.text);
        runs.push((start..source.len(), item.run));
        if let Some(node) = item.inserted {
            let id = *bound.get(&node.id()).ok_or(Error::Unrepresentable)?;
            if insertions.last() != Some(&(id, node)) {
                insertions.push((id, node));
            }
        }
        let Some(node) = item.removed else { continue };
        let change = *bound.get(&node.id()).ok_or(Error::Unrepresentable)?;
        let nodes = elements.entry(change).or_default();
        if nodes.last() != Some(&node) {
            nodes.push(node);
        }
        let kept = parts
            .iter()
            .any(|part| id_of(&part.removed) == Some(change));
        if !kept && decided.get(&change) == Some(&ReviewDecision::Reject) {
            let rejected = item.inserted.and_then(|node| bound.get(&node.id()));
            if rejected.is_some_and(|id| decided.get(id) == Some(&ReviewDecision::Reject)) {
                continue;
            }
            let at = item.run.range().start;
            let gap = segments.partition_point(|s| s.node.range().start < at);
            gaps.entry(gap)
                .or_default()
                .push((change, at, item.text.as_str()));
        }
    }
    let restored = restore(&segments, &mut targets, old, text, gaps);
    let kept = unchanged(&earlier, &parts, &decided, elements.clone());
    elements.retain(|id, _| kept.contains(id));
    let ranges = ranges(p, w, &bound);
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
        text,
        old_styles: &before.paragraph_properties(id)?.characters,
        styles: &after.paragraph_properties(id)?.characters,
        parts,
        next: 0,
        decided,
        segments,
        targets,
        index,
        runs,
        source,
        seen: 0,
        bound,
        insertions,
        kept: elements,
        restored,
        used: HashSet::new(),
        batch,
        budget,
        out: String::new(),
        cursor: 0,
        around: None,
        arrived: None,
        ranges,
        end: review_end(after.revisions(id)?),
        reformatted: after
            .revisions(id)?
            .iter()
            .find(|r| matches!(r.kind, RevisionKind::Paragraph { .. }))
            .map(|r| r.id),
        remarked: after
            .revisions(id)?
            .iter()
            .any(|r| matches!(r.kind, RevisionKind::Formatting { mark: Some(_), .. })),
        inside: None,
        open: None,
        waiting: None,
    };
    if !p.children().any(|n| n.has_tag_name((w, "pPr")))
        && let Some(marks) = weaver.end_marks(None)?
    {
        let ns = weaver.ns.clone();
        weaver.push(&format!("<w:pPr{ns}><w:rPr>{marks}</w:rPr></w:pPr>"))?;
    }
    weaver.walk(p)?;
    // Without text that stayed, new text follows the removed one and looks like it.
    if weaver.segments.is_empty()
        && weaver.cursor < text.len()
        && let Some(run) = weaver.runs.last().map(|(_, run)| *run)
    {
        weaver.piece(&(weaver.cursor..text.len()), run, None)?;
    }
    weaver.removed(true)?;
    weaver.close()?;
    weaver.arrive(None)?;
    if weaver.cursor != text.len() || weaver.next != weaver.parts.len() {
        return Err(Error::Unrepresentable);
    }
    Ok(weaver.out)
}
