//! Notes, fields and tracked changes of a Word file in the form that ODT holds.
use std::collections::BTreeSet;

use eoc_model::{
    FieldCode, Model, NoteParagraph, Object, ObjectId, ParagraphFlow, ParagraphProperties,
    ReferenceKind, Revision, RevisionId, RevisionKind, Snapshot,
};

use super::{ConversionDifference, ConversionEffect, ConversionSubject};
use crate::{OdfVersion, Result, odf};

fn bookmarks(model: &Model) -> Result<BTreeSet<&str>> {
    let mut names = BTreeSet::new();
    for id in model.walk() {
        if !matches!(model.object(id)?, Object::Paragraph(_)) {
            continue;
        }
        for reference in &model.paragraph_properties(id)?.references {
            if let ReferenceKind::Bookmark(name) = &reference.kind {
                names.insert(name.as_str());
            }
        }
    }
    Ok(names)
}

/// The styles of the paragraphs in all notes, in the order of the text.
fn note_styles(model: &Model) -> Result<Vec<odf::NoteStyles>> {
    let mut found = Vec::new();
    for id in model.walk() {
        if !matches!(model.object(id)?, Object::Paragraph(_)) {
            continue;
        }
        for reference in &model.paragraph_properties(id)?.references {
            let (ReferenceKind::Footnote(note) | ReferenceKind::Endnote(note)) = &reference.kind
            else {
                continue;
            };
            let plain = NoteParagraph::default();
            let mut start = 0;
            let mut styles = odf::NoteStyles::new();
            for line in note.body.split('\n') {
                let own = note.format.paragraphs.iter().rev();
                let own = own.into_iter().find(|p| p.start <= start).unwrap_or(&plain);
                let style = model.note_style(own);
                let name = style.map(|id| model.named_style(id)).transpose()?.flatten();
                styles.push(name.map(|name| name.key.clone()));
                start += line.len() + 1;
            }
            found.push(styles);
        }
    }
    Ok(found)
}

/// Takes out what ODT does not have. The text of a field stays.
fn hold(
    properties: &mut ParagraphProperties,
    text: &str,
    names: &BTreeSet<&str>,
    version: OdfVersion,
) -> BTreeSet<&'static str> {
    let mut lost = BTreeSet::new();
    if std::mem::take(&mut properties.continues_contents) {
        lost.insert("contents-list");
    }
    let mut end = 0;
    properties.references.retain_mut(|reference| {
        let bytes = reference.bytes.clone();
        match &mut reference.kind {
            ReferenceKind::Footnote(note) | ReferenceKind::Endnote(note) => {
                // The style of each paragraph is written in a later step.
                let format = std::mem::take(&mut note.format);
                let own = format.paragraphs.iter().any(|paragraph| {
                    paragraph.alignment.is_some() || paragraph.flow != ParagraphFlow::default()
                });
                if own || !format.runs.is_empty() {
                    lost.insert("note-format");
                }
                true
            }
            ReferenceKind::Field(field) => {
                let found = match field.code() {
                    Some(FieldCode::Reference(name) | FieldCode::PageReference(name)) => {
                        names.contains(name)
                    }
                    _ => true,
                };
                let value = text.get(bytes.clone()).unwrap_or_default();
                let held =
                    found && bytes.start >= end && odf::holds_field(field, value, version.as_str());
                if held {
                    end = bytes.end;
                } else {
                    let list = matches!(
                        field.code(),
                        Some(FieldCode::TableOfContents { .. } | FieldCode::Index)
                    );
                    lost.insert(if list { "contents-list" } else { "field" });
                }
                held
            }
            _ => true,
        }
    });
    lost
}

/// ODT knows inserted and removed text. Other changes are taken as they are.
fn changes(old: &[Revision]) -> Result<(Vec<Revision>, BTreeSet<&'static str>)> {
    let mut lost = BTreeSet::new();
    let mut kept = Vec::new();
    for change in old {
        let mut change = change.clone();
        change.kind = match change.kind {
            RevisionKind::MoveTo => {
                lost.insert("tracked-move");
                change.id = RevisionId::new()?;
                RevisionKind::Insertion
            }
            RevisionKind::MoveFrom { text, formats } => {
                lost.insert("tracked-move");
                change.id = RevisionId::new()?;
                RevisionKind::Deletion { text, formats }
            }
            RevisionKind::Formatting { .. } | RevisionKind::Paragraph { .. } => {
                lost.insert("tracked-format");
                continue;
            }
            other => other,
        };
        if !std::mem::take(&mut change.removed).is_empty() {
            lost.insert("tracked-removed-text");
        }
        if std::mem::take(&mut change.end) {
            lost.insert("tracked-paragraph-end");
        }
        if change.created_unix_ms.is_none() {
            change.created_unix_ms = Some(0);
            lost.insert("tracked-date");
        }
        if change.kind != RevisionKind::Insertion || !change.bytes.is_empty() {
            kept.push(change);
        }
    }
    Ok((kept, lost))
}

pub(super) fn settle(
    source: &Snapshot,
    materialized: Option<Snapshot>,
    version: OdfVersion,
    differences: &mut Vec<ConversionDifference>,
) -> Result<(Option<Snapshot>, Vec<odf::NoteStyles>)> {
    let base = materialized.as_ref().unwrap_or(source);
    let model = base.model();
    let styles = note_styles(model)?;
    let names = bookmarks(model)?;
    let mut note = |object: ObjectId, lost: BTreeSet<&'static str>| {
        differences.extend(lost.into_iter().map(|name| ConversionDifference {
            subject: ConversionSubject::Layout {
                object: Some(object),
                setting: name,
            },
            effect: ConversionEffect::Flatten,
        }));
    };
    let mut edited = Vec::new();
    for id in model.walk() {
        let Object::Paragraph(text) = model.object(id)? else {
            continue;
        };
        let old = model.paragraph_properties(id)?;
        let mut properties = old.clone();
        note(id, hold(&mut properties, text, &names, version));
        let (revisions, lost) = changes(model.revisions(id)?)?;
        note(id, lost);
        let properties = (properties != *old).then_some(properties);
        let revisions = (revisions != model.revisions(id)?).then_some(revisions);
        if properties.is_some() || revisions.is_some() {
            edited.push((id, properties, revisions));
        }
    }
    if edited.is_empty() {
        return Ok((materialized, styles));
    }
    let output = base.preview_edit(|tx| {
        for (id, properties, revisions) in edited {
            if let Some(revisions) = revisions {
                tx.replace_revisions(id, revisions)?;
            }
            if let Some(properties) = properties {
                tx.set_paragraph_properties(id, properties)?;
            }
        }
        Ok(())
    })?;
    Ok((Some(output), styles))
}
