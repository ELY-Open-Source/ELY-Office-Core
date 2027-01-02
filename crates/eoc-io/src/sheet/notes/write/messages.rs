//! Threaded comments, the people who wrote them and the note that stands for a thread in older versions.
use eoc_model::CommentReply;
use sha2::{Digest, Sha256};

use super::*;
use crate::sheet::notes::threads::{Entry, NS, guid, index};

/// What Excel itself writes above the messages in the note of a thread.
const INTRO: &str = "[Threaded comment]\n\nYour version of Excel allows you to read this threaded comment; however, any edits to it will get removed if the file is opened in a newer version of Excel. Learn more: https://go.microsoft.com/fwlink/?linkid=870924";

pub(super) fn placeholder(item: &Item<'_>) -> String {
    let mut text = format!("{INTRO}\n\nComment:\n    {}", item.data.text);
    for reply in &item.thread.replies {
        text.push_str("\nReply:\n    ");
        text.push_str(&reply.text);
    }
    let mut units = 0;
    let end = text.char_indices().find(|(_, c)| {
        units += c.len_utf16();
        units > 32_767
    });
    if let Some((end, _)) = end {
        text.truncate(end);
    }
    text
}

fn preserve(text: &str) -> &'static str {
    if text.trim().len() == text.len() {
        ""
    } else {
        r#" xml:space="preserve""#
    }
}

/// Ids of messages and people, which are unique in the workbook.
pub(in crate::sheet::notes) struct Ids {
    used: BTreeSet<String>,
    people: BTreeMap<String, String>,
    path: Option<String>,
    added: String,
}

impl Ids {
    pub(in crate::sheet::notes) fn read(book: &Opc<'_>) -> Result<Self> {
        let mut used = BTreeSet::new();
        for (from, links) in &book.links {
            for link in links
                .values()
                .filter(|link| !link.external && link.matches(book.class, "threadedComment"))
            {
                let doc = part(book, &link.internal(from, book.parts)?, THREADS)?;
                for id in doc.descendants().filter_map(|n| n.attribute("id")) {
                    used.insert(id.to_ascii_uppercase());
                }
            }
        }
        let mut people = BTreeMap::new();
        let path = book.single_related(book.main, "person")?;
        if let Some(path) = &path {
            let doc = part(book, path, PERSONS)?;
            for person in children(root(&doc, NS, "personList")?, "person") {
                let id = guid(required(person, "id")?)?;
                used.insert(id.clone());
                // A name alone must not pass for an account of an identity provider.
                if matches!(person.attribute("providerId"), None | Some("None")) {
                    let name = strings::decode(required(person, "displayName")?)?;
                    people.entry(name).or_insert(id);
                }
            }
        }
        Ok(Self {
            used,
            people,
            path,
            added: String::new(),
        })
    }

    /// The same content gets the same id, so saving twice gives the same file.
    pub(in crate::sheet::notes) fn create(&mut self, seed: &[&str]) -> String {
        let mut hash = Sha256::new();
        for text in seed {
            hash.update((text.len() as u64).to_le_bytes());
            hash.update(text);
        }
        let value = hash.finalize()[..16]
            .iter()
            .fold(0_u128, |value, &byte| value << 8 | u128::from(byte));
        self.free(value & !(0xf << 76 | 0x3 << 62) | 0x8 << 76 | 0x2 << 62)
    }

    /// The next id. Excel sorts messages of the same time by their ids.
    fn after(&mut self, id: &str) -> Result<String> {
        let digits: String = id.chars().filter(char::is_ascii_hexdigit).collect();
        let value = u128::from_str_radix(&digits, 16).map_err(|_| Error::InvalidXml)?;
        Ok(self.free(value.wrapping_add(1)))
    }

    fn free(&mut self, mut value: u128) -> String {
        loop {
            let id = format!("{value:032X}");
            let id = format!(
                "{{{}-{}-{}-{}-{}}}",
                &id[..8],
                &id[8..12],
                &id[12..16],
                &id[16..20],
                &id[20..]
            );
            if self.used.insert(id.clone()) {
                return id;
            }
            value = value.wrapping_add(1);
        }
    }

    fn person(&mut self, name: &str) -> Result<String> {
        if let Some(id) = self.people.get(name) {
            return Ok(id.clone());
        }
        let id = self.create(&["person", name]);
        let shown = strings::encode(name)?;
        push(
            &mut self.added,
            &format!(
                r#"<person xmlns="{NS}" displayName="{shown}" id="{id}" userId="{shown}" providerId="None"/>"#
            ),
        )?;
        self.people.insert(name.to_owned(), id.clone());
        Ok(id)
    }

    pub(super) fn write(self, book: &Opc<'_>, out: &mut Parts) -> Result<()> {
        if self.added.is_empty() {
            return Ok(());
        }
        let Some(path) = self.path else {
            let xml = format!(r#"<personList xmlns="{NS}">{}</personList>"#, self.added);
            return opc::attach_part(
                book,
                out,
                book.main,
                "person",
                "xml",
                PERSONS,
                xml.into_bytes(),
            )
            .map(drop);
        };
        let doc = part(book, &path, PERSONS)?;
        let mut edits = Edits::default();
        edits.append(root(&doc, NS, "personList")?, self.added)?;
        out.set(&path, edits.apply(doc.input_text())?)
    }
}

struct Writer<'a> {
    path: &'a str,
    ids: &'a mut Ids,
    xml: String,
}

#[derive(Clone, Copy)]
struct Message<'a> {
    author: &'a str,
    created: i64,
    text: &'a str,
}

impl<'a> Message<'a> {
    fn reply(reply: &'a CommentReply) -> Self {
        Self {
            author: &reply.author,
            created: reply.created_unix_ms,
            text: &reply.text,
        }
    }
}

impl Writer<'_> {
    fn message(
        &mut self,
        at: Cell,
        message: Message<'_>,
        id: &str,
        parent: Option<&str>,
        done: bool,
    ) -> Result<()> {
        let cell = reference(at.0, at.1);
        let person = self.ids.person(message.author)?;
        let mut extra = String::new();
        if message.created != 0 {
            // Excel takes the current time for any other number of decimals.
            let time = crate::timestamp::format(message.created)?;
            let time = time.trim_end_matches('Z');
            let (time, decimals) = time.split_once('.').unwrap_or((time, "00"));
            let decimals = decimals.get(..2).ok_or(Error::Unrepresentable)?;
            extra = format!(r#" dT="{time}.{decimals}""#);
        }
        let mut last = String::new();
        if let Some(parent) = parent {
            last = format!(r#" parentId="{parent}""#);
        }
        if done {
            last.push_str(r#" done="1""#);
        }
        push(
            &mut self.xml,
            &format!(
                r#"<threadedComment xmlns="{NS}" ref="{cell}"{extra} personId="{person}" id="{id}"{last}><text{}>{}</text></threadedComment>"#,
                preserve(message.text),
                strings::encode(message.text)?
            ),
        )
    }

    fn id(&mut self, at: Cell, message: Message<'_>, parent: &str) -> String {
        let (cell, time) = (reference(at.0, at.1), message.created.to_string());
        let Message { author, text, .. } = message;
        self.ids
            .create(&["message", self.path, &cell, author, &time, text, parent])
    }

    /// `ids` holds the first message and the replies before `known`.
    fn replies(&mut self, item: &Item<'_>, mut ids: Vec<String>, known: usize) -> Result<()> {
        let replies = &item.thread.replies;
        for (index, reply) in replies.iter().enumerate().skip(known) {
            let parent = ids
                .get(reply.parent.map_or(0, |index| index + 1))
                .ok_or(Error::Unrepresentable)?
                .clone();
            let message = Message::reply(reply);
            let before = index
                .checked_sub(1)
                .map_or(item.data.created_unix_ms, |last| {
                    replies[last].created_unix_ms
                });
            let last = ids.last().ok_or(Error::Unrepresentable)?;
            let id = if message.created / 10 <= before / 10 {
                self.ids.after(last)?
            } else {
                self.id(item.cell, message, &parent)
            };
            self.message(item.cell, message, &id, Some(&parent), false)?;
            ids.push(id);
        }
        Ok(())
    }

    fn thread(&mut self, item: &Item<'_>) -> Result<String> {
        let message = Message {
            author: &item.data.author,
            created: item.data.created_unix_ms,
            text: &item.data.text,
        };
        let id = self.id(item.cell, message, "");
        self.message(item.cell, message, &id, None, item.thread.resolved)?;
        self.replies(item, vec![id.clone()], 0)?;
        Ok(id)
    }
}

/// Whether a message holds nothing that a new one for the same content would lack.
fn plain(node: Node<'_, '_>) -> bool {
    node.children()
        .filter(Node::is_element)
        .all(|n| n.has_tag_name((NS, "text")))
        && node.attributes().all(|a| {
            a.namespace().is_none()
                && ["ref", "dT", "personId", "id", "parentId", "done"].contains(&a.name())
        })
}

fn replace_text(node: Node<'_, '_>, old: &str, new: &str, edits: &mut Edits) -> Result<()> {
    let text = child(node, "text")?
        .filter(|n| n.parent() == Some(node))
        .ok_or(Error::Unrepresentable)?;
    legacy::replace_value(text, new, edits)?;
    let Some(mentions) = child(node, "mentions")? else {
        return Ok(());
    };
    // A mention names a place in the text. It stays only where that place is unchanged.
    let mut end = 0;
    for mention in children(mentions, "mention") {
        let start = number(required(mention, "startIndex")?)?;
        end = end.max(start.saturating_add(number(required(mention, "length")?)?));
    }
    let head = |text: &str| -> Vec<u16> { text.encode_utf16().take(end as usize).collect() };
    if head(old) != head(new) {
        edits.replace(mentions.range(), String::new());
    }
    Ok(())
}

fn change(
    entries: &[Entry<'_, '_>],
    previous: Item<'_>,
    next: Item<'_>,
    writer: &mut Writer<'_>,
    edits: &mut Edits,
) -> Result<()> {
    let first = entries.first().ok_or(Error::InvalidXml)?.node;
    if previous.cell != next.cell {
        let key = reference(next.cell.0, next.cell.1);
        for entry in entries {
            set_attribute(entry.node, "ref", &key, edits)?;
        }
    }
    if previous.data.text != next.data.text {
        replace_text(first, &previous.data.text, &next.data.text, edits)?;
    }
    if previous.thread.resolved != next.thread.resolved {
        let done = if next.thread.resolved { "1" } else { "0" };
        set_attribute(first, "done", done, edits)?;
    }
    let ids = entries
        .iter()
        .map(|entry| guid(required(entry.node, "id")?))
        .collect::<Result<Vec<_>>>()?;
    let known = previous.thread.replies.len();
    writer.replies(&next, ids, known)
}

/// Saves the threads of a sheet. Gives their old cells and the ids of the new ones.
pub(super) fn write(
    book: &Opc<'_>,
    out: &mut Parts,
    path: &str,
    input: &Sources,
    comments: &Legacy<'_, '_>,
    plan: &Plan<'_>,
    ids: &mut Ids,
) -> Result<(BTreeSet<Cell>, BTreeMap<Cell, String>)> {
    let blank = format!(r#"<ThreadedComments xmlns="{NS}"/>"#);
    let doc = match &input.threads {
        Some(source) => part(book, source, THREADS)?,
        None => xml::parse(&blank)?,
    };
    let list = doc.root_element();
    let mut edits = Edits::default();
    let mut writer = Writer {
        path,
        ids,
        xml: String::new(),
    };
    let mut seen = BTreeSet::new();
    let mut removed = 0;
    for (at, entries) in index(&doc, &comments.placeholders, &mut BTreeSet::new())? {
        seen.insert(at);
        let Some(planned) = plan.changes.get(&at) else {
            continue;
        };
        if entries
            .iter()
            .any(|entry| entry.node.parent() != Some(list))
        {
            return Err(Error::Unrepresentable);
        }
        let Some(next) = planned.next else {
            if planned.transfer && !entries.iter().all(|entry| plain(entry.node)) {
                return Err(Error::Unrepresentable);
            }
            for entry in &entries {
                edits.replace(entry.node.range(), String::new());
            }
            removed += entries.len();
            continue;
        };
        change(&entries, planned.previous, next, &mut writer, &mut edits)?;
    }
    let mut roots = BTreeMap::new();
    for item in plan.added.values().filter(|item| item.visible.is_none()) {
        roots.insert(item.cell, writer.thread(item)?);
    }
    let added = writer.xml;
    if let Some(source) = &input.threads {
        let left = list.children().filter(Node::is_element).count() - removed;
        if removed > 0 && left == 0 && added.is_empty() && !book.links.contains_key(source) {
            detach(book, out, path, source, THREADS)?;
            return Ok((seen, roots));
        }
        if !added.is_empty() {
            edits.append(list, added)?;
        }
        let changed = edits.apply(doc.input_text())?;
        if changed != doc.input_text() {
            out.set(source, changed)?;
        }
    } else if !added.is_empty() {
        edits.append(list, added)?;
        let xml = edits.apply(doc.input_text())?;
        opc::attach_part(
            book,
            out,
            path,
            "threadedComment",
            "xml",
            THREADS,
            xml.into_bytes(),
        )?;
    }
    Ok((seen, roots))
}
