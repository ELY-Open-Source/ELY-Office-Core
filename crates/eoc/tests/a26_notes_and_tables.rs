//! Acceptance flow A26: footnotes around a continuous section, a moved picture and a long table.

use std::sync::Arc;
use std::time::{Duration, Instant};

use eoc::doc::{OutputPage, Pagination, PrintOptions, paginate};
use eoc::model::{
    Cell, CellAddress, Document, Drawing, EditTarget, Note, Object, ObjectId, Page,
    ParagraphProperties, Picture, PictureLayout, ReferenceKind, Section, SectionBreak, Shape,
    Snapshot, Table, TableLayout, TextReference, VerticalOrigin, WrapMode,
};
use eoc::text::{Fonts, TextStyle};
use eoc::{Conformance, FileError, FileFormat, SaveTarget, Session};

type Result<T = ()> = std::result::Result<T, FileError>;

const ROWS: u32 = 30;

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    fonts
        .add_embedded(
            include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf")
                .as_slice()
                .into(),
        )
        .unwrap();
    fonts
}

fn options() -> PrintOptions {
    PrintOptions {
        default_style: TextStyle {
            families: vec!["EOC-Latn".into()],
            ..TextStyle::default()
        },
        ..PrintOptions::default()
    }
}

fn note(body: &str) -> TextReference {
    TextReference {
        bytes: 1..1,
        kind: ReferenceKind::Footnote(Note {
            citation: None,
            body: body.into(),
            format: Default::default(),
        }),
    }
}

fn section(start: SectionBreak) -> Option<Box<Section>> {
    Some(Box::new(Section {
        start,
        page: Page {
            width: 7000,
            height: 7000,
            ..Page::default()
        },
        ..Section::default()
    }))
}

fn cell(text: &str) -> Cell {
    Cell {
        text: text.into(),
        ..Cell::default()
    }
}

struct Report {
    before: ObjectId,
    after: ObjectId,
    picture: ObjectId,
    table: ObjectId,
}

/// Two paragraphs around a continuous section break, a floating picture and the table.
fn fill(doc: &Document) -> Result<(Snapshot, Report)> {
    let blank = doc.snapshot()?;
    let before = blank.model().order()[0];
    let mut made = None;
    let done = doc.edit(blank.version(), |tx| {
        tx.replace(before, Object::Paragraph("A first".into()))?;
        tx.set_paragraph_properties(
            before,
            ParagraphProperties {
                section: section(SectionBreak::NextPage),
                ..ParagraphProperties::default()
            },
        )?;
        let after = tx.insert(Object::Paragraph("B second".into()))?;
        tx.set_paragraph_properties(
            after,
            ParagraphProperties {
                section: section(SectionBreak::Continuous),
                ..ParagraphProperties::default()
            },
        )?;
        let mut dot = b"GIF89a\x01\0\x01\0\x80\0\0\x01\x02\x03\xff\xff\xff".to_vec();
        dot.extend(b",\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;");
        let bytes: Arc<[u8]> = dot.into();
        let picture = tx.insert(Object::Drawing(Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: 900_000,
            height_emu: 600_000,
            shape: Shape::Picture(Picture {
                data: eoc::render::picture_data(bytes).unwrap(),
                crop: Default::default(),
                alt_text: "1".into(),
            }),
        }))?;
        tx.set_picture_anchor(picture, after, 0)?;
        tx.set_picture_layout(
            picture,
            PictureLayout {
                wrap: WrapMode::Square,
                vertical: VerticalOrigin::Paragraph,
                ..PictureLayout::default()
            },
        )?;
        let mut table = Table::new(ROWS, 2).unwrap();
        for row in 0..ROWS {
            let left = if row == 0 { "Head" } else { "Group" };
            if !(2..20).contains(&row) {
                table.set(row, 0, cell(left)).unwrap();
            }
            table.set(row, 1, cell(&format!("R{row}"))).unwrap();
        }
        table.merge(1, 0, 19, 1).unwrap();
        table
            .set_document_layout(TableLayout {
                widths: vec![1800, 1800],
                header_rows: 1,
                ..TableLayout::default()
            })
            .unwrap();
        let table = tx.insert(Object::Table(table))?;
        made = Some(Report {
            before,
            after,
            picture,
            table,
        });
        Ok(())
    })?;
    Ok((done, made.unwrap()))
}

/// Page and text of every line. Two layouts with the same page count still differ here.
fn lines(pages: &[OutputPage]) -> Vec<(u32, String)> {
    pages
        .iter()
        .flat_map(|page| {
            page.lines.iter().map(|line| {
                let text = &line.text[line.line.bytes.clone()];
                (page.physical, text.trim_end().to_owned())
            })
        })
        .collect()
}

fn page_of(seen: &[(u32, String)], part: &str) -> u32 {
    let hits: Vec<_> = seen.iter().filter(|line| line.1.contains(part)).collect();
    assert_eq!(hits.len(), 1, "{part} {hits:?}");
    hits[0].0
}

/// The incremental pages equal a fresh layout, and every row is printed exactly once.
fn layout(cache: &mut Pagination, snapshot: &Snapshot) -> Vec<OutputPage> {
    let mut faces = fonts();
    let fresh = paginate(snapshot, &mut faces, &options()).unwrap();
    let kept = cache.finish(snapshot, &mut faces, &options()).unwrap();
    assert!(kept == fresh.as_slice());
    let seen = lines(&fresh);
    for row in 1..ROWS {
        let name = format!("R{row}");
        assert_eq!(
            seen.iter().filter(|line| line.1 == name).count(),
            1,
            "{row}"
        );
    }
    let rows = |page: u32| {
        seen.iter()
            .any(|line| line.0 == page && line.1.starts_with('R'))
    };
    for page in &fresh {
        let heads = seen
            .iter()
            .filter(|line| line.0 == page.physical && line.1 == "Head")
            .count();
        assert_eq!(heads, usize::from(rows(page.physical)), "{}", page.physical);
    }
    fresh
}

/// A click into the middle of a line lands in that object and inside the line's own text.
fn check_hits(cache: &Pagination, snapshot: &Snapshot, pages: &[OutputPage], id: ObjectId) {
    for page in pages {
        for line in page.lines.iter().filter(|line| line.object == id) {
            let Some(source) = line.source.clone().filter(|_| line.cell.is_none()) else {
                continue;
            };
            let middle = line.x + line.line.advance / 2;
            let hit = cache
                .hit(
                    snapshot,
                    page.physical,
                    middle,
                    line.baseline - line.line.ascent / 2,
                )
                .unwrap()
                .unwrap();
            assert_eq!(hit.target, EditTarget::Object(id));
            assert!(
                source.start <= hit.byte && hit.byte <= source.end,
                "{hit:?}"
            );
        }
    }
}

fn set_notes(
    doc: &Document,
    at: &Snapshot,
    id: ObjectId,
    notes: Vec<TextReference>,
) -> Result<Snapshot> {
    Ok(doc.edit(at.version(), |tx| {
        let mut props = tx.model().paragraph_properties(id)?.clone();
        props.references = notes;
        tx.set_paragraph_properties(id, props)
    })?)
}

#[test]
fn a26_notes_pictures_and_rows_stay_in_place_through_edits_undo_and_reopening() -> Result {
    let mut session = Session::default();
    let key = session.create(FileFormat::Docx(Conformance::Transitional))?;
    let doc = session.document(key)?;
    let (start, report) = fill(doc)?;
    let mut cache = Pagination::default();
    let base = layout(&mut cache, &start);
    assert!(base.len() > 2);
    let plain = lines(&base);
    assert_eq!(page_of(&plain, "A first"), page_of(&plain, "B second"));

    // A note on each side of the section break stands on the page of its reference.
    let one = set_notes(doc, &start, report.before, vec![note("note one")])?;
    let two = set_notes(doc, &one, report.after, vec![note("note two")])?;
    let noted = layout(&mut cache, &two);
    let seen = lines(&noted);
    assert_eq!(page_of(&seen, "note one"), page_of(&seen, "first"));
    assert_eq!(page_of(&seen, "note two"), page_of(&seen, "second"));
    check_hits(&cache, &two, &noted, report.after);
    // The notes take room from the table, so rows move although no row was edited.
    assert_ne!(
        plain
            .iter()
            .filter(|l| l.1.starts_with('R'))
            .collect::<Vec<_>>(),
        seen.iter()
            .filter(|l| l.1.starts_with('R'))
            .collect::<Vec<_>>()
    );
    let fewer = set_notes(doc, &two, report.before, Vec::new())?;
    let after = lines(&layout(&mut cache, &fewer));
    assert!(!after.iter().any(|line| line.1.contains("note one")));
    assert_eq!(page_of(&after, "note two"), page_of(&after, "second"));

    // Move the picture down, then lengthen one row of the merged group.
    let moved = doc.edit(fewer.version(), |tx| {
        let Object::Drawing(mut drawing) = tx.model().object(report.picture)?.clone() else {
            unreachable!()
        };
        drawing.top_emu = 500_000;
        tx.replace(report.picture, Object::Drawing(drawing))
    })?;
    let place = |pages: &[OutputPage]| {
        let all: Vec<_> = pages.iter().flat_map(|page| &page.images).collect();
        assert_eq!(all.len(), 1);
        format!("{:?}", all[0])
    };
    let shifted = layout(&mut cache, &moved);
    assert_ne!(place(&shifted), place(&noted));
    // Word 16.0.20625 ends the first two pages of this document with these rows, with our font in 12 points.
    let seen = lines(&shifted);
    for (page, row) in [(1, "R7"), (2, "R18")] {
        let last = seen.iter().rfind(|l| l.0 == page && l.1.starts_with('R'));
        assert_eq!(last.map(|l| l.1.as_str()), Some(row));
    }
    let tall = |tx: &mut eoc::model::Transaction<'_>, count: usize| {
        let Object::Table(mut table) = tx.model().object(report.table)?.clone() else {
            unreachable!()
        };
        let text: Vec<_> = (0..count).map(|n| format!("T{n}")).collect();
        table.set(25, 1, cell(&text.join("\n"))).unwrap();
        tx.replace(report.table, Object::Table(table))
    };
    let grown = doc.edit(moved.version(), |tx| tall(tx, 900))?;
    let began = Instant::now();
    let pages = paginate(&grown, &mut fonts(), &options()).unwrap();
    // A generous bound for an unoptimised build. It only catches a layout that does not end.
    assert!(began.elapsed() < Duration::from_secs(60));
    let long = lines(&pages);
    for n in 0..900 {
        let name = format!("T{n}");
        assert_eq!(long.iter().filter(|line| line.1 == name).count(), 1, "{n}");
    }
    assert!(pages.iter().all(|page| page.overflow.is_empty()));

    // The reopened file has the same pages, and undo returns to the first ones.
    let bytes = session.encode(&moved, SaveTarget::NewFile)?;
    let mut again = Session::default();
    let copy = again.open_bytes(&bytes)?;
    let saved = again.document(copy)?.snapshot()?;
    let reread = layout(&mut Pagination::default(), &saved);
    assert_eq!(lines(&reread), lines(&shifted));
    let mut back = grown;
    while back.content_id() != start.content_id() {
        back = doc.undo(back.version())?;
    }
    assert_eq!(lines(&layout(&mut cache, &back)), plain);
    let address = CellAddress {
        table: report.table,
        row: 25,
        column: 1,
    };
    assert_eq!(EditTarget::Cell(address).text(back.model())?, "R25");
    Ok(())
}
