use std::ops::Range;

use eoc_model::{
    Cell, CellKind, CellValue, Document, Model, ModelError, Object, Orientation, PrintArea,
    PrintOrder, PrintPaper, PrintScale, SheetPrintSettings, SheetProtection, SheetVisibility,
    Table, TableError, Worksheet,
};

fn area(rows: Range<u32>, columns: Range<u32>) -> PrintArea {
    PrintArea { rows, columns }
}

fn settings() -> SheetPrintSettings {
    SheetPrintSettings {
        areas: vec![area(2..7, 1..5), area(9..12, 6..9), area(0..12, 0..10)],
        repeat_rows: Some(2..4),
        repeat_columns: Some(1..3),
        row_breaks: vec![2, 4, 8, 10],
        column_breaks: vec![1, 5, 8],
        orientation: Orientation::Landscape,
        scale: PrintScale::Fit {
            width: 1,
            height: 0,
        },
        order: PrintOrder::OverThenDown,
        paper: PrintPaper::LETTER,
        ..SheetPrintSettings::default()
    }
}

#[test]
fn invalid_print_settings_are_atomic_and_defaults_leave_no_table_state() -> Result<(), TableError> {
    let empty = Table::new(12, 10)?;
    let mut table = empty.clone();
    assert_eq!(table.print_settings().page_size(), (7_560_000, 10_692_000));
    table.set_print_settings(settings())?;
    assert_eq!(table.print_settings().page_size(), (10_058_400, 7_772_400));
    let saved = table.clone();
    for change in [
        SheetPrintSettings {
            areas: vec![area(2..2, 1..3)],
            ..settings()
        },
        SheetPrintSettings {
            areas: vec![area(0..13, 1..3)],
            ..settings()
        },
        SheetPrintSettings {
            areas: vec![area(0..1, 1..11)],
            ..settings()
        },
        SheetPrintSettings {
            repeat_rows: Some(2..13),
            ..settings()
        },
        SheetPrintSettings {
            repeat_columns: Some(0..0),
            ..settings()
        },
        SheetPrintSettings {
            row_breaks: vec![0],
            ..settings()
        },
        SheetPrintSettings {
            row_breaks: vec![1, 1],
            ..settings()
        },
        SheetPrintSettings {
            row_breaks: vec![1, 12],
            ..settings()
        },
        SheetPrintSettings {
            column_breaks: vec![4, 2],
            ..settings()
        },
        SheetPrintSettings {
            scale: PrintScale::Percent(9),
            ..settings()
        },
        SheetPrintSettings {
            scale: PrintScale::Percent(401),
            ..settings()
        },
        SheetPrintSettings {
            scale: PrintScale::Pages(0),
            ..settings()
        },
        SheetPrintSettings {
            margins: [0, u64::MAX, 0, 1],
            ..settings()
        },
        SheetPrintSettings {
            margins: [7_772_400, 0, 0, 0],
            ..settings()
        },
        SheetPrintSettings {
            paper: PrintPaper {
                width: 1,
                height: 0,
            },
            ..settings()
        },
    ] {
        assert_eq!(
            table.set_print_settings(change),
            Err(TableError::InvalidLayout)
        );
        assert_eq!(table, saved);
    }
    for percent in [10, 400] {
        table.set_print_settings(SheetPrintSettings {
            scale: PrintScale::Percent(percent),
            ..settings()
        })?;
    }
    table.set_print_settings(SheetPrintSettings::default())?;
    assert_eq!(table, empty);
    assert_eq!(table.allocated_blocks(), 0);
    assert_eq!(saved.print_settings(), &settings());
    Ok(())
}

#[test]
fn inserted_and_removed_tracks_project_areas_titles_and_manual_breaks_together()
-> Result<(), TableError> {
    let mut table = Table::new(12, 10)?;
    table.set_print_settings(settings())?;
    table.insert_rows(2, 2)?;
    table.insert_columns(2, 1)?;
    assert_eq!(
        table.print_settings(),
        &SheetPrintSettings {
            areas: vec![area(4..9, 1..6), area(11..14, 7..10), area(0..14, 0..11)],
            repeat_rows: Some(4..6),
            repeat_columns: Some(1..4),
            row_breaks: vec![4, 6, 10, 12],
            column_breaks: vec![1, 6, 9],
            ..settings()
        }
    );
    table.delete_rows(5, 6)?;
    table.delete_columns(1, 5)?;
    assert_eq!(
        table.print_settings(),
        &SheetPrintSettings {
            areas: vec![area(5..8, 2..5), area(0..8, 0..6)],
            repeat_rows: Some(4..5),
            repeat_columns: None,
            row_breaks: vec![4, 6],
            column_breaks: vec![1, 4],
            ..settings()
        }
    );
    let saved = table.clone();
    assert!(table.delete_rows(0, 8).is_err());
    assert_eq!(table, saved);
    Ok(())
}

#[test]
fn removing_the_last_selection_does_not_expand_the_scope_to_other_rows() -> Result<(), TableError> {
    let mut table = Table::new(12, 10)?;
    table.set_print_settings(SheetPrintSettings {
        areas: vec![area(1..3, 1..3)],
        row_breaks: vec![1, 3, 9],
        repeat_rows: Some(1..3),
        ..SheetPrintSettings::default()
    })?;
    table.delete_rows(0, 3)?;
    let after = table.print_settings();
    assert!(!after.print);
    assert!(after.areas.is_empty() && after.repeat_rows.is_none());
    assert_eq!(after.row_breaks, [6]);
    Ok(())
}

#[test]
fn replacing_the_low_level_table_cannot_bypass_sheet_protection() -> Result<(), ModelError> {
    let mut model = Model::default();
    let table = Table::new(12, 10).unwrap();
    let id = model.insert(Object::Table(table.clone()))?;
    model.set_sheet(
        id,
        Worksheet {
            name: "Sheet1".into(),
            visibility: SheetVisibility::Visible,
            protection: SheetProtection::Locked,
        },
    )?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let mut changed = table.clone();
    changed.set_print_settings(settings()).unwrap();
    assert!(matches!(
        doc.edit(start.version(), |tx| tx.replace(id, Object::Table(changed))),
        Err(ModelError::Restricted { object: Some(owner), .. }) if owner == id
    ));
    assert_eq!(doc.snapshot()?.version(), start.version());
    assert_eq!(doc.snapshot()?.model().object(id)?, &Object::Table(table));
    Ok(())
}

#[test]
fn single_page_equivalence_does_not_mask_paper_or_area_differences() {
    let fit = SheetPrintSettings {
        scale: PrintScale::Fit {
            width: 1,
            height: 1,
        },
        ..settings()
    };
    let one = SheetPrintSettings {
        scale: PrintScale::Pages(1),
        ..settings()
    };
    assert_ne!(fit, one);
    assert!(fit.equivalent(&one) && one.equivalent(&fit) && fit.equivalent(&fit));
    for altered in [
        SheetPrintSettings {
            scale: PrintScale::Pages(2),
            ..one.clone()
        },
        SheetPrintSettings {
            margins: [0; 4],
            ..one.clone()
        },
        SheetPrintSettings {
            paper: PrintPaper::A4,
            ..one.clone()
        },
        SheetPrintSettings {
            areas: vec![area(1..2, 1..2)],
            ..one.clone()
        },
        SheetPrintSettings {
            print: false,
            ..one.clone()
        },
        settings(),
    ] {
        assert!(!fit.equivalent(&altered));
        assert!(!one.equivalent(&altered));
    }
}

#[test]
fn rectangle_queries_match_allocated_and_nonblank_anchors_across_sparse_and_dense_blocks()
-> Result<(), TableError> {
    let mut table = Table::new(u32::MAX, 256)?;
    table.set_number_format(2, 4, Some("0".into()))?;
    table.set(
        62,
        4,
        Cell {
            text: "A".into(),
            row_span: 2,
            column_span: 2,
            ..Cell::default()
        },
    )?;
    table.set_value(63, 8, CellValue::Number(0.))?;
    for col in 0..128 {
        table.set_value(64, col, CellValue::Number(f64::from(col)))?;
    }
    table.set_value(65, 5, CellValue::Text(String::new()))?;
    table.set_value(127, 9, CellValue::Blank)?;
    table.set_value(128, 4, CellValue::Boolean(false))?;
    table.set_value(u32::MAX - 1, 4, CellValue::Error("#N/A".into()))?;
    assert_eq!(table.allocated_blocks(), 4);
    assert!(table.cells_in(63..64, 4..6).next().is_none());
    assert!(table.cells_in(2..3, 4..5).next().is_some());
    assert!(table.occupied(2..3, 4..5).next().is_none());
    for rows in [
        0..u32::MAX,
        2..3,
        62..64,
        63..65,
        64..128,
        65..65,
        120..130,
        u32::MAX - 1..u32::MAX,
    ] {
        for columns in [0..256, 0..1, 4..5, 5..10, 9..9, 128..256] {
            let expected = table
                .cells()
                .filter(|((r, c), _)| rows.contains(r) && columns.contains(c));
            assert!(table.cells_in(rows.clone(), columns.clone()).eq(expected));
            let occupied = table.cells().filter_map(|((r, c), _)| {
                (rows.contains(&r)
                    && columns.contains(&c)
                    && table.cell_kind(r, c) != CellKind::Blank)
                    .then_some((r, c))
            });
            assert!(table.occupied(rows.clone(), columns.clone()).eq(occupied));
        }
    }
    Ok(())
}
