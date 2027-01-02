#[path = "paginate/anchors.rs"]
mod anchors;
#[path = "paginate/compatibility.rs"]
mod compatibility;
#[path = "paginate/decoration.rs"]
mod decoration;
#[path = "paginate/edging.rs"]
mod edging;
#[path = "paginate/fields.rs"]
mod fields;
#[path = "paginate/headers.rs"]
mod headers;
#[path = "paginate/incremental.rs"]
mod incremental;
#[path = "paginate/incremental_dependencies.rs"]
mod incremental_dependencies;
#[path = "paginate/incremental_notes.rs"]
mod incremental_notes;
#[path = "paginate/incremental_tables.rs"]
mod incremental_tables;
#[path = "paginate/metrics.rs"]
mod metrics;
#[path = "paginate/notes.rs"]
mod notes;
#[path = "paginate/places.rs"]
mod places;
#[path = "paginate/review.rs"]
mod review;
#[path = "paginate/sections.rs"]
mod sections;
#[path = "paginate/stories.rs"]
mod stories;
#[path = "paginate/tables.rs"]
mod tables;

use std::num::NonZeroU32;

use eoc_doc::{OutputPage, PaginationError, PrintOptions, ReviewView, paginate};
use eoc_model::{
    Alignment, BorderStyle, Break, Cell, CellBorder, CellLayout, Column, Comment, CommentReply,
    CommentTarget, CommentThread, Crop, Document, DocumentGrid, Drawing, EMU_PER_TWIP, Equation,
    EquationAlignment, Field, Format, GridKind, HeaderFooter, HeaderRun, HorizontalOrigin,
    Ligatures, LineSpacing, ListLevel, ListSuffix, Marker, Model, NumberFormat, Numbering, Object,
    ObjectId, Page, ParagraphFlow, ParagraphFormat, ParagraphProperties, Picture, PictureData,
    PictureLayout, ReferenceKind, Section, SectionBreak, Shape, Style, TabAlignment, TabLeader,
    TabStop, Table, TableLayout, TextReference, VerticalOrigin, WordSettings, WrapMode,
};
use eoc_text::{Fonts, Paragraph, TextStyle};

type Result<T> = std::result::Result<T, PaginationError>;

const LATN: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
const HANS: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf");
// EOC-Latn uses 1069 and -293 font units per 1000 em, rounded separately at 12pt.
const ASCENT: i64 = 162_916;
const ROW: i64 = ASCENT + 44_653;
const ROW_TWIPS: u32 = (ROW as u32).div_ceil(EMU_PER_TWIP as u32);
const MARGIN: i64 = 720 * EMU_PER_TWIP;

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    fonts.add_embedded(LATN.into()).unwrap();
    fonts.add_embedded(HANS.into()).unwrap();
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

fn section(rows: u32, width: u32) -> Section {
    Section {
        page: Page {
            width: 1440 + width,
            height: 1440 + rows * ROW_TWIPS,
            top: 720,
            bottom: 720,
            left: 720,
            right: 720,
            header: 240,
            footer: 240,
            ..Page::default()
        },
        ..Section::default()
    }
}

fn paragraph(model: &mut Model, text: &str, paper: Section) -> Result<ObjectId> {
    let id = model.insert(Object::Paragraph(text.into()))?;
    model.set_paragraph_properties(
        id,
        ParagraphProperties {
            section: Some(Box::new(paper)),
            ..ParagraphProperties::default()
        },
    )?;
    Ok(id)
}

fn printed(pages: &[OutputPage], id: ObjectId) -> String {
    let mut text = String::new();
    for line in pages
        .iter()
        .flat_map(|p| &p.lines)
        .filter(|l| l.object == id)
    {
        text.push_str(&line.text[line.line.bytes.clone()]);
    }
    text
}

fn mapping(pages: &[OutputPage], id: ObjectId, original: &str) {
    for run in pages
        .iter()
        .flat_map(|page| &page.lines)
        .filter(|l| l.object == id)
    {
        let mut cursor = run.line.bytes.start;
        for cluster in &run.line.clusters {
            assert_eq!(cluster.bytes.start, cursor);
            assert!(run.text.get(cluster.bytes.clone()).is_some());
            assert!(cluster.start >= 0);
            assert!(cluster.glyphs.iter().all(|g| g.id != 0));
            cursor = cluster.bytes.end;
        }
        assert_eq!(cursor, run.line.bytes.end);
        if let Some(bytes) = &run.source {
            assert_eq!(run.text[run.line.bytes.clone()], original[bytes.clone()]);
        }
    }
}

#[test]
fn automatic_pages_use_the_fonts_real_breaks_and_page_local_baselines() -> Result<()> {
    let mut fonts = fonts();
    let opts = options();
    let text = "A B C D E F G H I J K L M N O P Q R S T";
    let mut model = Model::default();
    let p = paragraph(&mut model, text, section(2, 800))?;
    let snapshot = Document::new(model)?.snapshot()?;
    let reference = fonts.layout(
        text,
        &opts.default_style,
        &[],
        &Paragraph::new(800 * EMU_PER_TWIP, ROW),
    )?;
    assert!(reference.lines.len() > 4);
    assert!(
        reference.lines.iter().any(
            |line| line.advance > 800 * EMU_PER_TWIP && text[line.bytes.clone()].ends_with(' ')
        )
    );
    let pages = paginate(&snapshot, &mut fonts, &opts)?;
    assert_eq!(pages.len(), reference.lines.len().div_ceil(2));
    assert_eq!(printed(&pages, p), text);
    mapping(&pages, p, text);
    for (page, output) in pages.iter().enumerate() {
        assert_eq!(output.physical as usize, page + 1);
        assert_eq!(output.width, 2240 * EMU_PER_TWIP);
        assert_eq!(
            output.height,
            2 * MARGIN + 2 * i64::from(ROW_TWIPS) * EMU_PER_TWIP
        );
        for (index, line) in output.lines.iter().enumerate() {
            let expected = &reference.lines[page * 2 + index];
            assert_eq!(line.line.bytes, expected.bytes);
            assert_eq!(line.line.clusters, expected.clusters);
            assert_eq!(line.source.as_ref(), Some(&expected.bytes));
            assert_eq!(line.x, MARGIN);
            assert_eq!(line.line.metrics.ascent, ASCENT);
            assert_eq!(line.line.thickness, ROW);
            assert_eq!(line.baseline, MARGIN + ROW * index as i64 + ASCENT);
        }
    }
    Ok(())
}

#[test]
fn explicit_columns_and_pages_evaluate_first_even_and_total_fields_after_pagination() -> Result<()>
{
    let mut paper = section(3, 2100);
    paper.columns = vec![
        Column {
            width: 900,
            gap_after: 300,
        },
        Column {
            width: 900,
            gap_after: 0,
        },
    ];
    paper.separator = true;
    paper.different_first = true;
    paper.different_even = true;
    paper.header = HeaderFooter {
        first: Some(vec![
            HeaderRun::Text("H".into()),
            HeaderRun::Field(Field::Page),
        ]),
        even: Some(vec![HeaderRun::Field(Field::Date)]),
        odd: None,
    };
    let footer = vec![
        HeaderRun::Field(Field::Reference("K".into())),
        HeaderRun::Field(Field::NumPages),
    ];
    paper.footer.first = Some(footer.clone());
    paper.footer.even = Some(footer);
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph("A\nB\nC".into()))?;
    model.set_paragraph_properties(
        id,
        ParagraphProperties {
            section: Some(Box::new(paper)),
            breaks: vec![(1, Break::Column), (3, Break::Page)],
            references: vec![TextReference {
                bytes: 2..3,
                kind: ReferenceKind::Bookmark("K".into()),
            }],
            ..ParagraphProperties::default()
        },
    )?;
    let snap = Document::new(model)?.snapshot()?;
    let mut fonts = fonts();
    assert!(
        matches!(paginate(&snap, &mut fonts, &options()), Err(PaginationError::MissingDate(at)) if at == id)
    );
    let mut opts = options();
    opts.date = "2026".into();
    let pages = paginate(&snap, &mut fonts, &opts)?;
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[0].lines[0].x, MARGIN);
    assert_eq!(pages[0].lines[1].x, MARGIN + 1200 * EMU_PER_TWIP);
    assert_eq!(pages[0].lines[0].baseline, pages[0].lines[1].baseline);
    assert_eq!(pages[1].lines[0].source, Some(4..5));
    for (index, page) in pages.iter().enumerate() {
        assert_eq!(page.rects.len(), 1);
        let fields: Vec<_> = page.lines.iter().filter(|l| l.source.is_none()).collect();
        assert_eq!(
            fields[0].text.as_ref(),
            if index == 0 { "H1" } else { "2026" }
        );
        assert_eq!(fields[1].text.as_ref(), "B2");
        assert!(fields[0].baseline < MARGIN);
        assert!(fields[1].baseline > page.height - MARGIN);
    }
    mapping(&pages, id, "A\nB\nC");
    Ok(())
}

#[test]
fn unused_header_variants_and_unlinked_footers_do_not_require_field_values() -> Result<()> {
    let mut first = section(2, 1500);
    first.different_even = true;
    first.header.even = Some(vec![HeaderRun::Field(Field::Date)]);
    first.footer.odd = Some(vec![HeaderRun::Field(Field::Page)]);
    let mut second = section(2, 1500);
    second.different_even = true;
    second.header.even = Some(Vec::new());
    let mut model = Model::default();
    paragraph(&mut model, "A", first)?;
    paragraph(&mut model, "B", second)?;
    paragraph(&mut model, "C", section(2, 1500))?;
    let mut last = section(2, 1500);
    last.footer.odd = Some(Vec::new());
    paragraph(&mut model, "D", last)?;
    let pages = paginate(&Document::new(model)?.snapshot()?, &mut fonts(), &options())?;
    assert_eq!(pages.len(), 4);
    assert_eq!(pages[0].lines[1].text.as_ref(), "1");
    assert_eq!(pages[1].lines.len(), 1);
    assert_eq!(pages[2].lines[1].text.as_ref(), "3");
    assert_eq!(pages[3].lines.len(), 1);
    Ok(())
}

#[test]
fn a_final_hard_page_break_creates_one_blank_line_and_sections_obey_odd_page_parity() -> Result<()>
{
    let mut model = Model::default();
    let id = paragraph(&mut model, "A\n", section(2, 2000))?;
    let mut props = model.paragraph_properties(id)?.clone();
    props.breaks.push((1, Break::Page));
    model.set_paragraph_properties(id, props)?;
    let value = Document::new(model)?.snapshot()?;
    let mut fonts = fonts();
    let pages = paginate(&value, &mut fonts, &options())?;
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[1].lines.len(), 1);
    assert_eq!(pages[1].lines[0].source, Some(2..2));
    let mut model = Model::default();
    paragraph(&mut model, "X", section(2, 2000))?;
    let mut second = section(4, 2400);
    second.start = SectionBreak::OddPage;
    second.number_start = Some(7);
    second.footer.odd = Some(vec![HeaderRun::Field(Field::Page)]);
    paragraph(&mut model, "Y", second)?;
    let pages = paginate(&Document::new(model)?.snapshot()?, &mut fonts, &options())?;
    assert_eq!(pages.len(), 3);
    assert!(pages[1].lines.is_empty());
    assert_eq!(pages[2].width, 3840 * EMU_PER_TWIP);
    assert_eq!(pages[2].lines[1].text.as_ref(), "7");
    Ok(())
}

#[test]
fn markup_and_comments_reflow_without_assigning_source_bytes_to_deleted_or_comment_text()
-> Result<()> {
    let mut model = Model::default();
    let p = paragraph(&mut model, "AXB", section(2, 3000))?;
    let note = model.record_comment(
        Comment {
            target: CommentTarget::Text {
                paragraph: p,
                bytes: 0..1,
            },
            author: "A".into(),
            created_unix_ms: 0,
            text: "C".into(),
        },
        CommentThread {
            resolved: false,
            replies: vec![CommentReply {
                author: "B".into(),
                created_unix_ms: 1,
                text: "R".into(),
                parent: None,
            }],
        },
    )?;
    let doc = Document::new(model)?;
    let edited = doc.track_text(doc.snapshot()?.version(), p, 1..2, "YZ", "A", None)?;
    let mut fonts = fonts();
    let mut opts = options();
    let final_pages = paginate(&edited, &mut fonts, &opts)?;
    assert_eq!(printed(&final_pages, p), "AYZB");
    assert!(final_pages[0].rects.is_empty());
    mapping(&final_pages, p, "AYZB");
    opts.review = ReviewView::Original;
    let original = paginate(&edited, &mut fonts, &opts)?;
    assert_eq!(printed(&original, p), "AXB");
    assert_eq!(original[0].lines[1].source, None);
    assert_eq!(original[0].lines.last().unwrap().source, Some(3..4));
    mapping(&original, p, "AYZB");
    opts.review = ReviewView::Markup;
    let marked = paginate(&edited, &mut fonts, &opts)?;
    assert_eq!(printed(&marked, p), "AXYZB");
    assert!(marked[0].rects.len() >= 2);
    assert_ne!(marked[0].lines[1].color, marked[0].lines[2].color);
    opts.comments = true;
    let all = paginate(&edited, &mut fonts, &opts)?;
    assert_eq!(all.len(), 2);
    assert_eq!(printed(&all, p), "AXYZBA\tCB\tR");
    assert!(all[1].lines.iter().all(|l| l.source.is_none()));
    mapping(&all, p, "AYZB");
    assert_eq!(doc.snapshot()?.version(), edited.version());
    assert_eq!(
        doc.snapshot()?.model().comment_thread(note)?.replies.len(),
        1
    );
    Ok(())
}

#[test]
fn ligatures_remain_whole_in_final_view_and_do_not_swallow_revision_boundaries() -> Result<()> {
    let mut model = Model::default();
    let id = paragraph(&mut model, "fi", section(2, 2000))?;
    let document = Document::new(model)?;
    let edited = document.track_text(document.snapshot()?.version(), id, 1..1, "f", "A", None)?;
    let mut fonts = fonts();
    let mut opts = options();
    let pages = paginate(&edited, &mut fonts, &opts)?;
    assert_eq!(pages[0].lines[0].source, Some(0..3));
    assert_eq!(pages[0].lines[0].line.clusters.len(), 1);
    opts.review = ReviewView::Original;
    let pages = paginate(&edited, &mut fonts, &opts)?;
    assert_eq!(printed(&pages, id), "fi");
    assert_eq!(pages[0].lines[0].source, Some(0..1));
    assert_eq!(pages[0].lines[1].source, Some(2..3));
    mapping(&pages, id, "ffi");
    opts.review = ReviewView::Markup;
    let pages = paginate(&edited, &mut fonts, &opts)?;
    assert_eq!(printed(&pages, id), "ffi");
    assert_eq!(pages[0].lines[1].source, Some(1..2));
    assert_ne!(pages[0].lines[1].color, pages[0].lines[2].color);
    mapping(&pages, id, "ffi");
    Ok(())
}

#[test]
fn list_prefix_is_unmapped_and_direct_color_size_and_highlight_retain_byte_positions() -> Result<()>
{
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph("A中B".into()))?;
    let numbering = Numbering {
        instance: "1".into(),
        levels: vec![ListLevel {
            marker: Marker::Number(NumberFormat::Decimal),
            pattern: "%1".into(),
            start: 1,
            restart_after: None,
            suffix: ListSuffix::Tab,
            alignment: None,
            tab: None,
            format: Format::default(),
            indent: Some(480),
            first_line: Some(-480),
        }]
        .into(),
        level: 0,
        restart: None,
    };
    model.set_paragraph_properties(
        id,
        ParagraphProperties {
            section: Some(Box::new(section(3, 4000))),
            flow: ParagraphFlow {
                numbering: Some(numbering),
                ..ParagraphFlow::default()
            },
            ..ParagraphProperties::default()
        },
    )?;
    model.set_text_format(
        id,
        1..4,
        Format {
            font_size_hundredths_pt: NonZeroU32::new(1800),
            color_rgb: Some([10, 20, 30]),
            highlight_rgb: Some([220, 210, 200]),
            ..Format::default()
        },
    )?;
    let snapshot = Document::new(model)?.snapshot()?;
    let pages = paginate(&snapshot, &mut fonts(), &options())?;
    assert_eq!(printed(&pages, id), "1\tA中B");
    mapping(&pages, id, "A中B");
    let lines = &pages[0].lines;
    assert_eq!(lines[0].source, None);
    assert_eq!(lines[0].line.bytes, 0..2);
    assert_eq!(lines[1].x, MARGIN + 480 * EMU_PER_TWIP);
    assert_eq!(lines[2].source, Some(1..4));
    assert_eq!(lines[2].color, [10, 20, 30]);
    assert_eq!(
        lines[2].line.clusters[0].size_emu,
        18 * eoc_model::EMU_PER_PT
    );
    assert!(lines.iter().all(|l| l.baseline == lines[0].baseline));
    assert_eq!(pages[0].rects[0].color, [220, 210, 200]);
    Ok(())
}

fn picture() -> Drawing {
    let bytes: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"><rect width="1" height="1"/></svg>"#;
    Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: ROW as u64,
        height_emu: ROW as u64,
        shape: Shape::Picture(Picture {
            data: PictureData::new(bytes.into(), 1, 1).unwrap(),
            crop: Crop::default(),
            alt_text: String::new(),
        }),
    }
}

#[test]
fn inline_and_anchored_images_share_the_text_area_and_distinguish_foreground_from_background()
-> Result<()> {
    let mut model = Model::default();
    let inline = model.insert(Object::Drawing(picture()))?;
    let square = model.insert(Object::Drawing(picture()))?;
    let behind = model.insert(Object::Drawing(picture()))?;
    for (id, wrap) in [(square, WrapMode::Square), (behind, WrapMode::Behind)] {
        model.set_picture_layout(
            id,
            PictureLayout {
                wrap,
                horizontal: HorizontalOrigin::Column,
                vertical: VerticalOrigin::Paragraph,
                ..PictureLayout::default()
            },
        )?;
    }
    let id = paragraph(&mut model, "A\nB", section(3, 2000))?;
    let pages = paginate(&Document::new(model)?.snapshot()?, &mut fonts(), &options())?;
    assert_eq!(pages.len(), 1);
    let page = &pages[0];
    assert_eq!(page.images.len(), 3);
    assert_eq!(page.images[0].object, inline);
    assert_eq!((page.images[0].x, page.images[0].y), (MARGIN, MARGIN));
    assert_eq!(page.images[1].object, square);
    assert_eq!(page.images[1].y, MARGIN + ROW);
    assert!(!page.images[1].behind);
    assert_eq!(page.images[2].object, behind);
    assert!(page.images[2].behind);
    assert_eq!(page.lines[0].x, MARGIN + ROW);
    assert_eq!(page.lines[1].x, MARGIN);
    assert_eq!(printed(&pages, id), "A\nB");
    Ok(())
}

#[test]
fn page_and_margin_anchored_images_need_neither_text_fonts_nor_an_extra_line() -> Result<()> {
    for full in [false, true] {
        let mut model = Model::default();
        let mut catalog = Fonts::default();
        let paper = if full {
            catalog = fonts();
            let section = section(1, 1000);
            paragraph(&mut model, "A", section.clone())?;
            section.page
        } else {
            Page::default()
        };
        for vertical in [VerticalOrigin::Page, VerticalOrigin::Margin] {
            let id = model.insert(Object::Drawing(picture()))?;
            model.set_picture_layout(
                id,
                PictureLayout {
                    wrap: WrapMode::Behind,
                    vertical,
                    ..PictureLayout::default()
                },
            )?;
        }
        let output = paginate(&Document::new(model)?.snapshot()?, &mut catalog, &options())?;
        assert_eq!(output.len(), 1);
        assert_eq!(output[0].lines.len(), usize::from(full));
        assert_eq!(output[0].images.len(), 2);
        assert_eq!(output[0].images[0].y, 0);
        assert_eq!(output[0].images[1].y, i64::from(paper.top) * EMU_PER_TWIP);
    }
    Ok(())
}

#[test]
fn table_keeps_merged_row_groups_together_and_repeats_the_header_with_its_ink() -> Result<()> {
    let mut table = Table::new(4, 2)?;
    table.set(
        0,
        0,
        Cell {
            column_span: 2,
            text: "H".into(),
            ..Cell::default()
        },
    )?;
    table.set(
        1,
        0,
        Cell {
            row_span: 2,
            text: "A".into(),
            ..Cell::default()
        },
    )?;
    for row in 1..4 {
        table.set(
            row,
            1,
            Cell {
                text: row.to_string(),
                ..Cell::default()
            },
        )?;
    }
    let mut layout = TableLayout {
        header_rows: 1,
        fixed: true,
        widths: vec![1200, 800],
        ..TableLayout::default()
    };
    let border = CellBorder {
        width_eighth_pt: 8,
        color: [0, 0, 0],
        style: BorderStyle::Single,
    };
    layout.cells.insert(
        (0, 0),
        CellLayout {
            horizontal: Some(Alignment::Center),
            fill: Some([1, 2, 3]),
            borders: [Some(border); 4],
            ..CellLayout::default()
        },
    );
    table.set_document_layout(layout)?;
    let mut model = Model::default();
    let id = model.insert(Object::Table(table))?;
    let p = paragraph(&mut model, "X", section(3, 2000))?;
    let pages = paginate(&Document::new(model)?.snapshot()?, &mut fonts(), &options())?;
    assert_eq!(pages.len(), 2);
    assert_eq!(printed(&pages[..1], id), "HA12");
    assert_eq!(printed(&pages[1..], id), "H3");
    assert_eq!(printed(&pages[1..], p), "X");
    for page in &pages {
        assert_eq!(page.lines[0].text.as_ref(), "H");
        assert!(page.lines[0].x > MARGIN);
        assert!(
            page.lines
                .iter()
                .filter(|l| l.object == id)
                .all(|l| l.source.is_none())
        );
        assert_eq!(page.rects[0].color, [1, 2, 3]);
        assert_eq!(page.rects[0].width, 2000 * EMU_PER_TWIP);
        assert!(page.rects.len() >= 5);
    }
    Ok(())
}

#[test]
fn shared_table_edges_are_resolved_once_after_the_fills_on_each_page() -> Result<()> {
    let mut table = Table::new(3, 1)?;
    let thick = CellBorder {
        width_eighth_pt: 8,
        color: [20, 1, 1],
        style: BorderStyle::Single,
    };
    let thin = CellBorder {
        width_eighth_pt: 4,
        color: [1, 20, 1],
        style: BorderStyle::Single,
    };
    let mut layout = TableLayout {
        header_rows: 1,
        ..TableLayout::default()
    };
    for row in 0..3 {
        let mut borders = [None; 4];
        if row == 0 {
            borders[2] = Some(thick);
        } else {
            borders[0] = Some(thin);
        }
        layout.cells.insert(
            (row, 0),
            CellLayout {
                fill: Some([10, 10, 10]),
                borders,
                ..CellLayout::default()
            },
        );
    }
    table.set_document_layout(layout)?;
    let mut model = Model::default();
    model.insert(Object::Table(table))?;
    paragraph(&mut model, "A", section(2, 2000))?;
    let pages = paginate(&Document::new(model)?.snapshot()?, &mut fonts(), &options())?;
    assert_eq!(pages.len(), 3);
    for page in &pages[..2] {
        assert_eq!(page.rects.len(), 3);
        assert_eq!(page.rects[2].color, thick.color);
        assert_eq!(page.rects[2].y, MARGIN + ROW);
        assert_eq!(page.rects[2].height, eoc_model::EMU_PER_PT);
    }
    Ok(())
}

fn fraction() -> Equation {
    Equation::Fraction {
        numerator: Box::new(Equation::Atom("1".into())),
        denominator: Box::new(Equation::Atom("2".into())),
    }
}

fn empty_notdef() -> Vec<u8> {
    let table = |tag: &[u8; 4]| {
        let count = usize::from(u16::from_be_bytes([LATN[4], LATN[5]]));
        let directory = LATN[12..12 + count * 16].as_chunks::<16>().0;
        let entry = directory.iter().find(|entry| &entry[..4] == tag).unwrap();
        u32::from_be_bytes(entry[8..12].try_into().unwrap()) as usize
    };
    let mut bytes = LATN.to_vec();
    let loca = table(b"loca");
    let size = if bytes[table(b"head") + 51] == 0 {
        2
    } else {
        4
    };
    // Make glyph zero empty by giving it the same loca offset as glyph one.
    bytes.copy_within(loca + size..loca + 2 * size, loca);
    bytes
}

/// Office prints these pages too, and leaves the empty box of the font as a blank.
#[test]
fn a_character_whose_box_is_empty_is_reported_and_stops_no_page() -> Result<()> {
    let mut empty = Fonts::default();
    let actual = empty.add_embedded(empty_notdef().into())?[0];
    for header in [false, true] {
        let mut model = Model::default();
        let mut paper = section(1, 1000);
        if header {
            paper.different_first = true;
            paper.header.even = Some(vec![HeaderRun::Text("\u{10ffff}".into())]);
            paper.different_even = true;
        }
        let first = paragraph(&mut model, "A", paper)?;
        let second = model.insert(Object::Paragraph(
            if header { "A" } else { "\u{10ffff}" }.into(),
        ))?;
        let result = paginate(&Document::new(model)?.snapshot()?, &mut empty, &options());
        let pages = result?;
        assert_eq!(pages.len(), 2);
        let line = pages[1]
            .lines
            .iter()
            .find(|line| &*line.text == "\u{10ffff}");
        let line = line.unwrap();
        assert_eq!(line.object, if header { first } else { second });
        assert_eq!(line.source, if header { None } else { Some(0..4) });
        assert_eq!(line.line.clusters[0].glyphs[0].id, 0);
        let [issue] = line.issues.as_slice() else {
            panic!("{:?}", line.issues);
        };
        assert_eq!(issue.kind, eoc_text::FontIssueKind::MissingGlyph);
        assert_eq!((issue.used, issue.bytes.clone()), (actual, 0..4));
    }
    Ok(())
}

#[test]
fn overflow_and_unsupported_objects_cannot_produce_partial_pages() -> Result<()> {
    let mut fonts = fonts();
    let mut model = Model::default();
    let mut tiny = section(1, 1000);
    tiny.page.height -= 1;
    let large = paragraph(&mut model, "A", tiny)?;
    let result = paginate(&Document::new(model)?.snapshot()?, &mut fonts, &options());
    assert!(matches!(result, Err(PaginationError::Overflow(id)) if id == large));
    let mut model = Model::default();
    paragraph(&mut model, "A", section(1, 1000))?;
    let unsupported = model.insert(Object::Drawing(Drawing {
        shape: Shape::Rectangle,
        ..picture()
    }))?;
    let result = paginate(&Document::new(model)?.snapshot()?, &mut fonts, &options());
    assert!(matches!(result, Err(PaginationError::Unsupported(id)) if id == unsupported));
    let mut model = Model::default();
    paragraph(&mut model, "A", section(1, 1000))?;
    let eq = model.insert(Object::Equation(fraction()))?;
    let result = paginate(&Document::new(model)?.snapshot()?, &mut fonts, &options());
    assert!(matches!(result, Err(PaginationError::Overflow(id)) if id == eq));
    let mut model = Model::default();
    model.insert(Object::Table(Table::new(1_048_576, 16_384)?))?;
    let result = paginate(&Document::new(model)?.snapshot()?, &mut fonts, &options());
    assert!(matches!(result, Err(PaginationError::ResourceLimit)));
    Ok(())
}

fn word(settings: &[&str]) -> Result<Model> {
    let mut model = Model::default();
    let mut options = WordSettings::default();
    for &key in settings {
        options.compatibility.insert(key.into(), true);
    }
    model.set_word_settings(options)?;
    Ok(model)
}

fn properties(model: &mut Model, id: ObjectId, flow: ParagraphFlow) -> Result<()> {
    let mut p = model.paragraph_properties(id)?.clone();
    p.flow = flow;
    model.set_paragraph_properties(id, p)?;
    Ok(())
}

fn pages(model: Model) -> Result<Vec<OutputPage>> {
    paginate(&Document::new(model)?.snapshot()?, &mut fonts(), &options())
}

fn grid(kind: GridKind) -> Section {
    let mut paper = section(12, 3600);
    paper.grid = Some(DocumentGrid {
        kind: Some(kind),
        line_pitch: Some(400),
        char_space: Some(2 * 4096),
    });
    paper
}

fn numbering() -> Numbering {
    Numbering {
        instance: "1".into(),
        levels: vec![ListLevel {
            marker: Marker::Number(NumberFormat::Decimal),
            pattern: "%1".into(),
            start: 9,
            restart_after: None,
            suffix: ListSuffix::Tab,
            indent: Some(1000),
            first_line: Some(-500),
            alignment: Some(Alignment::End),
            tab: Some(1200),
            format: Format {
                font_size_hundredths_pt: NonZeroU32::new(1800),
                color_rgb: Some([1, 2, 3]),
                ..Format::default()
            },
        }]
        .into(),
        level: 0,
        restart: None,
    }
}

#[test]
fn wider_numbering_and_restarts_preserve_the_number_anchor_and_explicit_text_tab() -> Result<()> {
    let mut model = word(&[])?;
    let first = paragraph(&mut model, "A", section(8, 2800))?;
    let second = model.insert(Object::Paragraph("B".into()))?;
    let third = model.insert(Object::Paragraph("C".into()))?;
    for id in [first, second, third] {
        let mut number = numbering();
        if id == third {
            number.restart = Some(1);
        }
        properties(
            &mut model,
            id,
            ParagraphFlow {
                numbering: Some(number),
                ..ParagraphFlow::default()
            },
        )?;
    }
    let output = pages(model)?;
    let lines = &output[0].lines;
    assert_eq!(lines.len(), 6);
    for (index, text) in ["9\tA", "10\tB", "1\tC"].iter().enumerate() {
        let label = &lines[index * 2];
        let body = &lines[index * 2 + 1];
        assert_eq!(&*label.text, *text);
        let width: i64 = label
            .line
            .clusters
            .iter()
            .take_while(|c| &label.text[c.bytes.clone()] != "\t")
            .map(|c| c.advance)
            .sum();
        assert_eq!(label.x + width, MARGIN + 500 * EMU_PER_TWIP);
        assert_eq!(label.color, [1, 2, 3]);
        assert_eq!(label.line.clusters[0].size_emu, 18 * eoc_model::EMU_PER_PT);
        assert_eq!(body.x, MARGIN + 1200 * EMU_PER_TWIP);
        assert_eq!(body.source, Some(0..1));
        assert_eq!(label.source, None);
    }
    assert!(lines[2].x < lines[0].x);
    Ok(())
}

#[test]
fn decimal_tabs_use_the_column_origin_with_hanging_indents_and_paint_leaders_and_bars() -> Result<()>
{
    let mut model = word(&[])?;
    let id = paragraph(&mut model, "A\t\t12.34", section(3, 2800))?;
    properties(
        &mut model,
        id,
        ParagraphFlow {
            start: Some(300),
            first_line: Some(-200),
            tabs: vec![
                TabStop {
                    position: 1200,
                    alignment: TabAlignment::Decimal,
                    leader: TabLeader::Dots,
                },
                TabStop {
                    position: 1800,
                    alignment: TabAlignment::Bar,
                    leader: TabLeader::None,
                },
            ],
            ..ParagraphFlow::default()
        },
    )?;
    let output = pages(model)?;
    let line = &output[0].lines[0];
    let clusters = &line.line.clusters;
    assert_eq!(line.x, MARGIN + 100 * EMU_PER_TWIP);
    // ECMA-376-4 §14.8.3.31: the hanging indent is the first stop.
    assert!(clusters[1].glyphs.is_empty());
    assert_eq!(line.x + clusters[2].start, MARGIN + 300 * EMU_PER_TWIP);
    assert!(clusters[2].glyphs.len() > 1);
    let point = clusters
        .iter()
        .find(|c| &line.text[c.bytes.clone()] == ".")
        .unwrap();
    assert_eq!(line.x + point.start, MARGIN + 1200 * EMU_PER_TWIP);
    assert_eq!(output[0].rects[0].x, MARGIN + 1800 * EMU_PER_TWIP);
    assert_eq!(output[0].rects[0].height, line.line.thickness);
    mapping(&output, id, "A\t\t12.34");
    Ok(())
}

#[test]
fn equation_and_inline_picture_take_integral_grid_rows_and_expose_the_math_baseline() -> Result<()>
{
    let mut model = word(&[])?;
    let paper = grid(GridKind::Lines);
    let img = model.insert(Object::Drawing(picture()))?;
    let id = model.insert(Object::Equation(fraction()))?;
    let style = model.insert_style(Style {
        parent: None,
        format: Format {
            color_rgb: Some([1, 2, 3]),
            ..Format::default()
        },
    })?;
    model.set_style(id, Some(style))?;
    paragraph(&mut model, "A", paper)?;
    let output = pages(model)?;
    assert_eq!(output.len(), 1);
    let page = &output[0];
    let pitch = 400 * EMU_PER_TWIP;
    assert_eq!(page.images[0].object, img);
    assert_eq!(page.images[0].y, MARGIN + (pitch - ROW) / 2);
    let eq = &page.equations[0];
    assert_eq!(eq.object, id);
    let room = 3600 * EMU_PER_TWIP - eq.layout.width_emu();
    assert_eq!(eq.x, MARGIN + room / 2);
    assert_eq!(eq.color, [1, 2, 3]);
    assert_eq!(eq.baseline, eq.y + eq.layout.baseline_emu());
    assert!(eq.y >= MARGIN + pitch);
    let first_text = page.lines[0].baseline - page.lines[0].line.ascent;
    assert_eq!((first_text - MARGIN) % pitch, 0);
    assert!(first_text >= eq.y + eq.layout.height_emu());
    assert!(eq.layout.bounds(&[1]).unwrap().top_emu > eq.layout.bounds(&[0]).unwrap().top_emu);
    Ok(())
}

/// Word 16.0.20625.20254: without `w:bidi` a paragraph runs from left to right, whatever its first
/// letter is. The words of a run follow its own `w:rtl` alone: "אב AB" stands that way in the rows of
/// tests/word/runs/scripts.tsv, and `w:bidi` only moves the line to the right margin.
#[test]
fn a_first_hebrew_word_does_not_turn_the_paragraph_round() -> Result<()> {
    const HEBR: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Hebr/font.ttf");
    for (bidi, rtl) in [
        (None, None),
        (Some(false), None),
        (None, Some(true)),
        (Some(true), None),
        (Some(true), Some(true)),
    ] {
        let mut model = Model::default();
        model.set_word_settings(WordSettings {
            compatibility_mode: Some(15),
            ..WordSettings::default()
        })?;
        let text = "\u{5d0}\u{5d1} AB";
        let id = model.insert(Object::Paragraph(text.into()))?;
        if rtl.is_some() {
            let format = Format {
                rtl,
                ..Format::default()
            };
            model.set_text_format(id, 0..text.len(), format)?;
        }
        let mut properties = ParagraphProperties {
            section: Some(Box::new(section(2, 4000))),
            ..ParagraphProperties::default()
        };
        properties.flow.bidi = bidi;
        model.set_paragraph_properties(id, properties)?;
        let mut fonts = fonts();
        fonts.add_embedded(HEBR.into())?;
        let pages = paginate(&Document::new(model)?.snapshot()?, &mut fonts, &options())?;
        let line = &pages[0].lines[0];
        let mut drawn: Vec<_> = (line.line.clusters.iter())
            .map(|cluster| (cluster.start, cluster.bytes.start))
            .collect();
        drawn.sort_unstable();
        let order: Vec<_> = drawn.into_iter().map(|(_, byte)| byte).collect();
        if rtl == Some(true) {
            assert_eq!(order, [5, 6, 4, 2, 0]);
        } else {
            assert_eq!(order, [2, 0, 4, 5, 6], "{bidi:?}");
        }
        assert_eq!(line.x == MARGIN, bidi != Some(true), "{bidi:?}");
    }
    Ok(())
}
