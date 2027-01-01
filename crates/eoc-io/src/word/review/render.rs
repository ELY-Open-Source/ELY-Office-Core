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

    /// The elements around the runs of a change. A change of format has none.
    pub(super) fn wrap(&mut self, item: &Revision, ns: &str) -> Result<(String, String)> {
        let tag = match item.kind {
            RevisionKind::Insertion => "ins",
            RevisionKind::Deletion { .. } => "del",
            RevisionKind::MoveFrom { .. } => "moveFrom",
            RevisionKind::MoveTo => "moveTo",
            RevisionKind::Formatting { .. } => return Ok(Default::default()),
            RevisionKind::Paragraph { .. } => return Err(Error::Unrepresentable),
        };
        let data = attributes(item)?;
        let mut head = String::new();
        let mut tail = format!("</w:{tag}>");
        if matches!(tag, "moveFrom" | "moveTo") {
            if item.created_unix_ms.is_none() {
                return Err(Error::Unrepresentable);
            }
            let name = self.move_name(item.id)?;
            let key = self.ids.allocate()?;
            head = format!(r#"<w:{tag}RangeStart{ns} w:id="{key}" w:name="{name}"{data}/>"#);
            tail.push_str(&format!(r#"<w:{tag}RangeEnd{ns} w:id="{key}"/>"#));
        }
        let id = self.ids.allocate()?;
        head.push_str(&format!(r#"<w:{tag}{ns} w:id="{id}"{data}>"#));
        Ok((head, tail))
    }

    /// The mark of a changed format, with the properties that the run had before.
    pub(super) fn prior(&mut self, item: &Revision, ns: &str, inner: &str) -> Result<String> {
        let data = attributes(item)?;
        let id = self.ids.allocate()?;
        Ok(format!(
            r#"<w:rPrChange{ns} w:id="{id}"{data}><w:rPr>{inner}</w:rPr></w:rPrChange>"#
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
    open: Vec<i64>,
    close: Vec<i64>,
    revisions: Vec<&'a Revision>,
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
}

fn attributes(revision: &Revision) -> Result<String> {
    let author = attr(&revision.author)?;
    let mut data = format!(r#" w:author="{author}""#);
    if let Some(time) = revision.created_unix_ms {
        let date = crate::timestamp::format(time)?;
        data.push_str(&format!(r#" w:date="{date}""#));
    }
    Ok(data)
}

/// Where a change of format lies in final text or in the text that one change removed.
pub(super) struct Cover<'a> {
    bytes: Range<usize>,
    change: &'a Revision,
    previous: &'a [TextFormat],
}

pub(super) fn covers(revisions: &[Revision], holder: Option<RevisionId>) -> Vec<Cover<'_>> {
    let mut found = Vec::new();
    for change in revisions {
        let RevisionKind::Formatting {
            previous, removed, ..
        } = &change.kind
        else {
            continue;
        };
        if let Some(holder) = holder {
            let parts = removed.iter().filter(|part| part.revision == holder);
            found.extend(parts.map(|part| Cover {
                bytes: part.bytes.clone(),
                change,
                previous: &part.previous,
            }));
        } else if !change.bytes.is_empty() {
            found.push(Cover {
                bytes: change.bytes.clone(),
                change,
                previous,
            });
        }
    }
    found.sort_by_key(|cover| cover.bytes.start);
    found
}

/// The change of format at this byte with the format from before, and how far both reach.
pub(super) fn cover_at<'a>(
    covers: &[Cover<'a>],
    at: usize,
    limit: usize,
) -> (Option<(&'a Revision, Format)>, usize) {
    let index = covers.partition_point(|cover| cover.bytes.end <= at);
    match covers.get(index) {
        Some(cover) if cover.bytes.start <= at => {
            let start = cover.bytes.start;
            let limit = limit.min(cover.bytes.end) - start;
            let (format, end) = format_at(cover.previous, at - start, limit);
            let format = format.cloned().unwrap_or_default();
            (Some((cover.change, format)), start + end)
        }
        Some(cover) => (None, limit.min(cover.bytes.start)),
        None => (None, limit),
    }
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

    fn runs(
        &mut self,
        text: &str,
        bytes: Range<usize>,
        formats: &[TextFormat],
        covers: &[Cover<'_>],
        revision: Option<&Revision>,
    ) -> Result<()> {
        let mut cursor = bytes.start;
        while cursor < bytes.end {
            let (current, end) = format_at(formats, cursor, bytes.end);
            let (cover, end) = cover_at(covers, cursor, end);
            let mut properties = self.format(current)?;
            if let Some((change, old)) = cover {
                let prior = self.format(Some(&old))?;
                properties.push_str(&self.batch.prior(change, "", &prior)?);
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
            let value = text.get(cursor..end).ok_or(Error::Unrepresentable)?;
            let mut contents = crate::word::content("w:", value)?;
            if revision.is_some_and(|r| matches!(r.kind, RevisionKind::Deletion { .. })) {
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

    fn begin(&mut self, item: &Revision) -> Result<String> {
        let (head, tail) = self.batch.wrap(item, &self.ns)?;
        self.push(&head)?;
        Ok(tail)
    }

    fn body(&mut self, model: &Model, id: ObjectId, anchors: &[comments::Anchor]) -> Result<()> {
        let text = model_text(model, id)?;
        let formats = model.text_formats(id)?;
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
                .push(mark.key);
            cuts.entry(mark.bytes.end).or_default().close.push(mark.key);
        }
        let revisions = model.revisions(id)?;
        let over = covers(revisions, None);
        for item in revisions {
            match &item.kind {
                // The format of the paragraph and of its mark stands outside the runs.
                RevisionKind::Paragraph { .. } | RevisionKind::Formatting { mark: Some(_), .. } => {
                    return Err(Error::Unrepresentable);
                }
                RevisionKind::Formatting { .. } => continue,
                _ => {}
            }
            cuts.entry(item.bytes.start)
                .or_default()
                .revisions
                .push(item);
            cuts.entry(item.bytes.end).or_default();
        }
        let mut cursor = 0;
        let mut active: Option<(&Revision, String)> = None;
        for (at, edge) in cuts {
            if at < cursor || at > text.len() {
                return Err(Error::Unrepresentable);
            }
            self.runs(
                text,
                cursor..at,
                formats,
                &over,
                active.as_ref().map(|(item, _)| *item),
            )?;
            if let Some((_, tail)) = active.take_if(|(item, _)| item.bytes.end == at) {
                self.push(&tail)?;
            }
            cursor = at;
            for key in edge.close.into_iter().rev() {
                self.push(&format!(r#"<w:commentRangeEnd{} w:id="{key}"/><w:r{}><w:commentReference w:id="{key}"/></w:r>"#,self.ns,self.ns))?;
            }
            if active.is_some() && !edge.marks.is_empty() {
                return Err(Error::Unrepresentable);
            }
            for (_, xml) in edge.marks {
                self.push(xml)?;
            }
            for key in edge.open {
                self.push(&format!(
                    r#"<w:commentRangeStart{} w:id="{key}"/>"#,
                    self.ns
                ))?;
            }
            for item in edge.revisions {
                if active.is_some() {
                    return Err(Error::Unrepresentable);
                }
                let tail = self.begin(item)?;
                match &item.kind {
                    RevisionKind::Deletion { text, formats }
                    | RevisionKind::MoveFrom { text, formats } => {
                        let over = covers(revisions, Some(item.id));
                        self.runs(text, 0..text.len(), formats, &over, Some(item))?;
                        self.push(&tail)?;
                    }
                    _ => active = Some((item, tail)),
                }
            }
        }
        self.runs(text, cursor..text.len(), formats, &over, None)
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
    };
    if let Some(pr) = p
        .first_element_child()
        .filter(|n| n.has_tag_name((w, "pPr")))
    {
        writer.push(&p.document().input_text()[pr.range()])?;
    }
    writer.body(model, id, anchors)?;
    Ok(writer.out)
}
