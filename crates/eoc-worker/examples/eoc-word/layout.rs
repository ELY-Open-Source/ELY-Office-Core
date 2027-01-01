use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

use eoc::Session;
use eoc::doc::{OutputPage, PrintOptions, paginate};
use eoc::model::{CellAddress, Model, Object, ObjectId};
use eoc::text::Fonts;
use serde_json::{Value, json};

fn debug(error: impl std::fmt::Debug) -> String {
    format!("{error:?}")
}

type Key = (ObjectId, Option<(u32, u32)>, Vec<(usize, u32, u32)>);

/// Physical page, baseline and first display byte of every line.
type Lines = BTreeMap<(u32, i64), usize>;

fn cell(address: Option<CellAddress>) -> Option<(u32, u32)> {
    address.map(|a| (a.row, a.column))
}

fn record(model: &Model, pages: &[OutputPage]) -> Result<Vec<Value>, String> {
    let mut found: BTreeMap<Key, Lines> = BTreeMap::new();
    for page in pages {
        for line in page.lines.iter().filter(|line| !line.repeated) {
            let entry = found
                .entry((line.object, cell(line.cell), line.path.clone()))
                .or_default();
            let start = line.source.as_ref().unwrap_or(&line.line.bytes).start;
            entry
                .entry((page.physical, line.baseline))
                .and_modify(|first| *first = start.min(*first))
                .or_insert(start);
        }
    }
    let mut rows = Vec::new();
    let mut push = |key: Key, text: &str| {
        let lines: Vec<_> = found
            .get(&key)
            .into_iter()
            .flatten()
            .map(|(&(page, baseline), &byte)| (page, byte, baseline))
            .collect();
        rows.push(json!({"cell": key.1, "text": text, "lines": lines}));
    };
    for &id in model.order() {
        match model.object(id).map_err(debug)? {
            Object::Paragraph(body) => push((id, None, Vec::new()), body),
            Object::Table(table) => {
                for ((row, column), cell) in table.cells() {
                    push((id, Some((row, column)), Vec::new()), &cell.text);
                }
            }
            _ => {}
        }
    }
    Ok(rows)
}

pub fn write(file: &Path, out: &Path) -> Result<(), String> {
    let data = std::fs::read(file).map_err(debug)?;
    let mut session = Session::default();
    let id = session.open_bytes(&data).map_err(debug)?;
    let snapshot = session
        .document(id)
        .and_then(|d| d.snapshot())
        .map_err(debug)?;
    let mut fonts: Fonts = session.document_fonts(id).map_err(debug)?;
    fonts.discover_system();
    let started = Instant::now();
    let pages = paginate(&snapshot, &mut fonts, &PrintOptions::default()).map_err(debug)?;
    let seconds = started.elapsed().as_secs_f64();
    let value = json!({
        "pages": pages.len(), "seconds": seconds,
        "paragraphs": record(snapshot.model(), &pages)?,
    });
    std::fs::create_dir_all(out).map_err(debug)?;
    let name = file.file_name().ok_or("no file name")?.to_string_lossy();
    std::fs::write(out.join(format!("{name}.json")), value.to_string()).map_err(debug)?;
    println!("{name} pages={} {seconds:.1}s", pages.len());
    Ok(())
}
