use super::{Case, Failure, Outcome, check, invalid};
use eoc::model::{
    CalculatedValue, CellAddress, CellRange, CellValue, Comment, CommentTarget, Document,
    ModelError, ObjectId, Snapshot,
};
use eoc::render::EMU_PER_LOGICAL_PX;
use eoc::table::{
    calculation::{Calculator, Command},
    edit,
    grid::{GridView, Selection},
    remap,
    script::{self, Batch, Capture},
    workbook,
};
use eoc::text::{Fonts, Paragraph, TextStyle};
use eoc::{Conformance, FileFormat, Input, OdfVersion, SaveTarget, Session};
use serde_json::{Value, json};

const COMMENTS: &str = "table_comments";
const SCRIPT: &str = "table_script";
const FONT: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/fonts/Latn/font.ttf"
));

fn fail(error: impl std::fmt::Debug) -> Failure {
    Failure {
        stage: SCRIPT,
        code: format!("{error:?}"),
    }
}

fn text(value: &Value) -> Result<&str, Failure> {
    value.as_str().filter(|s| !s.is_empty()).ok_or_else(invalid)
}

fn number(value: &Value) -> Result<f64, Failure> {
    value.as_f64().ok_or_else(invalid)
}

fn flag(value: &Value) -> Result<bool, Failure> {
    value.as_bool().ok_or_else(invalid)
}

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn sheet(snapshot: &Snapshot) -> Result<ObjectId, Failure> {
    let &[id] = snapshot.model().order() else {
        return Err(invalid());
    };
    Ok(id)
}

fn note_state(case: &Case, snapshot: &Snapshot, sorted: bool) -> Outcome {
    let model = snapshot.model();
    let sheet = sheet(snapshot)?;
    let table = workbook::table(model, sheet)?;
    let (row, fields) = if sorted {
        (1, &case.input)
    } else {
        (0, &case.before)
    };
    let address = at(sheet, row, 0);
    let id = model.cell_comment(address).ok_or_else(invalid)?;
    let note = model.comment(id)?;
    let expected = if sorted {
        &case.observe["value"]
    } else {
        &case.before["A1"]
    };
    check(
        model.comments().count() == 1
            && model.cell_comment(at(sheet, 1 - row, 0)).is_none()
            && note.target == CommentTarget::Cell(address)
            && note.author == case.before["author"]
            && note.created_unix_ms == 0
            && note.text == fields["text"]
            && model.cell_note_visible(id)? == Some(flag(&fields["visible"])?)
            && model.comment_thread(id)?.replies.is_empty()
            && table.value(row, 0) == CellValue::Number(number(expected)?)
            && table.value(1 - row, 0) == CellValue::Number(number(&case.before["A2"])?),
        COMMENTS,
        "anchor",
    )
}

fn comment_file(case: &Case, format: FileFormat) -> Outcome {
    let mut session = Session::default();
    let file = session.create(format)?;
    let doc = session.document(file)?;
    let blank = doc.snapshot()?;
    let table = sheet(&blank)?;
    let a = number(&case.before["A1"])?;
    let b = number(&case.before["A2"])?;
    check(
        blank
            .model()
            .sheet(table)
            .is_some_and(|s| s.name == case.before["sheet"])
            && a > b
            && case.before["visible"] == false
            && case.input["visible"] == true
            && case.input["text"] != case.before["text"],
        COMMENTS,
        "before",
    )?;
    let initial = doc.edit(blank.version(), |tx| {
        edit::set_value(tx, at(table, 0, 0), CellValue::Number(a))?;
        edit::set_value(tx, at(table, 1, 0), CellValue::Number(b))
    })?;
    let inserted = session.insert_comment(
        initial.version(),
        Comment {
            target: CommentTarget::Cell(at(table, 0, 0)),
            author: text(&case.before["author"])?.to_owned(),
            created_unix_ms: 0,
            text: text(&case.before["text"])?.to_owned(),
        },
    )?;
    note_state(case, &inserted, false)?;
    let bytes = session.encode(&inserted, SaveTarget::NewFile)?;
    let file = session.open_bytes(&bytes)?;
    let doc = session.document(file)?;
    let before = doc.snapshot()?;
    note_state(case, &before, false)?;
    let table = sheet(&before)?;
    let start = at(table, 0, 0);
    let id = before.model().cell_comment(start).ok_or_else(invalid)?;
    let duplicate = before.model().comment(id)?.clone();
    check(
        case.failure["reject"] == "DuplicateCell"
            && case.failure["keep"] == "snapshot_and_history"
            && matches!(session.insert_comment(before.version(), duplicate),
                Err(ModelError::DuplicateCell(cell)) if cell == start)
            && doc.snapshot()?.version() == before.version()
            && !doc.can_undo(before.version())?
            && !doc.can_redo(before.version())?,
        COMMENTS,
        "duplicate",
    )?;
    let range = CellRange {
        table,
        first_row: 0,
        first_column: 0,
        row_count: 2,
        column_count: 1,
    };
    let edited = text(&case.input["text"])?;
    let visible = flag(&case.input["visible"])?;
    let changed = doc.edit(before.version(), |tx| {
        tx.edit_note(id, edited.to_owned())?;
        tx.set_note_visible(id, visible)?;
        remap::sort_rows(
            tx,
            range,
            &[remap::SortKey {
                column: 0,
                descending: false,
            }],
        )
    })?;
    check(
        case.input["sort"] == "A1:A2"
            && case.observe["cell"] == "A2"
            && changed.model().cell_comment(at(table, 1, 0)) == Some(id),
        COMMENTS,
        "sort",
    )?;
    note_state(case, &changed, true)?;
    let undo = doc.undo(changed.version())?;
    check(
        case.observe["undo"] == 1
            && undo.content_id() == before.content_id()
            && !doc.can_undo(undo.version())?
            && doc.can_redo(undo.version())?,
        COMMENTS,
        "undo",
    )?;
    note_state(case, &undo, false)?;
    let redo = doc.redo(undo.version())?;
    note_state(case, &redo, true)?;
    let saved = session.encode(&redo, SaveTarget::NewFile)?;
    let copy = session.open_bytes(&saved)?;
    check(
        session.input(copy)? == Input::Document(format),
        COMMENTS,
        "format",
    )?;
    note_state(case, &session.document(copy)?.snapshot()?, true)
}

pub(super) fn comments(case: &Case) -> Outcome {
    let formats = [
        FileFormat::Xlsx(Conformance::Transitional),
        FileFormat::Ods(OdfVersion::V1_4),
    ];
    check(
        case.observe["formats"] == formats.len(),
        COMMENTS,
        "formats",
    )?;
    for format in formats {
        comment_file(case, format)?;
    }
    Ok(())
}

fn prepare_script(case: &Case, doc: &Document, view: &mut GridView) -> Result<Snapshot, Failure> {
    let blank = doc.snapshot()?;
    let sheet = sheet(&blank)?;
    let name = text(&case.before["sheet"])?;
    let code = text(&case.before["A1"])?;
    let formula = text(&case.before["B1"])?;
    let widths: [u32; 3] =
        serde_json::from_value(case.before["widths"].clone()).map_err(|_| invalid())?;
    check(
        case.before["selection"] == "A1:C1" && case.before.get("C1") == Some(&Value::Null),
        SCRIPT,
        "selection",
    )?;
    let data = doc.edit(blank.version(), |tx| {
        workbook::rename_sheet(tx, sheet, name)?;
        edit::set_value(tx, at(sheet, 0, 0), CellValue::Text(code.into()))?;
        edit::set_value(tx, at(sheet, 0, 1), CellValue::Formula(formula.into()))?;
        edit::configure(tx, sheet, |grid| {
            for (column, size) in (0..3).zip(widths) {
                grid.columns.set_size(
                    column..column + 1,
                    Some(u64::from(size) * EMU_PER_LOGICAL_PX as u64),
                )?;
            }
            Ok(())
        })
    })?;
    let before = Calculator::default()
        .calculate(doc, data.version(), Command::Full, view.calculation)
        .map_err(fail)?
        .snapshot;
    let table = workbook::table(before.model(), sheet)?;
    view.selection = Some(Selection::new(table, (0, 0), (0, 2))?);
    let grid = table.grid().ok_or_else(invalid)?;
    check(
        before.model().sheet(sheet).is_some_and(|s| s.name == name)
            && (0..3).zip(widths).all(|(c, w)| {
                !grid.is_bold(0, c)
                    && grid.columns.size(c) == Some(u64::from(w) * EMU_PER_LOGICAL_PX as u64)
            })
            && before.confirmed_result(at(sheet, 0, 1))
                == Some(&CalculatedValue::Number(number(&case.before["value"])?)),
        SCRIPT,
        "before",
    )?;
    Ok(before)
}

fn captured(case: &Case, before: &Snapshot, selected: &Capture) -> Outcome {
    let sheet = sheet(before)?;
    let [a, b, c] = selected.cells() else {
        return Err(invalid());
    };
    let range = CellRange {
        table: sheet,
        first_row: 0,
        first_column: 0,
        row_count: 1,
        column_count: 3,
    };
    check(
        selected.version() == before.version()
            && selected.range() == range
            && a.value == CalculatedValue::Text(text(&case.before["A1"])?.to_owned())
            && a.formula.is_none()
            && b.formula.as_deref() == Some(text(&case.before["B1"])?)
            && b.value == CalculatedValue::Number(number(&case.before["value"])?)
            && c.value == CalculatedValue::Blank
            && c.formula.is_none(),
        SCRIPT,
        "typed_copy",
    )
}

fn measured(case: &Case, snapshot: &Snapshot, fonts: &mut Fonts, style: &TextStyle) -> Outcome {
    let sheet = sheet(snapshot)?;
    let table = workbook::table(snapshot.model(), sheet)?;
    let grid = table.grid().ok_or_else(invalid)?;
    let value = number(&case.observe["C1"])?;
    check(
        table.value(0, 0) == CellValue::Text(text(&case.before["A1"])?.to_owned())
            && table.formula(0, 1) == Some(text(&case.observe["B1"])?)
            && table.value(0, 2) == CellValue::Number(value)
            && (0..3).all(|c| grid.is_bold(0, c))
            && !grid.is_bold(1, 0)
            && !grid.is_bold(0, 3)
            && case.observe["header_bold"] == true
            && case.observe["autofit"] == true,
        SCRIPT,
        "writes",
    )?;
    let mut bold = style.clone();
    bold.style.weight = 700;
    let mut line = Paragraph::new(4096 * EMU_PER_LOGICAL_PX, bold.size_emu * 6 / 5);
    line.rtl = Some(false);
    let texts = [
        text(&case.before["A1"])?.to_owned(),
        number(&case.before["value"])?.to_string(),
        value.to_string(),
    ];
    let pixel = EMU_PER_LOGICAL_PX as u64;
    // Excel 16.0.20625 leaves a quarter of a digit, rounded up, on both sides and three pixels more.
    let zero = fonts.layout("0", &bold, &[], &line)?;
    let [zero] = zero.lines.as_slice() else {
        return Err(invalid());
    };
    let digit = u64::try_from(zero.advance).map_err(|_| invalid())?;
    let digit = (digit + pixel / 2) / pixel;
    let padding = 2 * digit.div_ceil(4) + 3;
    for (col, text) in (0..3).zip(texts) {
        let layout = fonts.layout(&text, &bold, &[], &line)?;
        let [line] = layout.lines.as_slice() else {
            return Err(invalid());
        };
        let advance = u64::try_from(line.advance).map_err(|_| invalid())?;
        let width = (advance.div_ceil(pixel) + padding) * pixel;
        check(
            advance > 0 && grid.columns.size(col) == Some(width),
            SCRIPT,
            "width",
        )?;
    }
    check(grid.columns.size(3).is_none(), SCRIPT, "outside")
}

pub(super) fn script(case: &Case) -> Outcome {
    let mut session = Session::default();
    let file = session.create(FileFormat::Xlsx(Conformance::Transitional))?;
    let doc = session.document(file)?;
    let mut view = GridView::new(320, 128, 1., 1.)?;
    let before = prepare_script(case, doc, &mut view)?;
    let sheet = sheet(&before)?;
    let selected = script::capture(&before, sheet, &view).map_err(fail)?;
    captured(case, &before, &selected)?;
    let mut fonts = Fonts::default();
    let face = fonts
        .add_embedded(FONT.into())?
        .first()
        .copied()
        .ok_or_else(invalid)?;
    let family = fonts
        .info(face)?
        .names
        .first()
        .ok_or_else(invalid)?
        .to_owned();
    let style = TextStyle {
        families: vec![family],
        ..Default::default()
    };
    let amount = number(&case.input["write"])?;
    let mut batch = Batch {
        writes: vec![(2, CalculatedValue::Number(amount))],
        header_bold: Some(flag(&case.input["header_bold"])?),
        autofit: flag(&case.input["autofit"])?,
    };
    check(
        case.input["cell"] == "C1"
            && batch.autofit
            && batch.header_bold == Some(true)
            && case.failure["reject"] == json!(["Formula", "Selection", "StaleRevision"])
            && case.failure["keep"] == "snapshot_and_history",
        SCRIPT,
        "batch",
    )?;
    batch.writes.push((1, CalculatedValue::Number(amount)));
    check(
        matches!(selected.apply(doc, sheet, &view, &batch, &mut fonts, &style),
            Err(script::Error::Formula(address)) if address == at(sheet, 0, 1)),
        SCRIPT,
        "formula",
    )?;
    batch.writes.pop();
    let mut reverse = view.clone();
    reverse.selection = Some(Selection::new(
        workbook::table(before.model(), sheet)?,
        (0, 2),
        (0, 0),
    )?);
    check(
        matches!(
            selected.apply(doc, sheet, &reverse, &batch, &mut fonts, &style),
            Err(script::Error::Selection)
        ) && doc.snapshot()?.version() == before.version()
            && doc.snapshot()?.content_id() == before.content_id()
            && !doc.can_redo(before.version())?,
        SCRIPT,
        "anchor",
    )?;
    let edited = selected
        .apply(doc, sheet, &view, &batch, &mut fonts, &style)
        .map_err(fail)?;
    measured(case, &edited, &mut fonts, &style)?;
    captured(case, &before, &selected)?;
    let undo = doc.undo(edited.version())?;
    check(
        case.observe["undo"] == 1
            && undo.content_id() == before.content_id()
            && workbook::table(undo.model(), sheet)? == workbook::table(before.model(), sheet)?
            && doc.can_redo(undo.version())?,
        SCRIPT,
        "undo",
    )?;
    let base = Calculator::default()
        .calculate(doc, undo.version(), Command::Full, view.calculation)
        .map_err(fail)?
        .snapshot;
    let selected = script::capture(&base, sheet, &view).map_err(fail)?;
    captured(case, &base, &selected)?;
    let extra = number(&case.failure["D5"])?;
    let newer = doc.edit(base.version(), |tx| {
        edit::set_value(tx, at(sheet, 4, 3), CellValue::Number(extra))
    })?;
    check(
        matches!(selected.apply(doc, sheet, &view, &batch, &mut fonts, &style),
            Err(script::Error::Model(ModelError::StaleRevision { expected, actual }))
            if expected == base.version().revision && actual == newer.version().revision),
        SCRIPT,
        "stale",
    )?;
    let kept = doc.snapshot()?;
    let values = workbook::table(kept.model(), sheet)?;
    check(
        kept.version() == newer.version()
            && kept.content_id() == newer.content_id()
            && values.value(4, 3) == CellValue::Number(extra)
            && values.value(0, 2) == CellValue::Blank
            && values.formula(0, 1) == Some(text(&case.before["B1"])?)
            && values.grid() == workbook::table(before.model(), sheet)?.grid()
            && doc.undo(kept.version())?.content_id() == base.content_id(),
        SCRIPT,
        "rollback",
    )
}

#[test]
fn comment_replay_checks_the_anchor_after_reopen() -> Outcome {
    let mut cases = super::catalog(super::ACTIVE, &[]).ok_or_else(invalid)?;
    let case = cases
        .iter_mut()
        .find(|c| c.id == "sdk.table_comments")
        .ok_or_else(invalid)?;
    comments(case)?;
    case.observe["cell"] = "A1".into();
    check(comments(case).is_err(), COMMENTS, "wrong_anchor")
}

#[test]
fn script_replay_checks_results_and_each_refusal() -> Outcome {
    let mut cases = super::catalog(super::ACTIVE, &[]).ok_or_else(invalid)?;
    let case = cases
        .iter_mut()
        .find(|c| c.id == "sdk.table_script")
        .ok_or_else(invalid)?;
    script(case)?;
    let correct = case.observe["C1"].clone();
    case.observe["C1"] = 1.into();
    check(script(case).is_err(), SCRIPT, "wrong_value")?;
    case.observe["C1"] = correct;
    case.failure["reject"] = json!(["Formula", "StaleRevision"]);
    check(script(case).is_err(), SCRIPT, "wrong_refusal")
}
