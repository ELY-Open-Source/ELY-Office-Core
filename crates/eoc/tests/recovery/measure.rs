use std::fs;
use std::path::Path;
use std::time::{Instant, SystemTime};

use eoc::model::{BatchEdit, CellAddress, CellValue, DocumentId, EditTarget, Object};
use eoc::recovery::{Hooks, RecoveryLog, Schedule, Written};
use eoc::table::calculation::{Calculator, Command};
use eoc::table::edit::set_value;
use eoc::table::eval::Context;
use eoc::{Conformance, FileFormat, Session};

use super::common::*;

const SAMPLES: usize = 100;

fn capture_and_write(session: &Session<'_>, log: &RecoveryLog, begun: Instant) -> Result<Written> {
    let hooks = Hooks {
        progress: &|_| {},
        monotonic_ms: &|| begun.elapsed().as_millis() as u64,
        wall_ms: &|| {
            let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
            now.unwrap().as_millis() as u64
        },
    };
    let due = (hooks.monotonic_ms)();
    let schedule = Schedule {
        first_edit_ms: due,
        due_ms: due,
        queued_ms: due,
    };
    let snapshot = session.document(log.document())?.snapshot()?;
    let capture = session.capture_recovery(log, &snapshot, None)?.unwrap();
    log.write(&capture, schedule, hooks, &NEVER)
}

fn sample(
    name: &str,
    session: &Session<'_>,
    log: &RecoveryLog,
    mut edit: impl FnMut(usize) -> Result,
) -> Result {
    let begun = Instant::now();
    let (mut times, mut bytes) = (Vec::new(), Vec::new());
    for n in 0..SAMPLES {
        edit(n)?;
        let written = capture_and_write(session, log, begun)?;
        times.push(written.lateness_ms());
        bytes.push(written.new_bytes);
    }
    times.sort_unstable();
    bytes.sort_unstable();
    let p95 = SAMPLES * 95 / 100 - 1;
    println!(
        "{name}: due to durable p95 {} ms max {} ms, new bytes p95 {} max {}",
        times[p95],
        times[SAMPLES - 1],
        bytes[p95],
        bytes[SAMPLES - 1]
    );
    Ok(())
}

fn size(name: &str, default: usize) -> usize {
    std::env::var(name).map_or(default, |value| value.parse().unwrap())
}

fn base(name: &str, session: &Session<'_>, id: DocumentId, folder: &Folder) -> Result<RecoveryLog> {
    let log = start(session, id, &folder.store())?;
    let written = capture_and_write(session, &log, Instant::now())?;
    println!(
        "{name} base: {} ms, {} bytes, peak {}",
        written.lateness_ms(),
        written.new_bytes,
        written.peak_bytes
    );
    Ok(log)
}

#[test]
#[ignore = "measurement, run in release on an idle machine"]
fn a_long_document() -> Result {
    let folder = Folder::new();
    let mut session = Session::default();
    let id = session.create(FileFormat::Docx(Conformance::Transitional))?;
    let document = session.document(id)?;
    let blank = document.snapshot()?;
    document.edit(blank.version(), |tx| {
        for n in 0..size("PARAGRAPHS", 20_000) {
            let text = format!("Paragraph {n}. ").repeat(12);
            tx.insert(Object::Paragraph(text))?;
        }
        Ok(())
    })?;
    let log = base("document", &session, id, &folder)?;
    let edit = |place: usize, text: String| -> Result {
        let now = document.snapshot()?;
        let id = now.model().order()[place];
        document.edit(now.version(), |tx| tx.replace(id, Object::Paragraph(text)))?;
        Ok(())
    };
    let middle = document.snapshot()?.model().order().len() / 2;
    sample("one line", &session, &log, |n| {
        edit(middle, format!("line {n}"))
    })?;
    sample("across pages", &session, &log, |n| {
        edit(middle + n, format!("moved {n} ").repeat(400))
    })
}

#[test]
#[ignore = "measurement, run in release on an idle machine"]
fn a_large_workbook() -> Result {
    let context = Context {
        now: 45_613.5,
        seed: 1,
        cell_limit: 4_000_000,
    };
    let folder = Folder::new();
    let mut session = Session::default();
    let id = session.create(FileFormat::Xlsx(Conformance::Transitional))?;
    let document = session.document(id)?;
    let blank = document.snapshot()?;
    let table = blank.model().order()[0];
    let rows = size("ROWS", 100_000) as u32;
    document.edit(blank.version(), |tx| {
        let Object::Table(sheet) = tx.model().object(table)? else {
            unreachable!()
        };
        let mut sheet = sheet.clone();
        for row in 0..rows {
            let line = row + 1;
            for (column, value) in [
                CellValue::Number(f64::from(row % 977) * 1.25),
                CellValue::Number(f64::from(row % 31)),
                CellValue::Formula(format!("=A{line}*B{line}")),
                CellValue::Formula(format!("=C{line}*$H$1")),
            ]
            .into_iter()
            .enumerate()
            {
                sheet.set_value(row, column as u32, value).unwrap();
            }
        }
        sheet.set_value(0, 7, CellValue::Number(1.)).unwrap();
        tx.replace(table, Object::Table(sheet))
    })?;
    let mut calculator = Calculator::default();
    let mut enter = |row, column, value: f64| -> Result {
        let now = document.snapshot()?;
        let at = CellAddress { table, row, column };
        let edited = document.edit(now.version(), |tx| {
            set_value(tx, at, CellValue::Number(value))
        })?;
        let report = calculator
            .calculate(document, edited.version(), Command::Edit, context)
            .unwrap();
        assert!(report.failures.is_empty());
        Ok(())
    };
    enter(0, 7, 1.5)?;
    let log = base("workbook", &session, id, &folder)?;
    sample("one row", &session, &log, |n| {
        enter(n as u32 * 7, 0, n as f64 + 0.5)
    })?;
    sample("whole column", &session, &log, |n| {
        enter(0, 7, n as f64 + 2.)
    })
}

/// EOC_T2 names out/T2/01.xlsx from bench/make.py. Needs about 6 GB.
#[test]
#[ignore = "needs several gigabytes and a generated workbook"]
fn a_million_row_workbook_is_rebuilt_from_its_recovery_points() -> Result {
    const RECORD: f64 = 500_000.;
    const PRICE: f64 = 100. + 500_000f64 % 997.;
    const TOTAL: f64 = 2_817_412_002.;
    let context = Context {
        now: 45_613.5,
        seed: 1,
        cell_limit: 1 << 24,
    };
    let path = std::env::var_os("EOC_T2").expect("EOC_T2");
    let folder = Folder::new();
    let store = folder.store();
    let mut row = 0;
    let branch = {
        let mut session = Session::default();
        let id = session.open_bytes(&std::fs::read(path).unwrap())?;
        let document = session.document(id)?;
        let table = document.snapshot()?.model().order()[0];
        let mut raise = |by: f64| -> Result {
            let now = document.snapshot()?;
            if row == 0 {
                let Object::Table(sheet) = now.model().object(table)? else {
                    unreachable!()
                };
                row = (1..=1_000_000)
                    .find(|&r| sheet.value(r, 0) == CellValue::Number(RECORD))
                    .unwrap();
            }
            let at = CellAddress {
                table,
                row,
                column: 3,
            };
            document.edit(now.version(), |tx| {
                set_value(tx, at, CellValue::Number(PRICE + by))
            })?;
            Ok(())
        };
        raise(1.)?;
        let log = base("T2", &session, id, &folder)?;
        raise(2.)?;
        let next = capture_and_write(&session, &log, Instant::now())?;
        println!(
            "T2 increment: {} ms, {} bytes, peak {}",
            next.lateness_ms(),
            next.new_bytes,
            next.peak_bytes
        );
        assert!(next.new_bytes <= 4 << 20);
        log.branch()
    };
    let mut session = Session::default();
    let begun = Instant::now();
    let restored = inspect(&store, branch)?.restore(&mut session, None)?;
    println!("T2 restore: {} ms", begun.elapsed().as_millis());
    let document = session.document(restored.document)?;
    let now = document.snapshot()?;
    let order = now.model().order();
    let Object::Table(sheet) = now.model().object(order[0])? else {
        unreachable!()
    };
    assert_eq!(sheet.value(row, 0), CellValue::Number(RECORD));
    assert_eq!(sheet.value(row, 3), CellValue::Number(PRICE + 2.));
    let report = Calculator::default()
        .calculate(document, now.version(), Command::Recalculate, context)
        .unwrap();
    // One unit of this record is sold, so each cent on its price adds one cent.
    for column in [1, 2] {
        let total = CellAddress {
            table: order[2],
            row: 101,
            column,
        };
        assert_eq!(
            report.snapshot.confirmed_result(total),
            Some(&eoc::model::CalculatedValue::Number(TOTAL + 2.))
        );
    }
    Ok(())
}

/// A generated benchmark file. `python -B bench/make.py D2/01.docx T2/01.xlsx` makes both.
fn input(name: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../bench/out")
        .join(name);
    fs::read(path).unwrap()
}

/// On the disk of the checkout, because the temporary folder of a test run may be on a share.
fn local(name: &str) -> Folder {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tools/tmp")
        .join(format!("{name}-{}", std::process::id()));
    fs::create_dir_all(&path).unwrap();
    Folder(path)
}

fn timed<T>(name: &str, work: impl FnOnce() -> T) -> T {
    let begun = Instant::now();
    let done = work();
    println!("{name}: {} ms", begun.elapsed().as_millis());
    done
}

#[test]
#[ignore = "measurement, run in release on an idle machine with the generated D2 file"]
fn the_long_benchmark_document() -> Result {
    let folder = local("measure-d2");
    let data = input("D2/01.docx");
    let mut session = Session::default();
    let id = timed("D2 open", || session.open_bytes(&data))?;
    let document = session.document(id)?;
    let insert = |paragraph: usize, at: usize, text: &str| -> Result {
        let now = document.snapshot()?;
        let target = EditTarget::Object(now.model().order()[paragraph]);
        let edit = BatchEdit::Text {
            target,
            bytes: at..at,
            value: text,
        };
        document.edit_batch(now.version(), &[edit])?;
        Ok(())
    };
    insert(5025, 72, "连")?;
    let snapshot = document.snapshot()?;
    let model = snapshot.model();
    let plain: Vec<usize> = (4000..model.order().len())
        .filter(|&at| matches!(model.object(model.order()[at]), Ok(Object::Paragraph(t)) if !t.is_empty()))
        .take(SAMPLES)
        .collect();
    let log = base("D2", &session, id, &folder)?;
    sample("D2 single line input", &session, &log, |_| {
        insert(5025, 72, "连")
    })?;
    sample("D2 no effect on later text", &session, &log, |n| {
        insert(plain[n], 0, "连")
    })?;
    let long = "连续编辑".repeat(1000);
    sample("D2 across pages", &session, &log, |_| {
        insert(4659, 61, &long)
    })
}

#[test]
#[ignore = "measurement, run in release on an idle machine with the generated T2 file"]
fn the_large_benchmark_workbook() -> Result {
    let context = Context {
        now: 46_000.,
        seed: 1,
        cell_limit: 1 << 26,
    };
    let folder = local("measure-t2");
    let data = input("T2/01.xlsx");
    let mut session = Session::default();
    let id = timed("T2 open", || session.open_bytes(&data))?;
    let document = session.document(id)?;
    let mut calculator = Calculator::default();
    let mut enter = |sheet: &str, row, column, value: f64| -> Result {
        let now = document.snapshot()?;
        let table = now.model().sheet_by_name(sheet).unwrap();
        let at = CellAddress { table, row, column };
        let edited = document.edit(now.version(), |tx| {
            set_value(tx, at, CellValue::Number(value))
        })?;
        let report = calculator
            .calculate(document, edited.version(), Command::Edit, context)
            .unwrap();
        assert!(report.failures.is_empty());
        Ok(())
    };
    timed("T2 first edit", || enter("Data", 347_317, 3, 604.))?;
    let log = base("T2", &session, id, &folder)?;
    sample("T2 single row", &session, &log, |n| {
        enter("Data", 347_317 + n as u32, 3, 604. + n as f64)
    })?;
    sample("T2 whole column parameter", &session, &log, |n| {
        enter("Params", 0, 0, n as f64 + 2.)
    })
}
