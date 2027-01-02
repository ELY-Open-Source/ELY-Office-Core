//! Files that Office wrote, each with one of its parts taken away.
use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};

use eoc::{FileError, SaveTarget, Session};
use eoc_model::{
    Cell, CellAddress, CellValue, Comment, CommentTarget, DiagnosticKind, Document, HeaderRun,
    Location, Model, Object, ObjectId, Shape, SheetGraphic, Snapshot,
};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

type Parts = BTreeMap<String, Vec<u8>>;

/// What Office shows of each file, and EOC where the two differ.
const OFFICE: &str = include_str!("missing/office.tsv");
const OPEN: &str = include_str!("missing/open.tsv");
const TYPES: &str = "[Content_Types].xml";
const MIME: &str = "mimetype";
const OPEN_FILES: [(&str, &[u8]); 3] = [
    ("book", include_bytes!("missing/book.ods")),
    ("doc", include_bytes!("missing/doc.odt")),
    ("deck", include_bytes!("missing/deck.odp")),
];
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
    // OpenDocument wants its type first and not compressed.
    let typed = parts.get_key_value(MIME);
    for (name, data) in typed
        .into_iter()
        .chain(parts.iter().filter(|(name, _)| *name != MIME))
    {
        let method = if name == MIME {
            CompressionMethod::Stored
        } else {
            CompressionMethod::Deflated
        };
        out.start_file(
            name.as_str(),
            SimpleFileOptions::default().compression_method(method),
        )
        .unwrap();
        out.write_all(data).unwrap();
    }
    out.finish().unwrap().into_inner()
}

fn graphic(graphic: &SheetGraphic) -> &'static str {
    match graphic {
        SheetGraphic::Chart(_) | SheetGraphic::Extended(_) => "chart",
        SheetGraphic::Control(_) => "control",
        SheetGraphic::Slicer(_) => "slicer",
        SheetGraphic::Timeline(_) => "timeline",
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
                if ["word/document.xml", "content.xml"].contains(&&**part) || part.starts_with("ppt/slides/"))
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

/// The parts in the report that lost their links, or that nothing leads to.
fn lost(model: &Model) -> Vec<String> {
    let mut found: Vec<_> = model
        .diagnostics()
        .filter(|issue| issue.kind == DiagnosticKind::BrokenLink)
        .filter_map(|issue| match &issue.location {
            Location::Source { part, .. } if !part.ends_with(".rels") => Some(part.to_string()),
            _ => None,
        })
        .collect();
    found.sort();
    found
}

/// The names in the report, each with the relationship part that holds it.
fn named(model: &Model, parts: &Parts) -> Vec<(String, String)> {
    let mut named: Vec<_> = model
        .diagnostics()
        .filter(|issue| issue.kind == DiagnosticKind::BrokenLink)
        .filter_map(|issue| match &issue.location {
            Location::Source { part, bytes, .. } => {
                if !part.ends_with(".rels") {
                    return None;
                }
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

/// What EOC has to show for each file and part: the same as Office, or the last column.
fn answers(table: &'static str) -> BTreeMap<(&'static str, String), &'static str> {
    let mut rows = BTreeMap::new();
    for line in table.lines().filter(|line| !line.starts_with('#')) {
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
    rows
}

/// What a second recovery after another one shows. Each point holds the parts of the file and no more.
fn recovered_twice(file: &str, kept: &Parts) -> String {
    let (mut package, mut document) = eoc_io::Package::open(&pack(kept)).unwrap();
    for _ in 0..2 {
        let snapshot = document.snapshot().unwrap();
        let content = package.capture_recovery(&snapshot, None).unwrap();
        let streams = content.streams().unwrap();
        let held: Vec<_> = streams
            .iter()
            .filter_map(|stream| stream.name.strip_prefix("part:"))
            .filter(|name| !kept.contains_key(*name))
            .collect();
        assert!(held.is_empty(), "{file}: {held:?}");
        let streams = streams
            .iter()
            .map(|stream| Ok((stream.name.clone(), stream.bytes.to_vec())));
        let restored = match eoc_io::Package::restore_recovery::<FileError>(streams, None) {
            Ok(restored) => restored,
            Err(error) => return format!("{error:?}"),
        };
        (package, document) = (restored.package, restored.document);
    }
    facts(file, document.snapshot().unwrap().model())
}

#[test]
fn a_missing_part_never_stops_the_rest_of_the_file() {
    let mut rows = answers(OFFICE);
    let mut wrong = Vec::new();
    for (file, main, bytes) in FILES {
        let parts = unpack(bytes);
        let names = parts.keys().filter(|name| *name != main && *name != TYPES);
        for gone in std::iter::once("-").chain(names.map(String::as_str)) {
            let expected = rows.remove(&(file, gone.to_owned())).unwrap();
            let kept = without(&parts, gone);
            if expected == "refused" {
                let refused = Session::default().open_bytes(&pack(&kept)).unwrap_err();
                assert_eq!(format!("{refused:?}"), "InvalidPackage", "{file} {gone}");
                continue;
            }
            for kept in [Some(kept.clone()), untyped(kept, gone)]
                .into_iter()
                .flatten()
            {
                let mut session = Session::default();
                let id = match session.open_bytes(&pack(&kept)) {
                    Ok(id) => id,
                    Err(error) => {
                        wrong.push(format!("{file}\t{gone}\t{error:?}"));
                        continue;
                    }
                };
                let snapshot = session.document(id).unwrap().snapshot().unwrap();
                let shown = facts(file, snapshot.model());
                if shown != expected {
                    wrong.push(format!("{file}\t{gone}\t{shown}"));
                }
                let missing = if gone == "-" {
                    Vec::new()
                } else {
                    owners(&kept, gone)
                };
                if gone.ends_with(".rels") {
                    if lost(snapshot.model()).is_empty() {
                        wrong.push(format!("{file}\t{gone}\tnot named"));
                    }
                } else {
                    let found = named(snapshot.model(), &kept);
                    if found != missing {
                        wrong.push(format!("{file}\t{gone}\t{found:?} instead of {missing:?}"));
                    }
                }
                let saved = session.encode(&snapshot, SaveTarget::NewFile).unwrap();
                if unpack(&saved) != kept {
                    wrong.push(format!("{file}\t{gone}\tsaved with changes"));
                }
                let again = recovered_twice(file, &kept);
                if again != shown {
                    wrong.push(format!("{file}\t{gone}\trecovered: {again}"));
                }
            }
        }
    }
    assert!(rows.is_empty(), "{rows:?}");
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

#[test]
fn a_part_is_found_whatever_the_case_of_its_name() {
    for (file, main, bytes) in FILES {
        let parts = unpack(bytes);
        let (_, whole) = open(bytes, file);
        let names: Vec<_> = parts.keys().filter(|name| *name != TYPES).collect();
        let all = |names: &[&String]| {
            let mut other = parts.clone();
            for &name in names {
                let data = other.remove(name).unwrap();
                other.insert(name.to_ascii_uppercase(), data);
            }
            other
        };
        let mut cases: Vec<_> = names.iter().map(|name| all(&[*name])).collect();
        cases.push(all(&names));
        for other in cases {
            let other = pack(&other);
            let (_, found) = open(&other, file);
            assert_eq!(
                facts(file, found.model()),
                facts(file, whole.model()),
                "{file}"
            );
            assert_eq!(lost(found.model()), lost(whole.model()), "{file}");
            assert_eq!(eoc::probe(&other, None).unwrap().main_part, main);
        }
    }
}

#[test]
fn an_open_document_file_needs_only_its_content() {
    let mut rows = answers(OPEN);
    let mut wrong = Vec::new();
    for (file, bytes) in OPEN_FILES {
        let parts = unpack(bytes);
        for gone in std::iter::once("-").chain(parts.keys().map(String::as_str)) {
            let expected = rows.remove(&(file, gone.to_owned())).unwrap();
            let kept = without(&parts, gone);
            if expected == "refused" {
                let refused = Session::default().open_bytes(&pack(&kept)).unwrap_err();
                assert_eq!(format!("{refused:?}"), "InvalidPackage", "{file} {gone}");
                continue;
            }
            let mut session = Session::default();
            let id = match session.open_bytes(&pack(&kept)) {
                Ok(id) => id,
                Err(error) => {
                    wrong.push(format!("{file}\t{gone}\t{error:?}"));
                    continue;
                }
            };
            let snapshot = session.document(id).unwrap().snapshot().unwrap();
            let shown = facts(file, snapshot.model());
            if shown != expected {
                wrong.push(format!("{file}\t{gone}\t{shown}"));
            }
            let named = snapshot
                .model()
                .diagnostics()
                .filter(|issue| issue.kind == DiagnosticKind::BrokenLink)
                .filter(|issue| match &issue.location {
                    Location::Source { part, bytes, .. } => {
                        let text = std::str::from_utf8(&kept[&**part][bytes.clone()]).unwrap();
                        text.contains(gone)
                    }
                    Location::Document => [MIME, "META-INF/manifest.xml"].contains(&gone),
                    _ => false,
                })
                .count();
            if named != usize::from(gone != "-") {
                wrong.push(format!("{file}\t{gone}\tnamed {named} times"));
            }
            match session.encode(&snapshot, SaveTarget::NewFile) {
                Ok(saved) if unpack(&saved) == kept => {}
                other => wrong.push(format!(
                    "{file}\t{gone}\tsaved {:?}",
                    other.map(|_| "with changes")
                )),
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
fn a_part_without_its_links_is_named_and_an_edit_leaves_it_so() {
    let mut wrong = Vec::new();
    for (file, _, bytes) in FILES {
        let parts = unpack(bytes);
        for gone in parts
            .keys()
            .filter(|name| name.ends_with(".rels") && *name != "_rels/.rels")
        {
            let kept = without(&parts, gone);
            if let Err(error) = Session::default().open_bytes(&pack(&kept)) {
                wrong.push(format!("{file}\t{gone}\t{error:?}"));
                continue;
            }
            let (session, before) = open(&pack(&kept), gone);
            let mut pages = Session::default();
            let id = pages.open_first_bytes(&pack(&kept), 1).unwrap();
            while let Some(batch) = pages.prepare_load(id, 1).unwrap() {
                pages.publish_load(id, batch).unwrap();
            }
            let paged = pages.document(id).unwrap().snapshot().unwrap();
            let whole = lost(before.model());
            if lost(paged.model()) != whole {
                wrong.push(format!(
                    "{file}\t{gone}\tpage by page {:?}, whole {whole:?}",
                    lost(paged.model())
                ));
            }
            let document = session.document(before.version().document).unwrap();
            let Some(after) = edit(document, &before) else {
                wrong.push(format!("{file}\t{gone}\tnothing to edit, {whole:?}"));
                continue;
            };
            match session.encode(&after, SaveTarget::NewFile) {
                // Nobody knows which part holds which sheet, so an edit of one cannot be saved.
                Err(eoc::FileError::Unrepresentable) if gone == "xl/_rels/workbook.xml.rels" => {}
                Err(error) => wrong.push(format!("{file}\t{gone}\t{error:?}")),
                Ok(saved) => {
                    let written = unpack(&saved);
                    let (_, next) = open(&saved, gone);
                    let (left, right) = (facts(file, next.model()), facts(file, after.model()));
                    if written.contains_key(gone) || lost(next.model()) != whole || left != right {
                        wrong.push(format!(
                            "{file}\t{gone}\twritten {} names {:?} of {whole:?}, {left} of {right}",
                            written.contains_key(gone),
                            lost(next.model())
                        ));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// A slide may use a layout that its master page does not list. Each block of slides still has one design.
#[test]
fn slides_with_an_unlisted_layout_load_page_by_page() {
    let mut parts = unpack(FILES[2].2);
    let master = "ppt/slideMasters/slideMaster1.xml";
    let text = String::from_utf8(parts[master].clone()).unwrap();
    let links =
        String::from_utf8(parts["ppt/slideMasters/_rels/slideMaster1.xml.rels"].clone()).unwrap();
    let at = links.find("slideLayout6.xml").unwrap();
    let entry = &links[links[..at].rfind('<').unwrap()..];
    let id = entry
        .split("Id=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let mark = text.find(&format!("r:id=\"{id}\"")).unwrap();
    let start = text[..mark].rfind('<').unwrap();
    let end = mark + text[mark..].find("/>").unwrap() + 2;
    parts.insert(
        master.into(),
        [&text[..start], &text[end..]].concat().into_bytes(),
    );
    // Only the second slide uses the layout.
    let slide = "ppt/slides/_rels/slide1.xml.rels";
    let own = String::from_utf8(parts[slide].clone()).unwrap();
    parts.insert(
        slide.into(),
        own.replace("slideLayout6", "slideLayout2").into_bytes(),
    );
    let bytes = pack(&parts);
    let (_, whole) = open(&bytes, "whole");
    let mut session = Session::default();
    let id = session.open_first_bytes(&bytes, 1).unwrap();
    while let Some(batch) = session.prepare_load(id, 1).unwrap() {
        session.publish_load(id, batch).unwrap();
    }
    let paged = session.document(id).unwrap().snapshot().unwrap();
    assert_eq!(facts("deck", paged.model()), facts("deck", whole.model()));
    assert!(paged.model().slide_design() == whole.model().slide_design());
}

/// A report whose records are gone keeps its cells, and a refresh reads the sheet behind it again.
#[test]
fn a_pivot_without_its_records_can_be_refreshed() {
    let gone = "xl/pivotCache/pivotCacheRecords1.xml";
    let parts = unpack(FILES[0].2);
    let (session, start) = open(&pack(&without(&parts, gone)), gone);
    let document = session.document(start.version().document).unwrap();
    let report = |state: &Snapshot| {
        let Object::Table(table) = state.model().object(state.model().order()[1]).unwrap() else {
            panic!("a sheet");
        };
        let cells: Vec<_> = table
            .cells()
            .map(|(at, cell)| (at, cell.text.clone()))
            .collect();
        (table.pivots()[0].layout.anchor, cells)
    };
    let (anchor, cells) = report(&start);
    let fresh = eoc::table::pivot::refresh(document, &start, anchor).unwrap();
    assert_eq!(report(&fresh).1, cells);
    assert_eq!(facts("book", fresh.model()), facts("book", start.model()));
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

/// Writes what EOC saves, once unchanged and once after an edit elsewhere, for bench/office/missing_parts.py.
#[test]
#[ignore = "writes files for a check with Microsoft Office into EOC_MISSING_OUTPUT"]
fn write_the_saved_files() {
    let root = std::path::PathBuf::from(std::env::var_os("EOC_MISSING_OUTPUT").unwrap());
    for (file, main, bytes) in FILES {
        let kind = match file {
            "book" => "xlsx",
            "doc" => "docx",
            _ => "pptx",
        };
        let parts = unpack(bytes);
        let names = parts
            .keys()
            .filter(|name| *name != "_rels/.rels" && *name != main && *name != TYPES);
        for gone in std::iter::once("whole").chain(names.map(String::as_str)) {
            let kept = pack(&without(&parts, gone));
            if let Err(error) = Session::default().open_bytes(&kept) {
                println!("NOT OPENED {file} {gone} {error:?}");
                continue;
            }
            let (session, before) = open(&kept, gone);
            let document = session.document(before.version().document).unwrap();
            let after = edit(document, &before);
            let label = gone.rsplit('/').next().unwrap().replace(['.', '-'], "_");
            let prefix = if gone.starts_with("docProps/") {
                "doc_"
            } else {
                ""
            };
            let states = [("same", Some(&before)), ("edited", after.as_ref())];
            for (folder, state) in states {
                let Some(state) = state else { continue };
                let folder = root.join(folder).join("cut");
                std::fs::create_dir_all(&folder).unwrap();
                let saved = match session.encode(state, SaveTarget::NewFile) {
                    Ok(saved) => saved,
                    Err(error) => {
                        println!("NOT SAVED {file} {gone} {error:?}");
                        continue;
                    }
                };
                let name = format!("{file}-{prefix}{label}.{kind}");
                std::fs::write(folder.join(name), saved).unwrap();
            }
        }
    }
}
