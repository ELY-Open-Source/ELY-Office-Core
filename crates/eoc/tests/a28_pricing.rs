//! Acceptance flow A28: the T2 workbook of PRD 12.3 with a price, a group and a parameter change.
//!
//! `EOC_T2_ROWS` sets the row count. The suite uses 1,000, the frozen load has 1,000,000.

use std::io::{Cursor, Read, Write};
use std::sync::{Arc, atomic::AtomicBool};

use eoc::model::{
    CalculatedValue as Value, CalculationMode as Mode, CellAddress as Address, CellRange,
    CellValue, Object, ObjectId, Snapshot, Table, WORKSHEET_COLUMNS, WORKSHEET_ROWS,
};
use eoc::table::calculation::{Calculator, Command, Report};
use eoc::table::edit::set_value;
use eoc::table::eval::Context;
use eoc::table::remap::{SortKey, sort_rows};
use eoc::table::workbook::{add_sheet, rename_sheet, table};
use eoc::{Conformance, FileError, FileFormat, SavePlan, SaveTarget, Session};

type Result<T = ()> = std::result::Result<T, FileError>;

const XLSX: FileFormat = FileFormat::Xlsx(Conformance::Transitional);
const DATA_PART: &str = "xl/worksheets/sheet1.xml";
const BOOK_PART: &str = "xl/workbook.xml";

fn rows() -> u32 {
    let rows: u32 = std::env::var("EOC_T2_ROWS").map_or(1_000, |n| n.parse().unwrap());
    assert!(rows >= 1000 && rows.is_multiple_of(100));
    rows
}

fn context(rows: u32) -> Context {
    Context {
        now: 46_022.5,
        seed: 28,
        cell_limit: rows as usize * 16,
    }
}

/// One record of the load, kept apart from the kernel so that it can check the results.
#[derive(Clone, Copy)]
struct Row {
    id: u64,
    group: u64,
    price: u64,
}

impl Row {
    fn amount(self) -> u64 {
        (1 + self.id % 10) * self.price - self.id % 5
    }

    fn counted(self, rate: u64) -> u64 {
        if self.id.is_multiple_of(7) {
            0
        } else {
            self.amount() * rate
        }
    }
}

/// A fixed permutation of 1..=n, because the step shares no factor with n.
fn records(n: u32) -> Vec<Row> {
    let n = u64::from(n);
    (0..n)
        .map(|k| {
            let id = 1 + (k * 7_368_787 + 41) % n;
            Row {
                id,
                group: id % 100,
                price: 100 + id % 997,
            }
        })
        .collect()
}

fn at(table: ObjectId, row: u32, column: u32) -> Address {
    Address { table, row, column }
}

struct Sheets {
    data: ObjectId,
    params: ObjectId,
    summary: ObjectId,
}

fn sheets(snapshot: &Snapshot) -> Sheets {
    let id = |name| snapshot.model().sheet_by_name(name).unwrap();
    Sheets {
        data: id("Data"),
        params: id("Params"),
        summary: id("Summary"),
    }
}

fn number(snapshot: &Snapshot, at: Address) -> u64 {
    match snapshot.confirmed_result(at) {
        Some(Value::Number(n)) if n.fract() == 0. && *n >= 0. => *n as u64,
        other => panic!("{at:?} {other:?}"),
    }
}

/// Every line, every group and both totals against a separate integer calculation.
fn check(snapshot: &Snapshot, records: &[Row], rate: u64) {
    let at_sheet = sheets(snapshot);
    let mut groups = [0; 100];
    for (index, record) in records.iter().enumerate() {
        let row = index as u32 + 1;
        assert_eq!(number(snapshot, at(at_sheet.data, row, 6)), record.amount());
        assert_eq!(
            number(snapshot, at(at_sheet.data, row, 7)),
            record.counted(rate)
        );
        groups[record.group as usize] += record.counted(rate);
    }
    for (group, total) in groups.iter().enumerate() {
        assert_eq!(
            number(snapshot, at(at_sheet.summary, group as u32 + 1, 1)),
            *total,
            "K{group:02}"
        );
    }
    let total: u64 = groups.iter().sum();
    assert_eq!(number(snapshot, at(at_sheet.summary, 101, 1)), total);
    assert_eq!(number(snapshot, at(at_sheet.summary, 101, 2)), total);
    let valid = records.iter().filter(|r| !r.id.is_multiple_of(7)).count();
    assert_eq!(number(snapshot, at(at_sheet.summary, 101, 3)), valid as u64);
}

fn build(records: &[Row], mode: Mode) -> Result<Vec<u8>> {
    let last = records.len() as u32 + 1;
    let mut session = Session::default();
    let id = session.create(XLSX)?;
    let doc = session.document(id)?;
    let blank = doc.snapshot()?;
    let data = blank.model().order()[0];
    let mut grid = Table::new(WORKSHEET_ROWS, WORKSHEET_COLUMNS)?;
    for (column, name) in [
        "ID", "Group", "Quantity", "Price", "Discount", "Valid", "Amount", "Counted",
    ]
    .into_iter()
    .enumerate()
    {
        grid.set_value(0, column as u32, CellValue::Text(name.into()))?;
    }
    for (index, record) in records.iter().enumerate() {
        let row = index as u32 + 1;
        let line = row + 1;
        for (column, value) in [
            CellValue::Number(record.id as f64),
            CellValue::Text(format!("K{:02}", record.group)),
            CellValue::Number((1 + record.id % 10) as f64),
            CellValue::Number(record.price as f64),
            CellValue::Number((record.id % 5) as f64),
            CellValue::Number(f64::from(!record.id.is_multiple_of(7))),
            CellValue::Formula(format!("=C{line}*D{line}-E{line}")),
            CellValue::Formula(format!("=IF(F{line}=1,G{line}*Params!$A$1,0)")),
        ]
        .into_iter()
        .enumerate()
        {
            grid.set_value(row, column as u32, value)?;
        }
    }
    let mut settings = blank.model().calculation_settings();
    settings.mode = mode;
    let built = doc.edit(blank.version(), |tx| {
        tx.set_calculation_settings(settings)?;
        rename_sheet(tx, data, "Data")?;
        let params = add_sheet(tx, "Params")?;
        set_value(tx, at(params, 0, 0), CellValue::Number(1.))?;
        let summary = add_sheet(tx, "Summary")?;
        tx.replace(data, Object::Table(grid))?;
        for group in 0..100 {
            let line = group + 2;
            set_value(
                tx,
                at(summary, group + 1, 0),
                CellValue::Text(format!("K{group:02}")),
            )?;
            set_value(
                tx,
                at(summary, group + 1, 1),
                CellValue::Formula(format!(
                    "=SUMIFS(Data!$H$2:$H${last},Data!$B$2:$B${last},A{line})"
                )),
            )?;
        }
        for (column, source) in [
            "=SUM(B2:B101)".to_owned(),
            format!("=SUM(Data!H2:H{last})"),
            format!("=COUNTIF(Data!F2:F{last},1)"),
        ]
        .into_iter()
        .enumerate()
        {
            set_value(
                tx,
                at(summary, 101, column as u32 + 1),
                CellValue::Formula(source),
            )?;
        }
        Ok(())
    })?;
    let report = Calculator::default()
        .calculate(
            doc,
            built.version(),
            Command::Full,
            context(records.len() as u32),
        )
        .unwrap();
    assert!(report.failures.is_empty());
    session.encode(&report.snapshot, SaveTarget::NewFile)
}

fn parts(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>> {
    let mut source = zip::ZipArchive::new(Cursor::new(bytes))?;
    let mut parts = Vec::new();
    for index in 0..source.len() {
        let mut entry = source.by_index(index)?;
        let mut data = Vec::new();
        entry.read_to_end(&mut data)?;
        parts.push((entry.name()?.into_owned(), data));
    }
    Ok(parts)
}

fn rewrite(bytes: &[u8], change: impl Fn(&str, String) -> Option<String>) -> Result<Vec<u8>> {
    let mut copy = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in parts(bytes)? {
        let data = if name.ends_with(".xml") || name.ends_with(".rels") {
            match change(&name, String::from_utf8(data).unwrap()) {
                Some(text) => text.into_bytes(),
                None => continue,
            }
        } else {
            data
        };
        copy.start_file(name, zip::write::SimpleFileOptions::default())?;
        copy.write_all(&data)?;
    }
    Ok(copy.finish()?.into_inner())
}

/// Replace each cached formula value with `cache`, or drop it.
fn with_caches(sheet: &str, cache: Option<&str>) -> String {
    let mut pieces = sheet.split("</f>");
    let mut out = pieces.next().unwrap().to_owned();
    let mut changed = 0;
    for piece in pieces {
        out.push_str("</f>");
        let rest = match piece.strip_prefix("<v>") {
            Some(rest) => {
                changed += 1;
                if let Some(value) = cache {
                    out.push_str(&format!("<v>{value}</v>"));
                }
                rest.split_once("</v>").unwrap().1
            }
            None => piece,
        };
        out.push_str(rest);
    }
    assert!(changed > 0);
    out
}

/// The workbook copies that T2 asks for. Each opens from the same records.
fn copies(records: &[Row]) -> Result<Vec<(&'static str, Vec<u8>)>> {
    let base = build(records, Mode::Automatic)?;
    let load = |xml: String| {
        assert!(!xml.contains("calcPr"), "{xml}");
        xml.replace("</sheets>", "</sheets><calcPr fullCalcOnLoad=\"1\"/>")
    };
    let sheets = |name: &str| name.starts_with("xl/worksheets/");
    Ok(vec![
        ("manual", build(records, Mode::Manual)?),
        (
            "no_cache",
            rewrite(&base, |name, text| {
                Some(if sheets(name) && text.contains("</f><v>") {
                    with_caches(&text, None)
                } else {
                    text
                })
            })?,
        ),
        (
            "stale",
            rewrite(&base, |name, text| {
                Some(match name {
                    BOOK_PART => load(text),
                    _ if sheets(name) && text.contains("</f><v>") => with_caches(&text, Some("77")),
                    _ => text,
                })
            })?,
        ),
        ("cached", base),
    ])
}

/// Read back a written workbook with an XML parser instead of the kernel's reader.
fn stored(bytes: &[u8]) -> Result<Vec<Vec<Option<f64>>>> {
    let parts = parts(bytes)?;
    let text = std::str::from_utf8(&parts.iter().find(|(name, _)| name == DATA_PART).unwrap().1)
        .unwrap()
        .to_owned();
    let tree = roxmltree::Document::parse(&text).unwrap();
    Ok(tree
        .descendants()
        .filter(|n| n.tag_name().name() == "row")
        .skip(1)
        .map(|row| {
            row.children()
                .filter(|n| n.tag_name().name() == "c")
                .map(|cell| {
                    cell.children()
                        .find(|n| n.tag_name().name() == "v")
                        .and_then(|v| v.text()?.parse().ok())
                })
                .collect()
        })
        .collect())
}

fn save(
    session: &Session<'_>,
    calc: &mut Calculator,
    snapshot: &Snapshot,
    rows: u32,
) -> Result<Vec<u8>> {
    let (_, plan) = session
        .prepare_workbook_save(
            snapshot.version(),
            SaveTarget::NewFile,
            calc,
            context(rows),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    let SavePlan::Write(bytes) = plan else {
        panic!("expected a written file")
    };
    Ok(bytes)
}

#[test]
fn a28_price_group_parameter_and_order_changes_reach_every_total_from_every_copy() -> Result {
    let rows = rows();
    let original = records(rows);
    let line = original
        .iter()
        .position(|r| r.id == 500)
        .map(|i| i as u32 + 1)
        .unwrap();
    for (name, bytes) in copies(&original)? {
        let mut records = original.clone();
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let opened = doc.snapshot()?;
        let at_sheet = sheets(&opened);
        let mut calc = Calculator::default();
        let run = |calc: &mut Calculator, command| -> Report {
            let version = doc.snapshot().unwrap().version();
            let report = calc
                .calculate(doc, version, command, context(rows))
                .unwrap();
            assert!(report.failures.is_empty(), "{name}");
            report
        };
        // A cached or damaged value never counts as a result before the calculation.
        assert_eq!(
            opened.confirmed_result(at(at_sheet.summary, 101, 1)),
            None,
            "{name}"
        );
        let base = run(&mut calc, Command::Full);
        check(&base.snapshot, &records, 1);

        // One price: two detail formulas, the hundred group sums and the two totals at most.
        let k = (line - 1) as usize;
        records[k].price += 1;
        doc.edit(base.snapshot.version(), |tx| {
            set_value(
                tx,
                at(at_sheet.data, line, 3),
                CellValue::Number(records[k].price as f64),
            )
        })?;
        let priced = run(&mut calc, Command::Recalculate);
        check(&priced.snapshot, &records, 1);
        let details: Vec<_> = priced
            .evaluated
            .iter()
            .filter(|cell| cell.table == at_sheet.data)
            .collect();
        assert_eq!(
            details,
            [&at(at_sheet.data, line, 6), &at(at_sheet.data, line, 7)],
            "{name}"
        );

        records[k].group = 1;
        doc.edit(priced.snapshot.version(), |tx| {
            set_value(
                tx,
                at(at_sheet.data, line, 1),
                CellValue::Text("K01".into()),
            )
        })?;
        let moved = run(&mut calc, Command::Recalculate);
        check(&moved.snapshot, &records, 1);
        assert!(
            moved.evaluated.iter().all(|c| c.table == at_sheet.summary),
            "{name}"
        );

        doc.edit(moved.snapshot.version(), |tx| {
            set_value(tx, at(at_sheet.params, 0, 0), CellValue::Number(2.))
        })?;
        let doubled = run(&mut calc, Command::Recalculate);
        check(&doubled.snapshot, &records, 2);

        let keys = [(1, false), (3, true), (0, false)]
            .map(|(column, descending)| SortKey { column, descending });
        doc.edit(doubled.snapshot.version(), |tx| {
            sort_rows(
                tx,
                CellRange {
                    table: at_sheet.data,
                    first_row: 1,
                    first_column: 0,
                    row_count: rows,
                    column_count: 8,
                },
                &keys,
            )
        })?;
        records.sort_by_key(|r| (r.group, std::cmp::Reverse(r.price), r.id));
        let sorted = run(&mut calc, Command::Recalculate);
        check(&sorted.snapshot, &records, 2);
        let sheet = table(sorted.snapshot.model(), at_sheet.data)?;
        for (index, record) in records.iter().enumerate() {
            let row = index as u32 + 1;
            assert_eq!(sheet.value(row, 0), CellValue::Number(record.id as f64));
            let own = format!("=C{0}*D{0}-E{0}", row + 1);
            assert_eq!(sheet.formula(row, 6), Some(own.as_str()));
        }

        // The written values are checked before anything can calculate them again.
        let saved = save(&session, &mut calc, &sorted.snapshot, rows)?;
        let written = stored(&saved)?;
        assert_eq!(written.len(), records.len(), "{name}");
        for (cells, record) in written.iter().zip(&records) {
            assert_eq!(cells[0], Some(record.id as f64));
            assert_eq!(cells[6], Some(record.amount() as f64), "{name}");
            assert_eq!(cells[7], Some(record.counted(2) as f64), "{name}");
        }
        let mut again = Session::default();
        let copy = again.open_bytes(&saved)?;
        let reopened = again.document(copy)?;
        let before = reopened.snapshot()?;
        let at_sheet = sheets(&before);
        let total: u64 = records.iter().map(|r| r.counted(2)).sum();
        for column in [1, 2] {
            assert_eq!(
                before
                    .model()
                    .formula_cache(at(at_sheet.summary, 101, column)),
                Some(&Value::Number(total as f64)),
                "{name}"
            );
        }
        let report = Calculator::default()
            .calculate(reopened, before.version(), Command::Rebuild, context(rows))
            .unwrap();
        check(&report.snapshot, &records, 2);
    }
    Ok(())
}

#[test]
fn a28_the_checker_reproduces_the_frozen_totals_of_the_full_load() {
    let records = records(1_000_000);
    let group = |k| -> u64 {
        records
            .iter()
            .filter(|r| r.group == k)
            .map(|r| r.counted(1))
            .sum()
    };
    assert_eq!(
        records.iter().map(|r| r.amount()).sum::<u64>(),
        3_286_973_387
    );
    assert_eq!(
        records.iter().map(|r| r.counted(1)).sum::<u64>(),
        2_817_412_002
    );
    assert_eq!(group(0), 5_121_718);
    let moved = records.iter().find(|r| r.id == 500_000).unwrap();
    assert_eq!((moved.group, moved.counted(1)), (0, 603));
    assert_eq!(
        records.iter().filter(|r| !r.id.is_multiple_of(7)).count(),
        857_143
    );
}
