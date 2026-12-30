use eoc_model::{
    CalculatedValue as Value, CellAddress, CellRange, CellValue, Document, ModelError, ObjectId,
    Snapshot, WORKSHEET_COLUMNS, WORKSHEET_ROWS,
};
use eoc_table::{
    calculation::{Calculator, Command},
    edit,
    grid::{GridView, Selection},
    script::{Batch, Capture, Error, capture},
    workbook::{new_workbook, table},
};
use eoc_text::{Fonts, TextStyle};

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn selected(state: &Snapshot, anchor: (u32, u32), focus: (u32, u32)) -> GridView {
    let mut view = GridView::new(128, 40, 1., 1.).unwrap();
    let sheet = table(state.model(), state.model().order()[0]).unwrap();
    view.selection = Some(Selection::new(sheet, anchor, focus).unwrap());
    view
}

fn write(
    doc: &Document,
    input: &Capture,
    view: &GridView,
    writes: Vec<(usize, Value)>,
) -> Result<Snapshot, Error> {
    let batch = Batch {
        writes,
        ..Default::default()
    };
    input.apply(
        doc,
        input.range().table,
        view,
        &batch,
        &mut Fonts::default(),
        &TextStyle::default(),
    )
}

fn reject(
    doc: &Document,
    input: &Capture,
    view: &GridView,
    writes: Vec<(usize, Value)>,
    error: Error,
) {
    let old = doc.snapshot().unwrap();
    let undo = doc.can_undo(old.version()).unwrap();
    let sheet = input.range().table;
    assert_eq!(write(doc, input, view, writes).err(), Some(error));
    let after = doc.snapshot().unwrap();
    assert_eq!(after.version(), old.version());
    assert_eq!(after.content_id(), old.content_id());
    assert_eq!(doc.can_undo(after.version()).unwrap(), undo);
    assert_eq!(
        table(after.model(), sheet).unwrap(),
        table(old.model(), sheet).unwrap()
    );
    assert!(after.calculated_cells().eq(old.calculated_cells()));
    assert!(after.spills().eq(old.spills()));
}

#[test]
fn reversed_rectangle_accepts_ten_thousand_row_major_cells_and_rejects_one_more() {
    let doc = new_workbook().unwrap();
    let start = doc.snapshot().unwrap();
    let id = start.model().order()[0];
    let oversized = selected(&start, (10_000, 7), (0, 7));
    assert_eq!(capture(&start, id, &oversized).unwrap_err(), Error::Limit);
    let entire = selected(&start, (0, 0), (WORKSHEET_ROWS - 1, WORKSHEET_COLUMNS - 1));
    assert_eq!(capture(&start, id, &entire).unwrap_err(), Error::Limit);
    let view = selected(&start, (101, 100), (2, 1));
    let input = capture(&start, id, &view).unwrap();
    assert_eq!(input.version(), start.version());
    assert_eq!(
        input.range(),
        CellRange {
            table: id,
            first_row: 2,
            first_column: 1,
            row_count: 100,
            column_count: 100,
        }
    );
    assert_eq!(input.cells().len(), 10_000);
    assert!(
        input
            .cells()
            .iter()
            .all(|cell| cell.value == Value::Blank && cell.formula.is_none())
    );
    let entries = |count: u32| {
        (0..count)
            .map(|i| (i as usize, Value::Number(f64::from(i))))
            .collect()
    };
    reject(&doc, &input, &view, entries(10_001), Error::Limit);
    let state = write(&doc, &input, &view, entries(10_000)).unwrap();
    let data = table(state.model(), id).unwrap();
    assert_eq!(data.cells().count(), 10_000);
    for index in 0..10_000 {
        assert_eq!(
            data.value(2 + index / 100, 1 + index % 100),
            CellValue::Number(f64::from(index))
        );
    }
    let read = capture(&state, id, &view).unwrap();
    assert_eq!(read.cells()[99].value, Value::Number(99.));
    assert_eq!(read.cells()[100].value, Value::Number(100.));
    assert_eq!(read.cells()[9999].value, Value::Number(9999.));
}

#[test]
fn single_text_limits_count_utf8_bytes_on_capture_and_write() {
    let doc = new_workbook().unwrap();
    let start = doc.snapshot().unwrap();
    let id = start.model().order()[0];
    let view = selected(&start, (2, 3), (2, 4));
    let input = capture(&start, id, &view).unwrap();
    let exact = format!("{}A", "形".repeat(10_922));
    let larger = format!("{exact}B");
    assert_eq!((exact.len(), larger.len()), (32_767, 32_768));
    let second = at(id, 2, 4);
    reject(
        &doc,
        &input,
        &view,
        vec![(0, Value::Boolean(true)), (1, Value::Text(larger.clone()))],
        Error::InvalidValue(second),
    );
    let accepted = write(&doc, &input, &view, vec![(1, Value::Text(exact.clone()))]).unwrap();
    assert_eq!(
        capture(&accepted, id, &view).unwrap().cells()[1].value,
        Value::Text(exact)
    );
    let too_large = doc
        .edit(accepted.version(), |tx| {
            edit::set_value(tx, second, CellValue::Text(larger))
        })
        .unwrap();
    assert_eq!(
        capture(&too_large, id, &view).unwrap_err(),
        Error::InvalidValue(second)
    );
    assert_eq!(doc.snapshot().unwrap().version(), too_large.version());
}

#[test]
fn four_mib_budget_includes_captured_values_and_the_complete_reply() {
    let doc = new_workbook().unwrap();
    let start = doc.snapshot().unwrap();
    let id = start.model().order()[0];
    let view = selected(&start, (0, 0), (128, 0));
    let input = capture(&start, id, &view).unwrap();
    let writes = |tail| {
        let mut entries: Vec<_> = (0..128)
            .map(|i| (i, Value::Text("A".repeat(32_767))))
            .collect();
        entries.push((128, Value::Text("B".repeat(tail))));
        entries
    };
    reject(&doc, &input, &view, writes(129), Error::Limit);
    let exact = write(&doc, &input, &view, writes(128)).unwrap();
    let full = capture(&exact, id, &view).unwrap();
    assert_eq!(full.cells().len(), 129);
    let bytes: usize = full
        .cells()
        .iter()
        .map(|cell| match &cell.value {
            Value::Text(text) => text.len(),
            _ => unreachable!(),
        })
        .sum();
    assert_eq!(bytes, 4 * 1024 * 1024);
    assert_eq!(full.cells()[128].value, Value::Text("B".repeat(128)));
    reject(
        &doc,
        &full,
        &view,
        vec![(0, Value::Blank), (1, Value::Boolean(false))],
        Error::Limit,
    );
    let changed = doc
        .edit(exact.version(), |tx| {
            edit::set_value(tx, at(id, 128, 0), CellValue::Text("B".repeat(129)))
        })
        .unwrap();
    assert_eq!(capture(&changed, id, &view).unwrap_err(), Error::Limit);
    let partial = selected(&changed, (0, 0), (127, 0));
    let prefix = capture(&changed, id, &partial).unwrap();
    reject(
        &doc,
        &prefix,
        &partial,
        vec![(0, Value::Text("C".repeat(129)))],
        Error::Limit,
    );
    let both = write(
        &doc,
        &prefix,
        &partial,
        vec![(0, Value::Text("C".repeat(128)))],
    )
    .unwrap();
    assert_eq!(
        table(both.model(), id).unwrap().value(0, 0),
        CellValue::Text("C".repeat(128))
    );
}

#[test]
fn dangerous_prefixes_are_literal_and_empty_strings_clear_existing_inputs() {
    let doc = new_workbook().unwrap();
    let start = doc.snapshot().unwrap();
    let id = start.model().order()[0];
    let texts = [
        "=1+2", "+1", "-1", "@A1", "\t=1", "\r+2", "\n-3", "  =4", "0007", "#REF!",
    ];
    let view = selected(&start, (1, 0), (1, 11));
    let input = capture(&start, id, &view).unwrap();
    let mut writes: Vec<_> = texts
        .iter()
        .enumerate()
        .map(|(i, s)| (i, Value::Text((*s).into())))
        .collect();
    writes.push((10, Value::Boolean(false)));
    writes.push((11, Value::Number(-3.)));
    let state = write(&doc, &input, &view, writes).unwrap();
    let data = table(state.model(), id).unwrap();
    let read = capture(&state, id, &view).unwrap();
    for (index, text) in texts.into_iter().enumerate() {
        assert_eq!(data.value(1, index as u32), CellValue::Text(text.into()));
        assert_eq!(read.cells()[index].formula, None);
        assert_eq!(read.cells()[index].value, Value::Text(text.into()));
    }
    assert_eq!(read.cells()[10].value, Value::Boolean(false));
    assert_eq!(read.cells()[11].value, Value::Number(-3.));
    let cleared = write(
        &doc,
        &read,
        &view,
        vec![
            (0, Value::Text(String::new())),
            (10, Value::Blank),
            (11, Value::Text(String::new())),
        ],
    )
    .unwrap();
    let sheet = table(cleared.model(), id).unwrap();
    for column in [0, 10, 11] {
        assert_eq!(sheet.value(1, column), CellValue::Blank);
    }
    assert_eq!(sheet.value(1, 1), CellValue::Text("+1".into()));
}

#[test]
fn invalid_values_repeated_offsets_and_overflowing_offsets_never_apply_the_valid_prefix() {
    let doc = new_workbook().unwrap();
    let start = doc.snapshot().unwrap();
    let id = start.model().order()[0];
    let view = selected(&start, (7, 6), (6, 5));
    let input = capture(&start, id, &view).unwrap();
    let target = at(id, 7, 5);
    for value in [
        Value::Text("A\0B".into()),
        Value::Number(f64::NAN),
        Value::Number(f64::INFINITY),
        Value::Number(f64::NEG_INFINITY),
        Value::Error("#REF!".into()),
    ] {
        reject(
            &doc,
            &input,
            &view,
            vec![(0, Value::Boolean(true)), (2, value)],
            Error::InvalidValue(target),
        );
    }
    for index in [4, usize::MAX] {
        reject(
            &doc,
            &input,
            &view,
            vec![(1, Value::Number(1.)), (index, Value::Blank)],
            Error::InvalidIndex(index),
        );
    }
    reject(
        &doc,
        &input,
        &view,
        vec![
            (2, Value::Number(1.)),
            (0, Value::Boolean(true)),
            (2, Value::Number(1.)),
        ],
        Error::Model(ModelError::DuplicateCell(target)),
    );
    assert!(!doc.can_undo(start.version()).unwrap());
    for value in [
        CellValue::Text("A\0B".into()),
        CellValue::Error("#DIV/0!".into()),
    ] {
        let changed = doc
            .edit(doc.snapshot().unwrap().version(), |tx| {
                edit::set_value(tx, target, value)
            })
            .unwrap();
        assert_eq!(
            capture(&changed, id, &view).unwrap_err(),
            Error::InvalidValue(target)
        );
        assert_eq!(doc.snapshot().unwrap().version(), changed.version());
    }
}

#[test]
fn either_side_of_a_merge_rejects_the_capture_at_its_anchor() {
    let doc = new_workbook().unwrap();
    let start = doc.snapshot().unwrap();
    let id = start.model().order()[0];
    let range = CellRange {
        table: id,
        first_row: 4,
        first_column: 5,
        row_count: 2,
        column_count: 2,
    };
    let merged = doc
        .edit(start.version(), |tx| edit::merge(tx, range))
        .unwrap();
    for (anchor, focus) in [((4, 5), (4, 5)), ((5, 6), (5, 6)), ((3, 4), (5, 6))] {
        let view = selected(&merged, anchor, focus);
        assert_eq!(
            capture(&merged, id, &view).unwrap_err(),
            Error::Merged(at(id, 4, 5))
        );
    }
    let next = selected(&merged, (4, 7), (5, 7));
    assert_eq!(capture(&merged, id, &next).unwrap().cells().len(), 2);
    assert_eq!(doc.snapshot().unwrap().version(), merged.version());
}

#[test]
fn confirmed_array_members_are_read_only_even_with_the_formula_outside_the_selection() {
    let doc = new_workbook().unwrap();
    let start = doc.snapshot().unwrap();
    let id = start.model().order()[0];
    let owner = at(id, 1, 1);
    let tail = at(id, 2, 3);
    let formula = "=SEQUENCE(2,3)";
    let second = "=SEQUENCE(2,2)";
    let pending = doc
        .edit(start.version(), |tx| {
            edit::set_value(tx, owner, CellValue::Formula(formula.into()))?;
            edit::set_value(tx, at(id, 1, 5), CellValue::Formula(second.into()))
        })
        .unwrap();
    let view = selected(&pending, (1, 1), (2, 4));
    assert_eq!(
        capture(&pending, id, &view).unwrap_err(),
        Error::Model(ModelError::UnconfirmedCell(owner))
    );
    let report = Calculator::default()
        .calculate(&doc, pending.version(), Command::Full, view.calculation)
        .unwrap();
    assert!(report.failures.is_empty());
    let state = report.snapshot;
    assert_eq!(state.confirmed_result(tail), Some(&Value::Number(6.)));
    let all = capture(&state, id, &view).unwrap();
    for (index, value) in [(0, 1.), (1, 2.), (2, 3.), (4, 4.), (5, 5.), (6, 6.)] {
        assert_eq!(all.cells()[index].value, Value::Number(value));
        assert_eq!(all.cells()[index].formula.as_deref(), Some(formula));
    }
    reject(
        &doc,
        &all,
        &view,
        vec![(3, Value::Boolean(true)), (0, Value::Number(1.))],
        Error::Formula(owner),
    );
    let adjacent = selected(&state, (2, 5), (2, 3));
    let edge = capture(&state, id, &adjacent).unwrap();
    assert_eq!(edge.cells()[0].formula.as_deref(), Some(formula));
    assert_eq!(edge.cells()[0].value, Value::Number(6.));
    assert_eq!(edge.cells()[1].formula, None);
    assert_eq!(edge.cells()[1].value, Value::Blank);
    assert_eq!(edge.cells()[2].formula.as_deref(), Some(second));
    assert_eq!(edge.cells()[2].value, Value::Number(3.));
    for (index, address) in [(0, tail), (2, at(id, 2, 5))] {
        reject(
            &doc,
            &edge,
            &adjacent,
            vec![(1, Value::Text("A".into())), (index, Value::Blank)],
            Error::Formula(address),
        );
    }
    assert_eq!(
        doc.snapshot().unwrap().confirmed_result(tail),
        Some(&Value::Number(6.))
    );
    let accepted = write(&doc, &edge, &adjacent, vec![(1, Value::Text("A".into()))]).unwrap();
    assert_eq!(
        table(accepted.model(), id).unwrap().value(2, 4),
        CellValue::Text("A".into())
    );
    assert_eq!(accepted.result(tail), Some(&Value::Number(6.)));
    assert_eq!(accepted.confirmed_result(tail), None);
    assert_eq!(
        capture(&accepted, id, &adjacent).unwrap_err(),
        Error::Model(ModelError::UnconfirmedCell(tail))
    );
}
