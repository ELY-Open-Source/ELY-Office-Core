use std::time::{Instant, SystemTime};

use eoc::model::{CellAddress, CellValue, DocumentId, Object};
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
