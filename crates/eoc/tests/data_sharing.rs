#[path = "data_sharing/heap.rs"]
mod heap;

use std::time::Instant;

use eoc::Conformance::Transitional;
use eoc::FileFormat::Xlsx;
use eoc::doc::{Pagination, PrintOptions, paginate};
use eoc::model::{
    Cell, CellAddress, CellLayout, CellValue, Document, Drawing, EditTarget, HeaderFooter,
    HeaderRun, MediaKind, MediaSource, Model, Object, ObjectId, ParagraphProperties, Section,
    Shape, SlideMedia, Snapshot, Table, WORKSHEET_COLUMNS, WORKSHEET_ROWS,
};
use eoc::table::{
    calculation::{Calculator, Command},
    edit::set_value,
    eval::Context,
    workbook::table,
};
use eoc::text::{Fonts, Paragraph, TextStyle};
use eoc::{SaveTarget, Session};
use heap::{Usage, measure};

const FONT: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
const EDITS: usize = 101;
const CONTEXT: Context = Context {
    now: 45_613.5,
    seed: 7,
    cell_limit: 1 << 20,
};

fn show(name: &str, usage: Usage, nanos: u128) {
    println!(
        "measure={name} allocated={} blocks={} peak={} retained={} micros={}",
        usage.allocated,
        usage.blocks,
        usage.peak,
        usage.retained,
        nanos / 1000
    );
}

fn median(mut samples: Vec<(Usage, u128)>) -> (Usage, u128) {
    samples.sort_unstable_by_key(|s| s.1);
    let time = samples[samples.len() / 2].1;
    samples.sort_unstable_by_key(|s| s.0.allocated);
    (samples[samples.len() / 2].0, time)
}

fn sheet(rows: u32) -> Table {
    let mut sheet = Table::new(WORKSHEET_ROWS, WORKSHEET_COLUMNS).unwrap();
    for row in 0..rows {
        let mut set = |column, value| sheet.set_value(row, column, value).unwrap();
        set(0, CellValue::Number(f64::from(row) + 0.25));
        set(1, CellValue::Number(f64::from(row % 97)));
        set(2, CellValue::Text(format!("Customer {row:06}")));
        set(3, CellValue::Formula(format!("=A{0}*B{0}", row + 1)));
    }
    sheet
}

fn workbook(session: &mut Session<'_>, rows: u32) -> (eoc::model::DocumentId, ObjectId) {
    let id = session.create(Xlsx(Transitional)).unwrap();
    let doc = session.document(id).unwrap();
    let blank = doc.snapshot().unwrap();
    let first = blank.model().order()[0];
    doc.edit(blank.version(), |tx| {
        tx.replace(first, Object::Table(sheet(rows)))?;
        let total = CellAddress {
            table: first,
            row: 0,
            column: 5,
        };
        set_value(tx, total, CellValue::Formula("=SUM(D:D)".into()))
    })
    .unwrap();
    (id, first)
}

fn price(doc: &Document, table: ObjectId, row: u32, value: f64) -> Snapshot {
    let base = doc.snapshot().unwrap();
    let at = CellAddress {
        table,
        row,
        column: 1,
    };
    doc.edit(base.version(), |tx| {
        set_value(tx, at, CellValue::Number(value))
    })
    .unwrap()
}

#[test]
fn a_price_edit_copies_a_bounded_block_whatever_the_sheet_size() {
    let mut sizes = Vec::new();
    for rows in [2_000, 60_000] {
        let mut session = Session::default();
        let (id, first) = workbook(&mut session, rows);
        let doc = session.document(id).unwrap();
        let before = doc.snapshot().unwrap();
        let mut samples = Vec::new();
        for i in 0..EDITS {
            let row = (i as u32 * 7919) % rows;
            let start = Instant::now();
            let (_, usage) = measure(|| price(doc, first, row, 0.5 + i as f64));
            samples.push((usage, start.elapsed().as_nanos()));
        }
        let (usage, time) = median(samples);
        show(&format!("price_edit_{rows}"), usage, time);
        let old = table(before.model(), first).unwrap();
        assert_eq!(old.value(0, 1), CellValue::Number(0.));
        sizes.push(usage.allocated);
    }
    assert!(sizes[1] < 2 * sizes[0], "{sizes:?}");
    assert!(sizes[1] < 64 * 1024, "{sizes:?}");
}

#[test]
fn a_price_edit_keeps_every_other_expression_and_dependency() {
    let rows = 20_000;
    let mut session = Session::default();
    let (id, first) = workbook(&mut session, rows);
    let doc = session.document(id).unwrap();
    let mut calc = Calculator::default();
    // The heap counter sees only this thread.
    calc.parallelism = std::num::NonZeroUsize::new(1);
    let base = doc.snapshot().unwrap();
    let start = Instant::now();
    let (full, usage) = measure(|| {
        calc.calculate(doc, base.version(), Command::Full, CONTEXT)
            .unwrap()
    });
    show("calculate_full", usage, start.elapsed().as_nanos());
    assert_eq!(full.evaluated.len(), rows as usize + 1);
    drop(full);
    let mut samples = Vec::new();
    let mut edits = Vec::new();
    for i in 0..21 {
        let start = Instant::now();
        let (edited, usage) = measure(|| price(doc, first, 11 + i * 531, 3.5));
        edits.push((usage, start.elapsed().as_nanos()));
        let start = Instant::now();
        let (report, usage) = measure(|| {
            calc.calculate(doc, edited.version(), Command::Edit, CONTEXT)
                .unwrap()
        });
        samples.push((usage, start.elapsed().as_nanos()));
        assert!(!report.rebuilt && report.expanded.is_empty());
        assert_eq!(report.evaluated.len(), 2);
    }
    let (usage, time) = median(samples);
    show("calculate_edit", usage, time);
    let (usage, time) = median(edits);
    show("price_edit_calculated", usage, time);
    let incremental = doc.snapshot().unwrap();
    let mut fresh = Calculator::default();
    let again = fresh
        .calculate(doc, incremental.version(), Command::Rebuild, CONTEXT)
        .unwrap();
    assert!(again.rebuilt);
    for (at, value) in incremental.calculated_cells() {
        assert_eq!(again.snapshot.confirmed_result(at), Some(value), "{at:?}");
    }
}

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    fonts.add_embedded(FONT.into()).unwrap();
    fonts
}

fn style() -> TextStyle {
    TextStyle {
        families: vec!["EOC-Latn".into()],
        ..TextStyle::default()
    }
}

fn report(count: usize, header: bool) -> (Document, Vec<ObjectId>) {
    let mut model = Model::default();
    let ids: Vec<_> = (0..count)
        .map(|i| {
            let text = format!("A{i} ") + &"AB BA ".repeat(20);
            model.insert(Object::Paragraph(text)).unwrap()
        })
        .collect();
    if header {
        let section = Section {
            header: HeaderFooter {
                odd: Some(vec![HeaderRun::Text("AB BA".into())]),
                ..HeaderFooter::default()
            },
            ..Section::default()
        };
        let properties = ParagraphProperties {
            section: Some(Box::new(section)),
            ..ParagraphProperties::default()
        };
        model.set_paragraph_properties(ids[0], properties).unwrap();
    }
    (Document::new(model).unwrap(), ids)
}

#[test]
fn a_local_text_edit_shares_the_untouched_pages() {
    edit_pages(false);
    edit_pages(true);
}

fn edit_pages(header: bool) {
    println!("measure=pages header={header}");
    let (doc, ids) = report(3_000, header);
    let options = PrintOptions {
        default_style: style(),
        ..PrintOptions::default()
    };
    let mut faces = fonts();
    let mut cache = Pagination::default();
    let base = doc.snapshot().unwrap();
    let start = Instant::now();
    let (pages, usage) = measure(|| cache.finish(&base, &mut faces, &options).unwrap().len());
    show("paginate_full", usage, start.elapsed().as_nanos());
    let full = usage;
    let shaped = faces.cache_entries();
    let mut samples = Vec::new();
    let mut edits = Vec::new();
    for i in 0..21 {
        let base = doc.snapshot().unwrap();
        let target = ids[1_400 + i * 5];
        let edit = Instant::now();
        let (next, usage) = measure(|| {
            doc.edit(base.version(), |tx| {
                let text = format!("B{i} ") + &"AB BA ".repeat(20);
                tx.replace(target, Object::Paragraph(text))
            })
            .unwrap()
        });
        edits.push((usage, edit.elapsed().as_nanos()));
        let start = Instant::now();
        let (_, usage) = measure(|| cache.finish(&next, &mut faces, &options).unwrap().len());
        samples.push((usage, start.elapsed().as_nanos()));
        let step = cache.progress();
        assert!(step.reflowed_objects < 90, "{step:?}");
        assert!(
            step.reused_prefix + step.reused_suffix + 4 >= pages as u32,
            "{step:?}"
        );
    }
    let (usage, time) = median(edits);
    show("paragraph_edit", usage, time);
    let (usage, time) = median(samples);
    show("paginate_edit", usage, time);
    println!("measure=paginate_pages pages={pages} shaped={shaped}");
    let last = doc.snapshot().unwrap();
    let expected = paginate(&last, &mut fonts(), &options).unwrap();
    assert_eq!(cache.complete(&last, &faces, &options).unwrap(), expected);
    assert!(
        usage.allocated * 8 < full.allocated,
        "{usage:?} against {full:?}"
    );
}

#[test]
fn a_cached_line_needs_no_allocation_for_each_glyph() {
    let text = "AB BA ".repeat(400);
    let mut faces = fonts();
    let paragraph = Paragraph::new(6_000_000, 200_000);
    let first = faces.layout(&text, &style(), &[], &paragraph).unwrap();
    let start = Instant::now();
    let (layout, usage) = measure(|| faces.layout(&text, &style(), &[], &paragraph).unwrap());
    show("layout_cached", usage, start.elapsed().as_nanos());
    let (copy, copied) = measure(|| layout.clone());
    show("layout_clone", copied, 0);
    assert_eq!(copy, first);
    let clusters = layout.lines.iter().map(|l| l.clusters.len()).sum::<usize>();
    println!("measure=layout_clusters clusters={clusters}");
}

#[test]
fn slide_edits_and_snapshots_never_copy_media_bytes() {
    const MEDIA: usize = 8 << 20;
    let mut model = Model::default();
    let page = model.insert_slide(0).unwrap();
    let shape = |left_emu| Drawing {
        left_emu,
        top_emu: 0,
        width_emu: 914_400,
        height_emu: 914_400,
        shape: Shape::Rectangle,
    };
    let source = MediaSource::Embedded {
        mime: "video/mp4".into(),
        bytes: vec![7; MEDIA].into(),
    };
    let media = SlideMedia::new(MediaKind::Video, source);
    let video = model.insert_slide_media(page, shape(0), media).unwrap();
    let box_id = model.insert_on_slide(page, shape(0)).unwrap();
    let doc = Document::new(model).unwrap();
    let base = doc.snapshot().unwrap();
    let start = Instant::now();
    let (next, usage) = measure(|| {
        let moved = doc
            .edit(base.version(), |tx| {
                tx.replace(box_id, Object::Drawing(shape(12_700)))
            })
            .unwrap();
        doc.edit(moved.version(), |tx| tx.duplicate_slide(page).map(|_| ()))
            .unwrap()
    });
    show("slide_edit_copy", usage, start.elapsed().as_nanos());
    assert!(usage.allocated < 256 * 1024, "{usage:?}");
    let bytes = |snapshot: &Snapshot, id| {
        let media = snapshot.model().slide_media(id).unwrap().unwrap();
        let MediaSource::Embedded { bytes, .. } = &media.source else {
            panic!()
        };
        bytes.clone()
    };
    let copy = next
        .model()
        .order()
        .iter()
        .copied()
        .find(|&id| id != video && next.model().slide_media(id).unwrap().is_some())
        .unwrap();
    let original = bytes(&base, video);
    assert!(std::sync::Arc::ptr_eq(&original, &bytes(&next, video)));
    assert!(std::sync::Arc::ptr_eq(&original, &bytes(&next, copy)));
}

#[test]
fn opening_a_large_sheet_holds_one_block_of_markup() {
    let rows = 30_000;
    let mut session = Session::default();
    let (id, _) = workbook(&mut session, rows);
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    let bytes = session.encode(&snapshot, SaveTarget::NewFile).unwrap();
    let mut opened = Session::default();
    let start = Instant::now();
    let (id, usage) = measure(|| opened.open_bytes(&bytes).unwrap());
    let time = start.elapsed().as_nanos();
    show("open_xlsx", usage, time);
    let decoded = opened
        .parts(id)
        .unwrap()
        .map(|part| part.size)
        .sum::<usize>();
    println!(
        "measure=open_xlsx_parts zip={} decoded={decoded} transient={}",
        bytes.len(),
        usage.peak - usage.retained
    );
    assert!(usage.peak - usage.retained < 4 << 20, "{usage:?}");
    let result = opened.document(id).unwrap().snapshot().unwrap();
    let old = table(snapshot.model(), snapshot.model().order()[0]).unwrap();
    let new = table(result.model(), result.model().order()[0]).unwrap();
    assert_eq!(old.cells().count(), new.cells().count());
    for ((row, column), _) in old.cells() {
        assert_eq!(old.value(row, column), new.value(row, column));
    }
}

/// The package with a style sheet whose default cell font has these properties.
fn with_font(package: &[u8], font: &str) -> Vec<u8> {
    use std::io::{Cursor, Read, Write};
    const STYLES: &str = "xl/styles.xml";
    let mut input = zip::ZipArchive::new(Cursor::new(package)).unwrap();
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for index in 0..input.len() {
        let mut entry = input.by_index(index).unwrap();
        let name = String::from_utf8(entry.name_raw().to_vec()).unwrap();
        assert_ne!(name, STYLES);
        let mut text = String::new();
        entry.read_to_string(&mut text).unwrap();
        let (end, extra) = match name.as_str() {
            "[Content_Types].xml" => (
                "</Types>",
                r#"<Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>"#,
            ),
            "xl/_rels/workbook.xml.rels" => (
                "</Relationships>",
                r#"<Relationship Id="styles" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>"#,
            ),
            _ => ("", ""),
        };
        if !end.is_empty() {
            assert!(text.ends_with(end), "{text}");
            text.insert_str(text.len() - end.len(), extra);
        }
        output.start_file(name, options).unwrap();
        output.write_all(text.as_bytes()).unwrap();
    }
    output.start_file(STYLES, options).unwrap();
    write!(
        output,
        r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><fonts count="1"><font>{font}</font></fonts><cellXfs count="1"><xf fontId="0"/></cellXfs></styleSheet>"#
    )
    .unwrap();
    output.finish().unwrap().into_inner()
}

#[test]
fn a_named_font_on_every_cell_costs_little_more_than_its_shared_name() {
    let rows = 30_000;
    let mut session = Session::default();
    let (id, _) = workbook(&mut session, rows);
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    let bytes = session.encode(&snapshot, SaveTarget::NewFile).unwrap();
    let [plain, named] = ["", r#"<name val="EOC-Latn"/>"#].map(|font| {
        let package = with_font(&bytes, font);
        let mut opened = Session::default();
        let (id, usage) = measure(|| opened.open_bytes(&package).unwrap());
        let snapshot = opened.document(id).unwrap().snapshot().unwrap();
        let at = CellAddress {
            table: snapshot.model().order()[0],
            row: rows - 1,
            column: 2,
        };
        let formats = snapshot.model().layout_formats(EditTarget::Cell(at));
        let family = formats
            .unwrap()
            .into_iter()
            .find_map(|f| f.format.font_family);
        assert_eq!(family.is_some(), !font.is_empty());
        usage.retained
    });
    // Formulas without a stored result have no text and no font.
    let cells = 3 * rows as usize;
    let cost = (named - plain) / cells;
    println!("measure=cell_font plain={plain} named={named} cells={cells} cost={cost}");
    assert!(cost <= 24, "{cost}");
}

// Shared strings, inline text, styles and formulas in more markup than one tree may hold.
#[cfg(not(debug_assertions))]
fn large_package(rows: u32) -> Vec<u8> {
    use std::fmt::Write as _;
    use std::io::{Cursor, Read, Write};
    let mut session = Session::default();
    let id = session.create(Xlsx(Transitional)).unwrap();
    let blank = session.document(id).unwrap().snapshot().unwrap();
    let source = session.encode(&blank, SaveTarget::NewFile).unwrap();
    let mut input = zip::ZipArchive::new(Cursor::new(source)).unwrap();
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for index in 0..input.len() {
        let mut entry = input.by_index(index).unwrap();
        let name = String::from_utf8(entry.name_raw().to_vec()).unwrap();
        let mut text = String::new();
        entry.read_to_string(&mut text).unwrap();
        if name == "xl/worksheets/sheet1.xml" {
            let mut data = String::from("<sheetData>");
            for r in 1..=rows {
                write!(
                    data,
                    r#"<row r="{r}"><c r="A{r}"><v>{r}.25</v></c><c r="B{r}"><v>{}</v></c><c r="C{r}" t="inlineStr"><is><t>Customer {r:06}</t></is></c><c r="D{r}"><f>A{r}*B{r}</f><v>0</v></c></row>"#,
                    r % 97
                )
                .unwrap();
            }
            text = text.replace("<sheetData/>", &(data + "</sheetData>"));
        }
        output.start_file(name, options).unwrap();
        output.write_all(text.as_bytes()).unwrap();
    }
    output.finish().unwrap().into_inner()
}

#[cfg(not(debug_assertions))]
#[test]
fn a_sheet_beyond_the_tree_limit_opens_in_blocks() {
    let rows = 250_000;
    let bytes = large_package(rows);
    let mut opened = Session::default();
    let start = Instant::now();
    let (result, usage) = measure(|| opened.open_bytes(&bytes));
    show("open_quarter_million", usage, start.elapsed().as_nanos());
    println!(
        "measure=open_quarter_million code={:?}",
        result.as_ref().err()
    );
    let snapshot = opened
        .document(result.unwrap())
        .unwrap()
        .snapshot()
        .unwrap();
    let sheet = table(snapshot.model(), snapshot.model().order()[0]).unwrap();
    assert_eq!(sheet.cells().count(), rows as usize * 4);
    assert_eq!(sheet.value(rows - 1, 0), CellValue::Number(250_000.25));
    assert_eq!(sheet.formula(131_071, 3), Some("=A131072*B131072"));
}

#[test]
fn a_cell_paragraph_costs_no_more_than_a_body_paragraph_and_its_place() {
    const ROWS: u32 = 1000;
    const COLUMNS: u32 = 10;
    const COUNT: usize = (ROWS * COLUMNS) as usize;
    let value = |n: usize| format!("{n:09}");
    let table = || {
        let mut model = Model::default();
        let mut grid = Table::new(ROWS, COLUMNS).unwrap();
        for n in 0..COUNT as u32 {
            let cell = Cell {
                text: value(n as usize),
                ..Cell::default()
            };
            grid.set(n / COLUMNS, n % COLUMNS, cell).unwrap();
        }
        let id = model.insert(Object::Table(grid)).unwrap();
        (model, id)
    };
    let (_plain, text) = measure(table);
    let (cells, story) = measure(|| {
        let (mut model, id) = table();
        model.adopt_cells(id).unwrap();
        model
    });
    let (_body, body) = measure(|| {
        let mut model = Model::default();
        for n in 0..COUNT {
            model.insert(Object::Paragraph(value(n))).unwrap();
        }
        model
    });
    assert_eq!(cells.walk().count(), COUNT + 1);
    let [text, story, body] = [text, story, body].map(|usage| usage.retained / COUNT);
    println!("bytes_per_item plain_cell={text} cell_paragraph={story} body_paragraph={body}");
    let place = size_of::<CellLayout>() + 2 * size_of::<CellAddress>() + 4 * size_of::<ObjectId>();
    assert!(story <= body + 2 * place, "{story} against {body}");
}
