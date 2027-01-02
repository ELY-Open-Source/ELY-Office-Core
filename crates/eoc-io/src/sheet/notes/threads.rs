use eoc_model::{CommentReply, CommentThread};

use super::*;

pub(super) const NS: &str =
    "http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments";

pub(super) fn guid(value: &str) -> Result<String> {
    let body = value
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .ok_or(Error::InvalidXml)?;
    if body.len() != 36
        || !body.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
    {
        return Err(Error::InvalidXml);
    }
    Ok(value.to_ascii_uppercase())
}

// MS-XLSX 2.3.7.3 pairs the legacy placeholder by its author's tc={GUID} token.
pub(super) fn marker(name: &str) -> Result<Option<String>> {
    let mut found = None;
    for (i, _) in name.match_indices("tc={") {
        if let Some(value) = name.get(i + 3..i + 41)
            && let Ok(key) = guid(value)
            && found.replace(key).is_some()
        {
            return Err(Error::Unsupported);
        }
    }
    Ok(found)
}

pub(super) fn people(book: &Opc<'_>) -> Result<BTreeMap<String, String>> {
    let path = book
        .single_related(book.main, "person")?
        .ok_or(Error::InvalidPackage)?;
    let doc = part(book, &path, PERSONS)?;
    let list = root(&doc, NS, "personList")?;
    let mut people = BTreeMap::new();
    for p in children(list, "person") {
        let id = guid(required(p, "id")?)?;
        let name = strings::decode(required(p, "displayName")?)?;
        if people.insert(id, name).is_some() {
            return Err(Error::InvalidXml);
        }
    }
    Ok(people)
}

pub(super) struct Entry<'a, 'i> {
    pub(super) node: Node<'a, 'i>,
    parent: Option<usize>,
}

type Groups<'a, 'i> = BTreeMap<Cell, Vec<Entry<'a, 'i>>>;

pub(super) fn index<'a, 'i>(
    doc: &'a Document<'i>,
    placeholders: &BTreeMap<String, Cell>,
    seen: &mut BTreeSet<String>,
) -> Result<Groups<'a, 'i>> {
    let root = root(doc, NS, "ThreadedComments")?;
    let mut nodes = Vec::new();
    let mut by_id = BTreeMap::new();
    for node in children(root, "threadedComment") {
        let id = guid(required(node, "id")?)?;
        if !seen.insert(id.clone()) {
            return Err(Error::InvalidXml);
        }
        let at = node.attribute("ref").map(address).transpose()?;
        let parent = node.attribute("parentId").map(guid).transpose()?;
        by_id.insert(id.clone(), nodes.len());
        nodes.push((node, id, at, parent));
    }
    let mut waiting = vec![Vec::new(); nodes.len()];
    let mut ready = BTreeSet::new();
    let mut parents = vec![None; nodes.len()];
    let mut matched = 0;
    for (i, (_, id, _, parent)) in nodes.iter().enumerate() {
        if let Some(parent) = parent {
            let p = *by_id.get(parent).ok_or(Error::InvalidXml)?;
            parents[i] = Some(p);
            waiting[p].push(i);
        } else {
            if placeholders.contains_key(id) {
                matched += 1;
            }
            ready.insert(i);
        }
    }
    if matched != placeholders.len() {
        return Err(Error::InvalidXml);
    }
    // Iterative topological order also handles a reply preceding its parent in the part.
    let mut placed: Vec<Option<(Cell, Option<Cell>, usize)>> = vec![None; nodes.len()];
    let mut groups: Groups<'_, '_> = BTreeMap::new();
    while let Some(i) = ready.pop_first() {
        let (node, id, at, _) = &nodes[i];
        let (cell, raw, parent) = if let Some(p) = parents[i] {
            let (cell, raw, slot) = placed[p].ok_or(Error::InvalidXml)?;
            if at.is_some() && *at != raw && *at != Some(cell) {
                return Err(Error::Unsupported);
            }
            (cell, raw, slot.checked_sub(1))
        } else {
            let cell = placeholders
                .get(id)
                .copied()
                .or(*at)
                .ok_or(Error::InvalidXml)?;
            if groups.contains_key(&cell) {
                return Err(Error::InvalidXml);
            }
            (cell, *at, None)
        };
        let group = groups.entry(cell).or_default();
        placed[i] = Some((cell, raw, group.len()));
        group.push(Entry {
            node: *node,
            parent,
        });
        ready.extend(waiting[i].iter().copied());
    }
    if placed.iter().any(Option::is_none) {
        return Err(Error::InvalidXml);
    }
    Ok(groups)
}

fn timestamp(value: &str) -> Result<i64> {
    // Preserve the full dT attribute in the part, project only whole milliseconds.
    if let Some(s) = value
        .get(20..)
        .filter(|_| value.as_bytes().get(19) == Some(&b'.'))
    {
        let digits = s.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 3 {
            return crate::timestamp::parse(&format!("{}{}", &value[..23], &s[digits..]));
        }
    }
    crate::timestamp::parse(value)
}

pub(super) fn read(
    groups: Groups<'_, '_>,
    people: &BTreeMap<String, String>,
    sheet: ObjectId,
    model: &mut Model,
    remaining: &mut usize,
) -> Result<()> {
    for (at, group) in groups {
        let mut thread = CommentThread::default();
        let mut comment = None;
        for entry in group {
            let node = entry.node;
            let name = people
                .get(&guid(required(node, "personId")?)?)
                .ok_or(Error::InvalidPackage)?;
            let created_unix_ms = node
                .attribute("dT")
                .map(timestamp)
                .transpose()?
                .unwrap_or(0);
            let text = child(node, "text")?
                .map(strings::value)
                .transpose()?
                .unwrap_or_default();
            let done = constraints::flag(node, "done")?;
            spend(remaining, name, &text)?;
            if comment.is_none() {
                thread.resolved = done.unwrap_or(false);
                comment = Some(Comment {
                    target: target(sheet, at),
                    author: name.clone(),
                    created_unix_ms,
                    text,
                });
            } else {
                thread.replies.push(CommentReply {
                    author: name.clone(),
                    created_unix_ms,
                    text,
                    parent: entry.parent,
                });
            }
        }
        model.record_cell_thread(comment.ok_or(Error::InvalidXml)?, thread)?;
    }
    Ok(())
}

/// New ids for the messages of a sheet that is copied.
pub(in crate::sheet) fn fresh_ids(
    book: &Opc<'_>,
    from: &str,
    to: &str,
) -> Result<BTreeMap<String, String>> {
    let Some(path) = book.single_related(from, "threadedComment")? else {
        return Ok(BTreeMap::new());
    };
    let mut ids = super::write::messages::Ids::read(book)?;
    let doc = part(book, &path, THREADS)?;
    children(root(&doc, NS, "ThreadedComments")?, "threadedComment")
        .map(|node| {
            let id = guid(required(node, "id")?)?;
            let new = ids.create(&["copy", to, &id]);
            Ok((id, new))
        })
        .collect()
}

pub(in crate::sheet) fn rename_ids(text: &str, ids: &BTreeMap<String, String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let known = rest
            .get(..38)
            .and_then(|id| ids.get(&id.to_ascii_uppercase()));
        let (next, length) = known.map_or(("{", 1), |id| (id, 38));
        out.push_str(next);
        rest = &rest[length..];
    }
    out.push_str(rest);
    out
}
