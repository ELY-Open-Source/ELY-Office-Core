use eoc_model::{CellAddress, CellRange, CellValue, Model, Object, ObjectId, Table};
use eoc_table::edit::set_value;
use eoc_table::formula::{AddressMode, ErrorKind, FormulaBar, Parameter, Target};
use eoc_table::workbook::{new_workbook, table};

fn sheets() -> [(ObjectId, &'static str); 3] {
    let mut model = Model::default();
    ["S1", "初'版", "S3"].map(|name| {
        let id = model
            .insert(Object::Table(Table::new(1_048_576, 16_384).unwrap()))
            .unwrap();
        (id, name)
    })
}

#[test]
fn formula_draft_commits_once_and_keeps_failed_edits_out_of_history() {
    let book = new_workbook().unwrap();
    let blank = book.snapshot().unwrap();
    let id = blank.model().order()[0];
    let cell = CellAddress {
        table: id,
        row: 0,
        column: 1,
    };
    let before = book
        .edit(blank.version(), |tx| {
            set_value(tx, cell, CellValue::Formula("=A1*3".into()))
        })
        .unwrap();
    let previous = table(before.model(), id).unwrap().formula(0, 1).unwrap();
    let mut bar = FormulaBar::new(previous).unwrap();
    bar.replace(1..5, "SUM(").unwrap();
    assert_eq!(bar.commit().unwrap_err().kind, ErrorKind::UnclosedGroup);
    assert_eq!(before.version(), book.snapshot().unwrap().version());
    bar.cancel();
    assert_eq!(bar.source(), previous);
    bar.replace(4..5, "4").unwrap();
    let f = bar.commit().unwrap();
    let after = book
        .edit(before.version(), |tx| {
            set_value(tx, cell, CellValue::Formula(f.source().to_owned()))
        })
        .unwrap();
    assert_eq!(
        table(after.model(), id).unwrap().formula(0, 1),
        Some("=A1*4")
    );
    let undone = book.undo(after.version()).unwrap();
    assert_eq!(undone.content_id(), before.content_id());
    assert_eq!(
        book.redo(undone.version()).unwrap().content_id(),
        after.content_id()
    );
}

#[test]
fn offered_completions_and_parameters_follow_nested_drafts() {
    let mut bar = FormulaBar::new("=su").unwrap();
    let functions = ["SUM", "SUMIF", "COUNT"];
    assert_eq!(bar.suggestions(&functions), ["SUM", "SUMIF"]);
    let before = bar.clone();
    assert_eq!(
        bar.complete("COUNT", &functions).unwrap_err().kind,
        ErrorKind::InvalidCompletion
    );
    assert_eq!(bar, before);
    bar.complete("SUMIF", &functions).unwrap();
    assert_eq!(bar.source(), "=SUMIF()");
    assert_eq!(bar.selection(), 7..7);
    assert_eq!(
        bar.parameter_hint().unwrap().parameter,
        Some(Parameter::Range)
    );
    bar.insert("A1:A5,IF(TRUE,\"A,B\",").unwrap();
    let hint = bar.parameter_hint().unwrap();
    assert_eq!(hint.function, "IF");
    assert_eq!(hint.argument, 2);
    assert_eq!(hint.parameter, Some(Parameter::IfFalse));
    assert_eq!(hint.optional, Some(true));
    bar.insert("SUM({1,2;3,4},TabA[[#Data],[K]])),").unwrap();
    let hint = bar.parameter_hint().unwrap();
    assert_eq!(&bar.source()[hint.bytes], "SUMIF");
    assert_eq!(hint.parameter, Some(Parameter::SumRange));
    assert_eq!(hint.argument, 2);
    bar.insert("B1:B5").unwrap();
    bar.commit().unwrap();
    let text = FormulaBar::new("=SUM(\"SU").unwrap();
    assert!(text.suggestions(&functions).is_empty());
    assert_eq!(text.parameter_hint().unwrap().function, "SUM");
    let x = FormulaBar::new("=_xlfn.XLOOKUP(1,A1:A3,").unwrap();
    assert_eq!(
        x.parameter_hint().unwrap().parameter,
        Some(Parameter::ReturnRange)
    );
}

#[test]
fn dragging_uses_actual_sheet_ids_then_jumps_and_cycles_the_same_area() {
    let sheets = sheets();
    let current = sheets[0].0;
    let mut bar = FormulaBar::new("=SUM()").unwrap();
    bar.select(5..5).unwrap();
    let mut range = CellRange {
        table: sheets[1].0,
        first_row: 2,
        first_column: 25,
        row_count: 2,
        column_count: 2,
    };
    bar.pick(current, &sheets, range, AddressMode::Relative)
        .unwrap();
    assert_eq!(bar.source(), "=SUM('初''版'!Z3:AA4)");
    for expected in ["$Z$3:$AA$4", "Z$3:AA$4", "$Z3:$AA4", "Z3:AA4"] {
        bar.toggle_absolute().unwrap();
        assert_eq!(bar.source(), format!("=SUM('初''版'!{expected})"));
        assert_eq!(bar.jump(current, &sheets).unwrap(), [range]);
    }
    range.table = current;
    range.first_row = 0;
    range.row_count = 1_048_576;
    bar.pick(current, &sheets, range, AddressMode::AbsoluteColumn)
        .unwrap();
    assert_eq!(bar.source(), "=SUM($Z:$AA)");
    assert_eq!(bar.jump(current, &sheets).unwrap(), [range]);
    let before = bar.clone();
    range.row_count += 1;
    assert_eq!(
        bar.pick(current, &sheets, range, AddressMode::Relative)
            .unwrap_err()
            .kind,
        ErrorKind::InvalidReference
    );
    assert_eq!(bar, before);
    bar.select(7..7).unwrap();
    bar.toggle_absolute().unwrap();
    assert_eq!(bar.source(), "=SUM(Z:$AA)");
    bar.toggle_absolute().unwrap();
    assert_eq!(bar.source(), "=SUM($Z:$AA)");
}

#[test]
fn partial_highlights_share_colors_and_unsupported_jumps_keep_their_target() {
    let sheets = sheets();
    let bar = FormulaBar::new("=SUM(A1,$A$1,A2,S1:S3!B3:A1,[1]S1!A1,TabA[K],\"初").unwrap();
    let colors = bar.highlights();
    assert_eq!(
        colors.iter().map(|h| h.color).collect::<Vec<_>>(),
        [0, 0, 1, 2, 3, 4]
    );
    for hit in &colors {
        assert_eq!(
            bar.reference_at(hit.reference.bytes.start).unwrap(),
            hit.reference
        );
    }
    let areas = colors[3].reference.jump(sheets[0].0, &sheets).unwrap();
    assert_eq!(areas.len(), 3);
    for (area, &(table, _)) in areas.iter().zip(&sheets) {
        assert_eq!(
            *area,
            CellRange {
                table,
                first_row: 0,
                first_column: 0,
                row_count: 3,
                column_count: 2
            }
        );
    }
    assert_eq!(
        colors[4]
            .reference
            .jump(sheets[0].0, &sheets)
            .unwrap_err()
            .kind,
        ErrorKind::Unrepresentable
    );
    assert!(matches!(colors[5].reference.target, Target::Structured(_)));
    assert_eq!(bar.commit().unwrap_err().kind, ErrorKind::UnclosedString);
}

#[test]
fn invalid_utf8_positions_and_non_reference_pick_locations_are_atomic() {
    let mut bar = FormulaBar::new("=\"初\"").unwrap();
    let before = bar.clone();
    assert_eq!(
        bar.select(3..3).unwrap_err().kind,
        ErrorKind::InvalidPosition
    );
    assert_eq!(
        bar.replace(1..4, "1").unwrap_err().kind,
        ErrorKind::InvalidPosition
    );
    assert_eq!(
        bar.replace(1..usize::MAX, "2").unwrap_err().kind,
        ErrorKind::InvalidPosition
    );
    assert_eq!(
        bar.insert(&"1".repeat(8192)).unwrap_err().kind,
        ErrorKind::TooLong
    );
    assert_eq!(bar, before);
    let sheets = sheets();
    let table = sheets[0].0;
    let range = CellRange {
        table,
        first_row: 0,
        first_column: 0,
        row_count: 1,
        column_count: 1,
    };
    bar.select(2..5).unwrap();
    let before = bar.clone();
    assert!(
        bar.pick(table, &sheets, range, AddressMode::Relative)
            .is_err()
    );
    assert_eq!(bar, before);
    let mut bar = FormulaBar::default();
    bar.pick(table, &sheets, range, AddressMode::AbsoluteRow)
        .unwrap();
    assert_eq!(bar.source(), "=A$1");
}
