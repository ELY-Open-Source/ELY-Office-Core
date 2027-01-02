//! What goes along when whole rows or blocks are cut and inserted. Where things end up was measured
//! in Excel 16.0.20625 on 2027-01-01.
use eoc_model::{
    AutoFilter, CellAddress, CellPoint, CellRange, CellValue, Comment, CommentTarget, Condition,
    ConditionalRule, ConditionalStyle, Document, DrawingAnchor, DrawingFollow, FilterColumn,
    FilterCondition, ModelError, Object, ObjectId, RuleOperator, SheetDrawing, SheetGraphic,
    SheetRule, Snapshot, TableTotal, TotalFunction, Transaction, ValidationKind, ValidationRule,
};
use eoc_table::edit::{Axis, configure, merge, set_array_formula, set_value};
use eoc_table::remap::insert_cut;
use eoc_table::workbook::{new_workbook, table};
use eoc_table::{rules, structured};

type Result<T> = std::result::Result<T, ModelError>;

fn area(table: ObjectId, rows: std::ops::Range<u32>, columns: std::ops::Range<u32>) -> CellRange {
    CellRange {
        table,
        first_row: rows.start,
        first_column: columns.start,
        row_count: rows.end - rows.start,
        column_count: columns.end - columns.start,
    }
}

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

/// Column B holds the number of each row.
fn book(
    change: impl FnOnce(&mut Transaction<'_>, ObjectId) -> Result<()>,
) -> (Document, Snapshot, ObjectId) {
    let doc = new_workbook().unwrap();
    let start = doc.snapshot().unwrap();
    let id = start.model().order()[0];
    let next = doc.edit(start.version(), |tx| {
        for row in 0..13 {
            set_value(tx, at(id, row, 1), CellValue::Number(f64::from(row + 1)))?;
        }
        change(tx, id)
    });
    (doc, next.ok().unwrap(), id)
}

/// Cuts rows and inserts them before another one, all counted from 0.
fn rows(
    doc: &Document,
    state: &Snapshot,
    id: ObjectId,
    cut: std::ops::Range<u32>,
    before: u32,
) -> Result<Snapshot> {
    let columns = table(state.model(), id)?.columns();
    doc.edit(state.version(), |tx| {
        insert_cut(tx, area(id, cut, 0..columns), at(id, before, 0), Axis::Rows)
    })
}

fn order(state: &Snapshot, id: ObjectId) -> Vec<u32> {
    let cells = table(state.model(), id).unwrap();
    let number = |row| match cells.value(row, 1) {
        CellValue::Number(n) => n as u32,
        _ => 0,
    };
    (0..13).map(number).collect()
}

fn drawing(name: &str, rows: [u32; 2]) -> SheetDrawing {
    SheetDrawing {
        name: name.into(),
        alt_text: String::new(),
        anchor: DrawingAnchor::Cells(rows.map(|row| CellPoint {
            row,
            column: 4,
            offset: [0, 10],
        })),
        follow: DrawingFollow::Move,
        graphic: SheetGraphic::Unsupported,
        theme: None,
        references: Vec::new(),
        untracked: false,
        partial: false,
        visible: true,
        printed: true,
    }
}

#[test]
fn rows_take_their_height_notes_drawings_and_rules_along() -> Result<()> {
    let mut note = None;
    let (doc, start, id) = book(|tx, id| {
        configure(tx, id, |grid| {
            for (row, height) in [(3, 30), (5, 40), (8, 50)] {
                grid.rows.set_size(row..row + 1, Some(height * 12_700))?;
            }
            grid.rows.set_hidden(6..7, true)?;
            grid.set_bold(4..5, 0..9, true)
        })?;
        let mut sheet = table(tx.model(), id)?.clone();
        let drawings = [
            ("cut", [3, 3]),
            ("between", [5, 6]),
            ("both", [2, 5]),
            ("below", [10, 10]),
        ];
        let drawings = drawings.map(|(name, rows)| drawing(name, rows));
        sheet.set_drawings(drawings.to_vec()).unwrap();
        tx.replace(id, Object::Table(sheet))?;
        note = Some(tx.insert_comment(Comment {
            target: CommentTarget::Cell(at(id, 3, 1)),
            author: "A".into(),
            created_unix_ms: 1_700_000_000_123,
            text: "7".into(),
        })?);
        set_array_formula(tx, area(id, 4..5, 2..4), "=B5:C5")?;
        let column = area(id, 1..12, 1..2);
        let rule = ConditionalRule {
            priority: 1,
            stop_if_true: false,
            condition: Condition::CellIs(RuleOperator::GreaterThan),
            style: ConditionalStyle {
                fill: Some([255, 0, 0].into()),
                ..ConditionalStyle::default()
            },
        };
        rules::insert(tx, SheetRule::conditional(column, rule, vec!["=20".into()]))?;
        let rule = ValidationRule {
            kind: ValidationKind::Whole,
            ..ValidationRule::default()
        };
        let limits = vec!["=1".into(), "=9".into()];
        rules::insert(tx, SheetRule::validation(column, rule, limits)).map(drop)
    });
    let next = rows(&doc, &start, id, 3..5, 8)?;
    assert_eq!(
        order(&next, id),
        [1, 2, 3, 6, 7, 8, 4, 5, 9, 10, 11, 12, 13]
    );
    let sheet = table(next.model(), id)?;
    let grid = sheet.grid().unwrap();
    let heights: Vec<_> = (0..13)
        .filter_map(|row| Some((row, grid.rows.size(row)? / 12_700)))
        .collect();
    assert_eq!(heights, [(3, 40), (6, 30), (8, 50)]);
    let hidden: Vec<_> = (0..13).filter(|&row| grid.rows.is_hidden(row)).collect();
    assert_eq!(hidden, [4]);
    assert!(grid.is_bold(7, 3) && !grid.is_bold(4, 3));
    let anchors = sheet.drawings().iter().map(|drawing| match drawing.anchor {
        DrawingAnchor::Cells(points) => (drawing.name.as_str(), points.map(|point| point.row)),
        _ => panic!(),
    });
    // Excel makes the one over both blocks follow its first row, and here it stays.
    let expected = [
        ("cut", [6, 6]),
        ("between", [3, 4]),
        ("both", [2, 5]),
        ("below", [10, 10]),
    ];
    assert_eq!(anchors.collect::<Vec<_>>(), expected);
    let notes: Vec<_> = next.model().cell_comments(id).collect();
    assert_eq!(notes, [(at(id, 6, 1), note.unwrap())]);
    assert_eq!(sheet.formula_regions().len(), 1);
    assert_eq!(sheet.formula_regions()[0].range(id), area(id, 7..8, 2..4));
    assert_eq!(sheet.formula(7, 2), Some("=B8:C8"));
    let ranges = sheet.annotations().rules.iter().map(|rule| rule.range);
    assert_eq!(ranges.collect::<Vec<_>>(), [area(id, 1..12, 1..2); 2]);

    // Back again, the other way.
    let back = rows(&doc, &next, id, 6..8, 3)?;
    assert_eq!(table(back.model(), id)?, table(start.model(), id)?);
    let undone = doc.undo(back.version())?;
    assert_eq!(table(undone.model(), id)?, sheet);

    // Nothing moves, or a place inside the cut cells.
    let same = rows(&doc, &undone, id, 3..5, 5)?;
    assert_eq!(table(same.model(), id)?, sheet);
    for before in [3, 4] {
        assert!(matches!(
            rows(&doc, &same, id, 3..5, before),
            Err(ModelError::InvalidRange(_))
        ));
    }
    Ok(())
}

#[test]
fn only_merged_cells_that_the_cut_goes_through_stop_it() -> Result<()> {
    let both = |rows: std::ops::Range<u32>| (rows, 1..2);
    for (merged, cut, expected) in [
        (both(4..6), None, None),
        (both(2..4), None, None),
        (both(2..9), None, None),
        (both(7..9), None, Some(None)),
        (both(3..5), None, Some(Some(6..8))),
        (both(5..7), None, Some(Some(3..5))),
        ((4..5, 1..3), Some(1..2), None),
        ((6..7, 1..3), Some(1..2), Some(None)),
    ] {
        let (doc, start, id) = book(|tx, id| {
            for row in merged.0.clone().skip(1) {
                set_value(tx, at(id, row, 1), CellValue::Blank)?;
            }
            merge(tx, area(id, merged.0.clone(), merged.1.clone()))
        });
        let next = match &cut {
            None => rows(&doc, &start, id, 3..5, 8),
            Some(columns) => doc.edit(start.version(), |tx| {
                insert_cut(
                    tx,
                    area(id, 3..5, columns.clone()),
                    at(id, 8, 1),
                    Axis::Rows,
                )
            }),
        };
        let Some(expected) = expected else {
            assert!(
                matches!(next, Err(ModelError::InvalidRange(_))),
                "{merged:?}"
            );
            continue;
        };
        let next = next?;
        let found = table(next.model(), id)?.merged_cells().next();
        let found = found.map(|((row, _), cell)| row..row + cell.row_span);
        assert_eq!(found, expected, "{merged:?}");
    }
    // Merged cells that the inserted ones push apart.
    let (doc, start, id) = book(|tx, id| {
        set_value(tx, at(id, 4, 4), CellValue::Number(50.))?;
        merge(tx, area(id, 4..6, 4..5))
    });
    let next = doc.edit(start.version(), |tx| {
        insert_cut(tx, area(id, 3..5, 1..2), at(id, 5, 4), Axis::Rows)
    })?;
    let sheet = table(next.model(), id)?;
    assert_eq!(sheet.merged_cells().count(), 0);
    let column: Vec<_> = (4..8).map(|row| sheet.value(row, 4)).collect();
    let n = CellValue::Number;
    assert_eq!(column, [n(50.), n(4.), n(5.), CellValue::Blank]);
    assert_eq!(order(&next, id)[3..5], [0, 0]);
    Ok(())
}

#[test]
fn rows_change_places_inside_a_table_and_take_a_whole_one_along() -> Result<()> {
    let (doc, start, id) = book(|tx, id| {
        for (column, title) in [(1, "One"), (2, "Two")] {
            set_value(tx, at(id, 2, column), CellValue::Text(title.into()))?;
        }
        structured::create(tx, area(id, 2..10, 1..3), "List")?;
        let mut sheet = table(tx.model(), id)?.clone();
        let mut filters = sheet.filters().to_vec();
        filters.push(AutoFilter {
            table_id: None,
            rows: 2..10,
            columns: 6..8,
            criteria: Vec::new(),
            excluded: Vec::new(),
        });
        sheet.set_filters(filters).unwrap();
        tx.replace(id, Object::Table(sheet))
    });
    let place = |state: &Snapshot| {
        let sheet = table(state.model(), id).unwrap();
        let filter = sheet
            .filters()
            .iter()
            .find(|filter| filter.table_id.is_none());
        (
            sheet.structured_tables()[0].rows.clone(),
            filter.unwrap().rows.clone(),
        )
    };
    let inside = rows(&doc, &start, id, 4..5, 7)?;
    assert_eq!(order(&inside, id)[3..8], [4, 6, 7, 5, 8]);
    assert_eq!(place(&inside), (2..10, 2..10));
    // All of it lies between, or is cut.
    let up = rows(&doc, &inside, id, 0..1, 11)?;
    assert_eq!(place(&up), (1..9, 1..9));
    let down = rows(&doc, &up, id, 1..9, 11)?;
    assert_eq!(place(&down), (3..11, 3..11));
    for (cut, before) in [(4..5, 12), (3..4, 7), (1..5, 12)] {
        let refused = rows(&doc, &down, id, cut.clone(), before);
        assert!(
            matches!(refused, Err(ModelError::InvalidRange(_))),
            "{cut:?}"
        );
    }
    // A part of the columns of a table.
    let refused = doc.edit(down.version(), |tx| {
        insert_cut(tx, area(id, 5..6, 1..2), at(id, 8, 1), Axis::Rows)
    });
    assert!(matches!(refused, Err(ModelError::InvalidRange(_))));
    Ok(())
}

const LISTS: &str = include_str!("excel/lists.tsv");

/// A table in B3:D10 as the questions have it. Column D adds the two before it.
fn listed(tx: &mut Transaction<'_>, id: ObjectId, kind: &str) -> Result<()> {
    let totals = kind == "totals";
    for row in 0..14 {
        for column in 1..7 {
            // The totals row has pushed the cells below the table on.
            let below = totals && row >= 10 && column < 4;
            let number = 100 * (column + 1) + row + 1 - u32::from(below);
            let empty = totals && column < 4 && (row == 9 || row == 10);
            if !empty {
                set_value(
                    tx,
                    at(id, row, column),
                    CellValue::Number(f64::from(number)),
                )?;
            }
        }
    }
    for (column, title) in [(1, "One"), (2, "Two"), (3, "Sum")] {
        set_value(tx, at(id, 2, column), CellValue::Text(title.into()))?;
    }
    let end = if totals { 9 } else { 10 };
    let list = structured::create(tx, area(id, 2..end, 1..4), "List")?;
    for row in 3..end {
        let sum = CellValue::Formula("=[@One]+[@Two]".into());
        set_value(tx, at(id, row, 3), sum)?;
    }
    if totals {
        structured::set_totals(tx, id, list, true)?;
        let sum = TableTotal::Function(TotalFunction::Sum);
        let last = table(tx.model(), id)?.structured_tables()[0].columns[2].id;
        structured::set_total(tx, id, list, last, sum)?;
        set_value(tx, at(id, 9, 1), CellValue::Text("Total".into()))?;
    }
    if kind == "tfilter" {
        let mut sheet = table(tx.model(), id)?.clone();
        let mut filters = sheet.filters().to_vec();
        filters.push(AutoFilter {
            table_id: Some(list),
            rows: 2..10,
            columns: 1..4,
            criteria: vec![FilterColumn {
                column: 0,
                condition: FilterCondition::Values {
                    items: vec!["204".into()],
                    blank: false,
                },
            }],
            excluded: std::iter::once(5..6).collect(),
        });
        sheet.set_filters(filters).unwrap();
        tx.replace(id, Object::Table(sheet))?;
    }
    Ok(())
}

#[test]
fn tables_take_in_and_give_away_rows_as_in_excel() -> Result<()> {
    let mut count = 0;
    for line in LISTS.lines().filter(|line| !line.starts_with('#')) {
        let [kind, cut, before, way, numbers, sums, range] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let case = format!("{kind} {cut} {before}");
        let doc = new_workbook()?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        let ready = doc.edit(start.version(), |tx| listed(tx, id, kind))?;
        let cell = |name: &str| -> (u32, u32) {
            let digits = name.find(|c: char| c.is_ascii_digit()).unwrap();
            let column = name
                .bytes()
                .next()
                .filter(|_| digits > 0)
                .map_or(0, |b| u32::from(b - b'A'));
            (name[digits..].parse::<u32>().unwrap() - 1, column)
        };
        let ends = |name: &str| {
            let (first, last) = name.split_once(':').unwrap();
            (cell(first), cell(last))
        };
        let ((top, left), (bottom, right)) = ends(cut);
        let columns = match way {
            "" => 0..table(ready.model(), id)?.columns(),
            _ => left..right + 1,
        };
        let (row, column) = cell(before.split(':').next().unwrap());
        let next = doc.edit(ready.version(), |tx| {
            insert_cut(
                tx,
                area(id, top..bottom + 1, columns),
                at(id, row, column),
                Axis::Rows,
            )
        });
        count += 1;
        if numbers == "refused" {
            assert!(matches!(next, Err(ModelError::InvalidRange(_))), "{case}");
            continue;
        }
        let next = next.unwrap_or_else(|error| panic!("{case} {error:?}"));
        let sheet = table(next.model(), id)?;
        let text = |row, column| match sheet.value(row, column) {
            CellValue::Blank => String::new(),
            CellValue::Number(n) => n.to_string(),
            CellValue::Text(text) | CellValue::Formula(text) => text,
            other => panic!("{other:?}"),
        };
        let first = (0..14).map(|row| {
            let hidden = sheet.grid().is_some_and(|grid| grid.rows.is_hidden(row));
            text(row, 1)
                + if hidden || sheet.is_filtered_out(row) {
                    "h"
                } else {
                    ""
                }
        });
        assert_eq!(first.collect::<Vec<_>>().join(","), numbers, "{case}");
        // A total is stored in the words of the file.
        let third: Vec<_> = (0..14)
            .map(|row| text(row, 3).replace("List[Sum]", "[Sum]"))
            .collect();
        assert_eq!(third.join(";"), sums, "{case}");
        let ((top, left), (bottom, right)) = ends(range);
        let list = &sheet.structured_tables()[0];
        assert_eq!(
            (list.rows.clone(), list.column_range()),
            (top..bottom + 1, left..right + 1),
            "{case}"
        );
        let undone = doc.undo(next.version())?;
        assert_eq!(undone.content_id(), ready.content_id());
    }
    assert_eq!(count, 24);
    Ok(())
}
