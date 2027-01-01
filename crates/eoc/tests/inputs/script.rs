use super::*;
use eoc::SavePlan;
use eoc::model::{
    CalculatedValue as Value, CellAddress, CellRange, CellValue, Document, EMU_PER_LOGICAL_PX,
};
use eoc::table::{
    calculation::{Calculator, Command},
    edit,
    grid::{GridView, Selection},
    script::{self, Batch, Cell},
    workbook,
};
use eoc::text::{Fonts, Paragraph, TextStyle};

fn at(table: ObjectId, column: u32) -> CellAddress {
    CellAddress {
        table,
        row: 0,
        column,
    }
}

fn seed(doc: &Document) -> Result<Snapshot> {
    let blank = doc.snapshot()?;
    let sheet = blank.model().order()[0];
    Ok(doc.edit(blank.version(), |tx| {
        edit::set_value(tx, at(sheet, 0), CellValue::Text("00123".into()))?;
        edit::set_value(tx, at(sheet, 1), CellValue::Formula("=1+1".into()))
    })?)
}

fn selection(state: &Snapshot) -> Result<GridView> {
    let sheet = state.model().order()[0];
    let table = workbook::table(state.model(), sheet)?;
    let mut view = GridView::new(256, 40, 1., 1.).unwrap();
    view.selection = Some(Selection::new(table, (0, 0), (0, 2)).unwrap());
    Ok(view)
}

fn calculate(doc: &Document, input: &Snapshot, view: &GridView) -> Snapshot {
    let result = Calculator::default()
        .calculate(doc, input.version(), Command::Full, view.calculation)
        .unwrap();
    assert!(result.failures.is_empty());
    assert!(result.cycles.is_empty());
    let sheet = input.model().order()[0];
    assert_eq!(
        result.snapshot.confirmed_result(at(sheet, 1)),
        Some(&Value::Number(2.0))
    );
    result.snapshot
}

fn face() -> (Fonts, TextStyle) {
    let mut fonts = Fonts::default();
    fonts
        .add_embedded(
            include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf")
                .as_slice()
                .into(),
        )
        .unwrap();
    let style = TextStyle {
        families: vec!["EOC-Latn".into()],
        size_emu: 12 * EMU_PER_LOGICAL_PX,
        ..TextStyle::default()
    };
    (fonts, style)
}

fn measured(fonts: &mut Fonts, base: &TextStyle) -> [u64; 3] {
    let mut bold = base.clone();
    bold.style.weight = 700;
    let paragraph = Paragraph::new(256 * EMU_PER_LOGICAL_PX, 20 * EMU_PER_LOGICAL_PX);
    let pixel = EMU_PER_LOGICAL_PX as u64;
    let mut advance = |text: &str| {
        let result = fonts.layout(text, &bold, &[], &paragraph).unwrap();
        assert_eq!(result.lines.len(), 1);
        u64::try_from(result.lines[0].advance).unwrap()
    };
    // Excel leaves a quarter of a digit, rounded up, on both sides and three pixels more.
    let digit = (advance("0") + pixel / 2) / pixel;
    let padding = 2 * digit.div_ceil(4) + 3;
    ["00123", "2", "7"].map(|text| (advance(text).div_ceil(pixel) + padding) * pixel)
}

fn batch() -> Batch {
    Batch {
        writes: vec![(2, Value::Number(7.0))],
        header_bold: Some(true),
        autofit: true,
    }
}

fn verify(state: &Snapshot, widths: [u64; 3]) -> Result<()> {
    let sheet = state.model().order()[0];
    let table = workbook::table(state.model(), sheet)?;
    assert_eq!(table.value(0, 0), CellValue::Text("00123".into()));
    assert_eq!(table.formula(0, 1), Some("=1+1"));
    assert_eq!(table.value(0, 2), CellValue::Number(7.0));
    let grid = table.grid().unwrap();
    for (i, width) in widths.into_iter().enumerate() {
        let column = i as u32;
        assert!(grid.is_bold(0, column));
        assert!(!grid.is_bold(1, column));
        assert_eq!(grid.columns.size(column), Some(width));
    }
    assert!(!grid.is_bold(0, 3));
    assert_eq!(grid.columns.size(3), grid.columns.default_size());
    Ok(())
}

#[test]
fn captured_values_formula_and_blank_apply_as_one_step_and_reopen_in_all_profiles() -> Result<()> {
    let (mut fonts, style) = face();
    let widths = measured(&mut fonts, &style);
    assert!(widths[0] > widths[1]);
    for format in formats().filter(|f| f.app() == Table) {
        let mut session = Session::default();
        let id = session.create(format)?;
        let doc = session.document(id)?;
        let input = seed(doc)?;
        let sheet = input.model().order()[0];
        let view = selection(&input)?;
        assert!(matches!(script::capture(&input, sheet, &view),
            Err(script::Error::Model(ModelError::UnconfirmedCell(cell))) if cell == at(sheet, 1)));
        let state = calculate(doc, &input, &view);
        let captured = script::capture(&state, sheet, &view).unwrap();
        assert_eq!(captured.version(), state.version());
        assert_eq!(
            captured.range(),
            CellRange {
                table: sheet,
                first_row: 0,
                first_column: 0,
                row_count: 1,
                column_count: 3,
            }
        );
        assert_eq!(
            captured.cells(),
            [
                Cell {
                    value: Value::Text("00123".into()),
                    formula: None
                },
                Cell {
                    value: Value::Number(2.0),
                    formula: Some("=1+1".into())
                },
                Cell {
                    value: Value::Blank,
                    formula: None
                },
            ]
        );
        let changed = captured
            .apply(doc, sheet, &view, &batch(), &mut fonts, &style)
            .unwrap();
        assert_eq!(changed.version().revision, state.version().revision + 1);
        verify(&changed, widths)?;
        let undo = doc.undo(changed.version())?;
        assert_eq!(
            workbook::table(undo.model(), sheet)?,
            workbook::table(state.model(), sheet)?
        );
        assert!(doc.can_redo(undo.version())?);
        let redo = doc.redo(undo.version())?;
        verify(&redo, widths)?;
        let confirmed = calculate(doc, &redo, &view);
        let data = session.encode(&confirmed, SaveTarget::NewFile)?;
        session.close(id)?;
        let saved = session.open_bytes(&data)?;
        assert_eq!(session.input(saved)?, Input::Document(format));
        let doc = session.document(saved)?;
        let loaded = doc.snapshot()?;
        verify(&loaded, widths)?;
        let table = loaded.model().order()[0];
        let formula = at(table, 1);
        assert_eq!(
            loaded.model().formula_cache(formula),
            Some(&Value::Number(2.0))
        );
        assert_eq!(loaded.confirmed_result(formula), None);
        let view = selection(&loaded)?;
        assert!(matches!(script::capture(&loaded, table, &view),
            Err(script::Error::Model(ModelError::UnconfirmedCell(cell))) if cell == formula));
        let fresh = calculate(doc, &loaded, &view);
        let recaptured = script::capture(&fresh, table, &view).unwrap();
        assert_eq!(&recaptured.cells()[..2], &captured.cells()[..2]);
        assert_eq!(
            recaptured.cells()[2],
            Cell {
                value: Value::Number(7.0),
                formula: None
            }
        );
        assert_eq!(captured.cells()[2].value, Value::Blank);
    }
    Ok(())
}

#[test]
fn formula_write_rejection_preserves_the_original_save_point_and_redo_branch() -> Result<()> {
    let (mut fonts, style) = face();
    for format in formats().filter(|f| f.app() == Table) {
        let (package, doc) = Package::create(format)?;
        let state = seed(&doc)?;
        let view = selection(&state)?;
        let bytes = package.encode(&calculate(&doc, &state, &view))?;
        with_file(&bytes, |file| {
            let mut session = Session::default();
            let id = session.open(Source {
                file,
                credential: None,
            })?;
            let doc = session.document(id)?;
            let start = doc.snapshot()?;
            let sheet = start.model().order()[0];
            let save_point = doc.saved_revision()?;
            let draft = doc.edit(start.version(), |tx| {
                edit::set_value(tx, at(sheet, 2), CellValue::Number(9.0))
            })?;
            let restored = doc.undo(draft.version())?;
            let view = selection(&restored)?;
            let ready = calculate(doc, &restored, &view);
            assert!(!doc.can_undo(ready.version())?);
            assert!(doc.can_redo(ready.version())?);
            assert_eq!(
                session.prepare_save(&ready, SaveTarget::Original)?,
                SavePlan::Unchanged
            );
            let captured = script::capture(&ready, sheet, &view).unwrap();
            let mut conflict = batch();
            conflict.writes.push((1, Value::Number(3.0)));
            let result = captured.apply(doc, sheet, &view, &conflict, &mut fonts, &style);
            assert!(
                matches!(result, Err(script::Error::Formula(address)) if address == at(sheet, 1))
            );
            let after = doc.snapshot()?;
            assert_eq!(after.version(), ready.version());
            assert_eq!(
                after.confirmed_result(at(sheet, 1)),
                Some(&Value::Number(2.0))
            );
            assert_eq!(
                workbook::table(after.model(), sheet)?,
                workbook::table(start.model(), sheet)?
            );
            assert_eq!(doc.saved_revision()?, save_point);
            assert!(!doc.is_modified()?);
            assert!(!doc.needs_write(&after)?);
            assert!(!doc.can_undo(after.version())?);
            assert!(doc.can_redo(after.version())?);
            assert_eq!(
                session.prepare_save(&after, SaveTarget::Original)?,
                SavePlan::Unchanged
            );
            let redone = doc.redo(after.version())?;
            assert_eq!(
                workbook::table(redone.model(), sheet)?,
                workbook::table(draft.model(), sheet)?
            );
            assert_eq!(
                workbook::table(redone.model(), sheet)?.value(0, 2),
                CellValue::Number(9.0)
            );
            Ok(())
        })?;
    }
    Ok(())
}
