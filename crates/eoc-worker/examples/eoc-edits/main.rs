//! eoc-edits <out.jsonl> <file...>: every simple edit at every place of a text document, and whether it is accepted and saved.
use std::collections::BTreeMap;
use std::fmt::Debug;
use std::fs::File;
use std::io::Write;
use std::ops::Range;
use std::process::ExitCode;

use eoc::model::{
    Alignment, Document, Format, ModelError, Object, ObjectId, ParagraphFormat, Snapshot,
    Transaction,
};
use eoc::{FileError, SaveTarget, Session};
use serde_json::{Value, json};

type Edit<'a> = Box<dyn Fn(&mut Transaction<'_>) -> Result<(), ModelError> + 'a>;

/// Names an error without the numbers of its objects, so that equal causes count together.
fn cause(error: impl Debug) -> String {
    let text = format!("{error:?}");
    text.split("ObjectId(")
        .enumerate()
        .map(|(index, part)| match index {
            0 => part,
            _ => part.split_once(')').map_or("", |(_, rest)| rest),
        })
        .collect()
}

fn typed<'a>(id: ObjectId, bytes: Range<usize>, value: &'a str) -> Edit<'a> {
    Box::new(move |tx| tx.replace_utf8(eoc::EditTarget::Object(id), &[(bytes.clone(), value)]))
}

/// A letter boundary near the middle of a text.
fn middle(text: &str) -> usize {
    let half = text.len() / 2;
    eoc::text::snap(text, half, false).map_or(0, |at| at.utf8)
}

fn paragraph<'a>(id: ObjectId, text: &str) -> Vec<(&'static str, Edit<'a>)> {
    let (half, end) = (middle(text), text.len());
    let last = eoc::text::navigate(text, eoc::Position::Utf8(end), eoc::Movement::Previous)
        .map_or(end, |at| at.utf8);
    let mut edits = vec![
        ("type at end", typed(id, end..end, "1")),
        (
            "enter at end",
            Box::new(move |tx: &mut Transaction<'_>| tx.split_paragraph(id, end).map(drop)),
        ),
        (
            "align right",
            Box::new(move |tx: &mut Transaction<'_>| {
                let alignment = Some(Alignment::End);
                let format = ParagraphFormat {
                    alignment,
                    ..tx.model().paragraph_format(id)?
                };
                tx.set_paragraph_format(id, format)
            }),
        ),
        (
            "remove paragraph",
            Box::new(move |tx: &mut Transaction<'_>| tx.remove(id).map(drop)),
        ),
    ];
    if end == 0 {
        return edits;
    }
    let bold = |bytes: Range<usize>| -> Edit<'a> {
        Box::new(move |tx| {
            let format = Format {
                bold: Some(true),
                ..Format::default()
            };
            tx.set_text_format(id, bytes.clone(), format)
        })
    };
    edits.push(("type at start", typed(id, 0..0, "1")));
    edits.push(("delete last letter", typed(id, last..end, "")));
    edits.push(("delete all text", typed(id, 0..end, "")));
    edits.push(("bold all", bold(0..end)));
    if half > 0 {
        edits.push(("type in middle", typed(id, half..half, "1")));
        edits.push(("bold first half", bold(0..half)));
        edits.push((
            "enter in middle",
            Box::new(move |tx: &mut Transaction<'_>| tx.split_paragraph(id, half).map(drop)),
        ));
    }
    edits
}

fn table<'a>(id: ObjectId, rows: u32) -> Vec<(&'static str, Edit<'a>)> {
    vec![
        (
            "insert row at end",
            Box::new(move |tx: &mut Transaction<'_>| tx.insert_table_rows(id, rows, 1, rows - 1)),
        ),
        (
            "delete last row",
            Box::new(move |tx: &mut Transaction<'_>| tx.delete_table_rows(id, rows - 1, 1)),
        ),
    ]
}

/// One edit from the untouched document: saved, taken back, and compared with what was there.
fn attempt(
    session: &Session<'_>,
    document: &Document,
    base: &mut Snapshot,
    edit: &Edit<'_>,
) -> Result<(&'static str, String), ModelError> {
    let after = match document.edit(base.version(), |tx| edit(tx)) {
        Ok(after) => after,
        Err(error) => return Ok(("edit refused", cause(error))),
    };
    let saved = session.encode(&after, SaveTarget::NewFile);
    if after.content_id() != base.content_id() {
        *base = document.undo(after.version())?;
    } else {
        *base = after;
    }
    Ok(match saved {
        Ok(_) => ("saved", String::new()),
        Err(error) => ("save refused", cause(error)),
    })
}

fn read(path: &str) -> Result<Vec<Value>, FileError> {
    let bytes = std::fs::read(path)?;
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    let document = session.document(id)?;
    let mut base = document.snapshot()?;
    let first = base.clone();
    let model = first.model();
    let mut found = Vec::new();
    for object in model.walk() {
        let edits = match model.object(object)? {
            Object::Paragraph(text) => paragraph(object, text),
            Object::Table(grid) if grid.rows() > 0 => table(object, grid.rows()),
            _ => continue,
        };
        let inside = model.cell_of(object).is_some();
        for (kind, edit) in edits {
            let (result, cause) = attempt(&session, document, &mut base, &edit)?;
            found.push(json!({
                "file": path, "object": object.value(), "cell": inside,
                "edit": kind, "result": result, "cause": cause,
            }));
        }
    }
    Ok(found)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [out, files @ ..] = args.as_slice() else {
        return ExitCode::from(2);
    };
    let mut out = match File::create(out) {
        Ok(file) => file,
        Err(error) => {
            eprintln!("{out}: {error}");
            return ExitCode::FAILURE;
        }
    };
    for path in files {
        let rows = read(path).unwrap_or_else(|error| {
            vec![json!({ "file": path, "edit": "open", "result": "edit refused", "cause": cause(error) })]
        });
        let mut counts = BTreeMap::<&str, usize>::new();
        for row in &rows {
            *counts
                .entry(row["result"].as_str().unwrap_or(""))
                .or_default() += 1;
            if let Err(error) = writeln!(out, "{row}") {
                eprintln!("{path}: {error}");
                return ExitCode::FAILURE;
            }
        }
        println!("{path} {counts:?}");
    }
    ExitCode::SUCCESS
}
