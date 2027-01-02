//! One edit after another on files that Microsoft Office wrote. What the model allows has to be saved, and the rest of the file has to stay.
//! EOC_OFFICE_SOURCES names a folder with more files, EOC_OFFICE_FILES one for the results and the list of what happened.
#[path = "support/workbook.rs"]
mod support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use eoc::model::{
    CellAddress, CellRange, CellValue, Comment, CommentTarget, EditTarget, Format, Model,
    ModelError, Object, ObjectId, Transaction,
};
use eoc::table::{
    edit::{Axis, Resize, merge, resize, set_number_format, set_value},
    remap, workbook,
};
use eoc::{DocumentApp, SaveTarget, Session};
use support::{Files, parts};

type Edit = fn(&mut Transaction<'_>) -> Result<(), ModelError>;

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn area(table: ObjectId, first_row: u32, row_count: u32, column_count: u32) -> CellRange {
    CellRange {
        table,
        first_row,
        first_column: 0,
        row_count,
        column_count,
    }
}

/// The first worksheet and the first row below everything on it.
fn grid(model: &Model) -> (ObjectId, u32) {
    let id = model.order()[0];
    let table = workbook::table(model, id).unwrap();
    let cells = table.cells().map(|((row, _), cell)| row + cell.row_span);
    let notes = model.cell_comments(id).map(|(at, _)| at.row + 1);
    (id, cells.chain(notes).max().unwrap_or(0).max(30) + 2)
}

fn occupied(model: &Model, value: fn(&CellValue) -> bool) -> Result<CellAddress, ModelError> {
    let id = model.order()[0];
    let table = workbook::table(model, id)?;
    table
        .cells()
        .map(|((row, column), _)| (row, column))
        .find(|&(row, column)| value(&table.value(row, column)))
        .map(|(row, column)| at(id, row, column))
        .ok_or(ModelError::InvalidLocation)
}

fn remark(target: CommentTarget) -> Comment {
    Comment {
        target,
        author: "EOC".into(),
        created_unix_ms: 1_714_000_000_000,
        text: "A remark".into(),
    }
}

const SHEETS: [(&str, Edit); 27] = [
    ("value", |tx| {
        let (id, row) = grid(tx.model());
        set_value(tx, at(id, row, 0), CellValue::Number(5.0))
    }),
    ("text", |tx| {
        let (id, row) = grid(tx.model());
        set_value(tx, at(id, row, 0), CellValue::Text("Added & kept".into()))
    }),
    ("formula", |tx| {
        let (id, row) = grid(tx.model());
        set_value(tx, at(id, row, 0), CellValue::Formula("=SUM(A1:B3)".into()))
    }),
    ("number", |tx| {
        let cell = occupied(tx.model(), |v| matches!(v, CellValue::Number(_)))?;
        set_value(tx, cell, CellValue::Number(7.5))
    }),
    ("retype", |tx| {
        let cell = occupied(tx.model(), |v| matches!(v, CellValue::Text(_)))?;
        set_value(tx, cell, CellValue::Number(7.5))
    }),
    ("clear", |tx| {
        let cell = occupied(tx.model(), |v| matches!(v, CellValue::Number(_)))?;
        set_value(tx, cell, CellValue::Blank)
    }),
    ("unformula", |tx| {
        let cell = occupied(tx.model(), |v| matches!(v, CellValue::Formula(_)))?;
        set_value(tx, cell, CellValue::Blank)
    }),
    ("format", |tx| {
        let cell = occupied(tx.model(), |_| true)?;
        set_number_format(tx, cell, Some("0.000".into()))
    }),
    ("rows-top", |tx| {
        let id = tx.model().order()[0];
        resize(tx, id, Axis::Rows, 0, 2, Resize::Insert)
    }),
    ("rows-inside", |tx| {
        let id = tx.model().order()[0];
        resize(tx, id, Axis::Rows, 2, 1, Resize::Insert)
    }),
    ("rows-gone", |tx| {
        let id = tx.model().order()[0];
        resize(tx, id, Axis::Rows, 2, 1, Resize::Delete)
    }),
    ("columns-left", |tx| {
        let id = tx.model().order()[0];
        resize(tx, id, Axis::Columns, 0, 1, Resize::Insert)
    }),
    ("columns-inside", |tx| {
        let id = tx.model().order()[0];
        resize(tx, id, Axis::Columns, 1, 1, Resize::Insert)
    }),
    ("columns-gone", |tx| {
        let id = tx.model().order()[0];
        resize(tx, id, Axis::Columns, 1, 1, Resize::Delete)
    }),
    ("sheet-added", |tx| {
        workbook::add_sheet(tx, "Added here").map(drop)
    }),
    ("sheet-renamed", |tx| {
        let id = tx.model().order()[0];
        workbook::rename_sheet(tx, id, "It's new")
    }),
    ("sheet-copied", |tx| {
        let id = tx.model().order()[0];
        workbook::copy_sheet(tx, id, "Copied").map(drop)
    }),
    ("sheet-moved", |tx| {
        let id = workbook::add_sheet(tx, "Added here")?;
        workbook::move_sheet(tx, id, 0)
    }),
    ("sheet-removed", |tx| {
        workbook::add_sheet(tx, "Added here").map(drop)
    }),
    ("sheet-hidden", |tx| {
        let id = tx.model().order()[0];
        workbook::add_sheet(tx, "Added here")?;
        workbook::set_visibility(tx, id, eoc::model::SheetVisibility::Hidden)
    }),
    ("note", |tx| {
        let (id, row) = grid(tx.model());
        tx.insert_comment(remark(CommentTarget::Cell(at(id, row, 1))))
            .map(drop)
    }),
    ("thread", |tx| {
        let (id, row) = grid(tx.model());
        tx.insert_cell_thread(remark(CommentTarget::Cell(at(id, row, 1))))
            .map(drop)
    }),
    ("merge", |tx| {
        let (id, row) = grid(tx.model());
        merge(tx, area(id, row, 2, 3))
    }),
    ("name", |tx| {
        workbook::define_name(tx, None, "added_name", "1+2")
    }),
    ("cells-moved", |tx| {
        let (id, row) = grid(tx.model());
        remap::move_range(tx, area(id, 0, 2, 2), at(id, row, 0)).map(drop)
    }),
    ("cells-copied", |tx| {
        let (id, row) = grid(tx.model());
        remap::copy_range(tx, area(id, 0, 2, 2), at(id, row, 0)).map(drop)
    }),
    ("cells-to-other-sheet", |tx| {
        let id = tx.model().order()[0];
        let other = workbook::add_sheet(tx, "Added here")?;
        remap::move_range(tx, area(id, 0, 3, 3), at(other, 1, 1)).map(drop)
    }),
];

/// The first or last paragraph with text, and its length.
fn paragraph(model: &Model, last: bool) -> Result<(ObjectId, usize), ModelError> {
    let mut found = model.order().iter().filter_map(|&id| {
        let text = EditTarget::Object(id).text(model).ok()?;
        (!text.trim().is_empty()).then_some((id, text.len()))
    });
    if last {
        found.next_back()
    } else {
        found.next()
    }
    .ok_or(ModelError::InvalidLocation)
}

fn first_letter(model: &Model, id: ObjectId) -> Result<usize, ModelError> {
    let text = EditTarget::Object(id).text(model)?;
    Ok(text.chars().next().map_or(0, char::len_utf8))
}

const WORDS: [(&str, Edit); 9] = [
    ("type", |tx| {
        let (id, end) = paragraph(tx.model(), true)?;
        tx.replace_utf8(EditTarget::Object(id), &[(end..end, "1")])
    }),
    ("type-first", |tx| {
        let (id, _) = paragraph(tx.model(), false)?;
        tx.replace_utf8(EditTarget::Object(id), &[(0..0, "X")])
    }),
    ("delete-letter", |tx| {
        let (id, _) = paragraph(tx.model(), false)?;
        let end = first_letter(tx.model(), id)?;
        tx.replace_utf8(EditTarget::Object(id), &[(0..end, "")])
    }),
    ("paragraph-added", |tx| {
        tx.insert(Object::Paragraph("Added & kept".into()))
            .map(drop)
    }),
    ("paragraph-between", |tx| {
        let (id, _) = paragraph(tx.model(), true)?;
        let at = tx.model().order().iter().position(|key| *key == id);
        let new = tx.insert(Object::Paragraph("Added & kept".into()))?;
        tx.move_to(new, at.ok_or(ModelError::InvalidLocation)?)
    }),
    ("paragraph-gone", |tx| {
        let (id, _) = paragraph(tx.model(), true)?;
        tx.remove(id).map(drop)
    }),
    ("paragraph-copied", |tx| {
        let (id, _) = paragraph(tx.model(), false)?;
        tx.duplicate(id).map(drop)
    }),
    ("bold", |tx| {
        let (id, end) = paragraph(tx.model(), false)?;
        let bold = Format {
            bold: Some(true),
            ..Format::default()
        };
        tx.set_text_format(id, 0..end, bold)
    }),
    ("comment", |tx| {
        let (paragraph, _) = paragraph(tx.model(), false)?;
        let bytes = 0..first_letter(tx.model(), paragraph)?;
        tx.insert_comment(remark(CommentTarget::Text { paragraph, bytes }))
            .map(drop)
    }),
];

const SLIDES: [(&str, Edit); 11] = [
    ("type", |tx| {
        let (id, end) = paragraph(tx.model(), true)?;
        tx.replace_utf8(EditTarget::Object(id), &[(end..end, "1")])
    }),
    ("type-first", |tx| {
        let (id, _) = paragraph(tx.model(), false)?;
        tx.replace_utf8(EditTarget::Object(id), &[(0..0, "X")])
    }),
    ("bold", |tx| {
        let (id, end) = paragraph(tx.model(), false)?;
        let bold = Format {
            bold: Some(true),
            ..Format::default()
        };
        tx.set_text_format(id, 0..end, bold)
    }),
    ("slide-added", |tx| {
        let end = tx.model().slides().len();
        tx.insert_slide(end).map(drop)
    }),
    ("slide-copied", |tx| {
        let id = tx.model().slides()[0];
        tx.duplicate_slide(id).map(drop)
    }),
    ("slide-moved", |tx| {
        let (id, last) = (tx.model().slides()[0], tx.model().slides().len() - 1);
        tx.move_slide(id, last)
    }),
    ("slide-gone", |tx| {
        let id = tx.model().slides()[0];
        tx.remove_slide(id)
    }),
    ("slide-hidden", |tx| {
        let id = tx.model().slides()[0];
        tx.set_slide_hidden(id, true)
    }),
    ("notes", |tx| {
        let id = tx.model().slides()[0];
        tx.set_slide_notes(id, "Spoken words".into())
    }),
    ("comment", |tx| {
        let target = CommentTarget::Slide {
            slide: tx.model().slides()[0],
            x_emu: 0,
            y_emu: 0,
        };
        tx.insert_comment(remark(target)).map(drop)
    }),
    ("object-gone", |tx| {
        let id = *tx
            .model()
            .order()
            .last()
            .ok_or(ModelError::InvalidLocation)?;
        tx.remove(id).map(drop)
    }),
];

enum Outcome {
    /// The model does not allow the edit.
    Refused(String),
    /// The model allowed it and the file could not be written or read again.
    Lost(String),
    Saved(Vec<u8>),
}

fn apply(source: &[u8], name: &str, edit: Edit) -> Outcome {
    let mut session = Session::default();
    let id = session.open_bytes(source).unwrap();
    let document = session.document(id).unwrap();
    let base = document.snapshot().unwrap();
    let done = if name == "sheet-removed" {
        document.edit(base.version(), edit).and_then(|added| {
            let first = added.model().order()[0];
            workbook::removal(&added, first)?.confirm(document)
        })
    } else {
        document.edit(base.version(), edit)
    };
    let after = match done {
        Ok(after) => after,
        Err(error) => return Outcome::Refused(format!("{error:?}")),
    };
    let saved = match session.encode(&after, SaveTarget::NewFile) {
        Ok(saved) => saved,
        Err(error) => return Outcome::Lost(format!("save {error:?}")),
    };
    match Session::default().open_bytes(&saved) {
        Ok(_) => Outcome::Saved(saved),
        Err(error) => Outcome::Lost(format!("open {error:?}")),
    }
}

/// Names of the parts that are new, gone or different.
fn changed(before: &Files, after: &Files) -> Vec<String> {
    let new = after.keys().filter(|name| !before.contains_key(*name));
    before
        .iter()
        .filter_map(|(name, bytes)| match after.get(name) {
            None => Some(format!("-{name}")),
            Some(other) if other != bytes => Some(format!("~{name}")),
            Some(_) => None,
        })
        .chain(new.map(|name| format!("+{name}")))
        .collect()
}

/// Parts that typing into one place may change besides the part with that place.
fn incidental(name: &str) -> bool {
    [
        "xl/workbook.xml",
        "xl/calcChain.xml",
        "xl/sharedStrings.xml",
        "xl/_rels/workbook.xml.rels",
        "[Content_Types].xml",
    ]
    .contains(&&name[1..])
}

struct Report {
    lines: Vec<String>,
    lost: Vec<String>,
}

fn run(name: &str, source: &[u8], folder: Option<&Path>, report: &Mutex<Report>) {
    let mut session = Session::default();
    let app = match session
        .open_bytes(source)
        .map_err(|e| format!("{e:?}"))
        .and_then(|id| session.input(id).map_err(|e| format!("{e:?}")))
    {
        Ok(input) => input.app(),
        Err(error) => {
            let mut report = report.lock().unwrap();
            report.lines.push(format!("{name}\topen\tlost\t{error}"));
            report.lost.push(format!("{name} does not open: {error}"));
            return;
        }
    };
    let edits: &[(&str, Edit)] = match app {
        DocumentApp::Table => &SHEETS,
        DocumentApp::Doc => &WORDS,
        DocumentApp::Show => &SLIDES,
    };
    let before = parts(source);
    let only = std::env::var("EOC_OFFICE_ONLY").ok();
    for &(edit, apply_edit) in edits {
        if only.as_ref().is_some_and(|only| only != edit) {
            continue;
        }
        let (state, detail) = match apply(source, edit, apply_edit) {
            Outcome::Refused(error) => ("refused", error),
            Outcome::Lost(error) => ("lost", error),
            Outcome::Saved(saved) => {
                let names = changed(&before, &parts(&saved));
                let content = names.iter().filter(|name| !incidental(name)).count();
                let single = matches!(edit, "value" | "text" | "type");
                if let Some(folder) = folder {
                    let (stem, end) = name.rsplit_once('.').unwrap();
                    std::fs::write(folder.join(format!("{stem}.{edit}.{end}")), &saved).unwrap();
                }
                let state = if single && content > 1 {
                    "spread"
                } else {
                    "saved"
                };
                (state, names.join(" "))
            }
        };
        let mut report = report.lock().unwrap();
        if matches!(state, "lost" | "spread") {
            report.lost.push(format!("{name} {edit} {state}: {detail}"));
        }
        report
            .lines
            .push(format!("{name}\t{edit}\t{state}\t{detail}"));
    }
    // Five times opened, changed at the same place and saved.
    let (_, first) = edits[0];
    let mut current = source.to_vec();
    for round in 1..=5 {
        match apply(&current, edits[0].0, first) {
            Outcome::Saved(saved) => current = saved,
            Outcome::Refused(_) if round == 1 => return,
            Outcome::Refused(error) | Outcome::Lost(error) => {
                let mut report = report.lock().unwrap();
                report.lost.push(format!("{name} round {round}: {error}"));
                return;
            }
        }
    }
    let names = changed(&before, &parts(&current));
    let content = names.iter().filter(|name| !incidental(name)).count();
    if let Some(folder) = folder {
        std::fs::write(folder.join(name.replace('.', ".rounds.")), &current).unwrap();
    }
    let mut report = report.lock().unwrap();
    if content > 1 {
        report.lost.push(format!("{name} five rounds: {names:?}"));
    }
    report
        .lines
        .push(format!("{name}\trounds\tsaved\t{}", names.join(" ")));
}

fn sources() -> BTreeMap<String, Vec<u8>> {
    let mut folders = vec![];
    if let Some(folder) = std::env::var_os("EOC_OFFICE_SOURCES") {
        folders.push(PathBuf::from(folder));
    } else {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
        folders.extend(["tabs", "objects", "threads"].map(|name| root.join(name)));
    }
    folders
        .iter()
        .flat_map(|folder| std::fs::read_dir(folder).unwrap())
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            let end = path.extension().and_then(|end| end.to_str());
            matches!(end, Some("xlsx" | "docx" | "pptx"))
        })
        .map(|path| {
            let name = path.file_name().unwrap().to_str().unwrap().to_owned();
            (name, std::fs::read(&path).unwrap())
        })
        .collect()
}

#[test]
fn every_edit_that_the_model_allows_on_a_file_of_office_is_saved() {
    let files: Vec<_> = sources().into_iter().collect();
    assert!(!files.is_empty());
    let folder = std::env::var_os("EOC_OFFICE_FILES").map(PathBuf::from);
    let report = Mutex::new(Report {
        lines: Vec::new(),
        lost: Vec::new(),
    });
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some((name, source)) = files.get(index) else {
                        return;
                    };
                    run(name, source, folder.as_deref(), &report);
                }
            });
        }
    });
    let mut report = report.into_inner().unwrap();
    // The columns of these tables stand in a query or an XML map too, which EOC does not change.
    const BOUND: [&str; 3] = [
        "table_query.xlsx",
        "table_query_column.xlsx",
        "table_xml.xlsx",
    ];
    report.lost.retain(|line| {
        let mut words = line.split(' ');
        let bound = words.next().is_some_and(|name| BOUND.contains(&name));
        !(bound
            && words
                .next()
                .is_some_and(|edit| edit.starts_with("columns-")))
    });
    report.lines.sort();
    report.lost.sort();
    if let Some(folder) = &folder {
        std::fs::write(folder.join("edits.tsv"), report.lines.join("\n")).unwrap();
    }
    assert!(report.lost.is_empty(), "{}", report.lost.join("\n"));
}
