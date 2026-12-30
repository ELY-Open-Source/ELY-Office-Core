use super::*;

pub(super) const MIME: &str = "application/vnd.ms-powerpoint.comments+xml";
const AUTHOR_TYPE: &str = "application/vnd.ms-powerpoint.authors+xml";
const AUTHOR_REL: &str = "http://schemas.microsoft.com/office/2018/10/relationships/authors";
const EXT: &str = "{6950BFC3-D8DA-4A85-94F7-54DA5524770B}";
const NS: &str = "http://schemas.microsoft.com/office/powerpoint/2018/8/main";
const PC: &str = "http://schemas.microsoft.com/office/powerpoint/2013/main/command";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";

pub(super) fn part(book: &Opc<'_>, path: &str) -> Result<Option<String>> {
    let Some(links) = book.links.get(path) else {
        return Ok(None);
    };
    if !links.values().any(|r| r.kind == MODERN) {
        return Ok(None);
    }
    let doc = parse(book.xml(path)?)?;
    let p = book.class.presentation();
    let Some(list) = child(doc.root_element(), p, "extLst")? else {
        return Ok(None);
    };
    let mut name = None;
    for ext in children(list).filter(|n| {
        n.has_tag_name((p, "ext")) && attr(*n, "uri").is_some_and(|s| s.eq_ignore_ascii_case(EXT))
    }) {
        let reference = required(ext, NS, "commentRel")?;
        // MS-PPTX CT_CommentRelationship imports the 2006 relationship namespace even on Strict slides.
        let id = reference.attribute((Conformance::Transitional.rel(), "id"));
        let strict = reference.attribute((Conformance::Strict.rel(), "id"));
        if id.zip(strict).is_some_and(|(a, b)| a != b) {
            return Err(Error::InvalidPackage);
        }
        let id = id.or(strict).ok_or(Error::InvalidPackage)?;
        let rel = links
            .get(id)
            .filter(|r| r.kind == MODERN)
            .ok_or(Error::InvalidPackage)?;
        ensure(name.replace(rel.internal(path, book.parts)?).is_none())?;
    }
    Ok(name)
}

fn moniker<'a, 'i>(cm: Node<'a, 'i>) -> Result<Node<'a, 'i>> {
    let list = required(cm, PC, "sldMkLst")?;
    required(list, PC, "docMk")?;
    required(list, PC, "sldMk")
}

pub(super) fn copy(book: &Opc<'_>, part: &str, slide: u32) -> Result<String> {
    let doc = parse(book.xml(part)?)?;
    let mut edits = Edits::default();
    for cm in children(doc.root_element()).filter(|n| n.has_tag_name((NS, "cm"))) {
        let key = moniker(cm)?;
        set_attribute(key, "sldId", &slide.to_string(), &mut edits)?;
        if let Some(creation) = xml::unqualified(key, "cId") {
            edits.replace(creation.range(), String::new());
        }
    }
    edits.apply(doc.input_text())
}

#[derive(Default)]
pub(super) struct Authors {
    path: Option<String>,
    reserved: BTreeSet<String>,
    serial: u64,
    authors: BTreeMap<String, String>,
    ids: BTreeMap<String, String>,
    added: String,
}

impl Authors {
    fn load(&mut self, book: &Opc<'_>) -> Result<()> {
        if self.path.is_some() {
            return Ok(());
        }
        let mut links = book
            .links
            .get(book.main)
            .into_iter()
            .flat_map(|m| m.values())
            .filter(|r| r.kind == AUTHOR_REL);
        let path = links
            .next()
            .ok_or(Error::Unsupported)?
            .internal(book.main, book.parts)?;
        ensure(links.next().is_none())?;
        parts::typed(book, &path, AUTHOR_TYPE)?;
        let doc = parse(book.xml(&path)?)?;
        let root = doc.root_element();
        ensure(root.has_tag_name((NS, "authorLst")))?;
        let mut pool = Self::default();
        for n in children(root).filter(|n| n.has_tag_name((NS, "author"))) {
            let id = get(n, "id")?.to_ascii_uppercase();
            let name = get(n, "name")?.to_owned();
            ensure(pool.reserved.insert(id.clone()))?;
            pool.authors.insert(id.clone(), name.clone());
            pool.ids.entry(name).or_insert(id);
        }
        pool.path = Some(path);
        *self = pool;
        Ok(())
    }

    fn fresh(&mut self, book: &Opc<'_>) -> Result<String> {
        if self.serial == 0 {
            for (owner, links) in &book.links {
                for edge in links.values().filter(|e| e.kind == MODERN && !e.external) {
                    let doc = parse(book.xml(&edge.internal(owner, book.parts)?)?)?;
                    for item in doc
                        .descendants()
                        .filter(|n| n.has_tag_name((NS, "cm")) || n.has_tag_name((NS, "reply")))
                    {
                        self.reserved.insert(get(item, "id")?.to_ascii_uppercase());
                    }
                }
            }
        }
        while self.serial < 0xFFFF_FFFF_FFFF {
            self.serial += 1;
            let id = format!("{{CC3C6744-478A-4D96-9E0B-{:012X}}}", self.serial);
            if self.reserved.insert(id.clone()) {
                return Ok(id);
            }
        }
        Err(Error::Limit)
    }

    fn props(&mut self, book: &Opc<'_>, name: &str, ms: i64) -> Result<String> {
        let id = self.fresh(book)?;
        let created = timestamp::format(ms)?;
        let author = if let Some(key) = self.ids.get(name) {
            key.clone()
        } else {
            let key = self.fresh(book)?;
            let label = attribute(name)?;
            self.added.push_str(&format!(r#"<p188:author xmlns:p188="{NS}" id="{key}" name="{label}" userId="{key}" providerId="EOC"/>"#));
            self.ids.insert(name.into(), key.clone());
            key
        };
        Ok(format!(
            r#"id="{id}" authorId="{author}" created="{created}""#
        ))
    }

    pub(super) fn finish(self, out: &mut Parts) -> Result<()> {
        if self.added.is_empty() {
            return Ok(());
        }
        let path = self.path.ok_or(Error::Unrepresentable)?;
        let doc = parse(out.text(&path)?)?;
        let mut edits = Edits::default();
        edits.append(doc.root_element(), self.added)?;
        out.set(&path, edits.apply(doc.input_text())?)
    }
}

fn drawing(body: Node<'_, '_>, book: &Opc<'_>) -> Result<&'static str> {
    if child(body, A, "bodyPr")?.is_some() {
        return Ok(A);
    }
    let a = book.class.drawing();
    required(body, a, "bodyPr")?;
    Ok(a)
}

struct Content {
    text: String,
    created: i64,
    author: String,
}

fn content(
    node: Node<'_, '_>,
    book: &Opc<'_>,
    pool: &Authors,
    ids: &mut BTreeSet<String>,
    remaining: &mut usize,
) -> Result<Content> {
    ensure(ids.insert(get(node, "id")?.to_ascii_uppercase()))?;
    let id = get(node, "authorId")?.to_ascii_uppercase();
    let author = pool.authors.get(&id).ok_or(Error::Unsupported)?;
    let body = required(node, NS, "txBody")?;
    let text = super::super::text(body, drawing(body, book)?)?;
    *remaining = remaining
        .checked_sub(size_of::<Comment>() + author.len() + text.len())
        .ok_or(Error::Limit)?;
    Ok(Content {
        text,
        created: time(get(node, "created")?)?,
        author: author.clone(),
    })
}

fn parsed(
    root: Node<'_, '_>,
    book: &Opc<'_>,
    number_id: u32,
    slide: SlideId,
    authors: &Authors,
) -> Result<Vec<(Comment, CommentThread)>> {
    ensure(root.has_tag_name((NS, "cmLst")))?;
    let mut values = Vec::new();
    let mut ids = BTreeSet::new();
    let mut remaining = crate::MAX_EXPANDED_BYTES;
    for node in children(root).filter(|n| n.has_tag_name((NS, "cm"))) {
        ensure(number::<u32>(get(moniker(node)?, "sldId")?)? == number_id)?;
        let pos = required(node, NS, "pos")?;
        let target = CommentTarget::Slide {
            slide,
            x_emu: number(get(pos, "x")?)?,
            y_emu: number(get(pos, "y")?)?,
        };
        let data = content(node, book, authors, &mut ids, &mut remaining)?;
        let comment = Comment {
            target,
            author: data.author,
            created_unix_ms: data.created,
            text: data.text,
        };
        let resolved = match attr(node, "status") {
            None | Some("active") => false,
            Some("closed" | "resolved") => true,
            _ => return Err(Error::Unsupported),
        };
        let mut replies = Vec::new();
        if let Some(list) = child(node, NS, "replyLst")? {
            for reply in children(list).filter(|n| n.has_tag_name((NS, "reply"))) {
                let data = content(reply, book, authors, &mut ids, &mut remaining)?;
                let mut parent = None;
                if let Some(ext) = child(reply, NS, "extLst")? {
                    for meta in children(ext)
                        .filter(|n| n.has_tag_name((P, "ext")) && attr(*n, "uri") == Some(EOC))
                    {
                        let index = number(get(required(meta, EOC, "parent")?, "index")?)?;
                        ensure(index < replies.len() && parent.replace(index).is_none())?;
                    }
                }
                replies.push(CommentReply {
                    author: data.author,
                    created_unix_ms: data.created,
                    text: data.text,
                    parent,
                });
            }
        }
        values.push((comment, CommentThread { resolved, replies }));
    }
    Ok(values)
}

pub(super) fn read(
    book: &Opc<'_>,
    name: &str,
    num: u32,
    slide: SlideId,
    authors: &mut Authors,
) -> Result<Vec<(Comment, CommentThread)>> {
    parts::typed(book, name, MIME)?;
    authors.load(book)?;
    let doc = parse(book.xml(name)?)?;
    parsed(doc.root_element(), book, num, slide, authors)
}

fn body(text: &str) -> Result<String> {
    let xml = text_xml(text, A)?;
    Ok(format!(
        r#"<p188:txBody xmlns:a="{A}"><a:bodyPr/><a:lstStyle/>{xml}</p188:txBody>"#
    ))
}

fn append_replies(book: &Opc<'_>, pool: &mut Authors, replies: &[CommentReply]) -> Result<String> {
    let mut xml = String::new();
    for reply in replies {
        let props = pool.props(book, &reply.author, reply.created_unix_ms)?;
        let text = body(&reply.text)?;
        let nested=reply.parent.map(|i|format!(r#"<p188:extLst><p:ext xmlns:p="{P}" uri="{EOC}"><eoc:parent xmlns:eoc="{EOC}" index="{i}"/></p:ext></p188:extLst>"#)).unwrap_or_default();
        xml.push_str(&format!(
            r#"<p188:reply xmlns:p188="{NS}" {props}>{text}{nested}</p188:reply>"#
        ));
    }
    Ok(xml)
}

fn wrapped(replies: String) -> String {
    if replies.is_empty() {
        return replies;
    }
    format!(r#"<p188:replyLst xmlns:p188="{NS}">{replies}</p188:replyLst>"#)
}

fn status(resolved: bool) -> &'static str {
    if resolved { "resolved" } else { "active" }
}

fn new_comment(
    book: &Opc<'_>,
    num: u32,
    authors: &mut Authors,
    comment: &Comment,
    thread: &CommentThread,
) -> Result<String> {
    let CommentTarget::Slide {
        x_emu: x, y_emu: y, ..
    } = comment.target
    else {
        return Err(Error::Unrepresentable);
    };
    let props = authors.props(book, &comment.author, comment.created_unix_ms)?;
    let text = body(&comment.text)?;
    let replies = wrapped(append_replies(book, authors, &thread.replies)?);
    let state = status(thread.resolved);
    Ok(format!(
        r#"<p188:cm xmlns:p188="{NS}" {props} status="{state}"><pc:sldMkLst xmlns:pc="{PC}"><pc:docMk/><pc:sldMk sldId="{num}"/></pc:sldMkLst><p188:pos x="{x}" y="{y}"/>{replies}{text}</p188:cm>"#
    ))
}

pub(super) fn write(
    book: &Opc<'_>,
    out: &mut Parts,
    (name, num): (&str, u32),
    authors: &mut Authors,
    mut delta: Changes<'_>,
) -> Result<()> {
    parts::typed(book, name, MIME)?;
    authors.load(book)?;
    let doc = parse(book.xml(name)?)?;
    let root = doc.root_element();
    let entries = parsed(root, book, num, delta.source, authors)?;
    ensure(entries.len() == delta.was.len())?;
    let mut edits = Edits::default();
    let nodes = children(root).filter(|n| n.has_tag_name((NS, "cm")));
    for ((node, (actual, original)), &(id, old, previous)) in nodes.zip(entries).zip(delta.was) {
        ensure(&actual == old && &original == previous && node.parent_element() == Some(root))?;
        let Some((comment, thread)) = delta.now.remove(&id) else {
            edits.replace(node.range(), String::new());
            continue;
        };
        if move_anchor(old, comment, delta.page)? {
            let CommentTarget::Slide { x_emu, y_emu, .. } = comment.target else {
                return Err(Error::Unrepresentable);
            };
            set_position(required(node, NS, "pos")?, x_emu, y_emu, &mut edits)?;
        }
        ensure(thread.replies.starts_with(&previous.replies))?;
        if delta.copied() {
            for n in node
                .descendants()
                .filter(|n| n.has_tag_name((NS, "cm")) || n.has_tag_name((NS, "reply")))
            {
                set_attribute(n, "id", &authors.fresh(book)?, &mut edits)?;
            }
        }
        let body = required(node, NS, "txBody")?;
        if old.text != comment.text {
            change_text(body, drawing(body, book)?, &comment.text, &mut edits)?;
        }
        if previous.resolved != thread.resolved {
            set_attribute(node, "status", status(thread.resolved), &mut edits)?;
        }
        let extra = append_replies(book, authors, &thread.replies[previous.replies.len()..])?;
        if !extra.is_empty() {
            if let Some(list) = child(node, NS, "replyLst")? {
                edits.append(list, extra)?;
            } else {
                edits.replace(body.range().start..body.range().start, wrapped(extra));
            }
        }
    }
    let mut xml = String::new();
    for (comment, thread) in delta.now.into_values() {
        xml.push_str(&new_comment(book, num, authors, comment, thread)?);
    }
    if !xml.is_empty() {
        edits.append(root, xml)?;
    }
    out.set(name, edits.apply(doc.input_text())?)
}
