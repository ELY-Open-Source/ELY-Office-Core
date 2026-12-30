use super::*;

pub(super) const MIME: &str =
    "application/vnd.openxmlformats-officedocument.presentationml.comments+xml";
const AUTHORS: &str =
    "application/vnd.openxmlformats-officedocument.presentationml.commentAuthors+xml";
const P15: &str = "http://schemas.microsoft.com/office/powerpoint/2012/main";
const THREAD: &str = "{C676402C-5697-4E1C-873F-D02D1690AC5C}";

type Key = (u32, u32);

#[derive(Default)]
pub(super) struct Authors {
    ready: bool,
    reserved: bool,
    path: Option<String>,
    names: BTreeMap<u32, String>,
    by_name: BTreeMap<String, u32>,
    last: BTreeMap<u32, u32>,
    changed: BTreeSet<u32>,
}

impl Authors {
    fn load(&mut self, book: &Opc<'_>) -> Result<()> {
        if self.ready {
            return Ok(());
        }
        let mut next = Self::default();
        if let Some(path) = book.single_related(book.main, "commentAuthors")? {
            parts::typed(book, &path, AUTHORS)?;
            let p = book.class.presentation();
            let doc = parse(book.xml(&path)?)?;
            let root = doc.root_element();
            ensure(root.has_tag_name((p, "cmAuthorLst")))?;
            for node in children(root).filter(|n| n.has_tag_name((p, "cmAuthor"))) {
                let id = number(get(node, "id")?)?;
                let name = get(node, "name")?.to_owned();
                let last = number(get(node, "lastIdx")?)?;
                ensure(next.names.insert(id, name.clone()).is_none())?;
                next.last.insert(id, last);
                next.by_name.entry(name).or_insert(id);
            }
            next.path = Some(path);
        }
        next.ready = true;
        *self = next;
        Ok(())
    }

    fn reserve(&mut self, book: &Opc<'_>) -> Result<()> {
        self.load(book)?;
        if self.reserved {
            return Ok(());
        }
        let p = book.class.presentation();
        for (owner, links) in &book.links {
            for edge in links.values().filter(|e| e.matches(book.class, "comments")) {
                let part = edge.internal(owner, book.parts)?;
                let doc = parse(book.xml(&part)?)?;
                for node in children(doc.root_element()).filter(|n| n.has_tag_name((p, "cm"))) {
                    let (id, idx) = key(node)?;
                    let last = self.last.get_mut(&id).ok_or(Error::Unrepresentable)?;
                    *last = (*last).max(idx);
                }
            }
        }
        self.reserved = true;
        Ok(())
    }

    fn next(&mut self, book: &Opc<'_>, name: &str, original: Option<u32>) -> Result<Key> {
        self.reserve(book)?;
        let id = if let Some(id) = original {
            ensure(self.names.get(&id).is_some_and(|s| s == name))?;
            id
        } else if let Some(&id) = self.by_name.get(name) {
            id
        } else {
            let id = self
                .names
                .last_key_value()
                .map_or(Ok(0), |(&n, _)| n.checked_add(1).ok_or(Error::Limit))?;
            self.names.insert(id, name.into());
            self.by_name.insert(name.into(), id);
            self.last.insert(id, 0);
            id
        };
        let last = self.last.get_mut(&id).ok_or(Error::Unrepresentable)?;
        *last = last.checked_add(1).ok_or(Error::Limit)?;
        self.changed.insert(id);
        Ok((id, *last))
    }

    pub(super) fn finish(mut self, book: &Opc<'_>, out: &mut Parts) -> Result<()> {
        if self.changed.is_empty() {
            return Ok(());
        }
        let p = book.class.presentation();
        let empty = format!(r#"<p:cmAuthorLst xmlns:p="{p}"/>"#);
        let content = if let Some(path) = &self.path {
            book.xml(path)?
        } else {
            &empty
        };
        let doc = parse(content)?;
        let root = doc.root_element();
        let mut edits = Edits::default();
        for node in children(root).filter(|n| n.has_tag_name((p, "cmAuthor"))) {
            let id = number(get(node, "id")?)?;
            if self.changed.remove(&id) {
                set_attribute(node, "lastIdx", &self.last[&id].to_string(), &mut edits)?;
            }
        }
        let mut added = String::new();
        for id in self.changed {
            let name = attribute(&self.names[&id])?;
            let last = self.last[&id];
            let color = id % 8;
            added.push_str(&format!(r#"<p:cmAuthor xmlns:p="{p}" id="{id}" name="{name}" initials="" lastIdx="{last}" clrIdx="{color}"/>"#));
        }
        if !added.is_empty() {
            edits.append(root, added)?;
        }
        let updated = edits.apply(content)?;
        if let Some(path) = self.path {
            out.set(&path, updated)
        } else {
            parts::add(book, out, book.main, "commentAuthors", AUTHORS, updated)?;
            Ok(())
        }
    }
}

fn key(node: Node<'_, '_>) -> Result<Key> {
    let k = (number(get(node, "authorId")?)?, number(get(node, "idx")?)?);
    ensure(k.1 != 0)?;
    Ok(k)
}

fn extension<'a, 'i>(node: Node<'a, 'i>, p: &str, uri: &str) -> Result<Option<Node<'a, 'i>>> {
    let Some(list) = child(node, p, "extLst")? else {
        return Ok(None);
    };
    let mut ext = children(list).filter(|n| {
        n.has_tag_name((p, "ext")) && attr(*n, "uri").is_some_and(|s| s.eq_ignore_ascii_case(uri))
    });
    let item = ext.next();
    ensure(ext.next().is_none())?;
    Ok(item)
}

fn threading<'a, 'i>(node: Node<'a, 'i>, p: &str) -> Result<Option<Node<'a, 'i>>> {
    extension(node, p, THREAD)?
        .map(|e| required(e, P15, "threadingInfo"))
        .transpose()
}

fn metadata<'a, 'i>(node: Node<'a, 'i>, p: &str) -> Result<Option<Node<'a, 'i>>> {
    extension(node, p, EOC)?
        .map(|e| required(e, EOC, "review"))
        .transpose()
}

fn instant(node: Node<'_, '_>, info: Option<Node<'_, '_>>) -> Result<i64> {
    let Some(dt) = attr(node, "dt") else {
        return Ok(0);
    };
    let ms = time(dt)?;
    if dt.get(19..).is_some_and(|s| s.contains(['+', '-', 'Z'])) {
        return Ok(ms);
    }
    let bias = info
        .and_then(|n| attr(n, "timeZoneBias"))
        .map(number::<i32>)
        .transpose()?
        .unwrap_or_default();
    ms.checked_add(i64::from(bias) * 60_000)
        .ok_or(Error::Unsupported)
}

// MS-OI29500 §19.4.5 stores legacy positions in eighths of a point.
fn coordinate(emu: i64) -> Result<i64> {
    let unit = i128::from(eoc_model::EMU_PER_PT);
    i64::try_from((i128::from(emu) * 8 + unit / 2) / unit).map_err(|_| Error::Unrepresentable)
}

fn emu(v: i64) -> Result<i64> {
    let scaled = i128::from(v) * i128::from(eoc_model::EMU_PER_PT);
    i64::try_from((scaled + scaled.signum() * 4) / 8).map_err(|_| Error::Unsupported)
}

fn anchor(node: Node<'_, '_>, p: &str, slide: SlideId) -> Result<(CommentTarget, bool)> {
    let pos = required(node, p, "pos")?;
    let meta = metadata(node, p)?;
    let exact = |name: &str| -> Result<i64> {
        let value = number(get(pos, name)?)?;
        if let Some(s) = meta.and_then(|m| attr(m, name)) {
            let n = number(s)?;
            if coordinate(n)? == value {
                return Ok(n);
            }
        }
        emu(value)
    };
    let resolved = match meta.and_then(|m| attr(m, "resolved")) {
        None | Some("false" | "0") => false,
        Some("true" | "1") => true,
        _ => return Err(Error::Unsupported),
    };
    Ok((
        CommentTarget::Slide {
            slide,
            x_emu: exact("x")?,
            y_emu: exact("y")?,
        },
        resolved,
    ))
}

struct Thread<'a, 'i> {
    comment: Comment,
    thread: CommentThread,
    nodes: Vec<Node<'a, 'i>>,
}

fn parsed<'a, 'i>(
    root: Node<'a, 'i>,
    p: &str,
    slide: SlideId,
    authors: &Authors,
) -> Result<Vec<Thread<'a, 'i>>> {
    ensure(root.has_tag_name((p, "cmLst")))?;
    let mut positions = BTreeMap::new();
    let mut ids = BTreeSet::new();
    let mut pending = BTreeMap::<Key, Vec<_>>::new();
    let mut list = Vec::new();
    let mut ready = BTreeSet::new();
    let mut budget = crate::MAX_EXPANDED_BYTES;
    let mut replies = Vec::new();
    for node in children(root).filter(|n| n.has_tag_name((p, "cm"))) {
        let id = key(node)?;
        ensure(ids.insert(id))?;
        let info = threading(node, p)?;
        let parent = info
            .map(|n| child(n, P15, "parentCm"))
            .transpose()?
            .flatten()
            .map(key)
            .transpose()?;
        let author = authors.names.get(&id.0).ok_or(Error::Unsupported)?;
        let body = required(node, p, "text")?;
        ensure(body.children().all(|n| n.is_text()))?;
        budget = budget
            .checked_sub(size_of::<Thread<'_, '_>>() + author.len() + body.range().len())
            .ok_or(Error::Limit)?;
        let text = body.children().filter_map(|n| n.text()).collect::<String>();
        let created_unix_ms = instant(node, info)?;
        if let Some(parent) = parent {
            let index = replies.len();
            pending.entry(parent).or_default().push(index);
            replies.push(Some((
                id,
                parent,
                node,
                CommentReply {
                    author: author.clone(),
                    created_unix_ms,
                    text,
                    parent: None,
                },
            )));
        } else {
            let (target, resolved) = anchor(node, p, slide)?;
            positions.insert(id, (list.len(), None));
            let comment = Comment {
                target,
                created_unix_ms,
                author: author.clone(),
                text,
            };
            list.push(Thread {
                comment,
                thread: CommentThread {
                    resolved,
                    replies: Vec::new(),
                },
                nodes: vec![node],
            });
        }
    }
    for id in positions.keys() {
        if let Some(children) = pending.remove(id) {
            ready.extend(children);
        }
    }
    while let Some(index) = ready.pop_first() {
        let (id, parent, node, mut reply) = replies[index].take().ok_or(Error::Unsupported)?;
        let &(slot, ancestor) = positions.get(&parent).ok_or(Error::Unsupported)?;
        let target = &mut list[slot];
        reply.parent = ancestor;
        positions.insert(id, (slot, Some(target.thread.replies.len())));
        target.nodes.push(node);
        target.thread.replies.push(reply);
        if let Some(children) = pending.remove(&id) {
            ready.extend(children);
        }
    }
    ensure(positions.len() == ids.len())?;
    Ok(list)
}

pub(super) fn read(
    book: &Opc<'_>,
    path: &str,
    slide: SlideId,
    authors: &mut Authors,
) -> Result<Vec<(Comment, CommentThread)>> {
    parts::typed(book, path, MIME)?;
    authors.load(book)?;
    let doc = parse(book.xml(path)?)?;
    Ok(parsed(
        doc.root_element(),
        book.class.presentation(),
        slide,
        authors,
    )?
    .into_iter()
    .map(|raw| (raw.comment, raw.thread))
    .collect())
}

fn extra(p: &str, x: i64, y: i64, resolved: bool) -> Result<String> {
    if !resolved && emu(coordinate(x)?)? == x && emu(coordinate(y)?)? == y {
        return Ok(String::new());
    }
    Ok(format!(
        r#"<p:ext xmlns:p="{p}" uri="{EOC}"><eoc:review xmlns:eoc="{EOC}" x="{x}" y="{y}" resolved="{resolved}"/></p:ext>"#
    ))
}

fn set_anchor(
    node: Node<'_, '_>,
    p: &str,
    target: &CommentTarget,
    resolved: bool,
    moved: bool,
    edits: &mut Edits,
) -> Result<()> {
    let CommentTarget::Slide { x_emu, y_emu, .. } = *target else {
        return Err(Error::Unrepresentable);
    };
    if moved {
        set_position(
            required(node, p, "pos")?,
            coordinate(x_emu)?,
            coordinate(y_emu)?,
            edits,
        )?;
    }
    if let Some(ext) = metadata(node, p)? {
        if moved {
            set_position(ext, x_emu, y_emu, edits)?;
        }
        return set_attribute(
            ext,
            "resolved",
            if resolved { "true" } else { "false" },
            edits,
        );
    }
    let ext = extra(p, x_emu, y_emu, resolved)?;
    if ext.is_empty() {
        return Ok(());
    }
    if let Some(list) = child(node, p, "extLst")? {
        edits.append(list, ext)
    } else {
        edits.append(node, format!(r#"<p:extLst xmlns:p="{p}">{ext}</p:extLst>"#))
    }
}

struct Editor<'a, 'b> {
    book: &'a Opc<'b>,
    authors: &'a mut Authors,
    added: String,
    edits: Edits,
}

impl Editor<'_, '_> {
    fn add(
        &mut self,
        k: Key,
        ms: i64,
        text: &str,
        anchor: &CommentTarget,
        parent: Option<Key>,
        resolved: bool,
    ) -> Result<()> {
        let CommentTarget::Slide { x_emu, y_emu, .. } = *anchor else {
            return Err(Error::Unrepresentable);
        };
        let p = self.book.class.presentation();
        let (x, y) = (coordinate(x_emu)?, coordinate(y_emu)?);
        let dt = timestamp::format(ms)?;
        let text = xml::escape(text)?;
        let mut ext = if let Some((id, index)) = parent {
            format!(
                r#"<p:ext uri="{THREAD}"><p15:threadingInfo xmlns:p15="{P15}" timeZoneBias="0"><p15:parentCm authorId="{id}" idx="{index}"/></p15:threadingInfo></p:ext>"#
            )
        } else {
            extra(p, x_emu, y_emu, resolved)?
        };
        if !ext.is_empty() {
            ext = format!("<p:extLst>{ext}</p:extLst>");
        }
        let (author, idx) = k;
        self.added.push_str(&format!(r#"<p:cm xmlns:p="{p}" authorId="{author}" dt="{dt}" idx="{idx}"><p:pos x="{x}" y="{y}"/><p:text>{text}</p:text>{ext}</p:cm>"#));
        if self.added.len() > crate::MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        Ok(())
    }

    fn replies(
        &mut self,
        target: &CommentTarget,
        mut keys: Vec<Key>,
        thread: &CommentThread,
    ) -> Result<()> {
        ensure(!keys.is_empty() && keys.len() - 1 <= thread.replies.len())?;
        for reply in &thread.replies[keys.len() - 1..] {
            let key = self.authors.next(self.book, &reply.author, None)?;
            let index = reply.parent.map_or(0, |i| i + 1);
            let parent = *keys.get(index).ok_or(Error::Unrepresentable)?;
            self.add(
                key,
                reply.created_unix_ms,
                &reply.text,
                target,
                Some(parent),
                false,
            )?;
            keys.push(key);
        }
        Ok(())
    }

    fn keys(&mut self, t: &Thread<'_, '_>, copy: bool) -> Result<Vec<Key>> {
        let p = self.book.class.presentation();
        let mut keys = Vec::new();
        for (index, &node) in t.nodes.iter().enumerate() {
            let old = key(node)?;
            if !copy {
                keys.push(old);
                continue;
            }
            let author = if index == 0 {
                &t.comment.author
            } else {
                &t.thread.replies[index - 1].author
            };
            let k = self.authors.next(self.book, author, Some(old.0))?;
            set_attribute(node, "idx", &k.1.to_string(), &mut self.edits)?;
            if index != 0 {
                let slot = t.thread.replies[index - 1].parent.map_or(0, |i| i + 1);
                let &(id, idx) = keys.get(slot).ok_or(Error::Unrepresentable)?;
                let info = threading(node, p)?.ok_or(Error::Unrepresentable)?;
                let parent = required(info, P15, "parentCm")?;
                ensure(key(parent)?.0 == id)?;
                set_attribute(parent, "idx", &idx.to_string(), &mut self.edits)?;
            }
            keys.push(k);
        }
        Ok(keys)
    }

    fn update(
        &mut self,
        raw: Thread<'_, '_>,
        comment: &Comment,
        thread: &CommentThread,
        copy: bool,
        moved: bool,
    ) -> Result<()> {
        let p = self.book.class.presentation();
        let node = raw.nodes[0];
        if raw.comment.text != comment.text {
            self.edits
                .set_inner(required(node, p, "text")?, xml::escape(&comment.text)?)?;
        }
        if moved || raw.thread.resolved != thread.resolved {
            set_anchor(
                node,
                p,
                &comment.target,
                thread.resolved,
                moved,
                &mut self.edits,
            )?;
        }
        if moved {
            for &reply in &raw.nodes[1..] {
                set_anchor(reply, p, &comment.target, false, true, &mut self.edits)?;
            }
        }
        ensure(thread.replies.starts_with(&raw.thread.replies))?;
        let keys = self.keys(&raw, copy)?;
        self.replies(&comment.target, keys, thread)
    }
}

pub(super) fn write(
    book: &Opc<'_>,
    out: &mut Parts,
    path: &str,
    authors: &mut Authors,
    mut delta: Changes<'_>,
) -> Result<()> {
    let p = book.class.presentation();
    let target = book.single_related(path, "comments")?;
    if target.is_none() && delta.was.is_empty() && delta.now.is_empty() {
        return Ok(());
    }
    let empty = format!(r#"<p:cmLst xmlns:p="{p}"/>"#);
    let source = if let Some(name) = &target {
        parts::typed(book, name, MIME)?;
        parts::owned(book, path, name)?;
        book.xml(name)?
    } else {
        &empty
    };
    let doc = parse(source)?;
    let root = doc.root_element();
    authors.load(book)?;
    let entries = parsed(root, p, delta.source, authors)?;
    ensure(entries.len() == delta.was.len())?;
    let mut editor = Editor {
        book,
        authors,
        added: String::new(),
        edits: Edits::default(),
    };
    for (raw, &(id, old, old_thread)) in entries.into_iter().zip(delta.was) {
        ensure(&raw.comment == old && &raw.thread == old_thread)?;
        if let Some((comment, thread)) = delta.now.remove(&id) {
            let moved = move_anchor(old, comment, delta.page)?;
            editor.update(raw, comment, thread, delta.copied(), moved)?;
        } else {
            for node in raw.nodes {
                ensure(node.parent_element() == Some(root))?;
                editor.edits.replace(node.range(), String::new());
            }
        }
    }
    for (comment, thread) in delta.now.into_values() {
        let k = editor.authors.next(book, &comment.author, None)?;
        editor.add(
            k,
            comment.created_unix_ms,
            &comment.text,
            &comment.target,
            None,
            thread.resolved,
        )?;
        editor.replies(&comment.target, vec![k], thread)?;
    }
    if !editor.added.is_empty() {
        editor.edits.append(root, editor.added)?;
    }
    let source = editor.edits.apply(source)?;
    if let Some(name) = target {
        out.set(&name, source)
    } else {
        parts::add(book, out, path, "comments", MIME, source)?;
        Ok(())
    }
}
