use super::*;

fn timing(value: &str, ids: &BTreeMap<&str, String>) -> String {
    value
        .split(';')
        .map(|part| {
            let token = part.trim_start();
            for (dot, _) in token.rmatch_indices('.') {
                if let Some(to) = ids.get(&token[..dot]) {
                    return format!(
                        "{}{}{}",
                        &part[..part.len() - token.len()],
                        to,
                        &token[dot..]
                    );
                }
            }
            part.to_owned()
        })
        .collect::<Vec<_>>()
        .join(";")
}

fn remap(
    page: Node<'_, '_>,
    slots: (usize, usize),
    names: &mut Names,
    refs: &slides::anchors::References,
    edits: &mut Edits,
) -> Result<()> {
    check_ranges(page)?;
    let mut targets = BTreeMap::new();
    let mut origins = BTreeMap::new();
    for node in page.descendants().filter(Node::is_element) {
        let xml = node.attribute((XML, "id"));
        let draw = if node.has_tag_name((DRAW, "glue-point")) {
            None
        } else {
            node.attribute((DRAW, "id"))
        };
        require(xml.zip(draw).is_none_or(|(a, b)| a == b))?;
        let id = xml.or(draw);
        let label = name(node).filter(|key| {
            node == page || node.tag_name().namespace() != Some(DRAW) || refs.referenced(key)
        });
        for key in [id, label].into_iter().flatten() {
            if let Some(owner) = origins.insert(key, node.range().start) {
                require(owner == node.range().start)?;
                continue;
            }
            let prefix = if node == page && id != Some(key) {
                "Slide "
            } else {
                "eoc"
            };
            targets.insert(key, names.fresh(prefix)?);
        }
    }
    if !page.has_attribute((DRAW, "name")) {
        attribute(page, DRAW, "name", &names.fresh("Slide ")?, edits)?;
    }
    for node in page.descendants().filter(Node::is_element) {
        for attr in node.attributes() {
            let value = attr.value();
            let replacement = match (attr.namespace(), attr.name()) {
                (Some(DRAW), "id") if node.has_tag_name((DRAW, "glue-point")) => continue,
                (Some(DRAW), "page-number")
                    if notes_thumbnail(node)
                        && value.trim().parse::<usize>().ok() == Some(slots.0 + 1) =>
                {
                    Some((slots.1 + 1).to_string())
                }
                (Some(crate::odf::LOEXT), "parent-name")
                    if node.has_tag_name((OFFICE, "annotation")) =>
                {
                    Some(targets.get(value).ok_or(Error::Unrepresentable)?.clone())
                }
                (Some(XML | DRAW), "id")
                | (Some(DRAW), "start-shape" | "end-shape" | "copy-of" | "chain-next-name")
                | (Some(PRESENTATION), "shape-id")
                | (Some(SMIL), "targetElement")
                | (Some(TEXT), "ref-name" | "continue-list" | "change-id")
                | (Some(OFFICE), "name")
                    if node.has_tag_name((OFFICE, "annotation-end")) || attr.name() != "name" =>
                {
                    targets.get(value).cloned()
                }
                (Some(TEXT), "name")
                    if matches!(
                        node.tag_name().name(),
                        "bookmark-end" | "reference-mark-end"
                    ) =>
                {
                    targets.get(value).cloned()
                }
                (Some(DRAW | TEXT | OFFICE | TABLE), "name") if name(node) == Some(value) => {
                    targets.get(value).cloned()
                }
                (Some(DRAW), "nav-order") => Some(
                    value
                        .split_whitespace()
                        .map(|key| targets.get(key).map_or(key, String::as_str))
                        .collect::<Vec<_>>()
                        .join(" "),
                ),
                (Some(SMIL), "begin" | "end") => Some(timing(value, &targets)),
                (Some(XLINK), "href") | (Some(RDF), "about" | "resource") => {
                    if let Some(old) = navigation::fragment(value)?
                        && let Some(new) = targets.get(old.as_str())
                    {
                        let (base, _) = value.split_once('#').ok_or(Error::InvalidXml)?;
                        Some(format!("{base}{}", navigation::uri(new)?))
                    } else {
                        None
                    }
                }
                (
                    _,
                    "idref" | "ref" | "target" | "shape-id" | "targetElement" | "page-id"
                    | "page-name" | "slide-id",
                ) => {
                    if let Some(key) = value.strip_prefix('#') {
                        targets.get(key).map(|new| format!("#{new}"))
                    } else {
                        targets.get(value).cloned()
                    }
                }
                _ => None,
            };
            if let Some(new) = replacement
                && new != value
            {
                edits.replace(attr.range_value(), escape(&new)?);
            }
        }
    }
    Ok(())
}

pub(super) fn extend(
    source: &Parts,
    parts: &mut Parts,
    before: &Model,
    after: &Model,
    ids: &mut Vec<SlideId>,
    names: &mut Names,
) -> Result<()> {
    let existing: BTreeMap<_, _> = ids.iter().copied().zip(0..).collect();
    let additions: Vec<_> = after
        .slides()
        .iter()
        .copied()
        .filter(|id| !existing.contains_key(id))
        .collect();
    if additions.is_empty() {
        return Ok(());
    }
    let original = parse(source.text(CONTENT)?)?;
    let source_body = body(original.root_element(), DocumentApp::Show)?;
    let pages = units(source_body, DocumentApp::Show).collect::<Vec<_>>();
    let current = parse(parts.text(CONTENT)?)?;
    let styles = parse(parts.text(STYLES)?)?;
    let mut out = parts.clone();
    let mut writer = picture::Writer::new(
        parts,
        &mut out,
        current.root_element(),
        Some(styles.root_element()),
    )?;
    writer.slide_source(source);
    let presentation = body(current.root_element(), DocumentApp::Show)?;
    let old = units(presentation, DocumentApp::Show).collect::<Vec<_>>();
    require(pages.len() == ids.len() && old.len() == ids.len())?;
    let at = old.last().ok_or(Error::InvalidSlideIndex)?.range().end;
    names.reserve(current.root_element());
    names.reserve(original.root_element());
    let mut extra = String::new();
    let mut copied = BTreeMap::new();
    let mut master = pages[0]
        .attribute((DRAW, "master-page-name"))
        .ok_or(Error::InvalidPackage)?;
    for &id in after.slides() {
        if let Some(&index) = existing.get(&id) {
            master = pages[index]
                .attribute((DRAW, "master-page-name"))
                .ok_or(Error::InvalidPackage)?;
            continue;
        }
        let origin = after.slide_source(id);
        let piece = if let Some((page, &index)) =
            origin.and_then(|source| existing.get(&source).map(|i| (source, i)))
        {
            let source_page = pages[index];
            let mut edits = Edits::default();
            slides::duplicate_frames(
                source_page,
                before,
                page,
                after,
                id,
                &mut edits,
                &mut writer,
            )?;
            copied.insert(ids.len(), index);
            edits.apply_node(source_page)?
        } else {
            let frames = slides::new_frames(after, id, &mut writer)?;
            let name = names.fresh("Slide ")?;
            format!(
                r#"<draw:page xmlns:draw="{DRAW}" draw:name="{name}" draw:master-page-name="{}">{frames}</draw:page>"#,
                escape(master)?
            )
        };
        if piece.len() > crate::MAX_EXPANDED_BYTES.saturating_sub(extra.len()) {
            return Err(Error::Limit);
        }
        ids.push(id);
        extra.push_str(&piece);
    }
    let mut edits = Edits::default();
    writer.finish(&mut edits)?;
    edits.replace(at..at, extra);
    let combined = edits.apply(parts.text(CONTENT)?)?;
    let result = if copied.is_empty() {
        combined
    } else {
        let tree = parse(&combined)?;
        let presentation = body(tree.root_element(), DocumentApp::Show)?;
        names.reserve(tree.root_element());
        let refs = slides::anchors::References::read(source_body)?;
        let mut patch = Edits::default();
        for (index, node) in units(presentation, DocumentApp::Show).enumerate() {
            if let Some(&origin) = copied.get(&index) {
                remap(node, (origin, index), names, &refs, &mut patch)?;
            }
        }
        patch.apply(&combined)?
    };
    out.set(CONTENT, result)?;
    *parts = out;
    Ok(())
}
