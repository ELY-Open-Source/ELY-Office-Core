//! The series of the fill handle, answered by Excel.
use eoc_model::{
    CellAddress, CellFill, CellRange, CellValue, Document, ModelError, ObjectId, Snapshot,
};
use eoc_table::edit::{set_number_format, set_value, update_look};
use eoc_table::organize::extend;
use eoc_table::workbook::{new_workbook, protect_sheet, table};

const ANSWERS: &str = include_str!("excel/fill.tsv");
const FIRST: u32 = 19;
const LIMIT: usize = 1 << 16;

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn area(table: ObjectId, rows: [u32; 2], columns: [u32; 2]) -> CellRange {
    CellRange {
        table,
        first_row: rows[0],
        first_column: columns[0],
        row_count: rows[1],
        column_count: columns[1],
    }
}

fn read(text: &str) -> CellValue {
    if let Some(text) = text.strip_prefix('\'') {
        return CellValue::Text(text.into());
    }
    match text {
        "" => CellValue::Blank,
        "TRUE" | "FALSE" => CellValue::Boolean(text == "TRUE"),
        "#N/A" => CellValue::Error(text.into()),
        _ if text.starts_with('=') => CellValue::Formula(text.into()),
        _ => match text.parse() {
            Ok(number) => CellValue::Number(number),
            Err(_) => CellValue::Text(text.into()),
        },
    }
}

fn same(own: &CellValue, excel: &CellValue) -> bool {
    match (own, excel) {
        (CellValue::Number(a), CellValue::Number(b)) => (a - b).abs() <= 1e-12 * b.abs().max(1.),
        _ => own == excel,
    }
}

fn book(cells: &[((u32, u32), CellValue)], code: &str) -> Result<(Document, Snapshot), ModelError> {
    let doc = new_workbook()?;
    let start = doc.snapshot()?;
    let id = start.model().order()[0];
    let start = doc.edit(start.version(), |tx| {
        for ((row, column), value) in cells {
            set_value(tx, at(id, *row, *column), value.clone())?;
            set_number_format(tx, at(id, *row, *column), Some(code.into()))?;
        }
        Ok(())
    })?;
    Ok((doc, start))
}

#[test]
fn every_start_goes_on_as_in_excel() -> Result<(), ModelError> {
    let mut failures = Vec::new();
    let mut count = 0;
    for line in ANSWERS.lines().filter(|line| !line.starts_with("# ")) {
        let fields: Vec<_> = line.split('\t').collect();
        let [way, code, _, source, answer] = fields.try_into().unwrap();
        // Excel turned these texts into dates while they were typed.
        if source.starts_with("January 1")
            || source.starts_with("Jan 5")
            || source.starts_with("Jan 1")
        {
            continue;
        }
        let seeds: Vec<_> = source.split('|').map(read).collect();
        let expected: Vec<_> = answer.split('|').map(read).collect();
        let size = seeds.len() as u32;
        let more = expected.len() as u32 - size;
        let first = if way == "up" { FIRST - more } else { FIRST };
        for across in [false, true] {
            let place = |along: u32| if across { (1, along) } else { (along, 1) };
            // References follow the direction, which the other test checks.
            if across && source.contains("=A1") {
                continue;
            }
            let cells: Vec<_> = (FIRST..).map(place).zip(seeds.clone()).collect();
            let (doc, start) = book(&cells, code)?;
            let id = start.model().order()[0];
            let strip = |from: u32, size: u32| {
                if across {
                    area(id, [1, 1], [from, size])
                } else {
                    area(id, [from, size], [1, 1])
                }
            };
            let next = doc.edit(start.version(), |tx| {
                extend(tx, strip(FIRST, size), strip(first, size + more), LIMIT)
            })?;
            let sheet = table(next.model(), id)?;
            let own: Vec<_> = (first..first + size + more)
                .map(|along| {
                    let (row, column) = place(along);
                    assert_eq!(sheet.number_format(row, column), Some(code), "{line}");
                    sheet.value(row, column)
                })
                .collect();
            if !own
                .iter()
                .zip(&expected)
                .all(|(own, excel)| same(own, excel))
            {
                failures.push(format!("{line}\n    {own:?}"));
            }
            count += 1;
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(count, 1162);
    Ok(())
}

#[test]
fn each_column_has_its_own_series_and_formats_go_along() -> Result<(), ModelError> {
    let number = |n: f64| CellValue::Number(n);
    let word = |text: &str| CellValue::Text(text.into());
    let (doc, start) = book(
        &[
            ((4, 1), number(1.)),
            ((5, 1), number(3.)),
            ((4, 2), word("Mon")),
            ((5, 2), word("Tue")),
            ((4, 3), CellValue::Formula("=B5*$B$5".into())),
            ((9, 1), word("old")),
        ],
        "0.0",
    )?;
    let id = start.model().order()[0];
    let source = area(id, [4, 2], [1, 3]);
    let start = doc.edit(start.version(), |tx| {
        update_look(tx, area(id, [5, 1], [1, 3]), |look| {
            look.fill = Some(CellFill::Solid([1, 2, 3]));
        })
    })?;
    let next = doc.edit(start.version(), |tx| {
        extend(tx, source, area(id, [4, 7], [1, 3]), LIMIT)
    })?;
    let sheet = table(next.model(), id)?;
    let column = |column| {
        (6..11)
            .map(|row| sheet.value(row, column))
            .collect::<Vec<_>>()
    };
    assert_eq!(column(1), [5., 7., 9., 11., 13.].map(number));
    assert_eq!(column(2), ["Wed", "Thu", "Fri", "Sat", "Sun"].map(word));
    let formula = |text: &str| CellValue::Formula(text.into());
    assert_eq!(
        column(3),
        [
            formula("=B7*$B$5"),
            CellValue::Blank,
            formula("=B9*$B$5"),
            CellValue::Blank,
            formula("=B11*$B$5"),
        ]
    );
    let filled = |row| {
        let look = sheet.grid().unwrap().look(row, 2);
        look.is_some_and(|look| look.fill.is_some())
    };
    assert_eq!(
        [6, 7, 8, 9, 10].map(filled),
        [false, true, false, true, false]
    );
    // One step takes all of it back, and a range on two sides is none that the handle can make.
    let undone = doc.undo(next.version())?;
    assert_eq!(undone.content_id(), start.content_id());
    for whole in [
        area(id, [3, 4], [1, 3]),
        area(id, [4, 3], [1, 4]),
        area(id, [5, 4], [1, 3]),
        area(id, [4, 1], [1, 3]),
    ] {
        let refused = doc.edit(undone.version(), |tx| extend(tx, source, whole, LIMIT));
        assert_eq!(refused.err(), Some(ModelError::InvalidRange(whole)));
    }
    let many = doc.edit(undone.version(), |tx| {
        extend(tx, source, area(id, [4, 20], [1, 3]), 10)
    });
    assert_eq!(many.err(), Some(ModelError::ResourceLimit));
    let locked = doc.edit(undone.version(), |tx| protect_sheet(tx, id, true))?;
    let refused = doc.edit(locked.version(), |tx| {
        extend(tx, source, area(id, [4, 7], [1, 3]), LIMIT)
    });
    assert!(matches!(refused, Err(ModelError::Restricted { .. })));
    Ok(())
}
