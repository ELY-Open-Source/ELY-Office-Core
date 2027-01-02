use std::cell::Cell;
use std::collections::HashMap;
use std::num::NonZeroU32;
use std::ops::Range;
use std::path::PathBuf;

use eoc::doc::ReferenceIndex;
use eoc::model::{
    CellAddress, CellRange, CellValue, Format, Model, ModelError, ObjectId, ParagraphPlace,
    SlideId, Snapshot, Transaction, Version,
};
use eoc::table::formula::{self, ExpressionKind};
use eoc::table::{edit as sheet_edit, workbook};
use eoc::text::Fonts;
use eoc::{DocumentApp, EditTarget, SaveTarget, Session, format_text};
use serde_json::{Value, json};

use crate::args::Args;
use crate::calc::{self, Settings};
use crate::cancel::Cancel;
use crate::error::{Code, Failure, Result, Site};
use crate::input::{Opened, Source, credential, read};
use crate::manifest::{Action, Input, Manifest, Operation, Step, Target};
use crate::pages::{Typeface, pdf};
use crate::places::{Places, bookmarks};
use crate::store::{Output, describe, publish};

/// Applies actions whose object indexes and byte ranges refer to one source revision.
struct Editor<'a> {
    source: &'a Model,
    index: &'a ReferenceIndex,
    cancel: &'a Cancel,
    replaced: HashMap<EditTarget, Vec<(Range<usize>, usize)>>,
    fonts: &'a Fonts,
}

fn area(model: &Model, sheet: &str, range: &str) -> Result<CellRange> {
    let id = model
        .sheet_by_name(sheet)
        .ok_or_else(|| Failure::argument("MissingSheet"))?;
    named_range(id, range)
}

fn named_range(table: ObjectId, range: &str) -> Result<CellRange> {
    let invalid = || Failure::argument("InvalidCellRange");
    let parsed = formula::parse(&format!("={range}")).map_err(|_| invalid())?;
    let ExpressionKind::Reference(at) = parsed.nodes()[parsed.root()].kind else {
        return Err(invalid());
    };
    let reference = &parsed.references()[at];
    if reference.qualifier.is_some() {
        return Err(invalid());
    }
    reference.range(table).ok_or_else(invalid)
}

fn cell(model: &Model, sheet: &str, name: &str) -> Result<CellAddress> {
    single(area(model, sheet, name)?)
}

fn single(range: CellRange) -> Result<CellAddress> {
    if range.row_count != 1 || range.column_count != 1 {
        return Err(Failure::argument("InvalidCellRange"));
    }
    Ok(CellAddress {
        table: range.table,
        row: range.first_row,
        column: range.first_column,
    })
}

fn value(input: &Input) -> CellValue {
    match input {
        Input::Blank(()) => CellValue::Blank,
        Input::Boolean(value) => CellValue::Boolean(*value),
        Input::Number(value) => CellValue::Number(*value),
        Input::Text(value) => CellValue::Text(value.clone()),
        Input::Formula { formula } => CellValue::Formula(formula.clone()),
    }
}

fn color(text: &str) -> Option<[u8; 3]> {
    if text.len() != 6 || !text.is_ascii() {
        return None;
    }
    let channel = |at: usize| u8::from_str_radix(&text[at..at + 2], 16).ok();
    Some([channel(0)?, channel(2)?, channel(4)?])
}

fn text_format(source: &crate::manifest::Format) -> Result<Format> {
    let invalid = || Failure::argument("InvalidFormat");
    let size = source
        .size_pt
        .map(|size| {
            let hundredths = (size * 100.).round();
            (1.0..=f64::from(u32::MAX))
                .contains(&hundredths)
                .then(|| NonZeroU32::new(hundredths as u32))
                .flatten()
                .ok_or_else(invalid)
        })
        .transpose()?;
    let rgb = source
        .color
        .as_deref()
        .map(|text| color(text).ok_or_else(invalid))
        .transpose()?;
    let format = Format {
        bold: source.bold,
        italic: source.italic,
        font_family: source.font.clone(),
        font_size_hundredths_pt: size,
        color_rgb: rgb,
        ..Format::default()
    };
    if format == Format::default() {
        return Err(invalid());
    }
    Ok(format)
}

impl Editor<'_> {
    /// The body object at this position, or the block that the path reaches in its cells.
    fn object(&self, index: usize, path: &[Step]) -> Result<ObjectId> {
        let pick = |list: &[ObjectId], index: usize| {
            let missing = || Failure::argument("MissingObject").with("objects", list.len());
            list.get(index).copied().ok_or_else(missing)
        };
        let mut id = pick(self.source.order(), index)?;
        for step in path {
            let at = single(named_range(id, &step.cell)?)?;
            id = pick(self.source.story(at)?, step.block)?;
        }
        Ok(id)
    }

    fn slide(&self, number: usize) -> Result<SlideId> {
        let slides = self.source.slides();
        number
            .checked_sub(1)
            .and_then(|at| slides.get(at))
            .copied()
            .ok_or_else(|| Failure::argument("MissingSlide").with("slides", slides.len()))
    }

    fn text(&self, target: &Target) -> Result<(EditTarget, Range<usize>)> {
        let (target, bytes) = match target {
            Target::Bookmark { bookmark } => {
                let found = self
                    .index
                    .bookmarks
                    .get(bookmark)
                    .ok_or_else(|| Failure::argument("MissingBookmark"))?;
                (
                    EditTarget::Object(found.paragraph),
                    Some(found.bytes.clone()),
                )
            }
            Target::Cell { sheet, cell: name } => {
                (EditTarget::Cell(cell(self.source, sheet, name)?), None)
            }
            Target::Object {
                object,
                path,
                bytes,
            } => (
                EditTarget::Object(self.object(*object, path)?),
                bytes.map(|[start, end]| start..end),
            ),
        };
        let text = target.text(self.source)?;
        let bytes = bytes.unwrap_or(0..text.len());
        if text.get(bytes.clone()).is_none() {
            return Err(Failure::argument("InvalidTextRange").with("length", text.len()));
        }
        Ok((target, bytes))
    }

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
        match operation {
            Operation::ReplaceText { target, from, to } => {
                let (target, bytes) = self.text(target)?;
                let before = &target.text(self.source)?[bytes.clone()];
                if from.as_deref().is_some_and(|expected| expected != before) {
                    return Err(
                        Failure::new(Code::Conflict, "TextMismatch").at(match target {
                            EditTarget::Object(id) => Site::Object(id),
                            EditTarget::Cell(at) => Site::Cell(at),
                        }),
                    );
                }
                let range = self.current(target, &bytes, true)?;
                tx.replace_utf8(target, &[(range, to)])?;
                let group = self.replaced.entry(target).or_default();
                let at = group.partition_point(|(old, _)| old.start < bytes.start);
                group.insert(at, (bytes, to.len()));
            }
            Operation::FormatText { target, format } => {
                let (target, bytes) = self.text(target)?;
                let EditTarget::Object(id) = target else {
                    return Err(Failure::new(Code::Unsupported, "CellTextFormat"));
                };
                let range = self.current(target, &bytes, false)?;
                format_text(tx, self.fonts, id, range, &text_format(format)?)?;
            }
            Operation::InsertParagraph { before, path, text } => {
                let Some(before) = before else {
                    if !path.is_empty() {
                        return Err(Failure::argument("MissingObject"));
                    }
                    tx.insert_paragraph(text.clone(), ParagraphPlace::End)?;
                    return Ok(());
                };
                let next = self.object(*before, path)?;
                tx.insert_paragraph(text.clone(), ParagraphPlace::Before(next))?;
            }
            Operation::RemoveObject { object, path } => {
                tx.remove(self.object(*object, path)?)?;
            }
            Operation::ProtectPart {
                object,
                path,
                protect,
            } => tx.protect_part(self.object(*object, path)?, *protect)?,
            Operation::SetCell {
                sheet,
                cell: name,
                value: input,
            } => {
                let at = cell(tx.model(), sheet, name)?;
                sheet_edit::set_value(tx, at, value(input))?;
            }
            Operation::SetRange {
                sheet,
                range,
                values,
            } => {
                let range = area(tx.model(), sheet, range)?;
                if values.len() != range.row_count as usize
                    || values
                        .iter()
                        .any(|row| row.len() != range.column_count as usize)
                {
                    return Err(Failure::argument("RangeSize")
                        .with("rows", range.row_count)
                        .with("columns", range.column_count));
                }
                let values = values.iter().flatten().map(value);
                let cancelled = || self.cancel.check().is_err();
                sheet_edit::set_values(tx, range, values, &cancelled)?;
            }
            Operation::SetNumberFormat { sheet, range, code } => {
                let range = area(tx.model(), sheet, range)?;
                for row in range.first_row..range.first_row + range.row_count {
                    self.cancel.check()?;
                    for column in range.first_column..range.first_column + range.column_count {
                        let at = CellAddress {
                            table: range.table,
                            row,
                            column,
                        };
                        sheet_edit::set_number_format(tx, at, code.clone())?;
                    }
                }
            }
            Operation::AddSheet { name } => {
                workbook::add_sheet(tx, name)?;
            }
            Operation::RenameSheet { sheet, name } => {
                let id = area(tx.model(), sheet, "A1")?.table;
                workbook::rename_sheet(tx, id, name)?;
            }
            Operation::MoveSheet { sheet, to } => {
                let id = area(tx.model(), sheet, "A1")?.table;
                workbook::move_sheet(tx, id, place(*to)?)?;
            }
            Operation::SetNotes { slide, text } => {
                tx.set_slide_notes(self.slide(*slide)?, text.clone())?;
            }
            Operation::HideSlide { slide, hidden } => {
                tx.set_slide_hidden(self.slide(*slide)?, *hidden)?;
            }
            Operation::MoveSlide { slide, to } => {
                tx.move_slide(self.slide(*slide)?, place(*to)?)?;
            }
            Operation::RemoveSlide { slide } => tx.remove_slide(self.slide(*slide)?)?,
            Operation::SaveCopy { .. } | Operation::ExportPdf { .. } => {}
        }
        Ok(())
    }
}

fn place(number: usize) -> Result<usize> {
    number
        .checked_sub(1)
        .ok_or_else(|| Failure::argument("InvalidPosition"))
}

/// The first action whose prefix the document rejects when the batch only fails as a whole.
fn culprit<'a>(
    snapshot: &Snapshot,
    index: &ReferenceIndex,
    edits: &[&'a Action],
    fonts: &Fonts,
    cancel: &Cancel,
) -> Option<&'a Action> {
    (1..=edits.len()).find_map(|count| {
        let checked = snapshot.preview_edit(|tx| {
            let mut editor = Editor {
                source: snapshot.model(),
                index,
                cancel,
                replaced: HashMap::new(),
                fonts,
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
        .filter(|action| action.operation.file().is_none())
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
    let names_font = |action: &&Action| matches!(&action.operation, Operation::FormatText { format, .. } if format.font.is_some());
    let fonts = if opened.session.input(opened.id)?.app() == DocumentApp::Show
        && edits.iter().any(names_font)
    {
        Typeface::load(args, opened)?.fonts
    } else {
        Fonts::default()
    };
    let mut editor = Editor {
        source: snapshot.model(),
        index: &index,
        cancel,
        replaced: HashMap::new(),
        fonts: &fonts,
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
                culprit(&snapshot, &index, &edits, &fonts, cancel)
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
    let named = manifest
        .actions
        .iter()
        .any(|a| a.operation.file().is_some());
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
                Operation::SaveCopy { file: name } => {
                    let path = file(directory, name, extension)?;
                    let bytes = save_copy(&opened, &snapshot, &settings, key, cancel)?;
                    outputs.push(Output { path, bytes });
                    reports.push(json!({ "kind": "copy", "action": action.id }));
                }
                Operation::ExportPdf {
                    file: name,
                    allow_unprotected,
                } => {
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
                _ => {}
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
                replaced: HashMap::new(),
                fonts: &Fonts::default(),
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
