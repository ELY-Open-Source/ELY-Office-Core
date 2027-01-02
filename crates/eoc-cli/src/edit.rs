use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;

use eoc::desk::form::{self, Sheet, Step, TextPlace, TextUse};
use eoc::doc::ReferenceIndex;
use eoc::model::{
    CellAddress, CommentId, Model, ModelError, ObjectId, SlideId, Snapshot, StyleId, Transaction,
    Version,
};
use eoc::text::Fonts;
use eoc::{DocumentApp, EditTarget, Input, SaveTarget, Session};
use serde_json::{Value, json};

use crate::args::Args;
use crate::calc::{self, Settings};
use crate::cancel::Cancel;
use crate::error::{Code, Failure, Result, Site};
use crate::input::{Opened, Source, credential, read};
use crate::manifest::{Action, Manifest, Operation, Output as Wanted};
use crate::pages::{Typeface, pdf};
use crate::places::{Places, bookmarks};
use crate::store::{Output, describe, publish};

/// Applies actions whose object numbers and byte ranges refer to one source revision.
struct Editor<'a> {
    source: &'a Model,
    index: &'a ReferenceIndex,
    cancel: &'a Cancel,
    input: Option<Input>,
    fonts: &'a Fonts,
    replaced: HashMap<EditTarget, Vec<(Range<usize>, usize)>>,
}

/// The source with the sheets that earlier actions left.
struct Found<'e, 'a> {
    editor: &'e mut Editor<'a>,
    current: &'e Model,
}

fn sheet(model: &Model, sheet: Sheet<'_>) -> Result<ObjectId> {
    let found = match sheet {
        Sheet::Name(name) => model.sheet_by_name(name),
        // A manifest names sheets, whose numbers no report shows.
        Sheet::Number(_) => None,
    };
    found.ok_or_else(|| Failure::argument("MissingSheet"))
}

fn index(number: u64) -> Option<usize> {
    usize::try_from(number).ok()
}

impl form::Places for Found<'_, '_> {
    type Error = Failure;

    /// The body object at this position, or the block that the path reaches in its cells.
    fn object(&mut self, number: u64, path: &[Step]) -> Result<ObjectId> {
        let source = self.editor.source;
        let pick = |list: &[ObjectId], at: Option<usize>| {
            let missing = || Failure::argument("MissingObject").with("objects", list.len());
            at.and_then(|at| list.get(at)).copied().ok_or_else(missing)
        };
        let mut id = pick(source.order(), index(number))?;
        for step in path {
            let at = CellAddress {
                table: id,
                row: step.row,
                column: step.column,
            };
            id = pick(source.story(at)?, Some(step.block))?;
        }
        Ok(id)
    }

    fn sheet(&mut self, name: Sheet<'_>) -> Result<ObjectId> {
        sheet(self.current, name)
    }

    fn slide(&mut self, number: u64) -> Result<SlideId> {
        let slides = self.editor.source.slides();
        index(number)
            .and_then(|number| slides.get(number.checked_sub(1)?))
            .copied()
            .ok_or_else(|| Failure::argument("MissingSlide").with("slides", slides.len()))
    }

    fn style(&mut self, _: u64) -> Result<StyleId> {
        Err(Failure::new(Code::Unsupported, "StyleReference"))
    }

    fn comment(&mut self, number: u64) -> Result<CommentId> {
        let source = self.editor.source;
        let missing =
            || Failure::argument("MissingComment").with("comments", source.comments().count());
        let found = index(number).and_then(|number| source.comments().nth(number));
        found.map(|(id, _)| id).ok_or_else(missing)
    }

    fn text(
        &mut self,
        place: TextPlace<'_>,
        purpose: TextUse<'_>,
    ) -> Result<(EditTarget, Range<usize>)> {
        let source = self.editor.source;
        let (target, bytes) = match place {
            TextPlace::Bookmark(name) => {
                let found = self.editor.index.bookmarks.get(name);
                let found = found.ok_or_else(|| Failure::argument("MissingBookmark"))?;
                let bytes = Some(found.bytes.clone());
                (EditTarget::Object(found.paragraph), bytes)
            }
            TextPlace::Object(id, bytes) => (EditTarget::Object(id), bytes),
            TextPlace::Cell {
                sheet: name,
                row,
                column,
                bytes,
            } => {
                let table = sheet(source, name)?;
                (EditTarget::Cell(CellAddress { table, row, column }), bytes)
            }
        };
        let text = target.text(source)?;
        let bytes = bytes.unwrap_or(0..text.len());
        let Some(before) = text.get(bytes.clone()) else {
            return Err(Failure::argument("InvalidTextRange").with("length", text.len()));
        };
        let TextUse::Replace { from, to } = purpose else {
            return Ok((target, self.editor.current(target, &bytes, false)?));
        };
        if from.is_some_and(|expected| expected != before) {
            return Err(
                Failure::new(Code::Conflict, "TextMismatch").at(match target {
                    EditTarget::Object(id) => Site::Object(id),
                    EditTarget::Cell(at) => Site::Cell(at),
                }),
            );
        }
        let range = self.editor.current(target, &bytes, true)?;
        let group = self.editor.replaced.entry(target).or_default();
        let at = group.partition_point(|(old, _)| old.start < bytes.start);
        group.insert(at, (bytes, to.len()));
        Ok((target, range))
    }
}

impl Editor<'_> {
    /// Map a source range past the replacements already made in the same text.
    fn current(
        &self,
        target: EditTarget,
        bytes: &Range<usize>,
        replace: bool,
    ) -> Result<Range<usize>> {
        let mut shift = 0isize;
        for (old, inserted) in self.replaced.get(&target).into_iter().flatten() {
            if old == bytes && !replace {
                let start = bytes.start.saturating_add_signed(shift);
                return Ok(start..start + inserted);
            }
            if old.start == bytes.start || old.start < bytes.end && bytes.start < old.end {
                return Err(Failure::argument("OverlappingText"));
            }
            if old.end <= bytes.start {
                shift += *inserted as isize - old.len() as isize;
            }
        }
        Ok(bytes.start.saturating_add_signed(shift)..bytes.end.saturating_add_signed(shift))
    }

    fn apply(&mut self, tx: &mut Transaction<'_>, operation: &Operation) -> Result<()> {
        let Operation::Edit(edit) = operation else {
            return Ok(());
        };
        let mut found = Found {
            current: tx.model(),
            editor: self,
        };
        let operation = form::read(&edit.name, &edit.fields, &mut found)?;
        let cancelled = || self.cancel.check().is_err();
        Ok(operation.apply(tx, (self.input, self.fonts), &cancelled)?)
    }
}

/// The first action whose prefix the document rejects when the batch only fails as a whole.
fn culprit<'a>(
    snapshot: &Snapshot,
    index: &ReferenceIndex,
    edits: &[&'a Action],
    (input, fonts): (Option<Input>, &Fonts),
    cancel: &Cancel,
) -> Option<&'a Action> {
    (1..=edits.len()).find_map(|count| {
        let checked = snapshot.preview_edit(|tx| {
            let mut editor = Editor {
                source: snapshot.model(),
                index,
                cancel,
                input,
                fonts,
                replaced: HashMap::new(),
            };
            for action in &edits[..count] {
                editor
                    .apply(tx, &action.operation)
                    .map_err(|_| ModelError::InvalidLocation)?;
            }
            Ok(())
        });
        checked.is_err().then(|| edits[count - 1])
    })
}

/// Commit every document change of a batch as one transaction, or none of them.
pub fn commit(
    args: &Args,
    opened: &Opened,
    expected_revision: u64,
    actions: &[Action],
    cancel: &Cancel,
) -> Result<Snapshot> {
    let snapshot = opened.snapshot()?;
    let document = opened.session.document(opened.id)?;
    let expected = Version {
        revision: expected_revision,
        ..snapshot.version()
    };
    let edits: Vec<_> = actions
        .iter()
        .filter(|action| !action.operation.is_output())
        .collect();
    let places = Places::new(&snapshot);
    let blame = |action: Option<&Action>, failure: Failure| {
        let failure = places.locate(failure);
        match action {
            Some(action) => action.blame(failure),
            None => failure,
        }
    };
    document
        .checked_snapshot(expected)
        .map_err(|error| blame(actions.first(), error.into()))?;
    if edits.is_empty() {
        return Ok(snapshot);
    }
    let index = bookmarks(snapshot.model())?;
    let input = opened.session.input(opened.id)?;
    let names_font =
        |action: &&Action| matches!(&action.operation, Operation::Edit(edit) if edit.names_font());
    let fonts = if input.app() == DocumentApp::Show && edits.iter().any(names_font) {
        Typeface::load(args, opened)?.fonts
    } else {
        Fonts::default()
    };
    let mut editor = Editor {
        source: snapshot.model(),
        index: &index,
        cancel,
        input: Some(input),
        fonts: &fonts,
        replaced: HashMap::new(),
    };
    let failed = Cell::new(None);
    let mut started = false;
    let result = document.edit(expected, |tx| {
        started = true;
        for action in &edits {
            if let Err(failure) = cancel
                .check()
                .and_then(|()| editor.apply(tx, &action.operation))
            {
                failed.set(Some((*action, failure)));
                return Err(ModelError::Cancelled);
            }
        }
        Ok(())
    });
    result.map_err(|error| match failed.take() {
        Some((_, failure)) if failure.code == Code::Cancelled => failure,
        Some((action, failure)) => blame(Some(action), failure),
        None => {
            let action = if started {
                culprit(&snapshot, &index, &edits, (Some(input), &fonts), cancel)
            } else {
                edits.first().copied()
            };
            blame(action, error.into())
        }
    })
}

/// Encode the current revision as a new file and prove that it opens again.
pub fn save_copy(
    opened: &Opened,
    snapshot: &Snapshot,
    settings: &Settings,
    key: Option<&[u8]>,
    cancel: &Cancel,
) -> Result<Vec<u8>> {
    let bytes = if opened.session.input(opened.id)?.app() == DocumentApp::Table {
        calc::encode(opened, &mut settings.calculator(), settings, cancel)?
    } else {
        opened.session.encode(snapshot, SaveTarget::NewFile)?
    };
    cancel.check()?;
    let mut check = Session::default();
    match key {
        Some(key) => check.open_encrypted_bytes(&bytes, key)?,
        None => check.open_bytes(&bytes)?,
    };
    Ok(bytes)
}

fn file(directory: &std::path::Path, name: &str, extension: &str) -> Result<PathBuf> {
    let path = std::path::Path::new(name);
    let plain =
        path.file_name().is_some_and(|file| file == name) && !name.contains(['/', '\\', ':']);
    if !plain {
        return Err(Failure::argument("InvalidOutputName"));
    }
    if !path
        .extension()
        .is_some_and(|found| found.eq_ignore_ascii_case(extension))
    {
        return Err(Failure::argument("ExtensionMismatch").with("expected", extension));
    }
    Ok(directory.join(path))
}

fn changes(source: &Snapshot, result: &Snapshot) -> Value {
    let set = result.changes();
    let (before, after) = (Places::new(source), Places::new(result));
    json!({
        "updated": set.updated.iter().map(|&id| before.object(id)).collect::<Vec<_>>(),
        "removed": set.removed.iter().map(|&id| before.object(id)).collect::<Vec<_>>(),
        "inserted": set.inserted.iter().map(|&id| after.object(id)).collect::<Vec<_>>(),
        "cells": set.cells.iter().map(|at| after.cell(at)).collect::<Vec<_>>(),
        "slides": set.slides.iter().map(|&id| after.slide(id)).collect::<Vec<_>>(),
        "workbook": set.workbook,
    })
}

pub fn run(args: &Args, cancel: &Cancel) -> Result<Value> {
    let settings = Settings::read(args)?;
    let source_file = args.required("--manifest", args.all("--manifest").first())?;
    let (single, directory) = (args.path("--out"), args.path("--out-dir"));
    let key = credential(args, cancel)?;
    let key = key.as_ref().map(|k| k.as_slice());
    let manifest = Manifest::read(&read(source_file, cancel)?)?;
    let named = manifest.actions.iter().any(|a| a.operation.is_output());
    match (&single, &directory, named) {
        (Some(_), None, false) | (None, Some(_), true) => {}
        (Some(_), Some(_), _) => return Err(Failure::argument("OutputGivenTwice")),
        (_, _, true) => return Err(Failure::argument("MissingOption").with("option", "--out-dir")),
        (_, _, false) => return Err(Failure::argument("MissingOption").with("option", "--out")),
    }
    let source = Source::read(&args.inputs[0], args, cancel)?;
    if source.sha256 != manifest.source_sha256 {
        return Err(Failure::new(Code::Conflict, "SourceFingerprint")
            .with("expected", manifest.source_sha256)
            .with("actual", source.sha256));
    }
    let opened = Opened::new(&source, key)?;
    let before = opened.snapshot()?;
    let snapshot = commit(
        args,
        &opened,
        manifest.expected_revision,
        &manifest.actions,
        cancel,
    )?;
    let extension = opened.save_format()?.1;
    let encrypted = opened.session.encryption(opened.id)?.is_some();
    let mut outputs = Vec::new();
    let mut reports = Vec::new();
    if let Some(path) = single {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        file(std::path::Path::new(""), &name, extension)?;
        let bytes =
            save_copy(&opened, &snapshot, &settings, key, cancel).map_err(|f| opened.locate(f))?;
        outputs.push(Output { path, bytes });
        reports.push(json!({ "kind": "copy" }));
    }
    for action in &manifest.actions {
        let mut produce = |directory: &PathBuf| -> Result<()> {
            match &action.operation {
                Operation::Output(Wanted::SaveCopy { file: name }) => {
                    let path = file(directory, name, extension)?;
                    let bytes = save_copy(&opened, &snapshot, &settings, key, cancel)?;
                    outputs.push(Output { path, bytes });
                    reports.push(json!({ "kind": "copy", "action": action.id }));
                }
                Operation::Output(Wanted::ExportPdf {
                    file: name,
                    allow_unprotected,
                }) => {
                    let path = file(directory, name, "pdf")?;
                    if encrypted && !allow_unprotected {
                        return Err(Failure::new(
                            Code::ProtectionUnavailable,
                            "UnprotectedOutput",
                        ));
                    }
                    let (bytes, report) = pdf(args, &opened, &settings, cancel)?;
                    outputs.push(Output { path, bytes });
                    reports.push(json!({
                        "kind": "pdf", "action": action.id, "layout": report,
                    }));
                }
                Operation::Edit(_) => {}
            }
            Ok(())
        };
        if let Some(directory) = &directory {
            produce(directory).map_err(|failure| action.blame(opened.locate(failure)))?;
        }
    }
    publish(&outputs, cancel)?;
    for (report, output) in reports.iter_mut().zip(&outputs) {
        if let (Value::Object(report), Value::Object(file)) = (report, describe(output)) {
            report.extend(file);
        }
    }
    let document = opened.session.document(opened.id)?;
    Ok(json!({
        "source": { "sha256": source.sha256, "size": source.bytes.len() },
        "revision": {
            "expected": manifest.expected_revision,
            "current": snapshot.version().revision,
            "saved": document.saved_revision()?,
        },
        "settings": settings.describe(),
        "actions": manifest.actions.iter().map(|a| json!({ "id": a.id, "op": a.name })).collect::<Vec<_>>(),
        "changes": changes(&before, &snapshot),
        "diagnostics": Places::new(&snapshot).diagnostics(),
        "cramped_reports": Places::new(&snapshot)
            .cramped(&opened.session.cramped_reports(&snapshot)?),
        "outputs": reports,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eoc::model::{Document, Object, Table};

    /// "0", a table of one row with "AB" and "C" as blocks, and "1".
    fn sample() -> (Document, ObjectId) {
        let mut model = Model::default();
        model.insert(Object::Paragraph("0".into())).unwrap();
        let mut table = Table::new(1, 2).unwrap();
        for (column, text) in [(0, "AB"), (1, "C")] {
            let cell = eoc::model::Cell {
                text: text.into(),
                ..eoc::model::Cell::default()
            };
            table.set(0, column, cell).unwrap();
        }
        let table = model.insert(Object::Table(table)).unwrap();
        model.insert(Object::Paragraph("1".into())).unwrap();
        model.adopt_cells(table).unwrap();
        (Document::new(model).unwrap(), table)
    }

    fn run(document: &Document, values: Vec<Value>) -> Result<Snapshot> {
        let snapshot = document.snapshot()?;
        let (index, cancel) = (ReferenceIndex::default(), Cancel::default());
        let actions = crate::manifest::actions(values, "manifest")?;
        let mut refused = None;
        let next = document.edit(snapshot.version(), |tx| {
            let mut editor = Editor {
                source: snapshot.model(),
                index: &index,
                cancel: &cancel,
                input: None,
                fonts: &Fonts::default(),
                replaced: HashMap::new(),
            };
            for action in &actions {
                if let Err(failure) = editor.apply(tx, &action.operation) {
                    refused = Some(failure);
                    return Err(ModelError::InvalidLocation);
                }
            }
            Ok(())
        });
        match refused {
            Some(failure) => Err(failure),
            None => Ok(next?),
        }
    }

    fn texts(snapshot: &Snapshot, table: ObjectId, column: u32) -> Vec<String> {
        let model = snapshot.model();
        let cell = CellAddress {
            table,
            row: 0,
            column,
        };
        let story = model.story(cell).unwrap().iter();
        story
            .map(|&id| EditTarget::Object(id).text(model).unwrap().to_owned())
            .collect()
    }

    #[test]
    fn a_path_reaches_a_block_for_every_action_on_objects() {
        let (document, table) = sample();
        let base = document.snapshot().unwrap();
        let first = json!([{ "cell": "A1", "block": 0 }]);
        let second = json!([{ "cell": "B1", "block": 0 }]);
        let next = run(
            &document,
            vec![
                json!({ "id": 1, "op": "replace_text", "from": "A", "to": "xy",
                    "target": { "object": 1, "path": first, "bytes": [0, 1] } }),
                json!({ "id": 2, "op": "insert_paragraph", "before": 1, "path": second,
                    "text": "new" }),
                json!({ "id": 3, "op": "remove_object", "object": 1, "path": second }),
            ],
        )
        .unwrap();
        assert_eq!(texts(&next, table, 0), ["xyB"]);
        assert_eq!(texts(&next, table, 1), ["new"]);
        assert_eq!(next.model().order(), base.model().order());
        let back = document.undo(next.version()).unwrap();
        assert_eq!(back.content_id(), base.content_id());
    }

    #[test]
    fn a_protected_part_opens_for_the_actions_after_it() {
        use eoc::model::{GuardKind, GuardedPart, Location};
        let mut model = Model::default();
        let ids = ["free", "closed"].map(|text| {
            let paragraph = Object::Paragraph(text.into());
            model.insert(paragraph).unwrap()
        });
        let part = GuardedPart {
            kind: GuardKind::Section,
            protected: true,
            keyed: false,
            key: None,
            members: vec![ids[1]],
        };
        model.record_guard(0, part).unwrap();
        model.report_guarded(Location::Object(ids[1])).unwrap();
        let document = Document::new(model).unwrap();
        let protect = |object: usize, protect: bool| json!({ "id": 1, "op": "protect_part", "object": object, "protect": protect });
        let write = json!({ "id": 2, "op": "replace_text", "to": "open",
            "target": { "object": 1 } });
        let refused = run(&document, vec![write.clone()]).err().unwrap();
        assert_eq!(refused.code, Code::ReadOnly);
        assert_eq!(refused.fields["restriction"], "ProtectedRegion");
        let refused = run(&document, vec![protect(0, true)]).err().unwrap();
        assert_eq!(refused.code, Code::InvalidArgument);
        let next = run(&document, vec![protect(1, false), write]).unwrap();
        let text = EditTarget::Object(ids[1]).text(next.model()).unwrap();
        assert_eq!(text, "open");
    }

    #[test]
    fn comments_follow_the_text_that_an_earlier_action_moved() {
        let (document, _) = sample();
        let comment = |id: u64, target: Value| {
            json!({ "id": id, "op": "insert_comment", "target": target, "author": "A",
                "created_unix_ms": 5, "text": "why" })
        };
        let cell = json!([{ "cell": "A1", "block": 0 }]);
        let first = run(
            &document,
            vec![
                json!({ "id": 1, "op": "replace_text", "to": "long",
                    "target": { "object": 1, "path": cell, "bytes": [0, 1] } }),
                comment(2, json!({ "object": 1, "path": cell, "bytes": [1, 2] })),
            ],
        )
        .unwrap();
        let (_, found) = first.model().comments().next().unwrap();
        let eoc::model::CommentTarget::Text { paragraph, bytes } = &found.target else {
            panic!("{found:?}");
        };
        let text = EditTarget::Object(*paragraph).text(first.model()).unwrap();
        assert_eq!((text, &text[bytes.clone()]), ("longB", "B"));
        // A number names a comment of the source.
        let remove = |number: u64| json!({ "id": 1, "op": "remove_comment", "comment": number });
        let failure = run(&document, vec![remove(1)]).err().unwrap();
        assert_eq!(failure.reason, "MissingComment");
        assert_eq!(failure.fields["comments"], 1);
        let next = run(&document, vec![remove(0)]).unwrap();
        assert_eq!(next.model().comments().count(), 0);
    }

    #[test]
    fn a_style_number_is_refused_because_no_report_shows_one() {
        let (document, _) = sample();
        let set = |style: Value| json!({ "id": 1, "op": "set_style", "object": 0, "style": style });
        let failure = run(&document, vec![set(json!(0))]).err().unwrap();
        assert_eq!(
            (failure.code, failure.reason.as_str()),
            (Code::Unsupported, "StyleReference")
        );
        let format = json!({ "id": 1, "op": "set_paragraph_format", "object": 0,
            "format": { "alignment": "center" } });
        let next = run(&document, vec![format]).unwrap();
        let first = next.model().order()[0];
        let found = next.model().paragraph_format(first).unwrap();
        assert_eq!(found.alignment, Some(eoc::model::Alignment::Center));
    }

    #[test]
    fn a_path_outside_the_document_or_to_the_last_block_is_refused() {
        let (document, _) = sample();
        let before = document.snapshot().unwrap().version();
        let remove = |object: usize, cell: &str, block: usize| {
            json!({ "id": 1, "op": "remove_object", "object": object,
                "path": [{ "cell": cell, "block": block }] })
        };
        for (action, reason) in [
            (remove(1, "A1", 1), "MissingObject"),
            (remove(1, "A1:B1", 0), "InvalidCellRange"),
            (remove(1, "C1", 0), "InvalidCell"),
            (remove(0, "A1", 0), "InvalidCell"),
            (remove(1, "A1", 0), "CellContent"),
            (
                json!({ "id": 1, "op": "insert_paragraph", "text": "",
                    "path": [{ "cell": "A1", "block": 0 }] }),
                "MissingObject",
            ),
        ] {
            let failure = run(&document, vec![action]).err().unwrap();
            assert_eq!(failure.reason, reason);
        }
        assert_eq!(document.snapshot().unwrap().version(), before);
    }
}
