use super::write::{Mark, Names};
use super::*;

pub(super) fn read<'a, 'i>(
    pair: Pair<'a, 'i>,
    id: ObjectId,
    extended: bool,
    parents: &mut BTreeMap<&'a str, (usize, Option<usize>)>,
    result: &mut Vec<Discussion<'a, 'i>>,
    budget: &mut usize,
) -> Result<()> {
    let node = pair.open;
    let name = key(node, (OFFICE, "name"))?;
    if node.attributes().any(|a| {
        a.namespace() == Some(LOEXT)
            && (!extended || !matches!(a.name(), "parent-name" | "resolved"))
    }) {
        return Err(Error::Unsupported);
    }
    let resolved = match node.attribute((LOEXT, "resolved")) {
        Some("true" | "1") => true,
        None | Some("false" | "0") => false,
        _ => return Err(Error::Unsupported),
    };
    let (author, created_unix_ms) = metadata(node, budget)?;
    let mut value = String::new();
    let mut first = true;
    for child in node.children().filter(Node::is_element) {
        if matches!(
            (child.tag_name().namespace(), child.tag_name().name()),
            (Some(DC), "creator" | "date") | (Some(META), "creator-initials" | "date-string")
        ) {
            continue;
        }
        if !child.has_tag_name((TEXT, "p"))
            || !child
                .descendants()
                .skip(1)
                .all(|n| text::plain(n) || n.has_tag_name((TEXT, "span")))
        {
            return Err(Error::Unsupported);
        }
        let line = text::read(child, *budget)?;
        charge(budget, line.len() + usize::from(!first))?;
        value
            .try_reserve(line.len() + 1)
            .map_err(|_| Error::Limit)?;
        if !first {
            value.push('\n');
        }
        first = false;
        value.push_str(&line);
    }
    if value.trim().is_empty() {
        return Err(Error::Unsupported);
    }
    if let Some(parent) = node.attribute((LOEXT, "parent-name")) {
        let &(root, which) = parents.get(parent).ok_or(Error::Unsupported)?;
        let item = &mut result[root];
        if item.marks[0].bytes != pair.bytes || (resolved && !item.thread.resolved) {
            return Err(Error::Unsupported);
        }
        charge(budget, size_of::<CommentReply>())?;
        parents.insert(name, (root, Some(item.thread.replies.len())));
        item.thread
            .replies
            .try_reserve(1)
            .map_err(|_| Error::Limit)?;
        item.thread.replies.push(CommentReply {
            author,
            created_unix_ms,
            text: value,
            parent: which,
        });
        item.marks.push(pair);
    } else {
        charge(budget, size_of::<Comment>() + size_of::<CommentThread>())?;
        let target = CommentTarget::Text {
            paragraph: id,
            bytes: pair.bytes.clone(),
        };
        parents.insert(name, (result.len(), None));
        result.try_reserve(1).map_err(|_| Error::Limit)?;
        result.push(Discussion {
            root: Comment {
                target,
                author,
                created_unix_ms,
                text: value,
            },
            thread: CommentThread {
                resolved,
                replies: Vec::new(),
            },
            marks: vec![pair],
        });
    }
    Ok(())
}

pub(super) fn index(model: &Model) -> Result<BTreeMap<ObjectId, Vec<CommentId>>> {
    let mut result = BTreeMap::<ObjectId, Vec<CommentId>>::new();
    for (id, comment) in model.comments() {
        let CommentTarget::Text { paragraph, .. } = comment.target else {
            return Err(Error::Unrepresentable);
        };
        result.entry(paragraph).or_default().push(id);
    }
    Ok(result)
}

fn create(
    name: &str,
    parent: Option<&str>,
    resolved: bool,
    author: &str,
    time: i64,
    value: &str,
) -> Result<(String, String)> {
    let mut ext = String::new();
    if parent.is_some() || resolved {
        ext.push_str(&format!(r#" xmlns:loext="{LOEXT}""#));
        if let Some(parent) = parent {
            ext.push_str(&format!(r#" loext:parent-name="{}""#, escape(parent)?));
        }
        if resolved {
            ext.push_str(r#" loext:resolved="true""#);
        }
    }
    let mut content = metadata_xml(author, time)?;
    for line in value.split('\n') {
        content.push_str(&text::paragraph(line)?);
        if content.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
    }
    let name = escape(name)?;
    let start = format!(
        r#"<office:annotation xmlns:office="{OFFICE}" office:name="{name}"{ext}>{content}</office:annotation>"#
    );
    let end = format!(r#"<office:annotation-end xmlns:office="{OFFICE}" office:name="{name}"/>"#);
    Ok((start, end))
}

fn retain(pair: &Pair<'_, '_>, resolved: bool, changed: bool) -> Result<(String, String)> {
    let mut edits = Edits::default();
    if changed {
        let value = if resolved { "true" } else { "false" };
        properties::attributes(
            pair.open,
            LOEXT,
            "loext",
            &[("resolved", Some(value))],
            &mut edits,
        )?;
    }
    Ok((
        edits.apply_node(pair.open)?,
        raw(pair.close.ok_or(Error::Unsupported)?).to_owned(),
    ))
}

pub(super) fn marks(
    comment: &Comment,
    thread: &CommentThread,
    old: Option<&Discussion<'_, '_>>,
    extended: bool,
    names: &mut Names,
    marks: &mut Vec<Mark>,
) -> Result<()> {
    let CommentTarget::Text { bytes, .. } = &comment.target else {
        return Err(Error::Unrepresentable);
    };
    if !extended && (thread.resolved || !thread.replies.is_empty()) {
        return Err(Error::Unrepresentable);
    }
    if let Some(source) = old
        && (source.root.text != comment.text
            || source.root.author != comment.author
            || source.root.created_unix_ms != comment.created_unix_ms
            || !thread.replies.starts_with(&source.thread.replies))
    {
        return Err(Error::Unrepresentable);
    }
    let changed = old.is_some_and(|s| s.thread.resolved != thread.resolved);
    let mut keys = Vec::<String>::new();
    keys.try_reserve(thread.replies.len() + 1)
        .map_err(|_| Error::Limit)?;
    for index in 0..=thread.replies.len() {
        let (start, end) = if let Some(pair) = old.and_then(|item| item.marks.get(index)) {
            keys.push(key(pair.open, (OFFICE, "name"))?.to_owned());
            retain(pair, thread.resolved, changed)?
        } else {
            let name = names.next("eocComment")?;
            let result = if index == 0 {
                create(
                    &name,
                    None,
                    thread.resolved,
                    &comment.author,
                    comment.created_unix_ms,
                    &comment.text,
                )?
            } else {
                let reply = &thread.replies[index - 1];
                let parent = reply.parent.map_or(0, |v| v + 1);
                let parent = keys.get(parent).ok_or(Error::Unrepresentable)?;
                create(
                    &name,
                    Some(parent),
                    thread.resolved,
                    &reply.author,
                    reply.created_unix_ms,
                    &reply.text,
                )?
            };
            keys.push(name);
            result
        };
        marks.push(Mark {
            bytes: bytes.clone(),
            start,
            end,
        });
    }
    Ok(())
}
