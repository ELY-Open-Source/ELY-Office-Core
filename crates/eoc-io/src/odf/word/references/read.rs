use super::*;

pub(super) fn present(p: Node<'_, '_>) -> bool {
    p.descendants().skip(1).any(|n| {
        n.tag_name().namespace() == Some(TEXT)
            && matches!(
                n.tag_name().name(),
                "a" | "note"
                    | "bookmark"
                    | "bookmark-start"
                    | "bookmark-end"
                    | "reference-mark"
                    | "reference-mark-start"
                    | "reference-mark-end"
                    | "alphabetical-index-mark"
                    | "page-number"
                    | "page-count"
                    | "database-display"
                    | "bookmark-ref"
                    | "reference-ref"
                    | "sequence"
                    | "sequence-ref"
            )
    })
}

fn empty(node: Node<'_, '_>) -> Result<()> {
    if node.has_children() {
        return Err(Error::Unsupported);
    }
    Ok(())
}

fn note(node: Node<'_, '_>, budget: &mut usize) -> Result<ReferenceKind> {
    attributes(node, &[(TEXT, "note-class"), (TEXT, "id")])?;
    let mut children = node
        .children()
        .filter(|n| !n.is_text() || !n.text().unwrap_or_default().trim().is_empty());
    let mark = children
        .next()
        .filter(|n| n.has_tag_name((TEXT, "note-citation")))
        .ok_or(Error::Unsupported)?;
    let content = children
        .next()
        .filter(|n| n.has_tag_name((TEXT, "note-body")))
        .ok_or(Error::Unsupported)?;
    if children.next().is_some() || !mark.children().all(|n| n.is_text()) {
        return Err(Error::Unsupported);
    }
    attributes(mark, &[(TEXT, "label")])?;
    attributes(content, &[])?;
    let displayed = mark.text().unwrap_or_default();
    let label = mark.attribute((TEXT, "label")).unwrap_or(displayed);
    let citation = if label.is_empty() {
        None
    } else {
        if label.trim().is_empty() || label.chars().any(char::is_control) {
            return Err(Error::Unsupported);
        }
        charge(budget, label.len())?;
        Some(label.to_owned())
    };
    let mut body = String::new();
    for (i, p) in content
        .children()
        .filter(|n| !n.is_text() || !n.text().unwrap_or_default().trim().is_empty())
        .enumerate()
    {
        if !p.has_tag_name((TEXT, "p"))
            || !p
                .descendants()
                .skip(1)
                .all(|n| text::plain(n) || n.has_tag_name((TEXT, "span")))
        {
            return Err(Error::Unsupported);
        }
        if i != 0 {
            charge(budget, 1)?;
            body.push('\n');
        }
        let value = text::read(p, *budget)?;
        charge(budget, value.len())?;
        body.try_reserve(value.len()).map_err(|_| Error::Limit)?;
        body.push_str(&value);
    }
    let note = Note {
        citation,
        body,
        format: Default::default(),
    };
    Ok(match key(node, (TEXT, "note-class"))? {
        "footnote" => ReferenceKind::Footnote(note),
        "endnote" => ReferenceKind::Endnote(note),
        _ => return Err(Error::Unsupported),
    })
}

fn link(node: Node<'_, '_>, budget: &mut usize) -> Result<ReferenceKind> {
    attributes(
        node,
        &[
            (XLINK, "href"),
            (XLINK, "type"),
            (XLINK, "actuate"),
            (XLINK, "show"),
            (OFFICE, "name"),
            (OFFICE, "title"),
            (OFFICE, "target-frame-name"),
            (TEXT, "style-name"),
            (TEXT, "visited-style-name"),
        ],
    )?;
    if node.attribute((XLINK, "type")) != Some("simple")
        || !matches!(node.attribute((XLINK, "actuate")), None | Some("onRequest"))
    {
        return Err(Error::Unsupported);
    }
    let href = key(node, (XLINK, "href"))?;
    charge(budget, href.len())?;
    Ok(ReferenceKind::Hyperlink(href.to_owned()))
}

fn record<'a, 'i>(
    items: &mut Vec<Source<'a, 'i>>,
    node: Node<'a, 'i>,
    value: TextReference,
    budget: &mut usize,
) -> Result<()> {
    charge(budget, size_of::<TextReference>())?;
    items.try_reserve(1).map_err(|_| Error::Limit)?;
    items.push(Source {
        value,
        node,
        end: None,
    });
    Ok(())
}

pub(super) fn scan<'a, 'i>(
    p: Node<'a, 'i>,
    value: &str,
    budget: &mut usize,
) -> Result<Vec<Source<'a, 'i>>> {
    let mut leaves = Vec::new();
    let decoded = text::decode(p, value.len(), |n, _, _, bytes| {
        if !bytes.is_empty() {
            if leaves.len() >= MAX_EXPANDED_BYTES / size_of::<(usize, usize)>() {
                return Err(Error::Limit);
            }
            leaves.try_reserve(1).map_err(|_| Error::Limit)?;
            leaves.push((n.range().start, bytes.end.min(value.len())));
        }
        Ok(())
    })?;
    if decoded != value {
        return Err(Error::Unsupported);
    }
    let offset = |position| {
        let index = leaves.partition_point(|(at, _)| *at < position);
        if index == 0 { 0 } else { leaves[index - 1].1 }
    };
    let mut markers = BTreeMap::<(&str, bool), usize>::new();
    let mut names = BTreeSet::new();
    let mut result = Vec::<Source<'a, 'i>>::new();
    let mut skip = 0;
    let mut link_end = 0;
    for n in p.descendants().skip(1) {
        if n.range().start < skip || text::plain(n) {
            continue;
        }
        if n.tag_name().namespace() != Some(TEXT) {
            return Err(Error::Unsupported);
        }
        let tag = n.tag_name().name();
        let at = offset(n.range().start);
        let mut bytes = at..at;
        let kind = match tag {
            "span" => continue,
            "bookmark" | "bookmark-start" | "reference-mark" | "reference-mark-start" => {
                empty(n)?;
                attributes(
                    n,
                    &[
                        (TEXT, "name"),
                        ("http://www.w3.org/XML/1998/namespace", "id"),
                    ],
                )?;
                let name = key(n, (TEXT, "name"))?;
                if !names.insert(name) {
                    return Err(Error::Unsupported);
                }
                if tag.ends_with("-start") {
                    markers.insert((name, tag.starts_with("bookmark")), result.len());
                }
                charge(budget, name.len())?;
                ReferenceKind::Bookmark(name.to_owned())
            }
            "bookmark-end" | "reference-mark-end" => {
                empty(n)?;
                attributes(n, &[(TEXT, "name")])?;
                let name = key(n, (TEXT, "name"))?;
                let which = markers
                    .remove(&(name, tag == "bookmark-end"))
                    .ok_or(Error::Unsupported)?;
                result[which].end = Some(n);
                result[which].value.bytes.end = at;
                continue;
            }
            "a" => {
                bytes.end = offset(n.range().end);
                if at < link_end || bytes.is_empty() {
                    return Err(Error::Unsupported);
                }
                link_end = bytes.end;
                link(n, budget)?
            }
            "note" => {
                skip = n.range().end;
                note(n, budget)?
            }
            "database-display" => {
                let field = database::read(n)?;
                charge(budget, field.instruction.len())?;
                bytes.end = offset(n.range().end);
                skip = n.range().end;
                ReferenceKind::Field(field)
            }
            "alphabetical-index-mark" => {
                empty(n)?;
                attributes(n, &[(TEXT, "string-value"), (TEXT, "main-entry")])?;
                if !matches!(
                    n.attribute((TEXT, "main-entry")),
                    None | Some("false" | "0")
                ) {
                    return Err(Error::Unsupported);
                }
                let name = key(n, (TEXT, "string-value"))?;
                charge(budget, name.len())?;
                ReferenceKind::IndexEntry(name.to_owned())
            }
            "page-number" | "page-count" | "bookmark-ref" | "reference-ref" | "sequence"
            | "sequence-ref" => {
                if !n.children().all(|v| v.is_text()) {
                    return Err(Error::Unsupported);
                }
                bytes.end = offset(n.range().end);
                if tag == "sequence" && n.has_attribute((TEXT, "ref-name")) {
                    let name = key(n, (TEXT, "ref-name"))?;
                    if !names.insert(name) {
                        return Err(Error::Unsupported);
                    }
                    charge(budget, name.len())?;
                    record(
                        &mut result,
                        n,
                        TextReference {
                            bytes: bytes.clone(),
                            kind: ReferenceKind::Bookmark(name.to_owned()),
                        },
                        budget,
                    )?;
                }
                let field = field::read(n)?;
                charge(budget, field.instruction.len())?;
                ReferenceKind::Field(field)
            }
            _ => return Err(Error::Unsupported),
        };
        record(&mut result, n, TextReference { bytes, kind }, budget)?;
    }
    if !markers.is_empty() {
        return Err(Error::Unsupported);
    }
    Ok(result)
}
