use eoc::model::{
    CellAddress, CellRange, CellValue, Document, GridPanes, ModelError, ObjectId, SheetProtection,
    Snapshot, WORKSHEET_COLUMNS, WORKSHEET_ROWS,
};
use eoc::render::{DevicePoint, EMU_PER_LOGICAL_PX, Point};
use eoc::table::formula::{AddressMode, ErrorKind, FormulaBar, FormulaError, Parameter};
use eoc::table::grid::GridView;
use eoc::table::{edit, workbook};
use eoc::{Conformance, FileFormat, Input, OdfVersion, SaveTarget, Session};
use serde_json::{Value, json};

use super::{Case, Failure, Outcome, check, invalid};

const STAGE: &str = "table_workbook";
const FORMATS: [FileFormat; 2] = [
    FileFormat::Xlsx(Conformance::Strict),
    FileFormat::Ods(OdfVersion::V1_4),
];

impl From<FormulaError> for Failure {
    fn from(error: FormulaError) -> Self {
        Self {
            stage: STAGE,
            code: format!("{error:?}"),
        }
    }
}

fn text(value: &Value) -> Result<&str, Failure> {
    value.as_str().filter(|s| !s.is_empty()).ok_or_else(invalid)
}

fn pair(value: &Value) -> Result<[u32; 2], Failure> {
    serde_json::from_value(value.clone()).map_err(|_| invalid())
}

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn prepare(case: &Case, doc: &Document) -> Result<Snapshot, Failure> {
    let blank = doc.snapshot()?;
    let &[first] = blank.model().order() else {
        return Err(invalid());
    };
    let sheet = text(&case.before["sheet"])?;
    check(
        blank
            .model()
            .sheet(first)
            .is_some_and(|tab| tab.name == sheet)
            && workbook::table(blank.model(), first)?.cells().count() == 0,
        STAGE,
        "blank",
    )?;
    let name = text(&case.input["name"])?;
    let defined = text(&case.input["defined"])?;
    let [a, b] = pair(&case.before["values"])?;
    let [rows, columns] = pair(&case.input["freeze"])?;
    let [row, column] = pair(&case.input["last"])?;
    let last = case.input["value"].as_f64().ok_or_else(invalid)?;
    check(
        row == WORKSHEET_ROWS - 1 && column == WORKSHEET_COLUMNS - 1,
        STAGE,
        "last_address",
    )?;
    let saved = doc.edit(blank.version(), |tx| {
        let data = workbook::add_sheet(tx, name)?;
        workbook::move_sheet(tx, data, 0)?;
        workbook::define_name(tx, None, defined, "=3")?;
        edit::set_value(tx, at(data, 0, 0), CellValue::Number(f64::from(a)))?;
        edit::set_value(tx, at(data, 0, 1), CellValue::Number(f64::from(b)))?;
        edit::set_value(tx, at(data, row, column), CellValue::Number(last))?;
        edit::configure(tx, data, |grid| {
            grid.freeze(rows, columns)?;
            grid.set_locked(0..1, 1..2, false)
        })
    })?;
    check(
        blank.model().order() == [first] && blank.model().defined_names().next().is_none(),
        STAGE,
        "snapshot",
    )?;
    Ok(saved)
}

fn draft(case: &Case, model: &eoc::model::Model) -> Result<String, Failure> {
    let &[data, summary] = model.order() else {
        return Err(invalid());
    };
    let sheets = [
        (data, text(&case.input["name"])?),
        (summary, text(&case.before["sheet"])?),
    ];
    let range = CellRange {
        table: data,
        first_row: 0,
        first_column: 0,
        row_count: 1,
        column_count: 2,
    };
    let mut bar = FormulaBar::new(text(&case.before["draft"])?)?;
    bar.pick(summary, &sheets, range, AddressMode::Relative)?;
    bar.toggle_absolute()?;
    let selection = bar.selection();
    check(
        json!([selection.start, selection.end]) == case.observe["selection"]
            && bar.jump(summary, &sheets)? == [range],
        STAGE,
        "selection",
    )?;
    bar.select(selection.end..selection.end)?;
    bar.insert(",")?;
    let hint = bar
        .parameter_hint()
        .ok_or_else(|| Failure::assertion(STAGE, "hint"))?;
    check(
        hint.function == "SUM"
            && hint.parameter == Some(Parameter::Number)
            && hint.optional == Some(true)
            && hint.argument == 1
            && case.observe["argument"] == hint.argument,
        STAGE,
        "hint",
    )?;
    bar.insert(text(&case.input["defined"])?)?;
    bar.insert(")")?;
    let formula = bar.commit()?;
    let highlights = bar.highlights();
    check(
        formula.source() == text(&case.observe["formula"])?
            && highlights.len() == 2
            && highlights[0].color != highlights[1].color
            && highlights[0].reference.bytes == selection
            && highlights
                .iter()
                .map(|h| &h.reference)
                .eq(formula.references()),
        STAGE,
        "formula",
    )?;
    Ok(formula.source().to_owned())
}

fn visible(case: &Case, snapshot: &Snapshot, data: ObjectId) -> Outcome {
    let [width, height] = pair(&case.input["viewport"])?;
    let mut view = GridView::new(width, height, 1., 1.)?;
    view.prefetch = 2;
    view.cell_limit = 64;
    let (extent_x, extent_y) = view.layout(snapshot, data)?.extent();
    let px = EMU_PER_LOGICAL_PX as u64;
    view.scroll = Point {
        x: extent_x
            .checked_sub(u64::from(width) * px)
            .ok_or_else(invalid)? as f64,
        y: extent_y
            .checked_sub(u64::from(height) * px)
            .ok_or_else(invalid)? as f64,
    };
    let layout = view.layout(snapshot, data)?;
    let frozen = layout
        .hit(DevicePoint { x: 1., y: 1. })?
        .ok_or_else(|| Failure::assertion(STAGE, "hit"))?;
    let end = DevicePoint {
        x: f64::from(width) - 0.5,
        y: f64::from(height) - 0.5,
    };
    let last = at(data, WORKSHEET_ROWS - 1, WORKSHEET_COLUMNS - 1);
    check(
        layout.version() == snapshot.version()
            && frozen == at(data, 0, 0)
            && json!([frozen.row, frozen.column]) == case.observe["hit"]
            && layout.hit(end)? == Some(last)
            && layout.visible().iter().any(|c| c.address == last)
            && layout
                .visible()
                .iter()
                .any(|c| c.address == frozen && c.locked)
            && layout.visible().len() + layout.prefetched().len() <= view.cell_limit,
        STAGE,
        "hit",
    )
}

fn verify(case: &Case, snapshot: &Snapshot) -> Outcome {
    let model = snapshot.model();
    let &[data, summary] = model.order() else {
        return Err(Failure::assertion(STAGE, "sheets"));
    };
    let names = [data, summary].map(|key| model.sheet(key).map(|tab| tab.name.as_str()));
    check(
        json!(names) == case.observe["order"]
            && model
                .sheet(data)
                .is_some_and(|tab| tab.protection == SheetProtection::Locked)
            && model
                .defined_name(None, text(&case.input["defined"])?)
                .is_some_and(|n| n.formula == "=3"),
        STAGE,
        "sheets",
    )?;
    let sheet = workbook::table(model, data)?;
    let [a, b] = pair(&case.before["values"])?;
    let value = case.input["value"].as_f64().ok_or_else(invalid)?;
    check(
        sheet.value(0, 0) == CellValue::Number(f64::from(a))
            && sheet.value(0, 1) == CellValue::Number(f64::from(b))
            && sheet.value(WORKSHEET_ROWS - 1, WORKSHEET_COLUMNS - 1) == CellValue::Number(value)
            && sheet.allocated_blocks() == 2
            && case.observe["blocks"] == sheet.allocated_blocks(),
        STAGE,
        "blocks",
    )?;
    let [rows, columns] = pair(&case.input["freeze"])?;
    check(
        sheet.grid().is_some_and(|g| {
            g.panes() == GridPanes::Frozen { rows, columns }
                && g.is_locked(0, 0)
                && !g.is_locked(0, 1)
        }),
        STAGE,
        "grid",
    )?;
    check(
        workbook::table(model, summary)?.formula(0, 0) == Some(text(&case.observe["formula"])?)
            && workbook::removal(snapshot, data)?.impacts()
                == [workbook::SheetImpact::Formula(at(summary, 0, 0))],
        STAGE,
        "references",
    )?;
    visible(case, snapshot, data)
}

fn rejection(case: &Case, doc: &Document, before: &Snapshot) -> Outcome {
    let &[data, summary] = before.model().order() else {
        return Err(invalid());
    };
    let bad = text(&case.failure["input"])?;
    let draft = FormulaBar::new(bad)?;
    let Err(error) = draft.commit() else {
        return Err(Failure::assertion(STAGE, "invalid_formula"));
    };
    check(
        error.kind == ErrorKind::ExpectedExpression
            && json!([error.bytes.start, error.bytes.end]) == case.failure["at"],
        STAGE,
        "error_position",
    )?;
    let version = before.version();
    let original = (
        doc.saved_revision()?,
        doc.can_undo(version)?,
        doc.can_redo(version)?,
        doc.is_modified()?,
    );
    let invalid_formula = doc.edit(version, |tx| {
        edit::set_value(tx, at(data, 0, 1), CellValue::Number(0.))?;
        edit::set_value(tx, at(summary, 0, 0), CellValue::Formula(bad.to_owned()))
    });
    let locked = doc.edit(version, |tx| {
        edit::set_value(tx, at(data, 0, 0), CellValue::Number(0.))
    });
    let name = text(&case.before["sheet"])?;
    let conflict = doc.edit(version, |tx| workbook::rename_sheet(tx, data, name));
    check(
        matches!(invalid_formula, Err(ModelError::InvalidFormula))
            && matches!(locked, Err(ModelError::Restricted { .. }))
            && matches!(conflict, Err(ModelError::NameConflict))
            && case.failure["reject"] == json!(["InvalidFormula", "Restricted", "NameConflict"]),
        STAGE,
        "rejection",
    )?;
    let current = doc.checked_snapshot(version)?;
    check(
        before.content_id() == current.content_id()
            && original
                == (
                    doc.saved_revision()?,
                    doc.can_undo(version)?,
                    doc.can_redo(version)?,
                    doc.is_modified()?,
                )
            && case.failure["keep"] == "snapshot_and_history",
        STAGE,
        "atomic",
    )?;
    verify(case, &current)
}

fn exercise(case: &Case, format: FileFormat) -> Outcome {
    let mut session = Session::default();
    let id = session.create(format)?;
    let doc = session.document(id)?;
    let before = prepare(case, doc)?;
    let &[data, summary] = before.model().order() else {
        return Err(invalid());
    };
    let source = draft(case, before.model())?;
    let edited = doc.edit(before.version(), |tx| {
        edit::set_value(tx, at(summary, 0, 0), CellValue::Formula(source))?;
        workbook::protect_sheet(tx, data, true)
    })?;
    verify(case, &edited)?;
    rejection(case, doc, &edited)?;
    let bytes = session.encode(&edited, SaveTarget::NewFile)?;
    let mut reopened = Session::default();
    let saved = reopened.open_bytes(&bytes)?;
    check(
        reopened.input(saved)? == Input::Document(format),
        STAGE,
        "profile",
    )?;
    let loaded = reopened.document(saved)?;
    let initial = loaded.snapshot()?;
    rejection(case, loaded, &initial)?;
    let undo = doc.undo(edited.version())?;
    check(
        undo.content_id() == before.content_id()
            && workbook::table(undo.model(), summary)?
                .formula(0, 0)
                .is_none()
            && undo
                .model()
                .sheet(data)
                .is_some_and(|tab| tab.protection == SheetProtection::None)
            && doc.can_redo(undo.version())?
            && case.observe["undo"] == 1,
        STAGE,
        "undo",
    )?;
    let redo = doc.redo(undo.version())?;
    check(
        redo.content_id() == edited.content_id() && !doc.can_redo(redo.version())?,
        STAGE,
        "redo",
    )?;
    verify(case, &redo)
}

pub(crate) fn run(case: &Case) -> Outcome {
    check(case.observe["formats"] == FORMATS.len(), STAGE, "formats")?;
    for format in FORMATS {
        exercise(case, format).inspect_err(|e| {
            eprintln!(
                "case={} profile={format:?} stage={} code={}",
                case.id, e.stage, e.code
            )
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ACTIVE, catalog};

    #[test]
    fn recording_checks_actual_references_failed_edits_and_sparse_grid_hits() -> Outcome {
        let mut cases = catalog(ACTIVE, &[]).ok_or_else(invalid)?;
        let case = cases
            .iter_mut()
            .find(|case| case.id == "sdk.table_workbook")
            .ok_or_else(invalid)?;
        run(case)?;
        let expected = case.observe.clone();
        for (field, value, code) in [
            ("formula", json!("=1+1"), "formula"),
            ("selection", json!([5, 20]), "selection"),
            ("blocks", json!(1), "blocks"),
            ("hit", json!([1, 1]), "hit"),
        ] {
            case.observe[field] = value;
            assert_eq!(run(case).unwrap_err().code, code);
            case.observe = expected.clone();
        }
        case.failure["at"] = json!([3, 4]);
        assert_eq!(run(case).unwrap_err().code, "error_position");
        case.failure["input"] = json!("=1+1");
        assert_eq!(run(case).unwrap_err().code, "invalid_formula");
        Ok(())
    }
}
