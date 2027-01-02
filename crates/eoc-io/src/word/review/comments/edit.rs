use super::*;

#[derive(Default)]
struct Changes {
    edits: Edits,
    added: String,
}

impl Changes {
    fn save(
        self,
        book: &Opc<'_>,
        out: &mut Parts,
        original: Option<Part<'_>>,
        extended: bool,
    ) -> Result<()> {
        let Self { mut edits, added } = self;
        if let Some(part) = original {
            if !added.is_empty() {
                edits.append(part.doc.root_element(), added)?;
            }
            let text = edits.apply(part.doc.input_text())?;
            if text != part.doc.input_text() {
                out.set(&part.path, text)?;
            }
        } else if !added.is_empty() {
            let (kind, tag, prefix, ns) = if extended {
                ("commentsExtended", "commentsEx", "w15", W15)
            } else {
                ("comments", "comments", "w", book.class.word())
            };
            let xml = format!(r#"<{prefix}:{tag} xmlns:{prefix}="{ns}">{added}</{prefix}:{tag}>"#);
            crate::opc::attach_word_xml(book, out, kind, xml)?;
        }
        Ok(())
    }
}

fn insert_attribute(n: Node<'_, '_>, value: String, edits: &mut Edits) -> Result<()> {
    let raw = &n.document().input_text()[n.range()];
    let at = n.range().start
        + raw
            .find([' ', '\t', '\n', '\r', '/', '>'])
            .ok_or(Error::InvalidXml)?;
    edits.replace(at..at, value);
    Ok(())
}

fn declaration(n: Node<'_, '_>, prefix: &str, ns: &str) -> Result<String> {
    match n.lookup_namespace_uri(Some(prefix)) {
        Some(uri) if uri == ns => Ok(String::new()),
        Some(_) => Err(Error::Unrepresentable),
        None => Ok(format!(r#" xmlns:{prefix}="{ns}""#)),
    }
}

fn add_identifier(p: Node<'_, '_>, value: u32, edits: &mut Edits) -> Result<()> {
    let w14 = declaration(p, "w14", W14)?;
    let mc = declaration(p, "mc", MC)?;
    let ignorable = if let Some(mark) = p.attribute_node((MC, "Ignorable")) {
        if !mark.value().split_ascii_whitespace().any(|s| s == "w14") {
            edits.replace(mark.range_value(), format!("{} w14", attr(mark.value())?));
        }
        String::new()
    } else {
        format!(r#"{mc} mc:Ignorable="w14""#)
    };
    insert_attribute(
        p,
        format!(r#"{w14}{ignorable} w14:paraId="{value:08X}""#),
        edits,
    )
}

fn group(model: &Model) -> Result<BTreeMap<ObjectId, Vec<CommentId>>> {
    let mut ids = BTreeMap::<_, Vec<_>>::new();
    for (id, comment) in model.comments() {
        let CommentTarget::Text { paragraph, .. } = comment.target else {
            return Err(Error::Unrepresentable);
        };
        ids.entry(paragraph).or_default().push(id);
    }
    Ok(ids)
}

pub(in crate::word::review) struct Writer<'a> {
    w: &'static str,
    catalog: Catalog<'a>,
    ids: Ids,
    next: u32,
    main: Changes,
    extra: Changes,
    prior: BTreeMap<ObjectId, Vec<CommentId>>,
    target: BTreeMap<ObjectId, Vec<CommentId>>,
    touched: BTreeSet<ObjectId>,
    /// Whether comments went together with their paragraphs, and those that were taken out already.
    lost: bool,
    deleted: BTreeSet<i64>,
}

/// The comments and answers that the text refers to.
fn references(root: Node<'_, '_>, w: &str) -> Result<BTreeSet<i64>> {
    let all = root.descendants();
    all.filter(|n| n.has_tag_name((w, "commentReference")))
        .map(|n| number(n, w))
        .collect()
}

impl<'a> Writer<'a> {
    pub(in crate::word::review) fn new(
        book: &Opc<'a>,
        root: Node<'_, '_>,
        before: &Model,
        after: &Model,
    ) -> Result<Self> {
        let prior = group(before)?;
        let target = group(after)?;
        let mut touched = BTreeSet::new();
        let mut lost = false;
        for (&p, items) in &prior {
            if after.object(p).is_err() {
                lost = true;
                continue;
            }
            // Insertions at a selection's end extend the left run but stay outside the comment.
            if target.get(&p) != Some(items)
                || before.object(p)? != after.object(p)?
                || before.text_edits(p) != after.text_edits(p)
                || items
                    .iter()
                    .any(|&id| before.comment_spot(id) != after.comment_spot(id))
            {
                touched.insert(p);
                continue;
            }
            for &id in items {
                if before.comment(id)? != after.comment(id)?
                    || before.comment_thread(id)? != after.comment_thread(id)?
                {
                    touched.insert(p);
                    break;
                }
            }
        }
        touched.extend(target.keys().filter(|p| !prior.contains_key(p)).copied());
        let mut catalog = Catalog::default();
        let mut ids = Ids::default();
        let w = book.class.word();
        if !touched.is_empty() || lost {
            catalog = Catalog::open(book)?;
            ids.reserve(root, w);
            ids.used.extend(catalog.notes.keys().copied());
        }
        Ok(Self {
            w,
            catalog,
            ids,
            next: 0,
            main: Changes::default(),
            extra: Changes::default(),
            prior,
            target,
            touched,
            lost,
            deleted: BTreeSet::new(),
        })
    }

    pub(in crate::word::review) fn lost(&self) -> bool {
        self.lost
    }

    /// Takes out the comments whose references went with their paragraphs.
    pub(in crate::word::review) fn drop_lost(
        &mut self,
        before: Node<'_, '_>,
        after: Node<'_, '_>,
    ) -> Result<()> {
        let gone = &references(before, self.w)? - &references(after, self.w)?;
        for key in gone {
            if self.catalog.replies.contains_key(&key) && !self.deleted.contains(&key) {
                self.delete(key)?;
            }
        }
        Ok(())
    }

    /// Takes away the comments whose references went with their text.
    pub(in crate::word::review) fn drop_gone(
        book: &Opc<'a>,
        root: Node<'_, '_>,
        model: &Model,
        out: &mut Parts,
    ) -> Result<()> {
        let text = out.text(book.main)?.to_owned();
        let after = xml::parse(&text)?;
        let w = book.class.word();
        if references(root, w)? == references(after.root_element(), w)? {
            return Ok(());
        }
        let mut writer = Self::new(book, root, model, model)?;
        writer.catalog = Catalog::open(book)?;
        writer.drop_lost(root, after.root_element())?;
        writer.save(book, out)
    }

    pub(in crate::word::review) fn touched(&self) -> &BTreeSet<ObjectId> {
        &self.touched
    }

    /// The marks that the file has, with those of answers at their comments.
    pub(in crate::word::review) fn group(&self, found: Vec<Anchor>) -> Result<Vec<Anchor>> {
        self.catalog
            .group(found)
            .map_err(|_| Error::Unrepresentable)
    }

    fn allocate_para(&mut self) -> Result<u32> {
        loop {
            self.next = self
                .next
                .checked_add(1)
                .filter(|v| *v < 0x8000_0000)
                .ok_or(Error::Limit)?;
            if self.catalog.paras.insert(self.next) {
                return Ok(self.next);
            }
        }
    }

    fn create(
        &mut self,
        author: &str,
        date: i64,
        text: &str,
        budget: &mut usize,
    ) -> Result<(i64, u32)> {
        let id = self.ids.allocate()?;
        let para = self.allocate_para()?;
        let w = self.w;
        let author = attr(author)?;
        let date = crate::timestamp::format(date)?;
        let out = &mut self.main.added;
        append(
            out,
            &format!(
                r#"<w:comment xmlns:w="{w}" xmlns:w14="{W14}" xmlns:mc="{MC}" mc:Ignorable="w14" w:id="{id}" w:author="{author}" w:date="{date}">"#
            ),
            budget,
        )?;
        let mut lines = text.split('\n').peekable();
        let mut first = true;
        while let Some(line) = lines.next() {
            if lines.peek().is_none() {
                append(out, &format!(r#"<w:p w14:paraId="{para:08X}">"#), budget)?;
            } else {
                append(out, "<w:p>", budget)?;
            }
            if first {
                append(out, "<w:r><w:annotationRef/></w:r>", budget)?;
                first = false;
            }
            if !line.is_empty() {
                let run = crate::word::content("w:", line)?;
                append(out, &format!("<w:r>{run}</w:r>"), budget)?;
            }
            append(out, "</w:p>", budget)?;
        }
        append(out, "</w:comment>", budget)?;
        Ok((id, para))
    }

    fn extra(
        &mut self,
        para: u32,
        parent: Option<u32>,
        resolved: bool,
        budget: &mut usize,
    ) -> Result<()> {
        let parent = parent
            .map(|id| format!(r#" w15:paraIdParent="{id:08X}""#))
            .unwrap_or_default();
        let done = u8::from(resolved);
        append(
            &mut self.extra.added,
            &format!(
                r#"<w15:commentEx xmlns:w15="{W15}" w15:paraId="{para:08X}"{parent} w15:done="{done}"/>"#
            ),
            budget,
        )
    }

    fn thread(
        &mut self,
        key: i64,
        new_root: Option<u32>,
        old: &CommentThread,
        new: &CommentThread,
        budget: &mut usize,
    ) -> Result<Vec<i64>> {
        let mut answers = self.catalog.replies.get(&key).cloned().unwrap_or_default();
        if old == new {
            return Ok(answers);
        }
        if !new.replies.starts_with(&old.replies) {
            return Err(Error::Unrepresentable);
        }
        let root = if let Some(id) = new_root {
            self.extra(id, None, new.resolved, budget)?;
            id
        } else {
            let original = self.catalog.notes.get(&key).ok_or(Error::Unrepresentable)?;
            let (node, extra, para) = (original.node, original.extra, original.para);
            let para = if let Some(id) = para {
                id
            } else {
                let id = self.allocate_para()?;
                let comment = self
                    .catalog
                    .main
                    .as_ref()
                    .ok_or(Error::Unrepresentable)?
                    .node(node)?;
                let last = comment
                    .last_element_child()
                    .filter(|n| n.has_tag_name((self.w, "p")))
                    .ok_or(Error::Unrepresentable)?;
                add_identifier(last, id, &mut self.main.edits)?;
                id
            };
            if let Some(ex) = extra {
                if new.resolved != old.resolved {
                    let node = self
                        .catalog
                        .extensions
                        .as_ref()
                        .ok_or(Error::Unrepresentable)?
                        .node(ex)?;
                    let value = u8::from(new.resolved).to_string();
                    if let Some(done) = node.attribute_node((W15, "done")) {
                        self.extra.edits.replace(done.range_value(), value);
                    } else {
                        let ns = declaration(node, "w15", W15)?;
                        insert_attribute(
                            node,
                            format!(r#"{ns} w15:done="{value}""#),
                            &mut self.extra.edits,
                        )?;
                    }
                }
            } else {
                self.extra(para, None, new.resolved, budget)?;
            }
            para
        };
        let mut ids = Vec::new();
        if new_root.is_none() {
            for id in self
                .catalog
                .replies
                .get(&key)
                .ok_or(Error::Unrepresentable)?
            {
                ids.push(
                    self.catalog
                        .notes
                        .get(id)
                        .and_then(|n| n.para)
                        .ok_or(Error::Unrepresentable)?,
                );
            }
        }
        if ids.len() != old.replies.len() {
            return Err(Error::Unrepresentable);
        }
        for reply in &new.replies[old.replies.len()..] {
            let parent = if let Some(i) = reply.parent {
                *ids.get(i).ok_or(Error::Unrepresentable)?
            } else {
                root
            };
            let (key, id) =
                self.create(&reply.author, reply.created_unix_ms, &reply.text, budget)?;
            self.extra(id, Some(parent), false, budget)?;
            ids.push(id);
            answers.push(key);
        }
        Ok(answers)
    }

    /// Takes a comment and its answers out of the lists, whatever else Word keeps with them.
    fn delete(&mut self, key: i64) -> Result<()> {
        let main = self.catalog.main.as_ref().ok_or(Error::Unrepresentable)?;
        let replies = self
            .catalog
            .replies
            .get(&key)
            .ok_or(Error::Unrepresentable)?;
        for id in std::iter::once(&key).chain(replies) {
            let item = self.catalog.notes.get(id).ok_or(Error::Unrepresentable)?;
            let node = main.node(item.node)?;
            self.deleted.insert(*id);
            self.main.edits.replace(node.range(), String::new());
            if let Some(extra) = item.extra {
                let ex = self
                    .catalog
                    .extensions
                    .as_ref()
                    .ok_or(Error::Unrepresentable)?
                    .node(extra)?;
                self.extra.edits.replace(ex.range(), String::new());
            }
        }
        Ok(())
    }

    pub(in crate::word::review) fn apply(
        &mut self,
        before: &Model,
        after: &Model,
        id: ObjectId,
        found: &[Anchor],
        budget: &mut usize,
    ) -> Result<Vec<Anchor>> {
        if !self.touched.remove(&id) {
            return Ok(found.to_vec());
        }
        let old = self.prior.remove(&id).unwrap_or_default();
        if old.len() != found.len() {
            return Err(Error::Unrepresentable);
        }
        let mut keys = BTreeMap::new();
        for (cid, anchor) in old.into_iter().zip(found) {
            let previous = before.comment(cid)?;
            match after.comment(cid) {
                Ok(current) => {
                    if previous.author != current.author
                        || previous.created_unix_ms != current.created_unix_ms
                        || previous.text != current.text
                    {
                        return Err(Error::Unrepresentable);
                    }
                    let answers = self.thread(
                        anchor.key,
                        None,
                        before.comment_thread(cid)?,
                        after.comment_thread(cid)?,
                        budget,
                    )?;
                    keys.insert(cid, (anchor.key, answers));
                }
                Err(ModelError::MissingComment(_)) => self.delete(anchor.key)?,
                Err(e) => return Err(e.into()),
            }
        }
        let mut next = Vec::new();
        for cid in self.target.remove(&id).unwrap_or_default() {
            let comment = after.comment(cid)?;
            let CommentTarget::Text { bytes, .. } = &comment.target else {
                return Err(Error::Unrepresentable);
            };
            let (key, answers) = if let Some(known) = keys.remove(&cid) {
                known
            } else {
                let (key, para) = self.create(
                    &comment.author,
                    comment.created_unix_ms,
                    &comment.text,
                    budget,
                )?;
                let answers = self.thread(
                    key,
                    Some(para),
                    &CommentThread::default(),
                    after.comment_thread(cid)?,
                    budget,
                )?;
                (key, answers)
            };
            next.push(Anchor {
                key,
                bytes: bytes.clone(),
                spot: after.comment_spot(cid),
                answers,
            });
        }
        let hidden = |anchor: &Anchor| anchor.spot.map_or(usize::MAX, |spot| spot.hidden[0]);
        next.sort_by_key(|anchor| (anchor.bytes.start, hidden(anchor)));
        Ok(next)
    }

    pub(in crate::word::review) fn save(self, book: &Opc<'_>, out: &mut Parts) -> Result<()> {
        if !self.touched.is_empty() {
            return Err(Error::Unrepresentable);
        }
        self.main.save(book, out, self.catalog.main, false)?;
        self.extra.save(book, out, self.catalog.extensions, true)
    }
}
