//! Host behaviours that involve no window: a stale write, formula completion and text export.

use std::fs;
use std::sync::atomic::AtomicBool;

use eoc::delimited::Dialect;
use eoc::export::sheet::{FormulaOutput, SheetError, TextOptions, export_text};
use eoc::model::{CellAddress, CellValue, Document, ModelError, ObjectId, Snapshot};
use eoc::storage::{CommitError, Storage, Target, Write};
use eoc::table::edit::set_value;
use eoc::table::formula::{ErrorKind, FormulaBar};
use eoc::table::workbook::table;
use eoc::{Layout, Session};
use serde_json::{Value, json};

use super::authoring::Room;
use super::{Case, Failure, Outcome, check, invalid};

const BOOK: &[u8] = include_bytes!("../../../../tests/fixtures/analysis.xlsx");

fn fail(error: impl std::fmt::Debug) -> Failure {
    Failure {
        stage: "behavior",
        code: format!("{error:?}"),
    }
}

fn word(value: &Value) -> Result<&str, Failure> {
    value.as_str().ok_or_else(invalid)
}

fn number(value: &Value) -> Result<f64, Failure> {
    value.as_f64().ok_or_else(invalid)
}

/// Brings a document to the revision of the case by writing a cell outside its data.
fn advance(doc: &Document, sheet: ObjectId, revision: u64) -> Result<Snapshot, Failure> {
    let mut current = doc.snapshot()?;
    while current.version().revision < revision {
        let value = CellValue::Number(current.version().revision as f64 + 1.);
        let at = CellAddress {
            table: sheet,
            row: 40,
            column: 9,
        };
        current = doc.edit(current.version(), |tx| set_value(tx, at, value))?;
    }
    Ok(current)
}

pub fn stale(case: &Case) -> Outcome {
    let (before, observe) = (&case.before, &case.observe);
    let base = before["revision"].as_u64().ok_or_else(invalid)?;
    let (name, cell) = word(&before["anchor"])?
        .split_once('!')
        .ok_or_else(invalid)?;
    check(
        cell == "B2" && before["save_point"] == base && case.input["expected"] == base,
        "manifest",
        "anchor",
    )?;
    let room = Room::new()?;
    let path = room.file("analysis.xlsx");
    fs::write(&path, BOOK)?;
    let open = || -> Result<(Session<'static>, ObjectId), Failure> {
        let mut session = Session::default();
        let id = session.open_bytes(&fs::read(&path)?).map_err(fail)?;
        let snapshot = session.document(id)?.snapshot()?;
        let sheet = snapshot.model().sheet_by_name(name).ok_or_else(invalid)?;
        let ready = advance(session.document(id)?, sheet, base)?;
        session.document(id)?.mark_saved(&ready)?;
        Ok((session, sheet))
    };
    let at = |sheet| CellAddress {
        table: sheet,
        row: 1,
        column: 1,
    };
    let value = |snapshot: &Snapshot, sheet| -> Result<Value, Failure> {
        match table(snapshot.model(), sheet)?.value(1, 1) {
            CellValue::Number(n) => Ok(json!(n)),
            other => Err(fail(other)),
        }
    };
    let write = |doc: &Document, sheet, version, n| {
        doc.edit(version, |tx| set_value(tx, at(sheet), CellValue::Number(n)))
    };

    let (session, sheet) = open()?;
    let id = session.document_ids().next().ok_or_else(invalid)?;
    let doc = session.document(id)?;
    let start = doc.snapshot()?;
    check(
        start.version().revision == base && value(&start, sheet)? == number(&before["value"])?,
        "before",
        "value",
    )?;
    let written = write(doc, sheet, start.version(), number(&case.input["write"])?)?;
    check(
        value(&written, sheet)? == number(&observe["value"])?
            && observe["newer_than_5"] == (written.version().revision > base)
            && observe["save_point"] == doc.saved_revision()?
            && doc.is_modified()?,
        "observe",
        "write",
    )?;
    check(
        observe["undo_delta"] == 1
            && doc.undo(written.version())?.content_id() == start.content_id(),
        "observe",
        "undo",
    )?;

    let (session, sheet) = open()?;
    let id = session.document_ids().next().ok_or_else(invalid)?;
    let doc = session.document(id)?;
    let start = doc.snapshot()?;
    let (input, want) = (&case.failure["input"], &case.failure["observe"]);
    let other = write(
        doc,
        sheet,
        start.version(),
        number(&input["intervening_write"])?,
    )?;
    let late = write(doc, sheet, start.version(), number(&input["write"])?).err();
    check(
        matches!(late, Some(ModelError::StaleRevision { expected, actual })
            if want["error"] == "StaleRevision" && input["expected"] == expected
                && input["current_revision"] == actual),
        "refusal",
        "error",
    )?;
    let current = doc.snapshot()?;
    check(
        current.version() == other.version()
            && want["revision"] == current.version().revision
            && value(&current, sheet)? == number(&want["value"])?
            && want["save_point"] == doc.saved_revision()?,
        "keep",
        "document",
    )?;
    let (fresh, own) = open()?;
    let id = fresh.document_ids().next().ok_or_else(invalid)?;
    check(
        value(&fresh.document(id)?.snapshot()?, own)? == number(&want["disk_value"])?,
        "keep",
        "file",
    )?;
    let undone = doc.undo(current.version())?;
    check(
        undone.content_id() == start.content_id() && want["extra_undo_steps"] == 0,
        "keep",
        "history",
    )
}

pub fn completion(case: &Case) -> Outcome {
    let (before, observe) = (&case.before, &case.observe);
    let offered: Vec<&str> = before["offered"]
        .as_array()
        .ok_or_else(invalid)?
        .iter()
        .map(word)
        .collect::<Result<_, _>>()?;
    let doc = eoc::table::workbook::new_workbook()?;
    let version = doc.snapshot()?.version();
    let draft = || -> Result<FormulaBar, Failure> {
        let source = word(&before["draft"])?;
        let mut bar = FormulaBar::new(source).map_err(fail)?;
        bar.select(source.len()..source.len()).map_err(fail)?;
        check(bar.suggestions(&offered) == offered, "before", "offered")?;
        Ok(bar)
    };
    let mut bar = draft()?;
    let taken = bar.complete(word(&case.input["click"])?, &offered).is_ok();
    let caret = bar.selection();
    check(
        observe["accepted"] == taken
            && observe["draft"] == bar.source()
            && caret.is_empty()
            && observe["caret_utf16"] == bar.source()[..caret.start].encode_utf16().count(),
        "observe",
        "draft",
    )?;
    let mut bar = draft()?;
    let refused = bar.complete(word(&case.failure["input"]["click"])?, &offered);
    let want = &case.failure["observe"];
    check(
        refused.is_err_and(|error| error.kind == ErrorKind::InvalidCompletion)
            && want["accepted"] == false
            && want["draft"] == bar.source(),
        "refusal",
        "draft",
    )?;
    // A draft is no edit, whether a completion was taken or not.
    let end = doc.snapshot()?;
    check(
        end.version() == version
            && !doc.can_undo(version)?
            && want["history_delta"] == 0
            && want["revision"] == before["revision"]
            && observe["revision"] == before["revision"]
            && observe["cell"] == before["cell"],
        "keep",
        "history",
    )
}

pub fn sheet_text(case: &Case) -> Outcome {
    let (before, observe) = (&case.before, &case.observe);
    let room = Room::new()?;
    let source = room.0.join(word(&before["owner"])?);
    fs::write(&source, BOOK)?;
    let mut session = Session::default();
    let id = session.open_bytes(&fs::read(&source)?).map_err(fail)?;
    let doc = session.document(id)?;
    let opened = doc.snapshot()?;
    let tabs = opened.model().order().to_vec();
    let names: Vec<_> = tabs
        .iter()
        .filter_map(|tab| opened.model().sheet(*tab))
        .map(|sheet| sheet.name.clone())
        .collect();
    check(before["sheets"] == json!(names), "before", "sheets")?;
    let saved = before["save_point"].as_u64().ok_or_else(invalid)?;
    let point = advance(doc, tabs[0], saved)?;
    doc.mark_saved(&point)?;
    let ready = advance(
        doc,
        tabs[0],
        before["revision"].as_u64().ok_or_else(invalid)?,
    )?;
    let size = std::num::NonZeroU64::MIN.saturating_add(9_143_999);
    let layout = Layout {
        content_width_emu: size,
        content_height_emu: size,
    };
    let mut view = session.attach_view(id, layout)?;
    let index = |value: &Value| -> Result<ObjectId, Failure> {
        let at = value["show_index"].as_u64().ok_or_else(invalid)?;
        tabs.get(at as usize).copied().ok_or_else(invalid)
    };
    session.select(&mut view, Some(index(&case.input)?))?;
    let options = TextOptions::new(Dialect::TSV, FormulaOutput::Values);
    let storage = Storage::open(&room.0.join("records"))?;
    let target = room.file(word(&case.input["target"])?);
    let state = |want: &Value| -> Outcome {
        let active = view
            .selection()
            .and_then(|tab| ready.model().sheet(tab))
            .map(|sheet| sheet.name.clone());
        check(
            doc.snapshot()?.version() == ready.version()
                && want["revision"] == ready.version().revision
                && want["save_point"] == doc.saved_revision()?
                && want["dirty"] == doc.is_modified()?
                && want["active"] == json!(active)
                && want["owner"] == before["owner"]
                && want["source_changed"] == (fs::read(&source)? != BOOK),
            "state",
            "document",
        )
    };

    // Cancelled at the last moment, once while encoding and once before the file is published.
    let want = &case.failure["observe"];
    check(
        case.failure["input"]["cancel"] == "before_commit",
        "manifest",
        "cancel",
    )?;
    let tab = index(&case.failure["input"])?;
    let mut checks = 0;
    let output = export_text(&ready, tab, &options, 4096, &mut || {
        checks += 1;
        false
    })
    .map_err(fail)?;
    let mut seen = 0;
    let stopped = export_text(&ready, tab, &options, 4096, &mut || {
        seen += 1;
        seen == checks
    });
    check(
        matches!(stopped, Err(SheetError::Cancelled)),
        "refusal",
        "export",
    )?;
    let job = |bytes| -> Result<Write, Failure> {
        Write::export(&ready, bytes, Target::new_file(&target).map_err(fail)?).map_err(fail)
    };
    let stopped = storage.commit(job(output.bytes.clone())?, &AtomicBool::new(true));
    check(
        matches!(stopped, Err(CommitError::Cancelled))
            && want["published"] == json!(room.created()?),
        "refusal",
        "commit",
    )?;
    state(want)?;

    storage
        .commit(job(output.bytes)?, &AtomicBool::new(false))
        .map_err(fail)?;
    let written = fs::read_to_string(&target).map_err(fail)?;
    let mut rows = Vec::new();
    for line in written.lines().skip(1) {
        let (name, amount) = line.split_once('\t').ok_or_else(invalid)?;
        rows.push(json!([name, amount.parse::<i64>().map_err(fail)?]));
    }
    check(
        observe["rows_excluding_header"] == json!(rows)
            && observe["separator"] == u32::from(options.dialect.delimiter)
            && observe["separator"] == case.input["separator"],
        "observe",
        "rows",
    )?;
    state(observe)
}
