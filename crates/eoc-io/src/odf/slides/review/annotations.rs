use super::*;
use odf::sheet::notes::DC;

const META: &str = "urn:oasis:names:tc:opendocument:xmlns:meta:1.0";
pub(super) const XML: &str = "http://www.w3.org/XML/1998/namespace";

pub(super) struct Discussion<'a, 'i> {
    pub root: Comment,
    pub thread: CommentThread,
    pub marks: Vec<Node<'a, 'i>>,
}

#[derive(Default)]
pub(super) struct Scan<'a, 'i> {
    pub threads: Vec<Discussion<'a, 'i>>,
    pub unsupported: Vec<Node<'a, 'i>>,
}

fn scalar<'a>(node: Node<'a, '_>, tag: &str) -> Result<&'a str> {
    let mut fields = node.children().filter(|n| n.has_tag_name((DC, tag)));
    let field = fields.next().ok_or(Error::Unsupported)?;
    if fields.next().is_some()
        || field.children().count() != 1
        || !field.first_child().is_some_and(|n| n.is_text())
    {
        return Err(Error::Unsupported);
    }
    field
        .text()
        .filter(|s| !s.trim().is_empty())
        .ok_or(Error::Unsupported)
}

fn position(node: Node<'_, '_>, attr: &str) -> Result<i64> {
    let raw = node.attribute((SVG, attr)).unwrap_or("0cm");
    let value = emu(raw.trim())?;
    if !(0..=27_273_042_316_900).contains(&value) {
        return Err(Error::Unsupported);
    }
    Ok(value as i64)
}

fn entry(
    node: Node<'_, '_>,
    slide: SlideId,
    extended: bool,
    remaining: &mut usize,
) -> Result<(Comment, bool)> {
    for a in node.attributes() {
        match (a.namespace(), a.name()) {
            (Some(OFFICE), "name" | "display")
            | (Some(XML), "id")
            | (Some(PRESENTATION), "class-names" | "style-name") => {}
            (
                Some(DRAW),
                "id" | "name" | "style-name" | "text-style-name" | "class-names" | "corner-radius"
                | "caption-point-x" | "caption-point-y" | "layer" | "z-index",
            ) => {}
            (Some(SVG), "x" | "y" | "width" | "height" | "rx" | "ry") => {}
            (Some(LOEXT), "parent-name" | "resolved") if extended => {}
            _ => return Err(Error::Unsupported),
        }
    }
    if node.children().any(|child| {
        if !child.is_element() {
            return child.is_text() && child.text().is_some_and(|t| !t.trim().is_empty());
        }
        !matches!(
            (child.tag_name().namespace(), child.tag_name().name()),
            (Some(DC), "creator" | "date")
                | (Some(META), "creator-initials" | "date-string")
                | (Some(TEXT), "p" | "list")
        )
    }) {
        return Err(Error::Unsupported);
    }
    let author = scalar(node, "creator")?;
    charge(remaining, author.len() + size_of::<Comment>())?;
    let created_unix_ms = timestamp::parse(scalar(node, "date")?.trim())?;
    let text = paragraphs(node, remaining)?;
    if text.trim().is_empty() {
        return Err(Error::Unsupported);
    }
    let resolved = flag(node.attribute((LOEXT, "resolved")))?;
    let target = CommentTarget::Slide {
        slide,
        x_emu: position(node, "x")?,
        y_emu: position(node, "y")?,
    };
    Ok((
        Comment {
            target,
            author: author.to_owned(),
            created_unix_ms,
            text,
        },
        resolved,
    ))
}

fn discussion<'a, 'i>(
    marks: &[Node<'a, 'i>],
    slide: SlideId,
    extended: bool,
    remaining: &mut usize,
) -> Result<Discussion<'a, 'i>> {
    let (first, replies) = marks.split_first().ok_or(Error::InvalidPackage)?;
    let (root, resolved) = entry(*first, slide, extended, remaining)?;
    let mut thread = CommentThread {
        resolved,
        ..CommentThread::default()
    };
    let mut parents = BTreeMap::new();
    if let Some(name) = first.attribute((OFFICE, "name")) {
        parents.insert(name, None);
    }
    for &node in replies {
        let parent = node
            .attribute((LOEXT, "parent-name"))
            .ok_or(Error::Unsupported)?;
        let parent = *parents.get(parent).ok_or(Error::Unsupported)?;
        let (reply, closed) = entry(node, slide, extended, remaining)?;
        if closed && !resolved {
            return Err(Error::Unsupported);
        }
        if let Some(name) = node.attribute((OFFICE, "name")) {
            parents.insert(name, Some(thread.replies.len()));
        }
        thread.replies.push(CommentReply {
            author: reply.author,
            created_unix_ms: reply.created_unix_ms,
            text: reply.text,
            parent,
        });
    }
    Ok(Discussion {
        root,
        thread,
        marks: marks.to_vec(),
    })
}

pub(super) fn scan<'a, 'i>(
    page: Node<'a, 'i>,
    slide: SlideId,
    version: OdfVersion,
    remaining: &mut usize,
) -> Result<Scan<'a, 'i>> {
    let mut result = Scan::default();
    let mut invalid = BTreeSet::new();
    let mut indices = BTreeMap::new();
    let mut groups: Vec<Vec<Node<'a, 'i>>> = Vec::new();
    for node in page.children().filter(Node::is_element) {
        if !matches!(node.tag_name().name(), "annotation" | "annotation-end") {
            continue;
        }
        charge(remaining, size_of::<Node<'a, 'i>>())?;
        let name = node.attribute((OFFICE, "name"));
        if !node.has_tag_name((OFFICE, "annotation"))
            || matches!(version, OdfVersion::V1_2 | OdfVersion::V1_3)
        {
            if let Some(name) = name {
                invalid.insert(name);
            }
            result.unsupported.push(node);
            continue;
        }
        let index = if let Some(parent) = node.attribute((LOEXT, "parent-name")) {
            let Some(&root) = indices.get(parent) else {
                invalid.insert(parent);
                if let Some(name) = name {
                    invalid.insert(name);
                }
                result.unsupported.push(node);
                continue;
            };
            root
        } else {
            groups.push(Vec::new());
            groups.len() - 1
        };
        if let Some(name) = name
            && (name.trim().is_empty() || indices.insert(name, index).is_some())
        {
            invalid.insert(name);
        }
        groups[index].push(node);
    }
    for group in groups {
        if group.iter().any(|n| {
            n.attribute((OFFICE, "name"))
                .is_some_and(|s| invalid.contains(s))
        }) {
            result.unsupported.extend(group);
            continue;
        }
        match discussion(
            &group,
            slide,
            version == OdfVersion::V1_4Extended,
            remaining,
        ) {
            Ok(item) => result.threads.push(item),
            Err(Error::Unsupported | Error::InvalidXml) => result.unsupported.extend(group),
            Err(e) => return Err(e),
        }
    }
    Ok(result)
}

fn encode(
    comment: &Comment,
    thread: &CommentThread,
    index: usize,
    keys: &[String],
) -> Result<String> {
    let CommentTarget::Slide { x_emu, y_emu, .. } = comment.target else {
        return Err(Error::Unrepresentable);
    };
    let mut attrs = String::new();
    if index > 0 || thread.resolved {
        attrs.push_str(&format!(r#" xmlns:loext="{LOEXT}""#));
    }
    let (author, time, body) = if index == 0 {
        (&comment.author, comment.created_unix_ms, &comment.text)
    } else {
        let reply = &thread.replies[index - 1];
        let parent = reply.parent.map_or(0, |i| i + 1);
        let name = keys.get(parent).ok_or(Error::Unrepresentable)?;
        attrs.push_str(&format!(r#" loext:parent-name="{}""#, escape(name)?));
        (&reply.author, reply.created_unix_ms, &reply.text)
    };
    if thread.resolved {
        attrs.push_str(r#" loext:resolved="true""#);
    }
    let name = escape(&keys[index])?;
    let x = cm(x_emu.into());
    let y = cm(y_emu.into());
    let author = escape(author)?;
    let date = timestamp::format(time)?;
    let body = content(body)?;
    Ok(format!(
        r#"<office:annotation xmlns:office="{OFFICE}" xmlns:dc="{DC}" xmlns:svg="{SVG}" office:name="{name}" svg:x="{x}" svg:y="{y}"{attrs}><dc:creator>{author}</dc:creator><dc:date>{date}</dc:date>{body}</office:annotation>"#
    ))
}

pub(super) struct Writer<'w> {
    pub version: OdfVersion,
    pub names: &'w mut Names,
    pub tail: &'w mut String,
    pub edits: &'w mut Edits,
}

impl Writer<'_> {
    pub fn update(
        &mut self,
        old: Option<&Discussion<'_, '_>>,
        value: &Comment,
        thread: &CommentThread,
    ) -> Result<()> {
        if let Some(previous) = old {
            if previous.root == *value && previous.thread == *thread {
                return Ok(());
            }
            check(
                previous.root.author == value.author
                    && previous.root.created_unix_ms == value.created_unix_ms
                    && thread.replies.starts_with(&previous.thread.replies),
            )?;
            if previous.root.target != value.target {
                let CommentTarget::Slide {
                    slide,
                    x_emu,
                    y_emu,
                } = value.target
                else {
                    return Err(Error::Unrepresentable);
                };
                check(
                    matches!(previous.root.target,CommentTarget::Slide{slide:old,..} if slide==old),
                )?;
                let (x, y) = (cm(x_emu.into()), cm(y_emu.into()));
                for &node in &previous.marks {
                    properties::attributes(
                        node,
                        SVG,
                        "svg",
                        &[("x", Some(&x)), ("y", Some(&y))],
                        self.edits,
                    )?;
                }
            }
            if previous.root.text != value.text {
                replace_text(previous.marks[0], &value.text, self.edits)?;
            }
        }
        check(matches!(
            self.version,
            OdfVersion::V1_4 | OdfVersion::V1_4Extended
        ))?;
        check(self.version == OdfVersion::V1_4Extended || thread == &CommentThread::default())?;
        let mut keys = Vec::new();
        let changed = old.is_some_and(|item| item.thread.resolved != thread.resolved);
        let named = thread
            .replies
            .iter()
            .skip(old.map_or(0, |item| item.thread.replies.len()))
            .map(|reply| reply.parent.map_or(0, |parent| parent + 1))
            .collect::<BTreeSet<_>>();
        for i in 0..=thread.replies.len() {
            if let Some(node) = old.and_then(|item| item.marks.get(i)).copied() {
                let key = if let Some(name) = node.attribute((OFFICE, "name")) {
                    name.to_owned()
                } else if named.contains(&i) {
                    let name = self.names.fresh("eocComment")?;
                    odf::pages::attribute(node, OFFICE, "name", &name, self.edits)?;
                    name
                } else {
                    String::new()
                };
                keys.push(key);
                if changed {
                    let active = if thread.resolved { "true" } else { "false" };
                    properties::attributes(
                        node,
                        LOEXT,
                        "loext",
                        &[("resolved", Some(active))],
                        self.edits,
                    )?;
                }
            } else {
                keys.push(self.names.fresh("eocComment")?);
                append(self.tail, &encode(value, thread, i, &keys)?)?;
            }
        }
        Ok(())
    }
}
