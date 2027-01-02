use eoc::doc::{ReferenceIndex, ReviewView, statistics};
use eoc::model::{CellKind, ModelError, Object, ObjectId, Snapshot};
use eoc::{CheckProgress, DocumentApp, Encryption, Input, Probe};
use serde_json::{Value, json};

use crate::args::Args;
use crate::cancel::Cancel;
use crate::error::{Result, unread};
use crate::input::{Opened, Source, credential};
use crate::places::{Places, bookmarks, bytes, cell_name, kind};

pub fn format(input: Input) -> Value {
    let (class, detail) = match input {
        Input::Document(format) => ("document", Some(format!("{format:?}"))),
        Input::Template(format) => ("template", Some(format!("{format:?}"))),
        Input::Slideshow(class) => ("slideshow", Some(format!("Pptx({class:?})"))),
        Input::Import(_) => ("import", None),
        Input::MacroEnabled(_) => ("macro_enabled", None),
    };
    // Debug prints `Docx(Strict)`, and the inner name is the conformance class or ODF version.
    let version = detail
        .as_deref()
        .and_then(|text| text.split_once('(')?.1.strip_suffix(')'));
    json!({
        "extension": input.extension(),
        "class": class,
        "app": format!("{:?}", input.app()),
        "version": version,
    })
}

pub fn probe(probe: &Probe) -> Value {
    json!({
        "format": format(probe.input),
        "main_part": probe.main_part,
        "content_type": probe.content_type,
        "read_only": probe.read_only,
        "extension_conflict": probe.extension_conflict,
    })
}

pub fn progress(value: CheckProgress) -> &'static str {
    match value {
        CheckProgress::Loading(_) => "loading",
        CheckProgress::Pending => "pending",
        CheckProgress::Complete => "complete",
        CheckProgress::NotApplicable => "not_applicable",
    }
}

fn objects(
    places: &Places<'_>,
    index: &ReferenceIndex,
    ids: &[ObjectId],
    with_text: bool,
) -> Result<Vec<Value>> {
    let model = places.model;
    let mut found = Vec::new();
    for &id in ids {
        let object = model.object(id)?;
        let mut item = places.object(id);
        item["capability"] = format!("{:?}", model.capability(id)?).into();
        let marks: Vec<_> = index
            .bookmarks
            .iter()
            .filter(|(_, target)| target.paragraph == id)
            .map(|(name, target)| json!({ "name": name, "bytes": bytes(&target.bytes) }))
            .collect();
        if !marks.is_empty() {
            item["bookmarks"] = marks.into();
        }
        if let Object::Table(table) = object {
            item["rows"] = table.rows().into();
            item["columns"] = table.columns().into();
            if table.has_stories() {
                let mut cells = Vec::new();
                for ((row, column), story) in table.stories() {
                    cells.push(json!({
                        "cell": cell_name(row, column),
                        "blocks": objects(places, index, story, with_text)?,
                    }));
                }
                item["cells"] = cells.into();
            } else if with_text {
                item["cells"] = table
                    .cells()
                    .filter(|((r, c), _)| table.cell_kind(*r, *c) != CellKind::Blank)
                    .map(|((r, c), cell)| {
                        json!({
                            "cell": cell_name(r, c),
                            "kind": format!("{:?}", table.cell_kind(r, c)),
                            "text": table.formula(r, c).map_or_else(|| eoc::model::halves::visible(&cell.text), Into::into),
                        })
                    })
                    .collect();
            }
        } else if let Ok(text) = eoc::EditTarget::Object(id).text(model) {
            item["text_bytes"] = text.len().into();
            if with_text {
                item["text"] = text.into();
            }
        }
        found.push(item);
    }
    Ok(found)
}

fn sheets(snapshot: &Snapshot) -> std::result::Result<Vec<Value>, ModelError> {
    let model = snapshot.model();
    let mut found = Vec::new();
    for &id in model.order() {
        let Some(sheet) = model.sheet(id) else {
            continue;
        };
        let table = eoc::table::workbook::table(model, id)?;
        let (mut rows, mut columns, mut cells) = (0, 0, 0);
        for (row, column) in table.occupied(0..table.rows(), 0..table.columns()) {
            rows = rows.max(row + 1);
            columns = columns.max(column + 1);
            cells += 1;
        }
        found.push(json!({
            "name": sheet.name,
            "visibility": format!("{:?}", sheet.visibility),
            "protected": sheet.protection != eoc::model::SheetProtection::None,
            "used_rows": rows,
            "used_columns": columns,
            "cells": cells,
            "formulas": table.indexed_cells(CellKind::Formula).count(),
        }));
    }
    Ok(found)
}

fn slides(snapshot: &Snapshot) -> std::result::Result<Vec<Value>, ModelError> {
    let model = snapshot.model();
    let pages = model.page_objects()?;
    model
        .slides()
        .iter()
        .enumerate()
        .map(|(index, &id)| {
            Ok(json!({
                "slide": index + 1,
                "hidden": model.slide_hidden(id)?,
                "objects": pages.get(&id).map_or(0, Vec::len),
                "animations": model.slide_animations(id)?.len(),
                "transition": format!("{:?}", model.slide_transition(id)?.effect),
                "notes_bytes": model.slide_notes(id)?.len(),
            }))
        })
        .collect()
}

/// Counts and structure of a document, without its text.
pub fn summary(opened: &Opened, snapshot: &Snapshot) -> Result<Value> {
    let model = snapshot.model();
    let app = opened.session.input(opened.id)?.app();
    let mut kinds = std::collections::BTreeMap::<_, usize>::new();
    for &id in model.order() {
        *kinds.entry(kind(model.object(id)?)).or_default() += 1;
    }
    let mut value = json!({
        "app": format!("{app:?}"),
        "revision": snapshot.version().revision,
        "objects": model.order().len(),
        "kinds": kinds,
        "comments": model.comments().count(),
    });
    let in_cell = |id: &ObjectId| model.cell_of(*id).is_some();
    let inside = model.walk().filter(in_cell).count();
    if inside > 0 {
        value["blocks_in_cells"] = inside.into();
    }
    match app {
        DocumentApp::Doc => {
            let count = statistics(snapshot, ReviewView::Final, None)?;
            value["statistics"] = json!({
                "characters": count.characters,
                "characters_without_spaces": count.characters_without_spaces,
                "words": count.words,
                "paragraphs": count.paragraphs,
            });
            value["bookmarks"] = bookmarks(model)?.bookmarks.into_keys().collect();
        }
        DocumentApp::Table => value["sheets"] = sheets(snapshot)?.into(),
        DocumentApp::Show => value["slides"] = slides(snapshot)?.into(),
    }
    Ok(value)
}

pub fn run(args: &Args, cancel: &Cancel) -> Result<Value> {
    let key = credential(args, cancel)?;
    let source = Source::read(&args.inputs[0], args, cancel)?;
    let opened = Opened::new(&source, key.as_ref().map(|k| k.as_slice()))?;
    cancel.check()?;
    let snapshot = opened.snapshot()?;
    let places = Places::new(&snapshot);
    let id = opened.id;
    let encryption = opened.session.encryption(id)?;
    let load = opened.session.load_progress(id)?;
    let mut value = json!({
        "source": { "sha256": source.sha256, "size": source.bytes.len() },
        // An encrypted file has no readable container until it is opened.
        "container": if encryption.is_none() { probe(&source.probe()?) } else { Value::Null },
        "format": format(opened.session.input(id)?),
        "read_only": opened.session.document(id)?.is_read_only(),
        "encryption": encryption.map(|e| match e {
            Encryption::OfficeAgile => "OfficeAgile",
            Encryption::OpenDocument { .. } => "OpenDocument",
        }),
        "loading": {
            "parts": { "loaded": load.parts.loaded, "total": load.parts.total },
            "page_count": progress(load.page_count),
            "search": progress(load.search),
            "formulas": progress(load.formulas),
            "compatibility": progress(load.compatibility),
        },
        "document": summary(&opened, &snapshot)?,
        "diagnostics": places.diagnostics(),
        "cramped_reports": places.cramped(&opened.session.cramped_reports(&snapshot)?),
        "unread": snapshot.model().unread().iter().map(unread).collect::<Vec<_>>(),
        "external_links": opened.session.external_links(&snapshot)?.iter().map(|link| json!({
            "part": link.part,
            "kind": format!("{:?}", link.kind),
            "cached": link.cache.is_some(),
        })).collect::<Vec<_>>(),
    });
    if args.has("--objects") || args.has("--text") {
        let model = snapshot.model();
        let index = bookmarks(model)?;
        value["objects"] = objects(&places, &index, model.order(), args.has("--text"))?.into();
    }
    if args.has("--parts") {
        value["parts"] = opened
            .session
            .parts(id)?
            .map(|part| json!({ "name": part.name, "size": part.size }))
            .collect();
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eoc::model::{Cell, CellAddress, Document, Model, Table};

    #[test]
    fn blocks_are_listed_in_their_cells_with_the_path_that_a_manifest_takes() {
        let table = |text: &str| {
            let mut table = Table::new(1, 1).unwrap();
            let cell = Cell {
                text: text.into(),
                ..Cell::default()
            };
            table.set(0, 0, cell).unwrap();
            Object::Table(table)
        };
        let mut model = Model::default();
        model.insert(Object::Paragraph("0".into())).unwrap();
        let outer = model.insert(table("A")).unwrap();
        model.adopt_cells(outer).unwrap();
        let cell = CellAddress {
            table: outer,
            row: 0,
            column: 0,
        };
        let inner = model.insert_in_cell(cell, 0, table("B")).unwrap();
        model.adopt_cells(inner).unwrap();
        let snapshot = Document::new(model).unwrap().snapshot().unwrap();
        let places = Places::new(&snapshot);
        let index = ReferenceIndex::default();
        let found = objects(&places, &index, snapshot.model().order(), true).unwrap();
        assert_eq!(found.len(), 2);
        let blocks = &found[1]["cells"][0]["blocks"];
        assert_eq!(found[1]["cells"][0]["cell"], "A1");
        assert_eq!(blocks[0]["kind"], "table");
        assert_eq!(blocks[1]["text"], "A");
        assert_eq!(blocks[1]["object"], 1);
        assert_eq!(blocks[1]["path"], json!([{ "cell": "A1", "block": 1 }]));
        let deep = &blocks[0]["cells"][0]["blocks"][0];
        assert_eq!(deep["text"], "B");
        assert_eq!(deep["object"], 1);
        assert_eq!(
            deep["path"],
            json!([{ "cell": "A1", "block": 0 }, { "cell": "A1", "block": 0 }])
        );
        assert!(found[0].get("path").is_none() && found[1].get("path").is_none());
    }
}
