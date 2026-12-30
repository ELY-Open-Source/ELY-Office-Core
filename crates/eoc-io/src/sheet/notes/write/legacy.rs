use super::*;
use crate::sheet::update::insert_attr;

const XML: &str = "http://www.w3.org/XML/1998/namespace";

pub(super) fn sole_content(input: &Legacy<'_, '_>) -> bool {
    let parent = input.list.document().root_element();
    parent
        .attributes()
        .all(|a| a.namespace() == Some(MC) && a.name() == "Ignorable")
        && parent
            .children()
            .filter(Node::is_element)
            .eq([input.authors, input.list])
        && [parent, input.authors, input.list].into_iter().all(|n| {
            n.children().all(|c| {
                c.is_element() || c.is_text() && c.text().is_some_and(|s| s.trim().is_empty())
            })
        })
        && input.list.attributes().len() == 0
        && input.list.children().filter(Node::is_element).count() == input.entries.len()
        && input.authors.attributes().len() == 0
        && input.authors.children().filter(Node::is_element).all(|n| {
            n.has_tag_name("author")
                && n.tag_name().namespace() == parent.tag_name().namespace()
                && n.attributes().len() == 0
                && strings::plain_value(n)
        })
}

fn new_note(note: Item<'_>, author: usize, class: Conformance) -> Result<String> {
    let ns = class.sheet();
    let key = reference(note.cell.0, note.cell.1);
    let text = strings::encode(&note.data.text)?;
    let shown = class == Conformance::Strict && note.visible == Some(true);
    let time = note.data.created_unix_ms;
    let mut extra = String::new();
    if shown || time != 0 {
        extra = format!(r#" xmlns:mc="{MC}" xmlns:en="{EXTRA}" mc:Ignorable="en""#);
        if shown {
            extra.push_str(r#" en:visible="1""#);
        }
        if time != 0 {
            extra.push_str(&format!(
                r#" en:created="{}""#,
                crate::timestamp::format(time)?
            ));
        }
    }
    Ok(format!(
        r#"<comment xmlns="{ns}" ref="{key}" authorId="{author}"{extra}><text><t xml:space="preserve">{text}</t></text></comment>"#
    ))
}

fn free(node: Node<'_, '_>, base: &str) -> Result<String> {
    (0..=u16::MAX)
        .map(|n| {
            if n == 0 {
                base.to_owned()
            } else {
                format!("{base}{n}")
            }
        })
        .find(|name| node.lookup_namespace_uri(Some(name)).is_none())
        .ok_or(Error::Limit)
}

fn visible(node: Node<'_, '_>, shown: bool, edits: &mut Edits) -> Result<()> {
    if let Some(attr) = node.attribute_node((EXTRA, "visible")) {
        edits.replace(attr.range_value(), u8::from(shown).to_string());
        return Ok(());
    }
    if !shown {
        return Ok(());
    }
    let en = free(node, "en")?;
    let mut declaration = format!(r#" xmlns:{en}="{EXTRA}" {en}:visible="1""#);
    if let Some(attr) = node.attribute_node((MC, "Ignorable")) {
        edits.replace(
            attr.range_value(),
            format!("{} {en}", xml::escape(attr.value())?),
        );
    } else {
        let mc = free(node, "mc")?;
        declaration.push_str(&format!(r#" xmlns:{mc}="{MC}" {mc}:Ignorable="{en}""#));
    }
    insert_attr(edits, node, declaration)
}

fn replace_value(node: Node<'_, '_>, value: &str, edits: &mut Edits) -> Result<()> {
    if node.children().any(|n| !n.is_text()) {
        return Err(Error::Unrepresentable);
    }
    if value.trim().len() != value.len() {
        if let Some(space) = node.attribute_node((XML, "space")) {
            edits.replace(space.range_value(), "preserve".into());
        } else {
            insert_attr(edits, node, r#" xml:space="preserve""#.into())?;
        }
    }
    edits.set_inner(node, strings::encode(value)?)
}

fn replace_text(node: Node<'_, '_>, old: &str, new: &str, edits: &mut Edits) -> Result<()> {
    let text = one(node, "text")?;
    let ns = text.tag_name().namespace().ok_or(Error::InvalidXml)?;
    if text.parent() != Some(node)
        || text
            .children()
            .filter(Node::is_element)
            .any(|n| !n.has_tag_name((ns, "t")) && !n.has_tag_name((ns, "r")))
        || legacy_text(text)? != old
        || new.encode_utf16().take(32_768).count() > 32_767
    {
        return Err(Error::Unrepresentable);
    }
    if let Some(t) = child(text, "t")? {
        return replace_value(t, new, edits);
    }
    // Only replace characters owned by one run, keeping the other runs and their formatting.
    let prefix: usize = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .map(|(ch, _)| ch.len_utf8())
        .sum();
    let suffix: usize = old[prefix..]
        .chars()
        .rev()
        .zip(new[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(ch, _)| ch.len_utf8())
        .sum();
    let mut offset = 0;
    for run in children(text, "r") {
        let t = one(run, "t")?;
        let end = offset + strings::value(t)?.len();
        if offset <= prefix && old.len() - suffix <= end {
            let after = new.len() - (old.len() - end);
            if t.parent() != Some(run) {
                return Err(Error::Unrepresentable);
            }
            return replace_value(
                t,
                new.get(offset..after).ok_or(Error::Unrepresentable)?,
                edits,
            );
        }
        offset = end;
    }
    if old.is_empty() {
        let value = strings::encode(new)?;
        return edits.append(
            text,
            format!(r#"<t xmlns="{ns}" xml:space="preserve">{value}</t>"#),
        );
    }
    Err(Error::Unrepresentable)
}

fn simple_transfer(node: Node<'_, '_>) -> Result<bool> {
    let text = one(node, "text")?;
    Ok(node.attributes().all(|a| match a.namespace() {
        None => matches!(a.name(), "ref" | "authorId"),
        Some(EXTRA) => matches!(a.name(), "visible" | "created"),
        Some(MC) => a.name() == "Ignorable",
        _ => false,
    }) && node.children().filter(Node::is_element).eq([text])
        && text.attributes().len() == 0
        && child(text, "t")?.is_some_and(|t| {
            strings::plain_value(t) && text.children().filter(Node::is_element).eq([t])
        }))
}

pub(super) fn apply(input: &Legacy<'_, '_>, plan: &Plan<'_>, class: Conformance) -> Result<String> {
    let authors = input.authors;
    let list = input.list;
    let parent = list.document().root_element();
    if authors.parent() != Some(parent) || list.parent() != Some(parent) {
        return Err(Error::Unrepresentable);
    }
    let mut edits = Edits::default();
    for (&at, &node) in &input.entries {
        if plan.copy && node.attributes().any(|a| a.name() == "uid") {
            return Err(Error::Unrepresentable);
        }
        let Some(change) = plan.changes.get(&at) else {
            continue;
        };
        if node.parent() != Some(list) {
            return Err(Error::Unrepresentable);
        }
        let Some(next) = change.next else {
            if change.transfer && !simple_transfer(node)? {
                return Err(Error::Unrepresentable);
            }
            edits.replace(node.range(), String::new());
            continue;
        };
        if at != next.cell {
            if child(node, "commentPr")?.is_some() {
                return Err(Error::Unrepresentable);
            }
            set_attribute(
                node,
                "ref",
                &reference(next.cell.0, next.cell.1),
                &mut edits,
            )?;
        }
        let previous = change.previous;
        if previous.data.text != next.data.text {
            replace_text(node, &previous.data.text, &next.data.text, &mut edits)?;
        }
        if previous.visible != next.visible
            && (class == Conformance::Strict || node.has_attribute((EXTRA, "visible")))
        {
            visible(
                node,
                next.visible.ok_or(Error::Unrepresentable)?,
                &mut edits,
            )?;
        }
    }
    let ns = class.sheet();
    let mut new_authors = String::new();
    let mut new_comments = String::new();
    let mut ids: BTreeMap<_, _> = input
        .names
        .iter()
        .enumerate()
        .map(|(i, s)| (s.as_str(), i))
        .collect();
    let mut count = input.names.len();
    for &note in plan.added.values() {
        let author = note.data.author.as_str();
        if threads::marker(author)?.is_some() {
            return Err(Error::Unrepresentable);
        }
        let index = if let Some(&i) = ids.get(author) {
            i
        } else {
            let encoded = strings::encode(author)?;
            push(
                &mut new_authors,
                &format!(r#"<author xmlns="{ns}">{encoded}</author>"#),
            )?;
            ids.insert(author, count);
            count += 1;
            count - 1
        };
        push(&mut new_comments, &new_note(note, index, class)?)?;
    }
    if !new_authors.is_empty() {
        edits.append(authors, new_authors)?;
    }
    if !new_comments.is_empty() {
        edits.append(list, new_comments)?;
    }
    edits.apply(list.document().input_text())
}
