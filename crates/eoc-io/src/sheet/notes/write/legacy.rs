use super::*;
use crate::sheet::update::insert_attr;
use crate::spread::spread;

const REVISION: &str = "http://schemas.microsoft.com/office/spreadsheetml/2014/revision";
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

fn new_note(
    note: Item<'_>,
    author: usize,
    class: Conformance,
    thread: Option<&str>,
    shape: Option<&u32>,
) -> Result<String> {
    let ns = class.sheet();
    let key = reference(note.cell.0, note.cell.1);
    let shape = shape.copied().unwrap_or(0);
    if let Some(id) = thread {
        let text = strings::encode(&messages::placeholder(&note))?;
        return Ok(format!(
            r#"<comment xmlns="{ns}" xmlns:mc="{MC}" xmlns:xr="{REVISION}" mc:Ignorable="xr" ref="{key}" authorId="{author}" shapeId="{shape}" xr:uid="{id}"><text><t xml:space="preserve">{text}</t></text></comment>"#
        ));
    }
    let text = strings::encode(&note.data.text)?;
    let shown = class == Conformance::Strict && note.visible == Some(true);
    let time = note.data.created_unix_ms;
    let mut extra = String::new();
    if shown || time != 0 {
        extra.push_str(&format!(
            r#" xmlns:mc="{MC}" xmlns:en="{EXTRA}" mc:Ignorable="en""#
        ));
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
        r#"<comment xmlns="{ns}" ref="{key}" authorId="{author}" shapeId="{shape}"{extra}><text><t xml:space="preserve">{text}</t></text></comment>"#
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

pub(super) fn replace_value(node: Node<'_, '_>, value: &str, edits: &mut Edits) -> Result<()> {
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
    let runs = children(text, "r").collect::<Vec<_>>();
    let mut nodes = Vec::with_capacity(runs.len());
    let mut ranges = Vec::with_capacity(runs.len());
    let mut offset = 0;
    for &run in &runs {
        let t = one(run, "t")?;
        if t.parent() != Some(run) || run.parent() != Some(text) {
            return Err(Error::Unrepresentable);
        }
        let end = offset + strings::value(t)?.len();
        nodes.push(t);
        ranges.push(offset..end);
        offset = end;
    }
    if !runs.is_empty() {
        let mut left = runs.len();
        let changes = spread(old, new, &ranges);
        for ((run, t), value) in runs.iter().zip(nodes).zip(changes) {
            let Some(value) = value else { continue };
            if value.is_empty() && left > 1 {
                edits.replace(run.range(), String::new());
                left -= 1;
            } else {
                replace_value(t, &value, edits)?;
            }
        }
        return Ok(());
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

/// Moves the place of the box that the comment itself may hold besides the shape.
pub(super) fn move_anchor(
    node: Node<'_, '_>,
    from: Cell,
    to: Cell,
    edits: &mut Edits,
) -> Result<()> {
    for anchor in node
        .descendants()
        .filter(|n| matches!(n.tag_name().name(), "anchor" | "twoCellAnchor"))
    {
        for (name, limit, from, to) in [("row", ROWS, from.0, to.0), ("col", COLUMNS, from.1, to.1)]
        {
            let places = anchor
                .descendants()
                .filter(|n| n.tag_name().name() == name)
                .map(|n| Ok((n, number(n.text().unwrap_or_default().trim())?)))
                .collect::<Result<Vec<_>>>()?;
            let first = places.iter().map(|p| p.1).min().unwrap_or(0);
            let last = places.iter().map(|p| p.1).max().unwrap_or(0);
            let delta = (i64::from(to) - i64::from(from))
                .clamp(-i64::from(first), i64::from(limit.saturating_sub(last + 1)));
            for (node, value) in places {
                edits.set_inner(node, (i64::from(value) + delta).to_string())?;
            }
        }
    }
    Ok(())
}

fn set_box(node: Node<'_, '_>, shape: Option<&u32>, edits: &mut Edits) -> Result<()> {
    shape.map_or(Ok(()), |shape| {
        set_attribute(node, "shapeId", &shape.to_string(), edits)
    })
}

fn carry(
    carried: &Carried<'_>,
    note: Item<'_>,
    author: usize,
    class: Conformance,
    shape: Option<&u32>,
) -> Result<String> {
    let doc = xml::parse(&carried.comment)?;
    let node = doc.root_element();
    let previous = carried.previous;
    let mut edits = Edits::default();
    let key = reference(note.cell.0, note.cell.1);
    set_attribute(node, "ref", &key, &mut edits)?;
    set_attribute(node, "authorId", &author.to_string(), &mut edits)?;
    set_box(node, shape, &mut edits)?;
    move_anchor(node, previous.cell, note.cell, &mut edits)?;
    if previous.data.text != note.data.text {
        replace_text(node, &previous.data.text, &note.data.text, &mut edits)?;
    }
    if previous.visible != note.visible
        && (class == Conformance::Strict || node.has_attribute((EXTRA, "visible")))
    {
        let shown = note.visible.ok_or(Error::Unrepresentable)?;
        visible(node, shown, &mut edits)?;
    }
    edits.apply(&carried.comment)
}

/// `threads` names the new threads, for which a note stands in older versions.
pub(super) fn apply(
    input: &Legacy<'_, '_>,
    plan: &Plan<'_>,
    class: Conformance,
    threads: &BTreeMap<Cell, String>,
    numbers: &BTreeMap<Cell, u32>,
) -> Result<String> {
    let authors = input.authors;
    let list = input.list;
    let parent = list.document().root_element();
    if authors.parent() != Some(parent) || list.parent() != Some(parent) {
        return Err(Error::Unrepresentable);
    }
    let mut edits = Edits::default();
    for (&at, &node) in &input.entries {
        let Some(change) = plan.changes.get(&at) else {
            set_box(node, numbers.get(&at), &mut edits)?;
            continue;
        };
        if node.parent() != Some(list) {
            return Err(Error::Unrepresentable);
        }
        let Some(next) = change.next else {
            edits.replace(node.range(), String::new());
            continue;
        };
        set_box(node, numbers.get(&next.cell), &mut edits)?;
        if at != next.cell {
            move_anchor(node, at, next.cell, &mut edits)?;
            set_attribute(
                node,
                "ref",
                &reference(next.cell.0, next.cell.1),
                &mut edits,
            )?;
        }
        let previous = change.previous;
        if next.visible.is_none() {
            let text = messages::placeholder(&next);
            if messages::placeholder(&previous) != text {
                let (ns, text) = (class.sheet(), strings::encode(&text)?);
                edits.set_inner(
                    one(node, "text")?,
                    format!(r#"<t xmlns="{ns}" xml:space="preserve">{text}</t>"#),
                )?;
            }
        } else if previous.data.text != next.data.text {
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
    let mut ids: BTreeMap<String, _> = input
        .names
        .iter()
        .enumerate()
        .map(|(i, s)| (s.clone(), i))
        .collect();
    let mut count = input.names.len();
    for &note in plan.added.values() {
        let thread = threads.get(&note.cell).map(String::as_str);
        let author = match thread {
            Some(id) => format!("tc={id}"),
            None if super::threads::marker(&note.data.author)?.is_some() => {
                return Err(Error::Unrepresentable);
            }
            None => note.data.author.clone(),
        };
        let index = if let Some(&i) = ids.get(&author) {
            i
        } else {
            let encoded = strings::encode(&author)?;
            push(
                &mut new_authors,
                &format!(r#"<author xmlns="{ns}">{encoded}</author>"#),
            )?;
            ids.insert(author, count);
            count += 1;
            count - 1
        };
        push(
            &mut new_comments,
            &match plan.carried.get(&note.cell) {
                Some(carried) => carry(carried, note, index, class, numbers.get(&note.cell))?,
                None => new_note(note, index, class, thread, numbers.get(&note.cell))?,
            },
        )?;
    }
    if !new_authors.is_empty() {
        edits.append(authors, new_authors)?;
    }
    if !new_comments.is_empty() {
        edits.append(list, new_comments)?;
    }
    edits.apply(list.document().input_text())
}
