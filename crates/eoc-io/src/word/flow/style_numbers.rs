//! Styles and direct paragraphs share the same numbering instances and abstract definitions.
use eoc_model::{NamedStyle, StyleId, StyleKind};

use super::numbering::Writer;
use super::*;

// The style writer checks ordinary properties before the shared numbering writer assigns numIds.
pub(in crate::word) fn same_style(expected: &NamedStyle, actual: Option<&NamedStyle>) -> bool {
    let Some(actual) = actual else { return false };
    let mut meta = expected.clone();
    meta.flow.numbering.clone_from(&actual.flow.numbering);
    meta.flow.suppress_numbering = actual.flow.suppress_numbering;
    meta == *actual
}

fn paragraph_styles<'a, 'i>(
    root: Node<'a, 'i>,
    w: &'static str,
) -> impl Iterator<Item = (&'a str, Node<'a, 'i>)> {
    xml::children(root).filter_map(move |n| {
        if !n.has_tag_name((w, "style"))
            || !matches!(n.attribute((w, "type")), Some("paragraph") | None)
        {
            return None;
        }
        let key = n
            .attribute((w, "styleId"))
            .filter(|s| !s.trim().is_empty())?;
        Some((key, n))
    })
}

/// A paragraph style whose list cannot be read, with the place of the list.
pub(super) type Lost = (StyleId, Arc<str>, Range<usize>);

pub(super) fn read(
    book: &Opc<'_>,
    root: Option<Node<'_, '_>>,
    model: &mut Model,
    catalog: &mut Catalog<'_, '_>,
) -> Result<Vec<Lost>> {
    let mut lost = Vec::new();
    let Some(root) = root else { return Ok(lost) };
    let w = book.class.word();
    let mut path = None;
    for (name, node) in paragraph_styles(root, w) {
        let Some(pr) = one(node, w, "pPr")? else {
            continue;
        };
        let Some(num) = one(pr, w, "numPr")? else {
            continue;
        };
        let id = model.style_by_key(name).ok_or(Error::InvalidPackage)?;
        let list = match catalog.style(num, name) {
            Ok(Some((_, list))) => list,
            Ok(None) => continue,
            Err(Error::Unsupported) => {
                if path.is_none() {
                    let source = book
                        .single_related(book.main, "styles")?
                        .ok_or(Error::InvalidPackage)?;
                    path = Some(Arc::<str>::from(source));
                }
                let part = path.as_ref().ok_or(Error::InvalidPackage)?;
                lost.push((id, Arc::clone(part), num.range()));
                model.report(
                    DiagnosticKind::UnsupportedObject,
                    Location::Source {
                        part: Arc::clone(part),
                        bytes: num.range(),
                        object: None,
                    },
                )?;
                continue;
            }
            Err(e) => return Err(e),
        };
        let mut meta = model.named_style(id)?.ok_or(Error::InvalidPackage)?.clone();
        meta.flow.numbering = Some(list);
        model.update_named_style(id, meta, model.style(id)?.clone())?;
    }
    Ok(lost)
}

fn binding_changed(before: &Model, name: &NamedStyle) -> Result<bool> {
    let Some(id) = before.style_by_key(&name.key) else {
        return Ok(name.flow.numbering.is_some() || name.flow.suppress_numbering);
    };
    let old = &before.named_style(id)?.ok_or(Error::Unrepresentable)?.flow;
    Ok(old.numbering != name.flow.numbering
        || old.suppress_numbering != name.flow.suppress_numbering)
}

pub(super) fn changed(before: &Model, after: &Model) -> Result<bool> {
    for id in after.style_ids() {
        if let Some(name) = after.named_style(id)?
            && name.kind == StyleKind::Paragraph
            && binding_changed(before, name)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn write<'m>(
    out: &Parts,
    before: &Model,
    after: &'m Model,
    catalog: &mut Catalog<'_, '_>,
    writer: &mut Writer<'m, '_, '_>,
) -> Result<Option<(String, String)>> {
    let mut needed = false;
    for id in after.style_ids() {
        let Some(meta) = after.named_style(id)? else {
            continue;
        };
        if meta.kind != StyleKind::Paragraph {
            continue;
        }
        let changed = binding_changed(before, meta)?;
        if let Some(list) = &meta.flow.numbering {
            writer.link(&meta.key, list, changed)?;
            needed = true;
        }
        needed |= changed;
    }
    if !needed {
        return Ok(None);
    }
    let book = Opc::open(out)?;
    let path = book
        .single_related(book.main, "styles")?
        .ok_or(Error::Unrepresentable)?;
    let doc = book.styles()?.ok_or(Error::Unrepresentable)?;
    let w = book.class.word();
    let mut edits = Edits::default();
    for (key, node) in paragraph_styles(doc.root_element(), w) {
        let id = after.style_by_key(key).ok_or(Error::Unrepresentable)?;
        let meta = after.named_style(id)?.ok_or(Error::Unrepresentable)?;
        let Some(pr) = one(node, w, "pPr")? else {
            if meta.flow.numbering.is_some() || meta.flow.suppress_numbering {
                return Err(Error::Unrepresentable);
            }
            continue;
        };
        let current = match one(pr, w, "numPr")? {
            Some(num) => match catalog.style(num, key) {
                Err(Error::Unsupported) if !binding_changed(before, meta)? => continue,
                value => value?,
            },
            None => None,
        };
        let old = current
            .as_ref()
            .map(|(k, _)| k.id)
            .or(numbering::suppressed(pr, w)?.then_some(0));
        let target = if let Some(list) = &meta.flow.numbering {
            let previous = current.as_ref().map(|(k, n)| (*k, n));
            Some(writer.assign(catalog, previous, list)?.id)
        } else {
            meta.flow.suppress_numbering.then_some(0)
        };
        if old != target {
            paragraph::style_number(pr, w, target, &mut edits)?;
        }
    }
    Ok(Some((path, edits.apply(doc.input_text())?)))
}

pub(super) fn verify(out: &Parts, model: &Model) -> Result<()> {
    let book = Opc::open(out)?;
    let doc = book.styles()?.ok_or(Error::Unrepresentable)?;
    let w = book.class.word();
    let source = definitions(&book)?;
    let mut catalog = Catalog::new(source.as_ref().map(Document::root_element), w)?;
    for (key, node) in paragraph_styles(doc.root_element(), w) {
        let id = model.style_by_key(key).ok_or(Error::Unrepresentable)?;
        let target = &model.named_style(id)?.ok_or(Error::Unrepresentable)?.flow;
        let Some(pr) = one(node, w, "pPr")? else {
            if target.numbering.is_some() || target.suppress_numbering {
                return Err(Error::Unrepresentable);
            }
            continue;
        };
        let list = match one(pr, w, "numPr")? {
            Some(num) => match catalog.style(num, key) {
                Err(Error::Unsupported) if target.numbering.is_none() => continue,
                result => result?.map(|(_, n)| n),
            },
            None => None,
        };
        if target.numbering != list || target.suppress_numbering != numbering::suppressed(pr, w)? {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(())
}
