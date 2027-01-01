use eoc_model::{
    CalculatedValue as Value, CellAddress, CellRange, CellValue, Document, EMU_PER_LOGICAL_PX,
    ModelError, ObjectId, RuleOperator, SheetRule, Snapshot, ValidationKind, ValidationRule,
};
use eoc_table::{
    calculation::{Calculator, Command},
    edit,
    grid::{GridView, Selection},
    rules::{self, RuleError},
    script::{Batch, Error, capture},
    workbook::{self, new_workbook, table},
};
use eoc_text::{Fonts, TextStyle};

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn book() -> (Document, ObjectId, GridView) {
    let doc = new_workbook().unwrap();
    let initial = doc.snapshot().unwrap();
    let sheet = initial.model().order()[0];
    let mut view = GridView::new(215, 40, 1., 1.).unwrap();
    view.selection =
        Some(Selection::new(table(initial.model(), sheet).unwrap(), (0, 0), (0, 2)).unwrap());
    (doc, sheet, view)
}

fn typography() -> (Fonts, TextStyle) {
    let mut fonts = Fonts::default();
    fonts
        .add_embedded(
            include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf")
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

fn fill() -> Batch {
    Batch {
        writes: vec![(0, Value::Text("00123".into())), (2, Value::Number(7.))],
        header_bold: Some(true),
        autofit: true,
    }
}

fn unchanged(doc: &Document, base: &Snapshot) {
    let current = doc.snapshot().unwrap();
    assert_eq!(current.version(), base.version());
    assert_eq!(current.content_id(), base.content_id());
}

#[test]
fn changed_sheet_anchor_direction_or_document_rejects_the_entire_batch() {
    let (doc, id, mut view) = book();
    let mut second = None;
    let base = doc
        .edit(doc.snapshot().unwrap().version(), |tx| {
            second = Some(workbook::add_sheet(tx, "S")?);
            Ok(())
        })
        .unwrap();
    let captured = capture(&base, id, &view).unwrap();
    let selection = view.selection.clone().unwrap();
    let (mut fonts, style) = typography();
    let mut apply =
        |d: &Document, i, v: &GridView| captured.apply(d, i, v, &fill(), &mut fonts, &style);
    assert!(matches!(
        apply(&doc, second.unwrap(), &view),
        Err(Error::Selection)
    ));
    assert!(matches!(
        apply(&new_workbook().unwrap(), id, &view),
        Err(Error::Model(ModelError::WrongDocument))
    ));
    for (a, b) in [((0, 2), (0, 0)), ((0, 0), (0, 1)), ((1, 0), (1, 2))] {
        view.selection = Some(Selection::new(table(base.model(), id).unwrap(), a, b).unwrap());
        assert!(matches!(apply(&doc, id, &view), Err(Error::Selection)));
    }
    view.selection = None;
    assert!(matches!(apply(&doc, id, &view), Err(Error::Selection)));
    view.selection = Some(selection);
    view.selection.as_mut().unwrap().anchor = (0, 1);
    assert!(matches!(capture(&base, id, &view), Err(Error::Selection)));
    unchanged(&doc, &base);
    assert!(!doc.can_redo(base.version()).unwrap());
}

#[test]
fn intervening_edit_undo_calculation_and_external_refresh_each_fence_the_capture() {
    let (doc, id, view) = book();
    let base = doc.snapshot().unwrap();
    let (mut fonts, style) = typography();
    let mut apply = |s: &Snapshot| {
        capture(s, id, &view)
            .unwrap()
            .apply(&doc, id, &view, &fill(), &mut fonts, &style)
    };
    let changed = doc
        .edit(base.version(), |tx| {
            edit::set_value(tx, at(id, 4, 3), CellValue::Number(3.))
        })
        .unwrap();
    assert!(matches!(
        apply(&base),
        Err(Error::Model(ModelError::StaleRevision { .. }))
    ));
    unchanged(&doc, &changed);
    let undone = doc.undo(changed.version()).unwrap();
    assert_eq!(undone.content_id(), base.content_id());
    assert!(matches!(
        apply(&base),
        Err(Error::Model(ModelError::StaleRevision { .. }))
    ));
    assert!(doc.can_redo(undone.version()).unwrap());
    let external = doc.invalidate_external(undone.version()).unwrap();
    assert!(matches!(
        apply(&undone),
        Err(Error::Model(ModelError::StaleExternal { .. }))
    ));
    unchanged(&doc, &external);
    let ticket = doc.begin_calculation(external.version()).unwrap();
    let calculated = doc.publish_calculation(ticket, []).unwrap();
    assert_ne!(
        external.version().calculation,
        calculated.version().calculation
    );
    assert!(matches!(
        apply(&external),
        Err(Error::Model(ModelError::StaleCalculation { .. }))
    ));
    unchanged(&doc, &calculated);
    assert!(doc.can_redo(calculated.version()).unwrap());
    let restored = doc.redo(calculated.version()).unwrap();
    assert_eq!(
        table(restored.model(), id).unwrap().value(4, 3),
        CellValue::Number(3.)
    );
}

#[test]
fn protected_sheet_allows_only_unlocked_values_and_preserves_the_save_point_on_refusal() {
    let (doc, id, view) = book();
    let locked = doc
        .edit(doc.snapshot().unwrap().version(), |tx| {
            edit::configure(tx, id, |g| g.set_locked(0..1, 0..1, false))?;
            workbook::protect_sheet(tx, id, true)
        })
        .unwrap();
    doc.mark_saved(&locked).unwrap();
    let input = capture(&locked, id, &view).unwrap();
    let mut write = fill();
    let apply = |b: &Batch| {
        input.apply(
            &doc,
            id,
            &view,
            b,
            &mut Fonts::default(),
            &TextStyle::default(),
        )
    };
    for (bold, autofit) in [(Some(false), false), (Some(true), false), (None, true)] {
        write.header_bold = bold;
        write.autofit = autofit;
        assert!(matches!(apply(&write),Err(Error::Protected(x)) if x==id));
    }
    write.autofit = false;
    assert!(matches!(
        apply(&write),
        Err(Error::Model(ModelError::Restricted { .. }))
    ));
    unchanged(&doc, &locked);
    assert!(!doc.is_modified().unwrap());
    write.writes.pop();
    let done = apply(&write).unwrap();
    assert_eq!(
        table(done.model(), id).unwrap().value(0, 0),
        CellValue::Text("00123".into())
    );
    assert_eq!(
        doc.undo(done.version()).unwrap().content_id(),
        locked.content_id()
    );
    assert!(!doc.is_modified().unwrap());
}

#[test]
fn validation_observes_all_proposed_values_before_commit_even_if_writes_arrive_backwards() {
    let (doc, id, view) = book();
    let target = at(id, 0, 2);
    let base = doc
        .edit(doc.snapshot().unwrap().version(), |tx| {
            edit::set_value(tx, at(id, 0, 0), CellValue::Number(1.))?;
            let range = CellRange {
                table: id,
                first_row: 0,
                first_column: 2,
                row_count: 1,
                column_count: 1,
            };
            rules::insert(
                tx,
                SheetRule::validation(
                    range,
                    ValidationRule {
                        kind: ValidationKind::Whole,
                        operator: RuleOperator::Equal,
                        show_error: true,
                        ..Default::default()
                    },
                    vec!["=A1".to_owned()],
                ),
            )?;
            Ok(())
        })
        .unwrap();
    let captured = capture(&base, id, &view).unwrap();
    let (mut fonts, style) = typography();
    let mut write = fill();
    write.writes = vec![(2, Value::Number(1.)), (0, Value::Number(7.))];
    assert!(
        matches!(captured.apply(&doc,id,&view,&write,&mut fonts,&style),Err(Error::Rule(at,RuleError::InvalidInput(_))) if at==target)
    );
    unchanged(&doc, &base);
    write.writes[0].1 = Value::Number(7.);
    let next = captured
        .apply(&doc, id, &view, &write, &mut fonts, &style)
        .unwrap();
    assert_eq!(next.version().revision, base.version().revision + 1);
    let grid = table(next.model(), id).unwrap().grid().unwrap();
    for column in 0..3 {
        assert!(grid.is_bold(0, column));
    }
    assert!(!grid.is_bold(1, 0));
    assert_eq!(
        doc.undo(next.version()).unwrap().content_id(),
        base.content_id()
    );
}

#[test]
fn autofit_measures_new_calculated_text_and_remote_rows_without_publishing_a_round() {
    let (doc, id, view) = book();
    let input = doc
        .edit(doc.snapshot().unwrap().version(), |tx| {
            edit::set_value(tx, at(id, 0, 1), CellValue::Formula("=A1&A1&A1".into()))?;
            edit::set_value(
                tx,
                at(id, 999999, 2),
                CellValue::Text("12345678901234567890".into()),
            )?;
            edit::configure(tx, id, |g| {
                g.columns
                    .set_size(0..4, Some(20 * EMU_PER_LOGICAL_PX as u64))
            })
        })
        .unwrap();
    assert!(matches!(
        capture(&input, id, &view),
        Err(Error::Model(ModelError::UnconfirmedCell(_)))
    ));
    let base = Calculator::default()
        .calculate(&doc, input.version(), Command::Full, view.calculation)
        .unwrap()
        .snapshot;
    let (mut fonts, style) = typography();
    let captured = capture(&base, id, &view).unwrap();
    assert_eq!(captured.cells()[1].formula.as_deref(), Some("=A1&A1&A1"));
    let hidden = doc
        .edit(base.version(), |tx| {
            edit::configure(tx, id, |grid| grid.set_concealed(0..1, 1..2, true))?;
            workbook::protect_sheet(tx, id, true)
        })
        .unwrap();
    let calculate = |version| {
        Calculator::default()
            .calculate(&doc, version, Command::Full, view.calculation)
            .unwrap()
            .snapshot
    };
    let withheld = capture(&calculate(hidden.version()), id, &view).unwrap();
    assert_eq!(withheld.cells()[1].formula.as_deref(), Some(""));
    let base = doc.undo(doc.snapshot().unwrap().version()).unwrap();
    let base = calculate(base.version());
    let captured = capture(&base, id, &view).unwrap();
    let mut invalid = fill();
    invalid.writes.push((1, Value::Number(0.)));
    assert!(
        matches!(captured.apply(&doc,id,&view,&invalid,&mut fonts,&style),Err(Error::Formula(x)) if x==at(id,0,1))
    );
    assert!(matches!(
        captured.apply(&doc, id, &view, &fill(), &mut Fonts::default(), &style),
        Err(Error::Layout(..))
    ));
    unchanged(&doc, &base);
    let changed = captured
        .apply(&doc, id, &view, &fill(), &mut fonts, &style)
        .unwrap();
    assert_eq!(changed.version().calculation, base.version().calculation);
    assert!(changed.confirmed_result(at(id, 0, 1)).is_none());
    let t = table(changed.model(), id).unwrap();
    assert_eq!(t.formula(0, 1), Some("=A1&A1&A1"));
    let width = |c| t.grid().unwrap().columns.size(c).unwrap() / EMU_PER_LOGICAL_PX as u64;
    assert!(width(0) > 20);
    assert!(width(1) > width(0) * 2);
    assert!(width(2) > width(1));
    assert_eq!(width(3), 20);
    let undo = doc.undo(changed.version()).unwrap();
    assert_eq!(undo.content_id(), base.content_id());
    assert_eq!(
        table(undo.model(), id).unwrap(),
        table(base.model(), id).unwrap()
    );
    let redo = doc.redo(undo.version()).unwrap();
    assert_eq!(t, table(redo.model(), id).unwrap());
}
