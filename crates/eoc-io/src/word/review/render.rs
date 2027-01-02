use eoc_model::ReferenceKind;

use super::*;

#[derive(Default)]
pub(super) struct Batch {
    ids: Ids,
    names: BTreeMap<RevisionId, String>,
    reserved: BTreeSet<String>,
    next: usize,
}

impl Batch {
    pub(super) fn new(book: &Opc<'_>, root: Node<'_, '_>) -> Result<Self> {
        let mut batch = Self::default();
        let w = book.class.word();
        batch.ids.reserve(root, w);
        for n in root.descendants().filter(|n| {
            n.has_tag_name((w, "moveFromRangeStart")) || n.has_tag_name((w, "moveToRangeStart"))
        }) {
            if let Some(name) = n.attribute((w, "name")).filter(|s| !s.trim().is_empty()) {
                batch.reserved.insert(name.to_owned());
                batch
                    .names
                    .insert(book.move_revision(name)?, name.to_owned());
            }
        }
        Ok(batch)
    }

    /// The elements around runs that this change inserted, removed or moved.
    pub(super) fn wrap(
        &mut self,
        mark: &ReviewMark,
        removed: bool,
        ns: &str,
    ) -> Result<(String, String)> {
        let tag = match (mark.moved, removed) {
            (false, false) => "ins",
            (false, true) => "del",
            (true, true) => "moveFrom",
            (true, false) => "moveTo",
        };
        let data = attributes(mark)?;
        let id = self.ids.allocate()?;
        let head = format!(r#"<w:{tag}{ns} w:id="{id}"{data}>"#);
        Ok((head, format!("</w:{tag}>")))
    }

    /// The marks around all text of a move at one of its places.
    pub(super) fn range(
        &mut self,
        mark: &ReviewMark,
        removed: bool,
        ns: &str,
    ) -> Result<(String, String)> {
        if mark.time.is_none() {
            return Err(Error::Unrepresentable);
        }
        let tag = if removed { "moveFrom" } else { "moveTo" };
        let data = attributes(mark)?;
        let name = self.move_name(mark.id)?;
        let key = self.ids.allocate()?;
        Ok((
            format!(r#"<w:{tag}RangeStart{ns} w:id="{key}" w:name="{name}"{data}/>"#),
            format!(r#"<w:{tag}RangeEnd{ns} w:id="{key}"/>"#),
        ))
    }

    /// The mark of a paragraph end that was inserted or removed.
    pub(super) fn end(&mut self, mark: &ReviewMark, tag: &str, ns: &str) -> Result<String> {
        if mark.moved {
            return Err(Error::Unrepresentable);
        }
        let data = attributes(mark)?;
        let id = self.ids.allocate()?;
        Ok(format!(r#"<w:{tag}{ns} w:id="{id}"{data}/>"#))
    }

    /// The mark of a changed format, with the properties that the run had before.
    pub(super) fn prior(&mut self, mark: &ReviewMark, ns: &str, inner: &str) -> Result<String> {
        let data = attributes(mark)?;
        let id = self.ids.allocate()?;
        Ok(format!(
            r#"<w:rPrChange{ns} w:id="{id}"{data}><w:rPr>{inner}</w:rPr></w:rPrChange>"#
        ))
    }

    /// The mark of a changed paragraph format, with the properties that the paragraph had before.
    pub(super) fn earlier(&mut self, mark: &ReviewMark, ns: &str, inner: &str) -> Result<String> {
        let data = attributes(mark)?;
        let id = self.ids.allocate()?;
        Ok(format!(
            r#"<w:pPrChange{ns} w:id="{id}"{data}><w:pPr>{inner}</w:pPr></w:pPrChange>"#
        ))
    }

    fn move_name(&mut self, id: RevisionId) -> Result<String> {
        if let Some(name) = self.names.get(&id) {
            return attr(name);
        }
        loop {
            self.next = self.next.checked_add(1).ok_or(Error::Limit)?;
            let name = format!("EOC{}", self.next);
            if self.reserved.insert(name.clone()) {
                self.names.insert(id, name.clone());
                return Ok(name);
            }
        }
    }
}

/// The namespace declaration that generated elements with the prefix w need below this paragraph.
pub(super) fn declaration(p: Node<'_, '_>, w: &str) -> String {
    if p.lookup_namespace_uri(Some("w")) == Some(w) {
        String::new()
    } else {
        format!(r#" xmlns:w="{w}""#)
    }
}

#[derive(Default)]
struct Edge<'a> {
    /// Bookmark edges and note references with their source position.
    marks: Vec<(usize, &'a str)>,
    open: Vec<Vec<i64>>,
    close: Vec<Vec<i64>>,
}

fn retain_marks<'a>(
    p: Node<'a, '_>,
    w: &str,
    refs: &[eoc_model::TextReference],
    cuts: &mut BTreeMap<usize, Edge<'a>>,
) -> Result<()> {
    let source = p.document().input_text();
    let mut starts = BTreeMap::new();
    let mut pairs = BTreeMap::new();
    let mut notes = Vec::new();
    for node in p.children().filter(Node::is_element) {
        if node.has_tag_name((w, "bookmarkStart")) {
            let key = number(node, w)?;
            let name = node.attribute((w, "name")).ok_or(Error::Unrepresentable)?;
            if starts.insert(key, (name, node.range())).is_some() {
                return Err(Error::Unrepresentable);
            }
        } else if node.has_tag_name((w, "bookmarkEnd")) {
            let key = number(node, w)?;
            let (name, start) = starts.remove(&key).ok_or(Error::Unrepresentable)?;
            if pairs.insert(name, (start, node.range())).is_some() {
                return Err(Error::Unrepresentable);
            }
        } else if note_run(node, w).map_err(|_| Error::Unrepresentable)? {
            notes.push(node.range());
        }
    }
    if !starts.is_empty() || pairs.len() + notes.len() != refs.len() {
        return Err(Error::Unrepresentable);
    }
    let mut notes = notes.into_iter();
    let mut keep = |at, range: Range<usize>| {
        let marks = &mut cuts.entry(at).or_default().marks;
        marks.push((range.start, &source[range]));
        marks.sort_unstable();
    };
    for reference in refs {
        match &reference.kind {
            ReferenceKind::Bookmark(name) => {
                let (start, end) = pairs.remove(name.as_str()).ok_or(Error::Unrepresentable)?;
                keep(reference.bytes.start, start);
                keep(reference.bytes.end, end);
            }
            ReferenceKind::Footnote(_) | ReferenceKind::Endnote(_)
                if reference.bytes.is_empty() =>
            {
                keep(
                    reference.bytes.start,
                    notes.next().ok_or(Error::Unrepresentable)?,
                );
            }
            _ => return Err(Error::Unrepresentable),
        }
    }
    Ok(())
}

struct Writer<'a, 'i, 'b> {
    p: Node<'a, 'i>,
    w: &'static str,
    ns: String,
    batch: &'b mut Batch,
    budget: &'b mut usize,
    out: String,
    /// The insertion that is open, with its end tag.
    around: Option<(RevisionId, String)>,
    /// The move that is open, with the mark of its end.
    arrived: Option<(RevisionId, String)>,
}

fn attributes(mark: &ReviewMark) -> Result<String> {
    let author = attr(&mark.author)?;
    let mut data = format!(r#" w:author="{author}""#);
    if let Some(time) = mark.time {
        let date = crate::timestamp::format(time)?;
        data.push_str(&format!(r#" w:date="{date}""#));
    }
    Ok(data)
}

pub(super) fn format_at(
    formats: &[TextFormat],
    at: usize,
    limit: usize,
) -> (Option<&Format>, usize) {
    let index = formats.partition_point(|r| r.bytes.end <= at);
    match formats.get(index) {
        Some(run) if run.bytes.start <= at => (Some(&run.format), limit.min(run.bytes.end)),
        Some(run) => (None, limit.min(run.bytes.start)),
        None => (None, limit),
    }
}

impl Writer<'_, '_, '_> {
    fn push(&mut self, xml: &str) -> Result<()> {
        append(&mut self.out, xml, self.budget)
    }

    fn format(&self, value: Option<&Format>) -> Result<String> {
        value
            .map(|f| properties::render_format(self.p, self.w, f))
            .transpose()
            .map(Option::unwrap_or_default)
    }

    /// Runs for one part. All its text has the same changes.
    fn runs(&mut self, part: &ReviewPart) -> Result<()> {
        let mut cursor = 0;
        while cursor < part.text.len() {
            let (current, mut end) = format_at(&part.formats, cursor, part.text.len());
            let mut properties = self.format(current)?;
            if let Some((mark, previous)) = &part.changed {
                let (old, stop) = format_at(previous, cursor, end);
                end = stop;
                let prior = self.format(old)?;
                properties.push_str(&self.batch.prior(mark, "", &prior)?);
            }
            if end <= cursor {
                return Err(Error::Unrepresentable);
            }
            self.push(&format!("<w:r{}>", self.ns))?;
            if !properties.is_empty() {
                self.push("<w:rPr>")?;
                self.push(&properties)?;
                self.push("</w:rPr>")?;
            }
            let value = part.text.get(cursor..end).ok_or(Error::Unrepresentable)?;
            let mut contents = crate::word::content("w:", value)?;
            if part.removed.as_ref().is_some_and(|mark| !mark.moved) {
                contents = contents
                    .replace("<w:t ", "<w:delText ")
                    .replace("</w:t>", "</w:delText>");
            }
            self.push(&contents)?;
            self.push("</w:r>")?;
            cursor = end;
        }
        Ok(())
    }

    /// Opens the element of an insertion, or leaves the one that is open.
    fn enter(&mut self, part: Option<&ReviewPart>) -> Result<()> {
        let arrived = part.and_then(ReviewPart::arrived);
        let moves = self.arrived.as_ref().map(|(id, _)| *id) != arrived.map(|mark| mark.id);
        let mark = part.and_then(|part| part.inserted.as_ref());
        if !moves && self.around.as_ref().map(|(id, _)| *id) == mark.map(|mark| mark.id) {
            return Ok(());
        }
        self.step_out()?;
        if moves {
            if let Some((_, tail)) = self.arrived.take() {
                self.push(&tail)?;
            }
            if let Some(mark) = arrived {
                let (head, tail) = self.batch.range(mark, false, &self.ns)?;
                self.push(&head)?;
                self.arrived = Some((mark.id, tail));
            }
        }
        if let Some(mark) = mark {
            let (head, tail) = self.batch.wrap(mark, false, &self.ns)?;
            self.push(&head)?;
            self.around = Some((mark.id, tail));
        }
        Ok(())
    }

    fn step_out(&mut self) -> Result<()> {
        match self.around.take() {
            Some((_, tail)) => self.push(&tail),
            None => Ok(()),
        }
    }

    fn edge(&mut self, edge: Edge<'_>) -> Result<()> {
        for keys in edge.close.into_iter().rev() {
            self.push(&place::end(&self.ns.clone(), &keys))?;
        }
        if !edge.marks.is_empty() {
            self.step_out()?;
        }
        for (_, xml) in edge.marks {
            self.push(xml)?;
        }
        for keys in edge.open {
            self.push(&place::start(&self.ns.clone(), &keys))?;
        }
        Ok(())
    }

    /// The properties of the paragraph with the changes of its end and of its mark.
    fn properties(&mut self, revisions: &[Revision]) -> Result<()> {
        let (p, w) = (self.p, self.w);
        let text = p.document().input_text();
        let pr = child(p, w, "pPr")?;
        let end = review_end(revisions);
        let mut marks = String::new();
        for (change, tag) in [(&end.inserted, "ins"), (&end.removed, "del")] {
            if let Some(change) = change {
                marks.push_str(&self.batch.end(change, tag, "")?);
            }
        }
        let mut prior = String::new();
        for revision in revisions {
            if let RevisionKind::Formatting {
                mark: Some(format), ..
            } = &revision.kind
            {
                let inner = self.format(Some(format))?;
                let mark = ReviewMark::of(revision);
                prior = self.batch.prior(&mark, "", &inner)?;
            }
        }
        if marks.is_empty() && prior.is_empty() {
            return match pr {
                Some(pr) => self.push(&text[pr.range()]),
                None => Ok(()),
            };
        }
        let ns = self.ns.clone();
        let mark = pr.map(|pr| child(pr, w, "rPr")).transpose()?.flatten();
        let inner: String = mark
            .into_iter()
            .flat_map(|mark| mark.children())
            .map(|n| &text[n.range()])
            .collect();
        let mark_xml = format!("<w:rPr{ns}>{marks}{inner}{prior}</w:rPr>");
        let Some(pr) = pr else {
            return self.push(&format!("<w:pPr{ns}>{mark_xml}</w:pPr>"));
        };
        let mut edits = Edits::default();
        match (mark, child(pr, w, "sectPr")?) {
            (Some(mark), _) => edits.replace(mark.range(), mark_xml),
            (None, Some(next)) => {
                let at = next.range().start;
                edits.replace(at..at, mark_xml);
            }
            (None, None) => edits.append(pr, mark_xml)?,
        }
        let xml = edits.apply_node(pr)?;
        self.push(&xml)
    }

    fn body(&mut self, model: &Model, id: ObjectId, anchors: &[comments::Anchor]) -> Result<()> {
        let text = model_text(model, id)?;
        let mut cuts = BTreeMap::<usize, Edge<'_>>::new();
        retain_marks(
            self.p,
            self.w,
            &model.paragraph_properties(id)?.references,
            &mut cuts,
        )?;
        for mark in anchors {
            cuts.entry(mark.bytes.start)
                .or_default()
                .open
                .push(mark.keys());
            cuts.entry(mark.bytes.end)
                .or_default()
                .close
                .push(mark.keys());
        }
        let revisions = model.revisions(id)?;
        let mut at = 0;
        for mut part in review_parts(text, model.text_formats(id)?, revisions) {
            loop {
                if let Some(edge) = cuts.remove(&at) {
                    self.edge(edge)?;
                }
                if let Some(mark) = &part.removed {
                    self.enter(Some(&part))?;
                    let (mut head, mut tail) = self.batch.wrap(mark, true, &self.ns)?;
                    if mark.moved {
                        let (first, last) = self.batch.range(mark, true, &self.ns)?;
                        head.insert_str(0, &first);
                        tail.push_str(&last);
                    }
                    self.push(&head)?;
                    self.runs(&part)?;
                    self.push(&tail)?;
                    break;
                }
                let next = cuts.keys().next().copied().unwrap_or(text.len());
                if next < at {
                    return Err(Error::Unrepresentable);
                }
                let len = part.text.len().min(next - at);
                let rest = part.split(len);
                let front = std::mem::replace(&mut part, rest);
                self.enter(Some(&front))?;
                self.runs(&front)?;
                at += len;
                if part.text.is_empty() {
                    break;
                }
            }
        }
        if let Some(edge) = cuts.remove(&at) {
            self.edge(edge)?;
        }
        self.enter(None)?;
        if cuts.is_empty() {
            Ok(())
        } else {
            Err(Error::Unrepresentable)
        }
    }
}

pub(super) fn paragraph(
    p: Node<'_, '_>,
    w: &'static str,
    model: &Model,
    id: ObjectId,
    anchors: &[comments::Anchor],
    batch: &mut Batch,
    budget: &mut usize,
) -> Result<String> {
    changes::ordinary(p, w).map_err(|_| Error::Unrepresentable)?;
    let props = model.paragraph_properties(id)?;
    if !props.controls.is_empty() || !props.characters.is_empty() {
        return Err(Error::Unrepresentable);
    }
    let ns = declaration(p, w);
    let mut writer = Writer {
        p,
        w,
        ns,
        batch,
        budget,
        out: String::new(),
        around: None,
        arrived: None,
    };
    writer.properties(model.revisions(id)?)?;
    writer.body(model, id, anchors)?;
    Ok(writer.out)
}
