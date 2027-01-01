//! Files that Office wrote, each with one of its parts taken away.
use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};

use eoc::{SaveTarget, Session};
use eoc_model::{
    Cell, CellAddress, CellValue, Comment, CommentTarget, DiagnosticKind, Document, HeaderRun,
    Location, Model, Object, ObjectId, Shape, SheetGraphic, Snapshot,
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

type Parts = BTreeMap<String, Vec<u8>>;

/// What Office shows of each file, and EOC where the two differ.
const OFFICE: &str = include_str!("missing/office.tsv");
const TYPES: &str = "[Content_Types].xml";
const FILES: [(&str, &str, &[u8]); 3] = [
    (
        "book",
        "xl/workbook.xml",
        include_bytes!("missing/book.xlsx"),
    ),
    (
        "doc",
        "word/document.xml",
        include_bytes!("missing/doc.docx"),
    ),
    (
        "deck",
        "ppt/presentation.xml",
        include_bytes!("missing/deck.pptx"),
    ),
];

fn unpack(bytes: &[u8]) -> Parts {
    let mut source = ZipArchive::new(Cursor::new(bytes)).unwrap();
    (0..source.len())
        .map(|index| {
            let mut file = source.by_index(index).unwrap();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            (file.name().unwrap().into_owned(), data)
        })
        .collect()
}

fn pack(parts: &Parts) -> Vec<u8> {
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in parts {
        out.start_file(name.as_str(), SimpleFileOptions::default())
            .unwrap();
        out.write_all(data).unwrap();
    }
    out.finish().unwrap().into_inner()
}

fn graphic(graphic: &SheetGraphic) -> &'static str {
    match graphic {
        SheetGraphic::Chart(_) | SheetGraphic::Extended(_) => "chart",
        SheetGraphic::Unsupported => "box",
        SheetGraphic::Shapes { items, .. } => match items.first().map(|(item, _)| &item.shape) {
            Some(Shape::Picture(_)) => "picture",
            _ => "shape",
        },
    }
}

/// The objects of one page. A box stands for what is named in the report instead of drawn.
fn shapes(model: &Model, ids: &[ObjectId]) -> String {
    let kinds: Vec<_> = ids
        .iter()
        // The data of a chart is no object of its own.
        .filter(|&&id| !matches!(model.object(id).unwrap(), Object::Table(_)))
        .map(|&id| match model.object(id).unwrap() {
            Object::Chart(_) => "chart",
            Object::Drawing(drawing) => match &drawing.shape {
                Shape::TextBox(text) if text.starts_with("Title") => "title",
                Shape::Picture(_) => "picture",
                _ => "shape",
            },
            other => panic!("{other:?}"),
        })
        .collect();
    kinds.join("+")
}

fn unread(model: &Model) -> impl Iterator<Item = &eoc_model::Diagnostic> {
    model.diagnostics().filter(|issue| {
        issue.kind == DiagnosticKind::UnsupportedObject
            && matches!(&issue.location, Location::Source { part, .. }
                if &**part == "word/document.xml" || part.starts_with("ppt/slides/"))
    })
}

fn boxed(drawn: String, boxes: usize) -> String {
    [drawn]
        .into_iter()
        .filter(|drawn| !drawn.is_empty())
        .chain(std::iter::repeat_n("box".to_owned(), boxes))
        .collect::<Vec<_>>()
        .join("+")
}

fn workbook(model: &Model) -> String {
    let sheets = model.order().iter().map(|&id| {
        let Object::Table(table) = model.object(id).unwrap() else {
            panic!("a workbook holds sheets only");
        };
        let drawings: Vec<_> = table
            .drawings()
            .iter()
            .map(|drawing| graphic(&drawing.graphic))
            .collect();
        let notes = model
            .comments()
            .filter(|(_, note)| matches!(note.target, CommentTarget::Cell(at) if at.table == id));
        format!(
            "{}:{}/{}/{}/{}",
            model.sheet(id).unwrap().name,
            if drawings.is_empty() {
                "-".into()
            } else {
                drawings.join("+")
            },
            notes.count(),
            table.pivots().len(),
            table.structured_tables().len(),
        )
    });
    let sheets: Vec<_> = sheets.collect();
    let Object::Table(first) = model.object(model.order()[0]).unwrap() else {
        panic!("a workbook holds sheets only");
    };
    let text = |row, column| {
        first
            .cell(row, column)
            .map_or("", |cell| cell.text.as_str())
    };
    format!("{} A2={} D1={}", sheets.join(" "), text(1, 0), text(0, 3))
}

fn text(model: &Model) -> String {
    let (mut paragraphs, mut notes, mut list, mut head) = (0, 0, String::new(), String::new());
    let mut pictures = Vec::new();
    for &id in model.order() {
        if !matches!(model.object(id).unwrap(), Object::Paragraph(_)) {
            pictures.push(id);
            continue;
        }
        paragraphs += 1;
        let found = model.paragraph_properties(id).unwrap();
        notes += found.references.len();
        if let Some(numbering) = &found.flow.numbering
            && list.is_empty()
        {
            let level = &numbering.levels[usize::from(numbering.level)];
            list = level.pattern.replace("%1", &level.start.to_string());
        }
        for run in found.section.iter().flat_map(|section| &section.header.odd) {
            for part in run {
                if let HeaderRun::Text(text) = part {
                    head.push_str(text);
                }
            }
        }
    }
    format!(
        "paragraphs={paragraphs} remarks={} notes={notes} {} head={head} list={list}",
        model.comments().count(),
        boxed(shapes(model, &pictures), unread(model).count()),
    )
}

fn deck(model: &Model) -> String {
    let objects = model.page_objects().unwrap();
    let pages = model.slides().iter().map(|slide| {
        let remarks = model.comments().filter(
            |(_, remark)| matches!(remark.target, CommentTarget::Slide { slide: on, .. } if on == *slide),
        );
        let boxes = unread(model).filter(|issue| issue.source_slide == Some(*slide));
        format!(
            "[{}/{}/{}]",
            boxed(
                shapes(model, objects.get(slide).map_or(&[], Vec::as_slice)),
                boxes.count()
            ),
            remarks.count(),
            model.slide_notes(*slide).unwrap()
        )
    });
    pages.collect::<Vec<_>>().join(" ")
}

fn facts(file: &str, model: &Model) -> String {
    match file {
        "book" => workbook(model),
        "doc" => text(model),
        _ => deck(model),
    }
}

/// The names in the report, each with the relationship part that holds it.
fn named(model: &Model, parts: &Parts) -> Vec<(String, String)> {
    let mut named: Vec<_> = model
        .diagnostics()
        .filter(|issue| issue.kind == DiagnosticKind::BrokenLink)
        .filter_map(|issue| match &issue.location {
            Location::Source { part, bytes, .. } => {
                let entry = std::str::from_utf8(&parts[&**part][bytes.clone()]).unwrap();
                let target = entry.split("Target=\"").nth(1).unwrap();
                let path = target.split('"').next().unwrap();
                let file = path.rsplit('/').next().unwrap();
                Some((part.to_string(), file.to_owned()))
            }
            _ => None,
        })
        .collect();
    named.sort();
    named
}

/// Every relationship part that leads to the missing one.
fn owners(parts: &Parts, gone: &str) -> Vec<(String, String)> {
    let file = gone.rsplit('/').next().unwrap();
    parts
        .iter()
        .filter(|(name, _)| name.ends_with(".rels"))
        .filter(|(_, data)| {
            let text = std::str::from_utf8(data).unwrap();
            text.contains(&format!("/{file}\"")) || text.contains(&format!("\"{file}\""))
        })
        .map(|(name, _)| (name.clone(), file.to_owned()))
        .collect()
}

fn open(bytes: &[u8], case: &str) -> (Session<'static>, Snapshot) {
    let mut session = Session::default();
    let id = session
        .open_bytes(bytes)
        .unwrap_or_else(|error| panic!("{case}: {error:?}"));
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    (session, snapshot)
}

fn without(parts: &Parts, gone: &str) -> Parts {
    let mut kept = parts.clone();
    kept.remove(gone);
    kept
}

/// Also takes the entry of the part out of the list of content types.
fn untyped(mut parts: Parts, gone: &str) -> Option<Parts> {
    let types = String::from_utf8(parts[TYPES].clone()).unwrap();
    let at = types.find(&format!("PartName=\"/{gone}\""))?;
    let start = types[..at].rfind('<')?;
    let end = at + types[at..].find("/>")? + 2;
    let text = [&types[..start], &types[end..]].concat();
    parts.insert(TYPES.into(), text.into_bytes());
    Some(parts)
}

/// Writes one more word or number far from the missing part.
fn edit(document: &Document, before: &Snapshot) -> Option<Snapshot> {
    let model = before.model();
    let target = model
        .order()
        .iter()
        .copied()
        .find(|&id| match model.object(id).unwrap() {
            Object::Table(_) => model.sheet(id).is_some_and(|sheet| sheet.name == "Data"),
            Object::Paragraph(text) => text == "Last line",
            Object::Drawing(drawing) => {
                matches!(&drawing.shape, Shape::TextBox(text) if text.starts_with("Title"))
            }
            _ => false,
        })?;
    let mut next = model.object(target).unwrap().clone();
    match &mut next {
        Object::Table(table) => {
            let cell = Cell {
                text: "9".into(),
                ..Cell::default()
            };
            table.set_typed(6, 4, cell, CellValue::Number(9.0)).unwrap();
        }
        Object::Paragraph(text) => text.push_str(" more"),
        Object::Drawing(drawing) => {
            if let Shape::TextBox(text) = &mut drawing.shape {
                text.push_str(" more");
            }
        }
        _ => unreachable!(),
    }
    let after = document.edit(before.version(), |tx| tx.replace(target, next));
    Some(after.unwrap())
}

#[test]
fn a_missing_part_never_stops_the_rest_of_the_file() {
    let mut rows = BTreeMap::new();
    for line in OFFICE.lines().filter(|line| !line.starts_with('#')) {
        let fields: Vec<_> = line.split('\t').collect();
        let &[file, gone, office, shown, ..] = fields.as_slice() else {
            panic!("{line}");
        };
        assert!(["opens", "repairs", "refuses"].contains(&office), "{line}");
        let own = fields.get(4).copied();
        assert_eq!(
            own.is_some(),
            office == "refuses" || own.is_some_and(|own| own != shown),
            "{line}"
        );
        rows.insert((file, gone.to_owned()), own.unwrap_or(shown));
    }
    let mut wrong = Vec::new();
    for (file, main, bytes) in FILES {
        let parts = unpack(bytes);
        let names = parts
            .keys()
            .filter(|name| !name.ends_with(".rels") && *name != main && *name != TYPES);
        for gone in std::iter::once("-").chain(names.map(String::as_str)) {
            let expected = rows.remove(&(file, gone.to_owned())).unwrap();
            let kept = without(&parts, gone);
            for kept in [Some(kept.clone()), untyped(kept, gone)]
                .into_iter()
                .flatten()
            {
                let (session, snapshot) = open(&pack(&kept), gone);
                let shown = facts(file, snapshot.model());
                if shown != expected {
                    wrong.push(format!("{file}\t{gone}\t{shown}"));
                }
                let missing = if gone == "-" {
                    Vec::new()
                } else {
                    owners(&kept, gone)
                };
                let found = named(snapshot.model(), &kept);
                if found != missing {
                    wrong.push(format!("{file}\t{gone}\t{found:?} instead of {missing:?}"));
                }
                let saved = session.encode(&snapshot, SaveTarget::NewFile).unwrap();
                if unpack(&saved) != kept {
                    wrong.push(format!("{file}\t{gone}\tsaved with changes"));
                }
            }
        }
    }
    assert!(rows.is_empty(), "{rows:?}");
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

#[test]
fn an_edit_elsewhere_keeps_what_is_there() {
    let mut wrong = Vec::new();
    for (file, main, bytes) in FILES {
        let parts = unpack(bytes);
        for gone in parts
            .keys()
            .filter(|name| !name.ends_with(".rels") && *name != main && *name != TYPES)
        {
            let kept = without(&parts, gone);
            let (session, before) = open(&pack(&kept), gone);
            let document = session.document(before.version().document).unwrap();
            let after = edit(document, &before).unwrap();
            let mut check = |fits: bool, what: &str| {
                if !fits {
                    wrong.push(format!("{file}\t{gone}\t{what}"));
                }
            };
            let saved = match session.encode(&after, SaveTarget::NewFile) {
                Ok(saved) => saved,
                Err(error) => {
                    check(false, &format!("{error:?}"));
                    continue;
                }
            };
            let written = unpack(&saved);
            let (_, next) = open(&saved, gone);
            // The edit fills the first sheet or the first slide when that is the missing part.
            let page =
                ["xl/worksheets/sheet1.xml", "ppt/slides/slide1.xml"].contains(&gone.as_str());
            check(page || !written.contains_key(gone), "written");
            let missing = if written.contains_key(gone) {
                Vec::new()
            } else {
                owners(&written, gone)
            };
            let found = named(next.model(), &written);
            check(
                found == missing,
                &format!("{found:?} instead of {missing:?}"),
            );
            for (name, data) in &kept {
                let rewritten = name == TYPES
                    || [
                        "xl/workbook.xml",
                        "xl/_rels/workbook.xml.rels",
                        "xl/worksheets/sheet1.xml",
                    ]
                    .contains(&name.as_str())
                    || name == "word/document.xml"
                    || name.starts_with("ppt/slides/slide");
                // Excel builds the calculation order again.
                if !rewritten && name != "xl/calcChain.xml" {
                    check(written.get(name) == Some(data), name);
                }
            }
            let (left, right) = (facts(file, next.model()), facts(file, after.model()));
            check(left == right, &format!("{left} instead of {right}"));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

#[test]
fn a_new_note_fills_the_place_of_the_missing_ones() {
    let gone = "xl/comments1.xml";
    let parts = unpack(FILES[0].2);
    let (session, before) = open(&pack(&without(&parts, gone)), gone);
    let document = session.document(before.version().document).unwrap();
    let at = CellAddress {
        table: before.model().order()[0],
        row: 8,
        column: 1,
    };
    let after = document
        .edit(before.version(), |tx| {
            tx.insert_comment(Comment {
                target: CommentTarget::Cell(at),
                author: "Author".into(),
                created_unix_ms: 0,
                text: "new".into(),
            })
            .map(drop)
        })
        .unwrap();
    let saved = session.encode(&after, SaveTarget::NewFile).unwrap();
    let written = unpack(&saved);
    assert_eq!(
        written
            .keys()
            .filter(|name| name.contains("comments"))
            .count(),
        1
    );
    let (_, next) = open(&saved, gone);
    assert_eq!(named(next.model(), &written), []);
    let notes: Vec<_> = next
        .model()
        .comments()
        .map(|(_, note)| note.text.as_str())
        .collect();
    assert_eq!(notes, ["new"]);
}

#[test]
fn a_file_read_page_by_page_names_the_same_parts() {
    for (file, main, bytes) in FILES {
        let parts = unpack(bytes);
        for gone in parts
            .keys()
            .filter(|name| !name.ends_with(".rels") && *name != main && *name != TYPES)
        {
            let kept = without(&parts, gone);
            let bytes = pack(&kept);
            let (_, whole) = open(&bytes, gone);
            let mut session = Session::default();
            let id = session.open_first_bytes(&bytes, 1).unwrap();
            while let Some(batch) = session.prepare_load(id, 1).unwrap() {
                session.publish_load(id, batch).unwrap();
            }
            let pages = session.document(id).unwrap().snapshot().unwrap();
            assert_eq!(
                named(pages.model(), &kept),
                named(whole.model(), &kept),
                "{file} {gone}"
            );
        }
    }
}
