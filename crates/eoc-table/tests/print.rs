use std::ops::Range;

use eoc_model::{
    CalculatedValue, CellAddress, CellRange, CellValue, Document, EMU_PER_LOGICAL_PX, FilterColumn,
    FilterCondition, ModelError, ObjectId, Orientation, PrintArea, PrintOrder, PrintPaper,
    PrintScale, SheetPrintSettings, SheetVisibility, Snapshot, WORKSHEET_COLUMNS as COLS,
    WORKSHEET_ROWS as ROWS,
};
use eoc_render::RenderError;
use eoc_table::{
    calculation::{Calculator, Command},
    edit::{self, Axis, Resize},
    eval::Context,
    grid::{DEFAULT_COLUMN_WIDTH, DEFAULT_ROW_HEIGHT},
    print::{PrintPlan, PrintRect, paginate, set_settings},
    workbook::{add_sheet, copy_sheet, new_workbook, protect_sheet, set_visibility, table},
};

const PX: u64 = EMU_PER_LOGICAL_PX as u64;
const W: u64 = 20 * PX;
const H: u64 = 10 * PX;

fn area(rows: Range<u32>, columns: Range<u32>) -> PrintArea {
    PrintArea { rows, columns }
}

fn cell(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn paper(columns: u64, rows: u64) -> SheetPrintSettings {
    SheetPrintSettings {
        margins: [0; 4],
        paper: PrintPaper {
            width: W * columns,
            height: H * rows,
        },
        ..SheetPrintSettings::default()
    }
}

fn start(settings: SheetPrintSettings) -> Result<(Document, ObjectId, Snapshot), ModelError> {
    let doc = new_workbook()?;
    let blank = doc.snapshot()?;
    let id = blank.model().order()[0];
    let state = doc.edit(blank.version(), |tx| {
        edit::configure(tx, id, |grid| {
            grid.rows.set_default_size(Some(H))?;
            grid.columns.set_default_size(Some(W))
        })?;
        set_settings(tx, id, settings)
    })?;
    Ok((doc, id, state))
}

fn bodies(plan: &PrintPlan) -> Vec<PrintArea> {
    plan.pages()
        .iter()
        .map(|p| area(p.rows.clone(), p.columns.clone()))
        .collect()
}

#[test]
fn titles_intersect_once_on_each_page_and_rtl_uses_the_right_margin() -> Result<(), RenderError> {
    let mut settings = SheetPrintSettings {
        areas: vec![area(0..5, 0..5)],
        repeat_rows: Some(0..1),
        repeat_columns: Some(0..1),
        paper: PrintPaper {
            width: 40 * PX,
            height: 76 * PX,
        },
        orientation: Orientation::Landscape,
        margins: [3 * PX, 5 * PX, 7 * PX, 11 * PX],
        ..SheetPrintSettings::default()
    };
    let (doc, id, source) = start(settings.clone())?;
    let plan = paginate(&source, id, 4)?;
    assert_eq!(plan.sheet(), id);
    assert_eq!(plan.version(), source.version());
    assert!(!plan.rtl());
    assert_eq!(
        bodies(&plan),
        [
            area(0..3, 0..3),
            area(3..5, 0..3),
            area(0..3, 3..5),
            area(3..5, 3..5)
        ]
    );
    assert_eq!(
        plan.pages()[0].regions().collect::<Vec<_>>(),
        [area(0..3, 0..3)]
    );
    assert_eq!(
        plan.pages()[3].regions().collect::<Vec<_>>(),
        [
            area(0..1, 0..1),
            area(0..1, 3..5),
            area(3..5, 0..1),
            area(3..5, 3..5)
        ]
    );
    let last = &plan.pages()[3];
    assert_eq!((last.width, last.height), (76 * PX, 40 * PX));
    assert_eq!(
        plan.rect(3, 0..1, 0..1),
        Some(PrintRect {
            x: 11 * PX,
            y: 3 * PX,
            width: W,
            height: H
        })
    );
    assert_eq!(
        plan.rect(3, 3..5, 3..5),
        Some(PrintRect {
            x: 31 * PX,
            y: 13 * PX,
            width: 2 * W,
            height: 2 * H
        })
    );
    assert_eq!(
        plan.rect(3, 4..5, 4..5),
        Some(PrintRect {
            x: 51 * PX,
            y: 23 * PX,
            width: W,
            height: H
        })
    );
    assert!(plan.rect(3, 0..4, 0..1).is_none());
    assert!(plan.rect(3, 0..1, 2..3).is_none());
    assert!(plan.rect(4, 0..1, 0..1).is_none());
    assert!(plan.rect(0, 0..0, 0..1).is_none());
    assert_eq!(
        paginate(&source, id, 3).unwrap_err(),
        RenderError::ResourceLimit
    );

    settings.order = PrintOrder::OverThenDown;
    let mirrored = doc.edit(source.version(), |tx| {
        set_settings(tx, id, settings)?;
        edit::configure(tx, id, |grid| {
            grid.rtl = true;
            grid.freeze(2, 2)
        })
    })?;
    let other = paginate(&mirrored, id, 4)?;
    assert!(other.rtl());
    assert_eq!(
        bodies(&other),
        [
            area(0..3, 0..3),
            area(0..3, 3..5),
            area(3..5, 0..3),
            area(3..5, 3..5)
        ]
    );
    assert_eq!(other.rect(3, 0..1, 0..1).unwrap().x, 51 * PX);
    assert_eq!(other.rect(3, 4..5, 4..5).unwrap().x, 11 * PX);
    assert_eq!(plan.rect(3, 4..5, 4..5).unwrap().x, 51 * PX);
    assert_eq!(other.version(), mirrored.version());
    assert_ne!(other.version(), plan.version());
    Ok(())
}

#[test]
fn hand_breaks_jump_over_hidden_filtered_and_collapsed_tracks_even_at_the_last_cell()
-> Result<(), RenderError> {
    let (doc, id, state) = start(SheetPrintSettings {
        areas: vec![area(0..ROWS, 0..COLS)],
        repeat_rows: Some(0..1),
        repeat_columns: Some(0..1),
        row_breaks: vec![10, ROWS - 3],
        column_breaks: vec![3, COLS - 4],
        ..paper(6, 6)
    })?;
    let last = cell(id, ROWS - 1, COLS - 1);
    let sparse = doc.edit(state.version(), |tx| {
        edit::set_value(tx, last, CellValue::Number(0.))?;
        edit::configure(tx, id, |grid| {
            grid.rows.set_hidden(1..ROWS - 5, true)?;
            grid.rows.set_group(ROWS - 4..ROWS - 2, Some(true))?;
            grid.columns.set_hidden(2..COLS - 2, true)?;
            grid.columns.set_size(COLS - 1..COLS, Some(2 * W))?;
            grid.rows.set_size(ROWS - 1..ROWS, Some(3 * H))?;
            grid.split(1, 1)
        })
    })?;
    let sparse = eoc_table::organize::apply_filter(
        &doc,
        &sparse,
        CellRange {
            table: id,
            first_row: ROWS - 6,
            first_column: 0,
            row_count: 2,
            column_count: 1,
        },
        vec![FilterColumn {
            column: 0,
            condition: FilterCondition::Values {
                items: vec!["1".into()],
                blank: false,
            },
        }],
    )?;
    assert!(table(sparse.model(), id)?.is_filtered_out(ROWS - 5));
    let plan = paginate(&sparse, id, 4)?;
    assert_eq!(
        bodies(&plan),
        [
            area(0..1, 0..2),
            area(ROWS - 2..ROWS, 0..2),
            area(0..1, COLS - 2..COLS),
            area(ROWS - 2..ROWS, COLS - 2..COLS),
        ]
    );
    assert_eq!(
        plan.rect(3, ROWS - 1..ROWS, COLS - 1..COLS),
        Some(PrintRect {
            x: 2 * W,
            y: 2 * H,
            width: 2 * W,
            height: 3 * H,
        })
    );
    assert!(plan.rect(3, ROWS - 3..ROWS - 2, COLS - 1..COLS).is_none());
    assert!(
        plan.rect(3, ROWS - 2..ROWS - 1, COLS - 5..COLS - 4)
            .is_none()
    );
    assert_eq!(table(sparse.model(), id)?.allocated_blocks(), 1);
    assert_eq!(
        paginate(&state, id, 4).unwrap_err(),
        RenderError::ResourceLimit
    );
    Ok(())
}

#[test]
fn fit_uses_unbroken_tracks_and_repeated_titles_for_every_independent_area()
-> Result<(), RenderError> {
    let settings = SheetPrintSettings {
        areas: vec![area(0..6, 0..5), area(9..10, 8..9)],
        repeat_rows: Some(0..1),
        repeat_columns: Some(0..1),
        row_breaks: vec![2],
        column_breaks: vec![1],
        ..paper(2, 3)
    };
    let (doc, id, state) = start(settings.clone())?;
    let manual = paginate(&state, id, 32)?;
    assert_eq!(manual.pages()[0].rows, 0..2);
    assert_eq!(manual.pages()[0].columns, 0..1);
    let mut current = state.clone();
    for (scale, percent, count) in [
        (
            PrintScale::Fit {
                width: 2,
                height: 2,
            },
            66,
            5,
        ),
        (
            PrintScale::Fit {
                width: 0,
                height: 1,
            },
            50,
            3,
        ),
        (PrintScale::Pages(2), 50, 3),
        (
            PrintScale::Fit {
                width: 1,
                height: 0,
            },
            40,
            2,
        ),
        (
            PrintScale::Fit {
                width: 1,
                height: 1,
            },
            40,
            2,
        ),
        (PrintScale::Pages(1), 40, 2),
    ] {
        current = doc.edit(current.version(), |tx| {
            set_settings(
                tx,
                id,
                SheetPrintSettings {
                    scale,
                    ..settings.clone()
                },
            )
        })?;
        let plan = paginate(&current, id, count)?;
        assert_eq!(plan.pages().len(), count);
        assert!(plan.pages().iter().all(|p| p.percent == percent));
        assert!(plan.pages()[..count - 1].iter().all(|p| p.area == 0));
        let last = &plan.pages()[count - 1];
        assert_eq!(last.area, 1);
        assert_eq!(last.repeat_rows, Some(0..1));
        assert_eq!(last.repeat_columns, Some(0..1));
        assert_eq!(last.regions().count(), 4);
        assert_eq!(
            paginate(&current, id, count - 1).unwrap_err(),
            RenderError::ResourceLimit
        );
        let after = table(current.model(), id)?.print_settings();
        assert_eq!(after.row_breaks, [2]);
        assert_eq!(after.column_breaks, [1]);
    }
    assert_eq!(paginate(&state, id, 32)?.pages(), manual.pages());
    Ok(())
}

#[test]
fn automatic_bounds_ignore_hidden_content_but_include_the_visible_merged_anchor()
-> Result<(), RenderError> {
    // Rows and columns of the last cell. Printing starts at the first shown column.
    const ROW: u32 = 20;
    const COLUMN: u32 = 5;
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let id = empty.model().order()[0];
    assert!(paginate(&empty, id, 0)?.pages().is_empty());
    let invisible = doc.edit(empty.version(), |tx| {
        edit::set_value(tx, cell(id, 0, 0), CellValue::Text("A".into()))?;
        edit::set_value(tx, cell(id, 7, 7), CellValue::Blank)?;
        edit::configure(tx, id, |g| g.columns.set_hidden(0..1, true))
    })?;
    assert!(paginate(&invisible, id, 0)?.pages().is_empty());
    let state = doc.edit(invisible.version(), |tx| {
        edit::set_value(tx, cell(id, ROW, COLUMN), CellValue::Number(0.))?;
        edit::merge(
            tx,
            CellRange {
                table: id,
                first_row: ROW,
                first_column: COLUMN,
                row_count: 2,
                column_count: 2,
            },
        )
    })?;
    let plan = paginate(&state, id, 1)?;
    assert_eq!(bodies(&plan), [area(0..ROW + 2, 1..COLUMN + 2)]);
    let merged = plan.rect(0, ROW..ROW + 2, COLUMN..COLUMN + 2).unwrap();
    assert_eq!(merged.width, 2 * DEFAULT_COLUMN_WIDTH);
    assert_eq!(merged.height, 2 * DEFAULT_ROW_HEIGHT);
    assert!(plan.rect(0, 0..1, 0..1).is_none());
    let explicit = doc.edit(state.version(), |tx| {
        set_settings(
            tx,
            id,
            SheetPrintSettings {
                areas: vec![area(2..3, 0..1), area(4..5, 5..6)],
                ..SheetPrintSettings::default()
            },
        )
    })?;
    let plan = paginate(&explicit, id, 1)?;
    assert_eq!(bodies(&plan), [area(4..5, 5..6)]);
    assert_eq!(plan.pages()[0].area, 1);
    assert!(plan.rect(0, ROW..ROW + 2, COLUMN..COLUMN + 2).is_none());
    let off = doc.edit(explicit.version(), |tx| {
        set_settings(
            tx,
            id,
            SheetPrintSettings {
                print: false,
                ..SheetPrintSettings::default()
            },
        )
    })?;
    assert!(paginate(&off, id, 0)?.pages().is_empty());
    let hidden = doc.edit(off.version(), |tx| {
        add_sheet(tx, "S2")?;
        set_settings(tx, id, SheetPrintSettings::default())?;
        set_visibility(tx, id, SheetVisibility::VeryHidden)
    })?;
    assert!(paginate(&hidden, id, 0)?.pages().is_empty());
    Ok(())
}

#[test]
fn confirmed_spills_expand_auto_bounds_and_print_edits_preserve_the_calculation_round()
-> Result<(), RenderError> {
    let doc = new_workbook()?;
    let first = doc.snapshot()?;
    let id = first.model().order()[0];
    let formula = cell(id, 9, 4);
    let data = doc.edit(first.version(), |tx| {
        edit::set_value(tx, formula, CellValue::Formula("=SEQUENCE(2,3)".into()))
    })?;
    let initial = paginate(&data, id, 1)?;
    assert_eq!(bodies(&initial), [area(0..10, 0..5)]);
    let result = Calculator::default()
        .calculate(
            &doc,
            data.version(),
            Command::Full,
            Context {
                now: 45_123.,
                seed: 7,
                cell_limit: 256,
            },
        )
        .unwrap();
    assert!(result.failures.is_empty());
    let computed = result.snapshot;
    assert_eq!(
        computed.confirmed_result(cell(id, 10, 6)),
        Some(&CalculatedValue::Number(6.))
    );
    let plan = paginate(&computed, id, 1)?;
    assert_ne!(initial.version().calculation, plan.version().calculation);
    assert_eq!(bodies(&plan), [area(0..11, 0..7)]);
    let edited = doc.edit(computed.version(), |tx| {
        set_settings(
            tx,
            id,
            SheetPrintSettings {
                orientation: Orientation::Landscape,
                ..SheetPrintSettings::default()
            },
        )
    })?;
    assert!(edited.changes().invalidated.contains(&id));
    assert!(!edited.changes().workbook && edited.changes().cells.is_empty());
    assert_eq!(edited.version().calculation, computed.version().calculation);
    assert_eq!(
        edited.confirmed_result(cell(id, 10, 6)),
        Some(&CalculatedValue::Number(6.))
    );
    let landscape = paginate(&edited, id, 1)?;
    assert_eq!(landscape.pages()[0].width, plan.pages()[0].height);
    assert_eq!(landscape.pages()[0].height, plan.pages()[0].width);
    assert_eq!(bodies(&landscape), bodies(&plan));
    assert_eq!(initial.pages()[0].rows, 0..10);
    Ok(())
}

#[test]
fn external_titles_and_fractional_scale_use_the_same_boundaries_for_neighboring_cells()
-> Result<(), RenderError> {
    let (doc, id, state) = start(SheetPrintSettings {
        areas: vec![area(20..22, 8..10)],
        repeat_rows: Some(0..1),
        repeat_columns: Some(1..2),
        scale: PrintScale::Percent(125),
        paper: PrintPaper {
            width: 100,
            height: 100,
        },
        margins: [0; 4],
        ..SheetPrintSettings::default()
    })?;
    let state = doc.edit(state.version(), |tx| {
        edit::configure(tx, id, |g| {
            g.rows.set_default_size(Some(17))?;
            g.columns.set_default_size(Some(21))
        })
    })?;
    let plan = paginate(&state, id, 1)?;
    let first = plan.rect(0, 20..21, 8..9).unwrap();
    let second = plan.rect(0, 21..22, 9..10).unwrap();
    assert_eq!(
        first,
        PrintRect {
            x: 26,
            y: 21,
            width: 27,
            height: 22
        }
    );
    assert_eq!(
        (first.x + first.width, first.y + first.height),
        (second.x, second.y)
    );
    assert_eq!(
        (second.x + second.width, second.y + second.height),
        (79, 64)
    );
    assert_eq!(
        plan.rect(0, 0..1, 1..2),
        Some(PrintRect {
            x: 0,
            y: 0,
            width: 26,
            height: 21
        })
    );
    assert!(plan.rect(0, 0..1, 2..3).is_none());
    assert!(plan.rect(0, 19..20, 9..10).is_none());
    Ok(())
}

#[test]
fn page_limits_and_unprintable_dimensions_never_return_a_partial_plan() -> Result<(), RenderError> {
    let (doc, id, initial) = start(SheetPrintSettings {
        areas: vec![area(0..ROWS, 0..COLS)],
        ..paper(1, 1)
    })?;
    assert_eq!(
        paginate(&initial, id, 0).unwrap_err(),
        RenderError::ResourceLimit
    );
    assert_eq!(
        paginate(&initial, id, 12).unwrap_err(),
        RenderError::ResourceLimit
    );
    let mut state = initial;
    for settings in [
        SheetPrintSettings {
            areas: vec![area(0..1, 0..21)],
            scale: PrintScale::Pages(1),
            ..paper(2, 1)
        },
        SheetPrintSettings {
            areas: vec![area(0..1, 0..2)],
            repeat_columns: Some(0..1),
            ..paper(1, 1)
        },
        SheetPrintSettings {
            areas: vec![area(0..1, 0..1)],
            scale: PrintScale::Percent(101),
            ..paper(1, 1)
        },
        SheetPrintSettings {
            areas: vec![area(0..2, 0..1)],
            repeat_rows: Some(4..5),
            ..paper(1, 1)
        },
    ] {
        state = doc.edit(state.version(), |tx| set_settings(tx, id, settings))?;
        assert_eq!(
            paginate(&state, id, 16).unwrap_err(),
            RenderError::InvalidGeometry
        );
        assert_eq!(doc.snapshot()?.version(), state.version());
    }
    Ok(())
}

#[test]
fn structural_edits_copy_history_and_protection_use_the_same_print_settings()
-> Result<(), RenderError> {
    let settings = SheetPrintSettings {
        areas: vec![area(2..7, 2..6), area(10..11, 0..COLS)],
        repeat_rows: Some(1..3),
        repeat_columns: Some(0..2),
        row_breaks: vec![4, 8],
        column_breaks: vec![2, 4],
        ..SheetPrintSettings::default()
    };
    let (doc, id, source) = start(settings.clone())?;
    let changed = doc.edit(source.version(), |tx| {
        edit::resize(tx, id, Axis::Rows, 2, 2, Resize::Insert)?;
        edit::resize(tx, id, Axis::Columns, 1, 2, Resize::Delete)
    })?;
    let expected = SheetPrintSettings {
        areas: vec![area(4..9, 1..4), area(12..13, 0..COLS)],
        repeat_rows: Some(1..5),
        repeat_columns: Some(0..1),
        row_breaks: vec![6, 10],
        column_breaks: vec![2],
        ..SheetPrintSettings::default()
    };
    assert_eq!(table(changed.model(), id)?.print_settings(), &expected);
    assert_eq!(table(source.model(), id)?.print_settings(), &settings);
    let undo = doc.undo(changed.version())?;
    assert_eq!(table(undo.model(), id)?.print_settings(), &settings);
    let redo = doc.redo(undo.version())?;
    assert_eq!(table(redo.model(), id)?.print_settings(), &expected);
    let copied = doc.edit(redo.version(), |tx| {
        copy_sheet(tx, id, "S2")?;
        set_settings(tx, id, SheetPrintSettings::default())
    })?;
    let second = copied.model().sheet_by_name("S2").unwrap();
    assert_eq!(table(copied.model(), second)?.print_settings(), &expected);
    assert_eq!(
        table(copied.model(), id)?.print_settings(),
        &SheetPrintSettings::default()
    );
    let locked = doc.edit(copied.version(), |tx| protect_sheet(tx, second, true))?;
    assert!(
        matches!(doc.edit(locked.version(),|tx|set_settings(tx,second,settings)),
            Err(ModelError::Restricted { object:Some(owner), .. }) if owner==second
        )
    );
    assert_eq!(doc.snapshot()?.version(), locked.version());
    Ok(())
}

#[test]
fn moved_copy_keeps_its_own_printed_cells_across_resizes_on_both_axes() -> Result<(), RenderError> {
    use eoc_table::workbook::move_sheet;

    let (doc, id, blank) = start(SheetPrintSettings {
        areas: vec![area(4..9, 5..10), area(20..22, 12..14)],
        repeat_rows: Some(1..3),
        repeat_columns: Some(1..3),
        row_breaks: vec![6],
        column_breaks: vec![7],
        ..paper(14, 14)
    })?;
    let original = doc.edit(blank.version(), |tx| {
        for (row, col, value) in [(1, 2, 12.), (6, 7, 67.), (20, 12, 20.), (2, 4, 24.)] {
            edit::set_value(tx, cell(id, row, col), CellValue::Number(value))?;
        }
        Ok(())
    })?;
    let original_plan = paginate(&original, id, 5)?;
    assert_eq!(
        bodies(&original_plan),
        [
            area(4..6, 5..7),
            area(6..9, 5..7),
            area(4..6, 7..10),
            area(6..9, 7..10),
            area(20..22, 12..14)
        ]
    );
    let duplicated = doc.edit(original.version(), |tx| {
        let copy = copy_sheet(tx, id, "S2")?;
        move_sheet(tx, copy, 0)
    })?;
    let copy = duplicated.model().sheet_by_name("S2").unwrap();
    assert_eq!(duplicated.model().order(), [copy, id]);
    assert_eq!(
        paginate(&duplicated, copy, 5)?.pages(),
        original_plan.pages()
    );
    let inserted = doc.edit(duplicated.version(), |tx| {
        edit::resize(tx, copy, Axis::Rows, 1, 2, Resize::Insert)?;
        edit::resize(tx, copy, Axis::Columns, 7, 2, Resize::Insert)
    })?;
    let shifted = paginate(&inserted, copy, 5)?;
    assert_eq!(
        bodies(&shifted),
        [
            area(6..8, 5..9),
            area(8..11, 5..9),
            area(6..8, 9..12),
            area(8..11, 9..12),
            area(22..24, 14..16)
        ]
    );
    assert_eq!(
        shifted.rect(3, 8..9, 9..10),
        original_plan.rect(3, 6..7, 7..8)
    );
    assert_eq!(
        table(inserted.model(), copy)?.cell(8, 9).unwrap().text,
        "67"
    );
    let changed = doc.edit(inserted.version(), |tx| {
        edit::resize(tx, copy, Axis::Rows, 6, 1, Resize::Delete)?;
        edit::resize(tx, copy, Axis::Columns, 1, 1, Resize::Delete)?;
        move_sheet(tx, id, 0)
    })?;
    assert_eq!(changed.model().order(), [id, copy]);
    assert_eq!(paginate(&changed, id, 5)?.pages(), original_plan.pages());
    let plan = paginate(&changed, copy, 5)?;
    assert_eq!(plan.sheet(), copy);
    assert_eq!(
        bodies(&plan),
        [
            area(6..7, 4..8),
            area(7..10, 4..8),
            area(6..7, 8..11),
            area(7..10, 8..11),
            area(21..23, 13..15)
        ]
    );
    let data = table(changed.model(), copy)?;
    assert_eq!(data.print_settings().row_breaks, [7]);
    assert_eq!(data.print_settings().column_breaks, [8]);
    assert_eq!(data.cell(3, 1).unwrap().text, "12");
    assert_eq!(data.cell(7, 8).unwrap().text, "67");
    assert_eq!(data.cell(21, 13).unwrap().text, "20");
    assert_eq!(data.cell(4, 3).unwrap().text, "24");
    for (index, page) in plan.pages().iter().enumerate() {
        assert_eq!(page.repeat_rows, Some(3..5));
        assert_eq!(page.repeat_columns, Some(1..2));
        assert_eq!(
            plan.rect(index, 3..4, 1..2),
            Some(PrintRect {
                x: 0,
                y: 0,
                width: W,
                height: H
            })
        );
        assert!(plan.rect(index, 4..5, 3..4).is_none());
    }
    assert_eq!(
        plan.rect(3, 7..8, 8..9),
        Some(PrintRect {
            x: W,
            y: 2 * H,
            width: W,
            height: H
        })
    );
    assert_eq!(plan.rect(4, 21..22, 13..14), plan.rect(3, 7..8, 8..9));
    let restored = doc.undo(changed.version())?;
    assert_eq!(restored.model().order(), [copy, id]);
    assert_eq!(paginate(&restored, copy, 5)?.pages(), shifted.pages());
    let final_state = doc.redo(restored.version())?;
    assert_eq!(paginate(&final_state, copy, 5)?.pages(), plan.pages());
    assert_eq!(
        paginate(&final_state, id, 5)?.pages(),
        original_plan.pages()
    );
    Ok(())
}

#[test]
fn deleting_selected_bands_cannot_expose_surviving_cells_via_automatic_bounds()
-> Result<(), RenderError> {
    let (doc, id, blank) = start(SheetPrintSettings {
        areas: vec![area(4..6, 3..5), area(8..10, 7..9)],
        repeat_rows: Some(1..3),
        repeat_columns: Some(1..3),
        row_breaks: vec![2, 4, 9],
        column_breaks: vec![1, 4, 8],
        ..paper(12, 12)
    })?;
    let source = doc.edit(blank.version(), |tx| {
        for (r, c, value) in [(0, 0, 1.), (4, 3, 2.), (9, 8, 3.), (11, 20, 4.)] {
            edit::set_value(tx, cell(id, r, c), CellValue::Number(value))?;
        }
        Ok(())
    })?;
    let one = doc.edit(source.version(), |tx| {
        edit::resize(tx, id, Axis::Rows, 1, 5, Resize::Delete)?;
        edit::resize(tx, id, Axis::Columns, 1, 2, Resize::Delete)
    })?;
    let data = table(one.model(), id)?;
    let settings = data.print_settings();
    assert!(settings.print);
    assert_eq!(settings.areas, [area(3..5, 5..7)]);
    assert!(settings.repeat_rows.is_none() && settings.repeat_columns.is_none());
    assert_eq!(settings.row_breaks, [4]);
    assert_eq!(settings.column_breaks, [2, 6]);
    assert_eq!(data.cell(4, 6).unwrap().text, "3");
    let selected = paginate(&one, id, 4)?;
    assert_eq!(
        bodies(&selected),
        [
            area(3..4, 5..6),
            area(4..5, 5..6),
            area(3..4, 6..7),
            area(4..5, 6..7)
        ]
    );
    for (i, page) in selected.pages().iter().enumerate() {
        assert_eq!(page.area, 0);
        assert_eq!(page.regions().count(), 1);
        assert!(selected.rect(i, 0..1, 0..1).is_none());
        assert!(selected.rect(i, 6..7, 18..19).is_none());
    }
    let removed = doc.edit(one.version(), |tx| {
        edit::resize(tx, id, Axis::Columns, 5, 2, Resize::Delete)
    })?;
    let data = table(removed.model(), id)?;
    assert_eq!(data.cell(0, 0).unwrap().text, "1");
    assert_eq!(data.cell(6, 16).unwrap().text, "4");
    assert!(data.print_settings().areas.is_empty());
    assert!(!data.print_settings().print);
    assert!(paginate(&removed, id, 0)?.pages().is_empty());
    let previous = doc.undo(removed.version())?;
    assert_eq!(paginate(&previous, id, 4)?.pages(), selected.pages());
    let again = doc.redo(previous.version())?;
    assert!(paginate(&again, id, 0)?.pages().is_empty());
    Ok(())
}

#[test]
fn inserting_near_the_sheet_limit_clips_only_blank_tail_and_failure_rolls_back_all_axes()
-> Result<(), RenderError> {
    let (doc, id, blank) = start(SheetPrintSettings {
        areas: vec![area(ROWS - 4..ROWS, COLS - 3..COLS)],
        repeat_rows: Some(ROWS - 6..ROWS - 4),
        repeat_columns: Some(COLS - 5..COLS - 3),
        row_breaks: vec![ROWS - 2],
        column_breaks: vec![COLS - 2],
        ..paper(8, 8)
    })?;
    let source = doc.edit(blank.version(), |tx| {
        edit::set_value(tx, cell(id, ROWS - 4, COLS - 3), CellValue::Number(1.))?;
        edit::set_value(tx, cell(id, ROWS - 6, COLS - 5), CellValue::Number(2.))
    })?;
    let original = paginate(&source, id, 4)?;
    assert_eq!(original.pages().len(), 4);
    let clipped = doc.edit(source.version(), |tx| {
        edit::resize(tx, id, Axis::Rows, ROWS - 6, 2, Resize::Insert)?;
        edit::resize(tx, id, Axis::Columns, COLS - 5, 2, Resize::Insert)
    })?;
    let data = table(clipped.model(), id)?;
    let actual = data.print_settings();
    assert_eq!(actual.areas, [area(ROWS - 2..ROWS, COLS - 1..COLS)]);
    assert_eq!(actual.repeat_rows, Some(ROWS - 4..ROWS - 2));
    assert_eq!(actual.repeat_columns, Some(COLS - 3..COLS - 1));
    assert!(actual.row_breaks.is_empty() && actual.column_breaks.is_empty());
    assert_eq!(data.cell(ROWS - 2, COLS - 1).unwrap().text, "1");
    assert_eq!(data.cell(ROWS - 4, COLS - 3).unwrap().text, "2");
    let plan = paginate(&clipped, id, 1)?;
    assert_eq!(bodies(&plan), actual.areas);
    assert_eq!(
        plan.rect(0, ROWS - 2..ROWS - 1, COLS - 1..COLS),
        Some(PrintRect {
            x: 2 * W,
            y: 2 * H,
            width: W,
            height: H
        })
    );
    let failure = doc.edit(clipped.version(), |tx| {
        edit::resize(tx, id, Axis::Rows, 0, 1, Resize::Delete)?;
        edit::resize(tx, id, Axis::Columns, 0, 1, Resize::Insert)
    });
    assert!(matches!(failure,Err(ModelError::InvalidCell(at)) if at==cell(id,ROWS-3,COLS-1)));
    let unchanged = doc.snapshot()?;
    assert_eq!(unchanged.version(), clipped.version());
    assert_eq!(table(unchanged.model(), id)?.print_settings(), actual);
    assert_eq!(paginate(&unchanged, id, 1)?.pages(), plan.pages());
    let previous = doc.undo(unchanged.version())?;
    assert_eq!(paginate(&previous, id, 4)?.pages(), original.pages());
    Ok(())
}
