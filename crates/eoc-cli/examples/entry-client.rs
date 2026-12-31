//! The Rust entry point for tests/fixtures/entries. It uses only the public SDK.
//!
//! Usage: `entry-client <entries> <case> <fonts> <new directory>`. The files of a successful case
//! are written to the directory, and one line reports code, failed action and revision.

use std::cell::Cell;
use std::error::Error;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use eoc::doc::{PrintOptions, reference_index};
use eoc::export::{DocumentOutput, PageSelection};
use eoc::model::{CellAddress, CellValue, ModelError, Snapshot, Transaction, Version};
use eoc::table::calculation::Calculator;
use eoc::table::edit::set_value;
use eoc::table::eval::Context;
use eoc::table::formula::{self, ExpressionKind};
use eoc::text::TextStyle;
use eoc::{DocumentApp, EditTarget, FileFormat, OdfVersion, SavePlan, SaveTarget, Session};

type Outcome<T> = Result<T, Box<dyn Error>>;

struct Row<'a> {
    id: u64,
    op: &'a str,
    target: &'a str,
    from: &'a str,
    to: &'a str,
}

fn replace(tx: &mut Transaction<'_>, row: &Row<'_>) -> Result<(), ModelError> {
    let index = reference_index(tx.model()).map_err(|_| ModelError::InvalidLocation)?;
    let mark = index
        .bookmarks
        .get(row.target)
        .ok_or(ModelError::InvalidLocation)?;
    let target = EditTarget::Object(mark.paragraph);
    if &target.text(tx.model())?[mark.bytes.clone()] != row.from {
        return Err(ModelError::InvalidLocation);
    }
    tx.replace_utf8(target, &[(mark.bytes.clone(), row.to)])
}

fn fill(tx: &mut Transaction<'_>, row: &Row<'_>) -> Result<(), ModelError> {
    let parsed =
        formula::parse(&format!("={}", row.target)).map_err(|_| ModelError::InvalidFormula)?;
    let ExpressionKind::Reference(at) = parsed.nodes()[parsed.root()].kind else {
        return Err(ModelError::InvalidFormula);
    };
    let reference = &parsed.references()[at];
    let sheet = reference.sheet.as_deref().unwrap_or_default();
    let table = tx
        .model()
        .sheet_by_name(sheet)
        .ok_or(ModelError::InvalidSheetName)?;
    let range = reference.range(table).ok_or(ModelError::InvalidLocation)?;
    for (row, line) in (range.first_row..).zip(row.to.split(';')) {
        for (column, text) in (range.first_column..).zip(line.split('|')) {
            let value = match text.parse() {
                Ok(number) => CellValue::Number(number),
                Err(_) if text.starts_with('=') => CellValue::Formula(text.into()),
                Err(_) => CellValue::Text(text.into()),
            };
            set_value(tx, CellAddress { table, row, column }, value)?;
        }
    }
    Ok(())
}

fn pdf(session: &Session<'_>, snapshot: &Snapshot, fonts: &Path) -> Outcome<Vec<u8>> {
    let mut loaded = session
        .document_fonts(snapshot.version().document)
        .map_err(|e| format!("{e:?}"))?;
    for script in ["Latn", "Hans"] {
        loaded.discover(&fonts.join(script));
    }
    let options = PrintOptions {
        default_style: TextStyle {
            families: vec!["EOC-Latn".into(), "EOC-Hans".into()],
            ..TextStyle::default()
        },
        date: "2026-01-02".into(),
        ..PrintOptions::default()
    };
    let output =
        DocumentOutput::new(snapshot, &mut loaded, &options).map_err(|e| format!("{e:?}"))?;
    let job = output
        .select(&PageSelection::default())
        .map_err(|e| format!("{e:?}"))?;
    Ok(job.pdf(&mut || false).map_err(|e| format!("{e:?}"))?)
}

fn copy(session: &Session<'_>, snapshot: &Snapshot) -> Outcome<Vec<u8>> {
    let id = snapshot.version().document;
    if session.input(id).map_err(|e| format!("{e:?}"))?.app() != DocumentApp::Table {
        return Ok(session
            .encode(snapshot, SaveTarget::NewFile)
            .map_err(|e| format!("{e:?}"))?);
    }
    let context = Context {
        now: 46_024.,
        seed: 1,
        cell_limit: 1 << 24,
    };
    let (_, plan) = session
        .prepare_workbook_save(
            snapshot.version(),
            SaveTarget::NewFile,
            &mut Calculator::default(),
            context,
            Arc::new(AtomicBool::new(false)),
        )
        .map_err(|e| format!("{e:?}"))?;
    match plan {
        SavePlan::Write(bytes) => Ok(bytes),
        SavePlan::Unchanged => Err("Unchanged".into()),
    }
}

fn line(code: &str, action: Option<u64>, revision: u64) -> String {
    let action = action.map_or("-".to_owned(), |id| id.to_string());
    format!("{code}\t{action}\t{revision}")
}

pub fn run(entries: &Path, case: &str, fonts: &Path, out: &Path) -> Outcome<String> {
    let table = std::fs::read_to_string(entries.join("actions.tsv"))?;
    let mut source = "";
    let mut revision = 0;
    let mut rows = Vec::new();
    for record in table.lines().skip(1) {
        let fields: Vec<_> = record.split('\t').collect();
        let [name, file, expected, id, op, target, from, to] = fields.as_slice() else {
            return Err(record.into());
        };
        if *name == case {
            source = file;
            revision = expected.parse()?;
            rows.push(Row {
                id: id.parse()?,
                op,
                target,
                from,
                to,
            });
        }
    }
    let mut session = Session::default();
    let id = session
        .open_bytes(&std::fs::read(entries.join(source))?)
        .map_err(|e| format!("{e:?}"))?;
    let document = session.document(id).map_err(|e| format!("{e:?}"))?;
    let mut snapshot = document.snapshot().map_err(|e| format!("{e:?}"))?;
    let failed = Cell::new(rows.first().map(|row| row.id));
    if rows
        .iter()
        .any(|row| matches!(row.op, "replace_text" | "set_range"))
    {
        let expected = Version {
            revision,
            ..snapshot.version()
        };
        let result = document.edit(expected, |tx| {
            for row in &rows {
                failed.set(Some(row.id));
                match row.op {
                    "replace_text" => replace(tx, row)?,
                    "set_range" => fill(tx, row)?,
                    _ => {}
                }
            }
            Ok(())
        });
        match result {
            Ok(next) => snapshot = next,
            Err(error) => {
                let code = match error {
                    ModelError::StaleRevision { .. } => "StaleRevision",
                    ModelError::Restricted { .. } => "ReadOnly",
                    _ => return Err(format!("{error:?}").into()),
                };
                let current = document.snapshot().map_err(|e| format!("{e:?}"))?;
                return Ok(line(code, failed.get(), current.version().revision));
            }
        }
    }
    let mut files = Vec::new();
    for row in &rows {
        let bytes = match row.op {
            "save_copy" => copy(&session, &snapshot)?,
            "export_pdf" => pdf(&session, &snapshot, fonts)?,
            "convert" => {
                let format = match row.target.rsplit('.').next() {
                    Some("odt") => FileFormat::Odt(OdfVersion::V1_4),
                    Some("ods") => FileFormat::Ods(OdfVersion::V1_4),
                    _ => return Err(row.target.into()),
                };
                let plan = session
                    .plan_conversion(&snapshot, format)
                    .map_err(|e| format!("{e:?}"))?;
                if plan.requires_confirmation() {
                    return Ok(line("LossySave", Some(row.id), snapshot.version().revision));
                }
                plan.encode().map_err(|e| format!("{e:?}"))?
            }
            _ => continue,
        };
        files.push((out.join(row.target), bytes));
    }
    for (path, bytes) in files {
        std::fs::write(path, bytes)?;
    }
    Ok(line("Ok", None, snapshot.version().revision))
}

#[allow(dead_code)]
fn main() -> Outcome<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [entries, case, fonts, out] = args.as_slice() else {
        return Err("entry-client <entries> <case> <fonts> <new directory>".into());
    };
    println!(
        "{}",
        run(entries.as_ref(), case, fonts.as_ref(), out.as_ref())?
    );
    Ok(())
}
