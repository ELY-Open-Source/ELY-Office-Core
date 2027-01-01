//! eoc-resave <out-dir> <file...>: a document's pages as PDF, and a document or deck saved after one typed letter or added slide.
use std::fmt::Debug;
use std::fs::File;
use std::path::Path;
use std::process::ExitCode;

use eoc::doc::PrintOptions;
use eoc::export::image::PageSet;
use eoc::export::{DocumentOutput, PageSelection};
use eoc::model::{BatchEdit, EditTarget, Object, Snapshot};
use eoc::{DocumentApp, SavePlan, SaveTarget, Session, Source};
use serde_json::{Value, json};

fn debug(error: impl Debug) -> String {
    format!("{error:?}").chars().take(300).collect()
}

/// The pages, and what stands on them without being read.
fn pdf(session: &Session<'_>, snapshot: &Snapshot) -> Result<(Vec<u8>, Vec<String>), String> {
    let mut fonts = session
        .document_fonts(snapshot.version().document)
        .map_err(debug)?;
    fonts.discover_system();
    let options = PrintOptions::default();
    let mut pages = eoc::doc::Pagination::default();
    pages
        .finish(snapshot, &mut fonts, &options)
        .map_err(debug)?;
    let output =
        DocumentOutput::from_pagination(&pages, snapshot, &fonts, &options).map_err(debug)?;
    let selection = PageSelection {
        allow_clipping: true,
        allow_omissions: true,
        ..PageSelection::default()
    };
    let pages = PageSet::document(&output, &selection).map_err(debug)?;
    let unread = pages.unread().iter().map(debug).collect();
    Ok((pages.pdf(&mut || false).map_err(debug)?, unread))
}

fn saved(session: &Session<'_>, snapshot: &Snapshot, show: bool) -> Result<Vec<u8>, String> {
    let document = session
        .document(snapshot.version().document)
        .map_err(debug)?;
    let next = if show {
        document
            .edit(snapshot.version(), |tx| {
                let end = tx.model().slides().len();
                tx.insert_slide(end).map(drop)
            })
            .map_err(debug)?
    } else {
        let model = snapshot.model();
        let last = model
            .order()
            .iter()
            .rev()
            .find_map(|&id| match model.object(id) {
                Ok(Object::Paragraph(text)) if !text.is_empty() => Some((id, text.len())),
                _ => None,
            });
        let (id, end) = last.ok_or("no paragraph with text")?;
        let typed = BatchEdit::Text {
            target: EditTarget::Object(id),
            bytes: end..end,
            value: "1",
        };
        document
            .edit_batch(snapshot.version(), &[typed])
            .map_err(debug)?
    };
    match session
        .prepare_save(&next, SaveTarget::Original)
        .map_err(debug)?
    {
        SavePlan::Write(bytes) => Ok(bytes),
        SavePlan::Unchanged => Err("unchanged".into()),
    }
}

fn write(file: &Path, out: &Path) -> Result<Value, String> {
    let name = file.file_name().ok_or("no file name")?.to_string_lossy();
    let source: &'static File = Box::leak(Box::new(File::open(file).map_err(debug)?));
    let mut session = Session::default();
    // Saving over the original needs the file itself, which has to outlive the session.
    let source = Source {
        file: source,
        credential: None,
    };
    let id = session.open(source).map_err(debug)?;
    let app = session.input(id).map_err(debug)?.app();
    let snapshot = session
        .document(id)
        .and_then(|document| document.snapshot())
        .map_err(debug)?;
    let keep = |end: &str, result: Result<Vec<u8>, String>| -> Result<Value, String> {
        match result {
            Ok(bytes) => {
                std::fs::write(out.join(format!("{name}{end}")), &bytes).map_err(debug)?;
                Ok(json!({ "bytes": bytes.len() }))
            }
            Err(error) => Ok(json!({ "error": error })),
        }
    };
    let printed = match app {
        DocumentApp::Doc => {
            let (bytes, unread) = match pdf(&session, &snapshot) {
                Ok((bytes, unread)) => (Ok(bytes), unread),
                Err(error) => (Err(error), Vec::new()),
            };
            let mut record = keep(".pdf", bytes)?;
            record["unread"] = json!(unread);
            record
        }
        DocumentApp::Show => Value::Null,
        DocumentApp::Table => return Err("eoc-sheet reads workbooks".into()),
    };
    let save = keep("", saved(&session, &snapshot, app == DocumentApp::Show))?;
    // Whether the document takes a new paragraph. The saved file stays without it.
    let insert = (app == DocumentApp::Doc).then(|| {
        let mut copy = Session::default();
        let id = copy
            .open_bytes(&std::fs::read(file).map_err(debug)?)
            .map_err(debug)?;
        let document = copy.document(id).map_err(debug)?;
        let version = document.snapshot().map_err(debug)?.version();
        document
            .edit(version, |tx| {
                tx.insert(Object::Paragraph("1".into())).map(drop)
            })
            .map(drop)
            .map_err(debug)
    });
    let insert = insert.and_then(Result::err);
    let issues: Vec<_> = snapshot
        .model()
        .diagnostics()
        .map(|issue| {
            json!([
                debug(issue.kind),
                debug(issue.level),
                debug(&issue.location)
            ])
        })
        .collect();
    Ok(json!({
        "print": printed, "save": save, "insert_refused": insert, "diagnostics": issues,
    }))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [out, files @ ..] = args.as_slice() else {
        return ExitCode::from(2);
    };
    let out = Path::new(out);
    for file in files {
        let path = Path::new(file);
        let record = write(path, out).unwrap_or_else(|error| json!({ "error": error }));
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if let Err(error) = std::fs::write(out.join(format!("{name}.json")), record.to_string()) {
            eprintln!("{name}: {error}");
            return ExitCode::FAILURE;
        }
        println!("{name} {}", record["error"].as_str().unwrap_or("read"));
    }
    ExitCode::SUCCESS
}
