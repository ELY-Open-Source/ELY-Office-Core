//! Writes the style and format that a paragraph had before a tracked change of them.

use eoc_model::ParagraphFlow;

use super::*;
use crate::word::flow;

/// What the paragraph has in this state, or had before the change that was open already.
fn known(model: &Model, id: ObjectId) -> Result<PriorParagraph> {
    for revision in model.revisions(id)? {
        if let RevisionKind::Paragraph { previous } = &revision.kind {
            return Ok((**previous).clone());
        }
    }
    Ok(PriorParagraph {
        style: model.object_style(id)?,
        format: model.paragraph_format(id)?,
        flow: model.paragraph_properties(id)?.flow.clone(),
    })
}

/// The properties of a source paragraph, without what an earlier format does not hold.
fn of_source(p: Node<'_, '_>, w: &str) -> Result<String> {
    let Some(pr) = child(p, w, "pPr")? else {
        return Ok(String::new());
    };
    let pr = match child(pr, w, "pPrChange")? {
        Some(change) => child(change, w, "pPr")?.ok_or(Error::Unrepresentable)?,
        None => pr,
    };
    let kept = pr.children().filter(|n| {
        let outside = ["rPr", "sectPr", "pPrChange"];
        n.is_element() && !outside.iter().any(|tag| n.has_tag_name((w, *tag)))
    });
    let text = pr.document().input_text();
    Ok(kept.map(|n| &text[n.range()]).collect())
}

/// The same for an earlier format that no paragraph of the source has.
fn of_model(model: &Model, previous: &PriorParagraph, w: &'static str) -> Result<String> {
    if previous.flow.numbering.is_some() {
        return Err(Error::Unrepresentable);
    }
    let empty = format!(r#"<w:p xmlns:w="{w}"><w:pPr/></w:p>"#);
    let doc = xml::parse(&empty)?;
    let mut edits = Edits::default();
    let p = doc.root_element();
    properties::write_paragraph(p, w, model, (previous.style, previous.format), &mut edits)?;
    let text = edits.apply(&empty)?;
    let doc = xml::parse(&text)?;
    let pr = child(doc.root_element(), w, "pPr")?.ok_or(Error::Unrepresentable)?;
    let mut edits = Edits::default();
    flow::write_style(pr, w, &ParagraphFlow::default(), &previous.flow, &mut edits)?;
    let text = edits.apply(&text)?;
    of_source(xml::parse(&text)?.root_element(), w)
}

pub(in crate::word) fn write(
    book: &Opc<'_>,
    before: &Model,
    after: &Model,
    out: &mut Parts,
) -> Result<()> {
    let mut wanted = BTreeMap::new();
    for id in after.walk_text() {
        if !matches!(after.object(id)?, Object::Paragraph(_)) {
            continue;
        }
        for revision in after.revisions(id)? {
            let old = before.revisions(id).unwrap_or_default();
            if let RevisionKind::Paragraph { previous } = &revision.kind
                && old.iter().all(|r| r.id != revision.id)
            {
                wanted.insert(id, (revision, previous));
            }
        }
    }
    if wanted.is_empty() {
        return Ok(());
    }
    let w = book.class.word();
    let first = xml::parse(book.xml(book.main)?)?;
    let first = crate::word::body(first.root_element(), book.class)?;
    let places = crate::word::paragraph_places(first, book.class, before)?;
    let sources: BTreeMap<_, _> = places.into_iter().map(|(p, id)| (id, p)).collect();
    let mut holders = BTreeMap::new();
    for id in before.walk_text() {
        for revision in before.revisions(id)? {
            if matches!(revision.kind, RevisionKind::Paragraph { .. }) {
                holders.insert(revision.id, id);
            }
        }
    }
    let text = out.text(book.main)?;
    let doc = xml::parse(text)?;
    let root = doc.root_element();
    let body = crate::word::body(root, book.class)?;
    let mut batch = render::Batch::new(book, root)?;
    let mut edits = Edits::default();
    for (p, id) in crate::word::paragraph_places(body, book.class, after)? {
        let Some((revision, previous)) = wanted.remove(&id) else {
            continue;
        };
        // A change goes to a new paragraph together with the end that it belonged to.
        let owner = holders.get(&revision.id).copied().unwrap_or(id);
        let inner = match sources.get(&owner) {
            Some(source) if known(before, owner)? == **previous => of_source(*source, w)?,
            _ => of_model(after, previous, w)?,
        };
        let ns = render::declaration(p, w);
        let change = batch.earlier(&ReviewMark::of(revision), &ns, &inner)?;
        match child(p, w, "pPr")? {
            Some(pr) if child(pr, w, "pPrChange")?.is_some() => return Err(Error::Unrepresentable),
            Some(pr) => edits.append(pr, change)?,
            None => {
                let content = format!("<w:pPr{ns}>{change}</w:pPr>");
                match p.first_child() {
                    Some(first) => {
                        let at = first.range().start;
                        edits.replace(at..at, content);
                    }
                    None => edits.append(p, content)?,
                }
            }
        }
    }
    if !wanted.is_empty() {
        return Err(Error::Unrepresentable);
    }
    let updated = edits.apply(text)?;
    out.set(book.main, updated)
}
