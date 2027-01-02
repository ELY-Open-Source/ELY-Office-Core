//! Cells whose paragraphs, tables and pictures are objects of their own.
use std::collections::BTreeMap;

use super::*;
use eoc_doc::{OverflowCause, Pagination, UnfinishedCause};
use eoc_model::{
    Affinity, CellAddress, EditTarget, FloatingTable, Note, NoteNumbering, NoteRestart, RowLayout,
    Snapshot,
};

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn text(value: &str) -> Object {
    Object::Paragraph(value.into())
}

fn grid(rows: u32, widths: &[u32], values: &[&str]) -> Result<Table> {
    let columns = widths.len() as u32;
    let mut table = Table::new(rows, columns)?;
    for (n, value) in (0..).zip(values) {
        let cell = Cell {
            text: (*value).into(),
            ..Cell::default()
        };
        table.set(n / columns, n % columns, cell)?;
    }
    table.set_document_layout(TableLayout {
        fixed: true,
        widths: widths.to_vec(),
        ..TableLayout::default()
    })?;
    Ok(table)
}

fn flow(model: &mut Model, id: ObjectId, flow: ParagraphFlow) -> Result<()> {
    let properties = ParagraphProperties {
        flow,
        ..ParagraphProperties::default()
    };
    Ok(model.set_paragraph_properties(id, properties)?)
}

fn printed_pages(model: Model) -> Result<(Snapshot, Vec<OutputPage>)> {
    let snapshot = Document::new(model)?.snapshot()?;
    let pages = paginate(&snapshot, &mut fonts(), &options())?;
    Ok((snapshot, pages))
}

/// Left edge, top and text of every line that shows something.
fn places(pages: &[OutputPage]) -> Vec<(u32, i64, i64, String)> {
    let mut found = Vec::new();
    for page in pages {
        for line in &page.lines {
            let value = line.text[line.line.bytes.clone()].trim_end_matches('\n');
            if !value.is_empty() {
                let top = line.baseline - line.line.ascent;
                found.push((page.physical, line.x, top, value.to_owned()));
            }
        }
    }
    found
}

#[test]
fn blocks_made_from_plain_cells_print_where_the_plain_cells_did() -> Result<()> {
    let inner = grid(1, &[400], &["C\nD"])?;
    let mut table = grid(3, &[900, 1100], &["H", "I", "A\nB", "1\n2\n3\n4", "E", "F"])?;
    let mut layout = table.document_layout().unwrap().clone();
    layout.header_rows = 1;
    layout.margins = [Some(40), Some(60), Some(20), Some(80)];
    layout.cells.insert(
        (1, 0),
        CellLayout {
            nested: vec![(1, inner)],
            horizontal: Some(Alignment::End),
            fill: Some([1, 2, 3]),
            ..CellLayout::default()
        },
    );
    table.set_document_layout(layout)?;
    for fixed in [true, false] {
        let mut layout = table.document_layout().unwrap().clone();
        layout.fixed = fixed;
        let mut table = table.clone();
        table.set_document_layout(layout)?;
        let build = |adopt: bool| -> Result<_> {
            let mut model = Model::default();
            let id = model.insert(Object::Table(table.clone()))?;
            paragraph(&mut model, "X", section(4, 2000))?;
            if adopt {
                model.adopt_cells(id)?;
            }
            printed_pages(model)
        };
        let (_, plain) = build(false)?;
        let (snapshot, blocks) = build(true)?;
        assert!(plain.len() > 1);
        assert_eq!(places(&blocks), places(&plain));
        for (a, b) in blocks.iter().zip(&plain) {
            assert_eq!(a.rects, b.rects);
            let bounds = |page: &OutputPage| -> Vec<_> {
                page.fragments
                    .iter()
                    .map(|f| (f.bounds, f.repeated))
                    .collect()
            };
            assert_eq!(bounds(a), bounds(b));
        }
        let model = snapshot.model();
        for line in blocks.iter().flat_map(|page| &page.lines) {
            assert!(line.path.is_empty());
            if line.repeated {
                assert_eq!(line.cell, None);
            } else {
                assert_eq!(line.cell, model.cell_of(line.object));
            }
        }
    }
    Ok(())
}

#[test]
fn cell_paragraphs_keep_their_own_indents_spacing_and_alignment() -> Result<()> {
    let mut model = Model::default();
    let id = model.insert(Object::Table(grid(1, &[2000], &[])?))?;
    let cell = at(id, 0, 0);
    let first = model.insert_in_cell(cell, 0, text("A"))?;
    let second = model.insert_in_cell(cell, 1, text("B"))?;
    let third = model.insert_in_cell(cell, 2, text("C\nD"))?;
    let space = |before, after| ParagraphFlow {
        before: Some(before),
        after: Some(after),
        ..ParagraphFlow::default()
    };
    flow(&mut model, first, space(100, 200))?;
    flow(&mut model, second, space(50, 60))?;
    flow(
        &mut model,
        third,
        ParagraphFlow {
            start: Some(300),
            first_line: Some(-100),
            ..ParagraphFlow::default()
        },
    )?;
    let end = ParagraphFormat {
        alignment: Some(Alignment::End),
        ..ParagraphFormat::default()
    };
    model.set_paragraph_format(second, end)?;
    model.set_word_settings(WordSettings::default())?;
    paragraph(&mut model, "X", section(12, 2000))?;
    let margins = TableLayout {
        fixed: true,
        widths: vec![2000],
        margins: [Some(0); 4],
        ..TableLayout::default()
    };
    let Object::Table(mut table) = model.object(id)?.clone() else {
        panic!("not a table");
    };
    let cells = table.document_layout().unwrap().cells.clone();
    table.set_document_layout(TableLayout { cells, ..margins })?;
    model.replace(id, Object::Table(table))?;
    let (_, pages) = printed_pages(model)?;
    let lines = places(&pages);
    let twips = |n: i64| n * EMU_PER_TWIP;
    let left: Vec<_> = lines.iter().map(|line| line.1 - MARGIN).collect();
    let top: Vec<_> = lines.iter().map(|line| line.2 - MARGIN).collect();
    assert_eq!(top[0], twips(100));
    // Word takes the larger of the two spaces between paragraphs.
    assert_eq!(top[1] - top[0], ROW + twips(200));
    assert_eq!(top[2] - top[1], ROW + twips(60));
    assert_eq!(top[3] - top[2], ROW);
    assert_eq!(top[4] - top[3], ROW);
    assert_eq!([left[0], left[2], left[3]], [0, twips(200), twips(300)]);
    let b = &pages[0].lines[1];
    assert_eq!(b.x + b.line.advance, MARGIN + twips(2000));
    Ok(())
}

#[test]
fn space_after_the_last_paragraph_makes_the_row_taller() -> Result<()> {
    let mut model = Model::default();
    let id = model.insert(Object::Table(grid(1, &[2000], &["A"])?))?;
    model.adopt_cells(id)?;
    let block = model.story(at(id, 0, 0))?[0];
    let after = ParagraphFlow {
        after: Some(200),
        ..ParagraphFlow::default()
    };
    flow(&mut model, block, after)?;
    paragraph(&mut model, "X", section(4, 2000))?;
    let (_, pages) = printed_pages(model)?;
    let lines = places(&pages);
    assert_eq!(lines[1].2 - lines[0].2, ROW + 200 * EMU_PER_TWIP);
    Ok(())
}

#[test]
fn numbers_run_through_cells_and_the_body_and_hang_inside_the_cell() -> Result<()> {
    let mut model = Model::default();
    let id = model.insert(Object::Table(grid(1, &[1500, 2500], &[])?))?;
    let paper = paragraph(&mut model, "A", section(6, 4000))?;
    model.move_to(paper, 0)?;
    let inside = [
        model.insert_in_cell(at(id, 0, 1), 0, text("B"))?,
        model.insert_in_cell(at(id, 0, 1), 1, text("C"))?,
    ];
    model.insert_in_cell(at(id, 0, 0), 0, text("x"))?;
    let last = model.insert(text("D"))?;
    for block in [paper, inside[0], inside[1], last] {
        let mut properties = model.paragraph_properties(block)?.clone();
        let mut numbers = numbering();
        let mut level = numbers.levels[0].clone();
        level.start = 1;
        level.alignment = None;
        level.tab = None;
        level.format = Format::default();
        numbers.levels = vec![level].into();
        properties.flow.numbering = Some(numbers);
        model.set_paragraph_properties(block, properties)?;
    }
    let (snapshot, pages) = printed_pages(model)?;
    let label = |block: ObjectId| {
        let line = pages[0].lines.iter().find(|l| l.object == block).unwrap();
        (line.text.to_string(), line.x, line.source.clone())
    };
    let found = [paper, inside[0], inside[1], last].map(|block| label(block).0);
    assert_eq!(found, ["1\tA", "2\tB", "3\tC", "4\tD"]);
    let (_, x, source) = label(inside[0]);
    assert_eq!(x, MARGIN + (1500 + 1000 - 500) * EMU_PER_TWIP);
    assert_eq!(source, None);
    assert_eq!(snapshot.model().cell_of(inside[0]), Some(at(id, 0, 1)));
    Ok(())
}

#[test]
fn a_row_breaks_between_lines_of_any_block_and_its_header_has_no_positions() -> Result<()> {
    let mut model = Model::default();
    let mut table = grid(2, &[2000], &["H"])?;
    let mut layout = table.document_layout().unwrap().clone();
    layout.header_rows = 1;
    table.set_document_layout(layout)?;
    let id = model.insert(Object::Table(table))?;
    model.adopt_cells(id)?;
    let cell = at(id, 1, 0);
    let blank = model.story(cell)?[0];
    model.replace(blank, text("1\n2"))?;
    let inner = model.insert_in_cell(cell, 1, Object::Table(grid(1, &[900], &["3\n4"])?))?;
    model.adopt_cells(inner)?;
    let tail = model.insert_in_cell(cell, 2, text("5"))?;
    paragraph(&mut model, "X", section(3, 2000))?;
    let (snapshot, pages) = printed_pages(model)?;
    let shown: Vec<String> = pages
        .iter()
        .map(|page| {
            places(std::slice::from_ref(page))
                .into_iter()
                .map(|p| p.3)
                .collect()
        })
        .collect();
    assert_eq!(shown, ["H12", "H34", "H5X"]);
    let mut cache = Pagination::default();
    cache.finish(&snapshot, &mut fonts(), &options())?;
    for page in &pages[1..] {
        let header = &page.lines[0];
        assert!(header.repeated);
        let top = header.baseline - header.line.ascent;
        assert_eq!(cache.hit(&snapshot, page.physical, header.x, top)?, None);
    }
    let line = pages[2].lines.iter().find(|l| l.object == tail).unwrap();
    let top = line.baseline - line.line.ascent;
    let hit = cache.hit(&snapshot, 3, line.x, top)?.unwrap();
    assert_eq!((hit.target, hit.byte), (EditTarget::Object(tail), 0));
    let anchor = snapshot.anchor_utf8(hit.target, 1, Affinity::Before)?;
    let found = cache.locate(&snapshot, &anchor)?.unwrap();
    assert_eq!((found.page, found.x), (3, line.x + line.line.advance));
    let nested = pages[1]
        .fragments
        .iter()
        .find(|f| f.address == at(inner, 0, 0));
    assert!(nested.is_some_and(|f| f.complete && f.path.is_empty()));
    Ok(())
}

#[test]
fn pictures_and_equations_in_cells_are_drawn_and_what_is_unfinished_is_named() -> Result<()> {
    let build = |extra: Option<Object>, floating: bool| -> Result<_> {
        let mut model = Model::default();
        let id = model.insert(Object::Table(grid(1, &[2000], &["AB"])?))?;
        model.adopt_cells(id)?;
        let cell = at(id, 0, 0);
        let owner = model.story(cell)?[0];
        let inline = model.insert_in_cell(cell, 1, Object::Drawing(picture()))?;
        model.set_picture_anchor(inline, owner, 1)?;
        if floating {
            let layout = PictureLayout {
                wrap: WrapMode::Square,
                ..PictureLayout::default()
            };
            model.set_picture_layout(inline, layout)?;
        }
        let alone = model.insert_in_cell(cell, 2, Object::Drawing(picture()))?;
        let extra = extra
            .map(|object| model.insert_in_cell(cell, 3, object))
            .transpose()?;
        paragraph(&mut model, "X", section(8, 2000))?;
        let snapshot = Document::new(model)?.snapshot()?;
        let pages = paginate(&snapshot, &mut fonts(), &options());
        Ok((pages, inline, alone, extra))
    };
    let (pages, inline, alone, _) = build(None, false)?;
    let pages = pages?;
    let images = &pages[0].images;
    let objects: Vec<_> = images.iter().map(|image| image.object).collect();
    assert_eq!(objects, [inline, alone]);
    assert!(images[0].x > MARGIN && images[1].x == MARGIN);
    assert!(images[1].y >= images[0].y + images[0].height);
    let x = places(&pages).into_iter().find(|p| p.3 == "X").unwrap();
    assert!(x.2 >= images[1].y + images[1].height);

    let named = |pages: &[OutputPage]| -> Vec<_> {
        let all = pages.iter().flat_map(|page| &page.unfinished);
        all.map(|u| (u.object, u.cause)).collect()
    };
    assert!(named(&pages).is_empty());
    // Text does not flow around a picture in a cell yet, but the picture and all text are there.
    let (pages, floating, alone, _) = build(None, true)?;
    let pages = pages?;
    assert_eq!(named(&pages), [(floating, UnfinishedCause::NoWrapInCell)]);
    let objects: Vec<_> = pages[0].images.iter().map(|image| image.object).collect();
    assert_eq!(objects, [floating, alone]);
    let shown: String = places(&pages).into_iter().map(|p| p.3).collect();
    assert_eq!(shown, "ABX");
    let (pages, .., extra) = build(Some(Object::Equation(fraction())), false)?;
    let pages = pages?;
    assert!(named(&pages).is_empty());
    assert_eq!(pages[0].equations[0].object, extra.unwrap());
    let x = places(&pages).into_iter().find(|p| p.3 == "X").unwrap();
    assert!(x.2 >= pages[0].equations[0].baseline);
    let shape = Drawing {
        shape: Shape::Ellipse,
        ..picture()
    };
    let (pages, .., extra) = build(Some(Object::Drawing(shape)), false)?;
    let pages = pages?;
    assert_eq!(named(&pages), [(extra.unwrap(), UnfinishedCause::Undrawn)]);
    assert!(!pages[0].rects.is_empty());
    Ok(())
}

#[test]
fn a_fixed_row_names_the_hidden_bytes_of_each_paragraph() -> Result<()> {
    let mut model = Model::default();
    let mut table = grid(1, &[2000], &["A\nBC\nD"])?;
    let mut layout = table.document_layout().unwrap().clone();
    layout.rows.insert(
        0,
        RowLayout {
            height: Some(ROW_TWIPS),
            exact: true,
            ..RowLayout::default()
        },
    );
    table.set_document_layout(layout)?;
    let id = model.insert(Object::Table(table))?;
    model.adopt_cells(id)?;
    let story = model.story(at(id, 0, 0))?.to_vec();
    paragraph(&mut model, "X", section(4, 2000))?;
    let (_, pages) = printed_pages(model)?;
    let hidden: Vec<_> = pages[0]
        .overflow
        .iter()
        .map(|o| (o.object, o.bytes.clone(), o.cell, o.cause))
        .collect();
    let row = |object, bytes| (object, bytes, Some(at(id, 0, 0)), OverflowCause::FixedRow);
    assert_eq!(hidden, [row(story[1], 0..2), row(story[2], 0..1)]);
    Ok(())
}

#[test]
fn editing_a_cell_paragraph_reflows_like_a_full_layout() -> Result<()> {
    let mut model = Model::default();
    let id = model.insert(Object::Table(grid(
        3,
        &[1000, 1000],
        &["A", "1", "B", "2\n3", "C", "4"],
    )?))?;
    model.adopt_cells(id)?;
    let inner = model.insert_in_cell(at(id, 1, 0), 0, Object::Table(grid(1, &[500], &["N"])?))?;
    model.adopt_cells(inner)?;
    paragraph(&mut model, "X", section(3, 2000))?;
    for value in ["Y", "Z", "W", "V"] {
        model.insert(text(value))?;
    }
    let deep = model.story(at(inner, 0, 0))?[0];
    let doc = Document::new(model)?;
    let mut cache = Pagination::default();
    let mut current = doc.snapshot()?;
    cache.finish(&current, &mut fonts(), &options())?;
    for edit in ["N\nO", "N", "N\nO\nP\nQ"] {
        let version = current.version();
        current = doc.edit(version, |tx| tx.replace(deep, text(edit)))?;
        cache.finish(&current, &mut fonts(), &options())?;
        let full = paginate(&current, &mut fonts(), &options())?;
        assert_eq!(cache.progress().total, Some(full.len() as u32));
        for page in &full {
            assert_eq!(cache.page(&current, page.physical)?, page, "{edit}");
        }
    }
    Ok(())
}

#[test]
fn a_picture_in_a_repeated_header_is_marked_as_a_copy() -> Result<()> {
    let mut model = Model::default();
    let mut table = grid(3, &[2000], &["H", "1", "2"])?;
    let mut layout = table.document_layout().unwrap().clone();
    layout.header_rows = 1;
    table.set_document_layout(layout)?;
    let id = model.insert(Object::Table(table))?;
    model.adopt_cells(id)?;
    let cell = at(id, 0, 0);
    let owner = model.story(cell)?[0];
    let image = model.insert_in_cell(cell, 1, Object::Drawing(picture()))?;
    model.set_picture_anchor(image, owner, 1)?;
    paragraph(&mut model, "X", section(3, 2000))?;
    let (_, pages) = printed_pages(model)?;
    let found: Vec<_> = pages
        .iter()
        .flat_map(|page| &page.images)
        .map(|i| (i.object, i.repeated))
        .collect();
    assert_eq!(found, [(image, false), (image, true)]);
    Ok(())
}

fn cite(model: &mut Model, id: ObjectId, body: &str) -> Result<()> {
    let mut properties = model.paragraph_properties(id)?.clone();
    properties.references.push(TextReference {
        bytes: 1..1,
        kind: ReferenceKind::Footnote(Note {
            citation: None,
            body: body.into(),
            format: Default::default(),
        }),
    });
    Ok(model.set_paragraph_properties(id, properties)?)
}

/// The page of each numbered reference and the page where its note starts.
fn note_pages(pages: &[OutputPage], owners: &[ObjectId]) -> Vec<(u32, u32)> {
    let find = |test: &dyn Fn(&eoc_doc::PrintedLine) -> bool| {
        let mut found = pages
            .iter()
            .filter(|page| page.lines.iter().any(test))
            .map(|page| page.physical);
        found.next().unwrap()
    };
    (1..)
        .zip(owners)
        .map(|(number, &owner)| {
            let label = number.to_string();
            let start = format!("{label} N{label}");
            let reference =
                find(&|line| line.object == owner && line.text[line.line.bytes.clone()] == label);
            let note = find(&|line| line.text.starts_with(&start));
            (reference, note)
        })
        .collect()
}

#[test]
fn notes_of_cells_are_numbered_in_reading_order_and_start_beside_their_reference() -> Result<()> {
    for (rows, paper, header) in [(2, 9, 0), (6, 5, 0), (6, 5, 1), (7, 4, 0), (5, 3, 1)] {
        let mut model = Model::default();
        let values = vec!["A\nB"; rows as usize * 2];
        let mut table = grid(rows, &[1000, 1000], &values)?;
        let mut layout = table.document_layout().unwrap().clone();
        layout.header_rows = header;
        table.set_document_layout(layout)?;
        let id = model.insert(Object::Table(table))?;
        model.adopt_cells(id)?;
        let tail = paragraph(&mut model, "XY", section(paper, 2000))?;
        let mut owners = Vec::new();
        for row in header..rows {
            for column in 0..2 {
                if (row + column) % 2 == 0 {
                    owners.push(model.story(at(id, row, column))?[column as usize]);
                }
            }
        }
        owners.push(tail);
        for (number, &owner) in (1..).zip(&owners) {
            cite(&mut model, owner, &format!("N{number}"))?;
        }
        let (snapshot, pages) = printed_pages(model)?;
        // Two repeated lines and the one with the reference fill three. Word 16.0.20625 then gives
        // the note the next page for itself.
        let full = header > 0 && paper == 3;
        for (number, (reference, note)) in (1..).zip(note_pages(&pages, &owners)) {
            let later = u32::from(full && number < owners.len());
            assert_eq!(
                reference + later,
                note,
                "note {number} of {rows} rows on {paper} lines"
            );
        }
        let mut cache = Pagination::default();
        cache.through(&snapshot, &mut fonts(), &options(), 1)?;
        assert_eq!(cache.finish(&snapshot, &mut fonts(), &options())?, pages);
    }
    Ok(())
}

/// Lines of a page from top to bottom, with the cells of a row beside each other.
fn page_lines(page: &OutputPage) -> String {
    let mut lines = BTreeMap::<i64, Vec<(i64, &str)>>::new();
    for line in page.lines.iter() {
        let shown = &line.text[line.line.bytes.clone()];
        lines
            .entry(line.baseline)
            .or_default()
            .push((line.x, shown));
    }
    let lines = lines.into_values().map(|mut line| {
        line.sort_unstable();
        line.into_iter().map(|(_, text)| text).collect::<String>()
    });
    lines.collect::<Vec<_>>().join("|")
}

#[test]
fn notes_of_cells_divide_rows_like_in_word() -> Result<()> {
    // Word 16.0.20625 put the same lines on the same pages.
    for (rows, paper, header, expected) in [
        (2, 9, 0, &["A1A|BB|AA|BB2|X|1 N1|2 N2"][..]),
        (
            6,
            5,
            0,
            &[
                "A1A|BB|AA|B|1 N1",
                "B2|A3A|BB|2 N2|3 N3",
                "AA|BB4|A5A|4 N4|5 N5",
                "BB|AA|BB6|X|6 N6",
            ],
        ),
        (
            6,
            5,
            1,
            &[
                "AA|BB|AA|BB1|1 N1",
                "AA|BB|A2A|BB|2 N2",
                "AA|BB|AA|BB3|3 N3",
                "AA|BB|A4A|BB|4 N4",
                "AA|BB|AA|BB5|5 N5",
                "X",
            ],
        ),
        (
            7,
            4,
            0,
            &[
                "A1A|BB|AA|1 N1",
                "BB2|A3A|2 N2|3 N3",
                "BB|AA|BB4|4 N4",
                "A5A|BB|AA|5 N5",
                "BB6|A7A|6 N6|7 N7",
                "BB|X",
            ],
        ),
        (
            5,
            3,
            1,
            &[
                "AA|BB|AA",
                "AA|BB|BB1",
                "1 N1",
                "AA|BB|A2A",
                "2 N2",
                "AA|BB|BB",
                "AA|BB|AA",
                "AA|BB|BB3",
                "3 N3",
                "AA|BB|A4A",
                "4 N4",
                "AA|BB|BB",
                "X",
            ],
        ),
    ] {
        let mut model = Model::default();
        let values = vec!["A\nB"; rows as usize * 2];
        let mut table = grid(rows, &[1000, 1000], &values)?;
        let mut layout = table.document_layout().unwrap().clone();
        layout.header_rows = header;
        table.set_document_layout(layout)?;
        let id = model.insert(Object::Table(table))?;
        model.adopt_cells(id)?;
        // The files had room for the line above the notes as well.
        let mut sheet = section(paper, 2000);
        sheet.page.height += 60;
        paragraph(&mut model, "X", sheet)?;
        let mut number = 0;
        for (row, column) in (header..rows).flat_map(|row| [(row, 0), (row, 1)]) {
            if (row + column) % 2 == 0 {
                number += 1;
                let owner = model.story(at(id, row, column))?[column as usize];
                cite(&mut model, owner, &format!("N{number}"))?;
            }
        }
        let (_, pages) = printed_pages(model)?;
        let found: Vec<_> = pages.iter().map(page_lines).collect();
        assert_eq!(found, expected, "{rows} rows on {paper} lines");
    }
    Ok(())
}

#[test]
fn notes_larger_than_the_page_go_on_and_page_numbering_is_named_as_unfinished() -> Result<()> {
    let build = |restart: Option<NoteRestart>, keep: bool| -> Result<_> {
        let mut model = Model::default();
        let mut table = grid(1, &[1000, 1000], &["A", "B"])?;
        let mut layout = table.document_layout().unwrap().clone();
        let row = RowLayout {
            keep_together: keep,
            ..RowLayout::default()
        };
        layout.rows.insert(0, row);
        table.set_document_layout(layout)?;
        let id = model.insert(Object::Table(table))?;
        model.adopt_cells(id)?;
        let owners = [0, 1].map(|column| model.story(at(id, 0, column)).unwrap()[0]);
        cite(&mut model, owners[0], "N1\n1\n2\n3\n4")?;
        cite(&mut model, owners[1], "N2\n5\n6")?;
        let mut paper = section(4, 2000);
        paper.notes.footnotes = NoteNumbering {
            restart,
            ..NoteNumbering::default()
        };
        paragraph(&mut model, "X", paper)?;
        let snapshot = Document::new(model)?.snapshot()?;
        Ok((paginate(&snapshot, &mut fonts(), &options()), owners))
    };
    for keep in [false, true] {
        let (pages, owners) = build(None, keep)?;
        let pages = pages?;
        assert!(pages.len() > 1 && pages.len() < 6);
        let found = note_pages(&pages, &owners);
        assert!(
            found
                .iter()
                .all(|(reference, note)| *reference == 1 && note >= reference)
        );
        let printed: String = pages
            .iter()
            .flat_map(|page| &page.lines)
            .map(|line| &line.text[line.line.bytes.clone()])
            .collect();
        for line in ["1", "2", "3", "4", "5", "6"] {
            assert!(printed.contains(line), "{line} in {printed}");
        }
    }
    let (pages, owners) = build(Some(NoteRestart::EachPage), false)?;
    let pages = pages?;
    let all = pages.iter().flat_map(|page| &page.unfinished);
    let named: Vec<_> = all.map(|u| (u.object, u.cause)).collect();
    let cause = UnfinishedCause::NoteNumbers;
    assert_eq!(named, owners.map(|owner| (owner, cause)));
    Ok(())
}

#[test]
fn a_picture_wider_than_its_cell_is_drawn_and_named() -> Result<()> {
    let mut model = Model::default();
    let id = model.insert(Object::Table(grid(1, &[200, 1800], &["A", "B"])?))?;
    model.adopt_cells(id)?;
    let wide = model.insert_in_cell(at(id, 0, 0), 1, Object::Drawing(picture()))?;
    paragraph(&mut model, "X", section(8, 2000))?;
    let (_, pages) = printed_pages(model)?;
    let page = &pages[0];
    assert_eq!(page.images[0].object, wide);
    assert_eq!(page.images[0].width, ROW);
    let named: Vec<_> = page
        .unfinished
        .iter()
        .map(|u| (u.object, u.cause))
        .collect();
    assert_eq!(named, [(wide, UnfinishedCause::WiderThanCell)]);
    Ok(())
}

#[test]
fn contextual_spacing_above_a_table_looks_into_its_first_cell() -> Result<()> {
    let mut tops = Vec::new();
    for same in [true, false] {
        let mut model = Model::default();
        model.set_word_settings(WordSettings::default())?;
        let above = paragraph(&mut model, "A", section(8, 2000))?;
        let id = model.insert(Object::Table(grid(1, &[900], &["B"])?))?;
        model.adopt_cells(id)?;
        let [style, other] = [
            model.insert_style(Style::default())?,
            model.insert_style(Style::default())?,
        ];
        model.set_style(above, Some(style))?;
        let inside = model.story(at(id, 0, 0))?[0];
        model.set_style(inside, Some(if same { style } else { other }))?;
        let spaced = ParagraphFlow {
            after: Some(200),
            contextual_spacing: Some(true),
            ..ParagraphFlow::default()
        };
        properties(&mut model, above, spaced)?;
        let (_, pages) = printed_pages(model)?;
        let found = places(&pages);
        tops.push(found[1].2 - found[0].2);
    }
    assert_eq!(tops, [ROW, ROW + 200 * EMU_PER_TWIP]);
    Ok(())
}

#[test]
fn spacing_at_the_edges_of_a_cell_follows_word() -> Result<()> {
    // Each paragraph has the space before and after, whether spacing is contextual and whether it
    // has another style. Word 16.0.20625 gave these row heights with lines of 400 twips.
    type Spaced = (u32, u32, bool, bool);
    const PLAIN: Spaced = (0, 0, false, false);
    const OTHER: Spaced = (0, 0, false, true);
    const SAME: Spaced = (300, 300, true, false);
    type Case = (&'static str, Option<bool>, [&'static [Spaced]; 2], i64);
    let cases: [Case; 9] = [
        ("top", None, [&[(300, 0, false, false)], &[PLAIN]], 700),
        (
            "between",
            None,
            [
                &[
                    (0, 300, false, false),
                    (200, 0, false, false),
                    (400, 100, false, false),
                ],
                &[PLAIN],
            ],
            2000,
        ),
        ("end same", None, [&[SAME], &[PLAIN]], 700),
        ("end other", None, [&[SAME], &[OTHER]], 1000),
        ("last same", None, [&[PLAIN], &[SAME]], 400),
        ("last other", None, [&[OTHER], &[SAME]], 700),
        ("start same", Some(false), [&[SAME], &[OTHER]], 700),
        ("start other", Some(true), [&[SAME], &[OTHER]], 1000),
        ("second same", Some(true), [&[PLAIN], &[SAME]], 400),
    ];
    for (name, above, cells, height) in cases {
        let mut model = Model::default();
        model.set_word_settings(WordSettings::default())?;
        let style = model.insert_style(Style::default())?;
        let first = paragraph(&mut model, "X", section(20, 2000))?;
        if above == Some(true) {
            model.set_style(first, Some(style))?;
        }
        let texts = cells.map(|cell| vec!["A"; cell.len()].join("\n"));
        let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
        let table = model.insert(Object::Table(grid(1, &[1000, 1000], &texts)?))?;
        model.adopt_cells(table)?;
        if above.is_none() {
            // Without a paragraph above, the table stands at the top of the page.
            model.insert(text("end"))?;
            model.move_to(table, 0)?;
        }
        for (column, cell) in (0..).zip(cells) {
            let story = model.story(at(table, 0, column))?.to_vec();
            for (&id, &(before, after, contextual, other)) in story.iter().zip(cell) {
                let flow = ParagraphFlow {
                    before: Some(before),
                    after: Some(after),
                    contextual_spacing: Some(contextual),
                    line: Some(LineSpacing::Exact(400)),
                    ..ParagraphFlow::default()
                };
                let properties = ParagraphProperties {
                    flow,
                    ..ParagraphProperties::default()
                };
                model.set_paragraph_properties(id, properties)?;
                model.set_style(id, other.then_some(style))?;
            }
        }
        let (_, pages) = printed_pages(model)?;
        let found = pages[0].fragments.iter().next().unwrap().bounds;
        let found = (found.bottom - found.top) / eoc_model::EMU_PER_TWIP;
        assert_eq!(found, height, "{name}");
    }
    Ok(())
}

/// Tables that were not drawn, each with the page of its box.
type Named = Vec<(u32, ObjectId)>;

/// The named tables, and the whole document laid out page by page as at once.
fn undrawn(model: Model) -> Result<(Vec<OutputPage>, Named)> {
    let snapshot = Document::new(model)?.snapshot()?;
    let pages = paginate(&snapshot, &mut fonts(), &options())?;
    let (mut cache, mut faces) = (Pagination::default(), fonts());
    cache.through(&snapshot, &mut faces, &options(), 1)?;
    let steps = cache.finish(&snapshot, &mut faces, &options())?;
    assert!(steps.iter().eq(&pages));
    let mut named = Vec::new();
    for page in &pages {
        for item in &page.overflow {
            assert_eq!(item.cause, OverflowCause::UndrawnTable);
            let boxed = page.unfinished.iter().find(|u| u.object == item.object);
            let boxed = boxed.ok_or(PaginationError::InvalidGeometry)?;
            assert_eq!(boxed.cause, UnfinishedCause::Undrawn);
            let top = boxed.bounds.top;
            assert!(
                page.rects
                    .iter()
                    .any(|r| r.y == top && r.x == boxed.bounds.left)
            );
            named.push((page.physical, item.object));
        }
    }
    Ok((pages, named))
}

#[test]
fn a_table_that_cannot_be_drawn_leaves_a_named_box_and_the_document_goes_on() -> Result<()> {
    let mut model = Model::default();
    paragraph(&mut model, "A", section(6, 2000))?;
    let id = model.insert(Object::Table(grid(2, &[900], &["B", "C"])?))?;
    model.adopt_cells(id)?;
    let mut inner = grid(1, &[400], &["D"])?;
    inner.set_document_layout(TableLayout {
        floating: Some(FloatingTable::default()),
        ..TableLayout::default()
    })?;
    model.insert_in_cell(at(id, 1, 0), 0, Object::Table(inner))?;
    model.insert(text("E"))?;
    let (pages, named) = undrawn(model)?;
    assert_eq!(named, [(1, id)]);
    let found = places(&pages);
    let shown: Vec<_> = found.iter().map(|place| place.3.as_str()).collect();
    assert_eq!(shown, ["A", "E"]);
    assert!(found[1].2 >= pages[0].unfinished[0].bounds.bottom);
    Ok(())
}

#[test]
fn a_table_that_fails_on_a_later_page_keeps_the_rows_above() -> Result<()> {
    let mut model = Model::default();
    let mut table = grid(2, &[900], &["A", "B"])?;
    let mut layout = table.document_layout().cloned().unwrap_or_default();
    layout.cells.entry((1, 0)).or_default().line = Some(LineSpacing::Exact(ROW_TWIPS * 9));
    table.set_document_layout(layout)?;
    let id = model.insert(Object::Table(table))?;
    paragraph(&mut model, "C", section(4, 2000))?;
    let (pages, named) = undrawn(model)?;
    assert_eq!(named, [(2, id)]);
    let found = places(&pages);
    let shown: Vec<_> = found.iter().map(|p| (p.0, p.3.as_str())).collect();
    assert_eq!(shown, [(1, "A"), (2, "C")]);
    Ok(())
}

/// Measured in Word 16.0.20625 in compatibility modes 12 and 15.
#[test]
fn the_empty_paragraph_between_a_nested_table_and_the_end_of_its_cell_has_no_height() -> Result<()>
{
    let next = |word: bool, rest: &[&str]| -> Result<i64> {
        let mut model = Model::default();
        if word {
            model.set_word_settings(WordSettings {
                compatibility_mode: Some(15),
                ..WordSettings::default()
            })?;
        }
        let id = model.insert(Object::Table(grid(2, &[2000], &[])?))?;
        for (index, value) in (0..).zip(rest) {
            let block = model.insert_in_cell(at(id, 0, 0), index, text(value))?;
            let exact = ParagraphFlow {
                line: Some(LineSpacing::Exact(400)),
                before: Some(100),
                after: Some(200),
                ..ParagraphFlow::default()
            };
            flow(&mut model, block, exact)?;
        }
        let inner = model.insert_in_cell(at(id, 0, 0), 0, Object::Table(grid(1, &[900], &[])?))?;
        model.insert_in_cell(at(inner, 0, 0), 0, text("I"))?;
        model.insert_in_cell(at(id, 1, 0), 0, text("N"))?;
        paragraph(&mut model, "X", section(20, 2400))?;
        let (_, pages) = printed_pages(model)?;
        let line = places(&pages).into_iter().find(|line| line.3 == "N");
        Ok(line.unwrap().2 / EMU_PER_TWIP)
    };
    let one = next(true, &[""])?;
    assert_eq!(next(true, &["x"])? - one, 700);
    assert_eq!(next(true, &["", ""])? - one, 1400 - 100);
    assert_eq!(next(false, &[""])? - one, 700);
    Ok(())
}
