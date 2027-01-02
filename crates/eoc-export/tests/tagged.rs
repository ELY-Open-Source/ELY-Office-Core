#[path = "tagged/cells.rs"]
mod cells;
#[path = "tagged/embedding.rs"]
mod embedding;
#[path = "support/places.rs"]
mod places;
#[path = "support/plain.rs"]
mod plain;
#[path = "tagged/reader.rs"]
mod reader;
#[path = "tagged/sheets.rs"]
mod sheets;
#[path = "tagged/slides.rs"]
mod slides;

use std::num::NonZeroU32;
use std::sync::Arc;

use eoc_doc::{OutputPage, PrintOptions};
use eoc_export::sheet::Newline;
use eoc_export::text::{TextError, TextOptions};
use eoc_export::{
    DocumentOutput, PageParity, PageSelection, PdfError, PdfOptions, PdfProperties, PdfTime,
};
use eoc_model::{
    Cell, Crop, Document, Drawing, EMU_PER_PT, Format, HeaderFooter, HeaderRun, ListLevel,
    ListSuffix, Marker, Model, Note, NumberFormat, Numbering, Object, ObjectId, Page,
    ParagraphFormat, ParagraphProperties, Picture, PictureLayout, ReferenceKind, Section, Shape,
    Snapshot, Table, TableLayout, TextReference, WrapMode,
};
use eoc_render::picture_data;
use eoc_text::{Fonts, TextStyle};
use reader::File;

const LATIN: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
const HAN: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf");
const RED: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="1"><rect width="2" height="1" fill="#ff0000"/></svg>"##;

pub fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    for data in [LATIN, HAN] {
        fonts.add_embedded(data.into()).unwrap();
    }
    fonts
}

pub fn picture(alt: &str) -> Shape {
    Shape::Picture(Picture {
        data: picture_data(RED.into()).unwrap(),
        crop: Crop::new(0, 0, 0, 0).unwrap(),
        alt_text: alt.into(),
    })
}

fn options() -> PrintOptions {
    PrintOptions {
        default_style: TextStyle {
            families: ["EOC-Latn", "EOC-Hans"].map(str::to_owned).into(),
            ..TextStyle::default()
        },
        ..PrintOptions::default()
    }
}

fn paragraph(model: &mut Model, text: &str) -> ObjectId {
    model.insert(Object::Paragraph(text.into())).unwrap()
}

fn change(model: &mut Model, id: ObjectId, edit: impl FnOnce(&mut ParagraphProperties)) {
    let mut properties = model.paragraph_properties(id).unwrap().clone();
    edit(&mut properties);
    model.set_paragraph_properties(id, properties).unwrap();
}

fn heading(model: &mut Model, text: &str, level: u32) -> ObjectId {
    let id = paragraph(model, text);
    let format = ParagraphFormat {
        heading_level: NonZeroU32::new(level),
        alignment: None,
    };
    model.set_paragraph_format(id, format).unwrap();
    id
}

pub fn numbering(instance: &str, level: u8) -> Numbering {
    let rule = |format, pattern: &str, indent| ListLevel {
        marker: Marker::Number(format),
        pattern: pattern.into(),
        start: 1,
        restart_after: None,
        suffix: ListSuffix::Space,
        alignment: None,
        tab: None,
        format: Format::default(),
        indent: Some(indent),
        first_line: Some(-360),
    };
    Numbering {
        instance: instance.into(),
        levels: Arc::new([
            rule(NumberFormat::Decimal, "%1.", 720),
            rule(NumberFormat::LowerLetter, "%2)", 1440),
        ]),
        level,
        restart: None,
    }
}

fn section(width: u32, height: u32) -> Section {
    Section {
        page: Page {
            width,
            height,
            left: 720,
            right: 720,
            top: 720,
            bottom: 720,
            header: 240,
            footer: 240,
            ..Page::default()
        },
        ..Section::default()
    }
}

fn cell(text: &str, rows: u32, columns: u32) -> Cell {
    Cell {
        text: text.into(),
        row_span: rows,
        column_span: columns,
        style: None,
    }
}

fn table() -> Table {
    let mut table = Table::new(3, 2).unwrap();
    table.set(0, 0, cell("Head", 1, 2)).unwrap();
    table.set(1, 0, cell("A", 2, 1)).unwrap();
    table.set(1, 1, cell("B", 1, 1)).unwrap();
    table.set(2, 1, cell("C\nD", 1, 1)).unwrap();
    table
        .set_document_layout(TableLayout {
            header_rows: 1,
            ..TableLayout::default()
        })
        .unwrap();
    table
}

fn report() -> Snapshot {
    let mut model = Model::default();
    model.set_document_language(Some("en-US".into())).unwrap();
    let title = heading(&mut model, "Title", 1);
    change(&mut model, title, |p| {
        let mut first = section(8000, 12000);
        let run = |text: &str| Some(vec![HeaderRun::Text(text.into())]);
        first.header = HeaderFooter {
            odd: run("Top"),
            ..HeaderFooter::default()
        };
        first.footer = HeaderFooter {
            odd: run("End"),
            ..HeaderFooter::default()
        };
        p.section = Some(Box::new(first));
        p.flow.numbering = Some(numbering("H", 0));
        p.references = vec![TextReference {
            bytes: 5..5,
            kind: ReferenceKind::Footnote(Note {
                citation: Some("*".into()),
                body: "First".into(),
                format: Default::default(),
            }),
        }];
    });
    let id = paragraph(&mut model, "See site, 中文.");
    change(&mut model, id, |p| {
        p.references = vec![
            TextReference {
                bytes: 3..3,
                kind: ReferenceKind::Footnote(Note {
                    citation: None,
                    body: "Note".into(),
                    format: Default::default(),
                }),
            },
            TextReference {
                bytes: 4..8,
                kind: ReferenceKind::Hyperlink("https://example.invalid/".into()),
            },
        ];
    });
    let han = Format {
        language: Some("zh-CN".into()),
        ..Format::default()
    };
    model.set_text_format(id, 10..16, han).unwrap();
    for (text, level) in [("One", 0), ("Inner", 1), ("Two", 0)] {
        let id = paragraph(&mut model, text);
        change(&mut model, id, |p| {
            p.flow.numbering = Some(numbering("L", level));
        });
    }
    model.insert(Object::Table(table())).unwrap();
    heading(&mut model, "Part", 2);
    let id = paragraph(&mut model, "Pic!");
    let image = model
        .insert(Object::Drawing(Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: 20 * EMU_PER_PT as u64,
            height_emu: 10 * EMU_PER_PT as u64,
            shape: picture("Red"),
        }))
        .unwrap();
    model
        .set_picture_layout(
            image,
            PictureLayout {
                wrap: WrapMode::Inline,
                ..PictureLayout::default()
            },
        )
        .unwrap();
    model.set_picture_anchor(image, id, 3).unwrap();
    Document::new(model).unwrap().snapshot().unwrap()
}

fn matches_preview(file: &File, index: usize, page: &OutputPage) {
    let expected: Vec<_> = page
        .lines
        .iter()
        .filter(|line| !line.repeated)
        .flat_map(|line| {
            let clusters = line.line.clusters.iter();
            let starts = places::starts(
                page.width,
                clusters.clone().map(|c| {
                    let look = (c.font, c.x_size_emu, c.size_emu);
                    let drawn = c.glyphs.iter().map(|glyph| glyph.x_advance).sum();
                    let place = [line.x + c.start, c.advance, c.x_size_emu, drawn];
                    (place, &line.text[c.bytes.clone()], look, c.rtl)
                }),
            );
            clusters.zip(starts).map(move |(c, start)| (line, c, start))
        })
        .collect();
    let glyphs = &file.pages[index].glyphs;
    assert_eq!(glyphs.len(), expected.len());
    for (glyph, (line, cluster, start)) in glyphs.iter().zip(expected) {
        assert_eq!(glyph.text, line.text[cluster.bytes.clone()]);
        let x = start as f64 / EMU_PER_PT as f64;
        let down = places::baseline(
            line.baseline,
            line.line.ascent,
            line.line.thickness,
            page.height,
        );
        let y = (page.height - down) as f64 / EMU_PER_PT as f64;
        assert!((glyph.origin[0] - x).abs() < 1e-3 && (glyph.origin[1] - y).abs() < 1e-3);
    }
}

#[test]
fn an_independent_parser_reads_every_kind_of_document_content_in_logical_order() {
    let snapshot = report();
    let mut fonts = fonts();
    let output = DocumentOutput::new(&snapshot, &mut fonts, &options()).unwrap();
    assert_eq!(output.preview().len(), 1);
    let job = output.select(&PageSelection::default()).unwrap();
    let result = job.pdf_with(&PdfOptions::default(), &mut || false).unwrap();
    assert!(result.report.missing_title && !result.report.missing_language);
    assert!(result.report.missing_alternatives.is_empty());
    let file = File::open(result.bytes);
    assert_eq!(
        file.structure(),
        [
            r#"H1["1. Title" Reference["*"]]"#,
            r#"Note[Lbl["* "] P["First"]]"#,
            r#"P["See" Reference["1"] " " Link["site" @https://example.invalid/] ", " zh-CN:"中文" "."]"#,
            r#"Note[Lbl["1 "] P["Note"]]"#,
            r#"L(Decimal)[LI[Lbl["1. "] LBody[P["One"] L(LowerAlpha)[LI[Lbl["a) "] LBody[P["Inner"]]]]]] LI[Lbl["2. "] LBody[P["Two"]]]]"#,
            r#"Table[TR[TH(Column,columns=2)[P["Head"]]] TR[TD(rows=2)[P["A"]] TD[P["B"]]] TR[TD[P["C\n"] P["D"]]]]"#,
            r#"H2["Part"]"#,
            r#"P["Pic" Figure(alt=Red)[] "!"]"#,
        ]
    );
    assert_eq!(file.pages[0].artifacts, "TopEnd");
    assert_eq!(file.bookmarks(), ["1. Title 1", "  Part 1"]);
    assert_eq!(reader::text(&file.catalog().get("Lang").unwrap()), "en-US");
    matches_preview(&file, 0, &output.preview()[0]);
}

#[test]
fn one_paragraph_and_one_table_continue_across_pages_and_a_range_keeps_only_its_part() {
    let mut model = Model::default();
    let id = paragraph(&mut model, "A\nB\nC");
    change(&mut model, id, |p| {
        p.section = Some(Box::new(section(3440, 2094)));
    });
    let mut long = Table::new(4, 1).unwrap();
    for (row, text) in ["H", "1", "2", "3"].into_iter().enumerate() {
        long.set(row as u32, 0, cell(text, 1, 1)).unwrap();
    }
    long.set_document_layout(TableLayout {
        header_rows: 1,
        ..TableLayout::default()
    })
    .unwrap();
    model.insert(Object::Table(long)).unwrap();
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let mut fonts = fonts();
    let output = DocumentOutput::new(&snapshot, &mut fonts, &options()).unwrap();
    let count = output.preview().len();
    assert!(count > 2);
    let all = output.select(&PageSelection::default()).unwrap();
    let file = File::open(all.pdf(&mut || false).unwrap());
    assert_eq!(
        file.structure(),
        [
            r#"P["A\nB\nC"]"#,
            r#"Table[TR[TH(Column)[P["H"]]] TR[TD[P["1"]]] TR[TD[P["2"]]] TR[TD[P["3"]]]]"#,
        ]
    );
    for (index, page) in output.preview().iter().enumerate() {
        matches_preview(&file, index, page);
    }
    let last = PageSelection {
        ranges: std::iter::once(count as u32..=count as u32).collect(),
        parity: PageParity::All,
        allow_clipping: false,
        allow_omissions: false,
    };
    let last = output.select(&last).unwrap();
    let file = File::open(last.pdf(&mut || false).unwrap());
    let lines = file.structure();
    assert_eq!(lines.len(), 1);
    assert!(lines[0].starts_with("Table[") && lines[0].contains(r#"P["3"]"#));
    assert!(!lines[0].contains(r#""H""#) && !lines[0].contains(r#""1""#));
    let text = last.text(&TextOptions::default(), &mut || false).unwrap();
    assert!(!text.bytes.contains(&b'A') && text.bytes.ends_with(b"3\r\n"));
}

#[test]
fn properties_come_from_the_caller_and_invalid_values_are_refused() {
    let snapshot = report();
    let mut fonts = fonts();
    let output = DocumentOutput::new(&snapshot, &mut fonts, &options()).unwrap();
    let job = output.select(&PageSelection::default()).unwrap();
    let mut options = PdfOptions {
        properties: PdfProperties {
            title: Some("A <b> & 中".into()),
            author: Some("EOC".into()),
            created: Some(PdfTime {
                unix_ms: 951_827_696_789,
            }),
            ..PdfProperties::default()
        },
        language: Some("fr".into()),
        ..PdfOptions::default()
    };
    let result = job.pdf_with(&options, &mut || false).unwrap();
    assert!(!result.report.missing_title);
    let file = File::open(result.bytes);
    let info = file.metadata();
    let utf16: Vec<u8> = "\u{feff}A <b> & 中"
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect();
    assert_eq!(info.title.as_deref(), Some(utf16.as_slice()));
    let date = info.creation_date.unwrap();
    assert_eq!((date.year, date.month, date.day), (2000, 2, 29));
    assert_eq!((date.hour, date.minute, date.second), (12, 34, 56));
    let catalog = file.catalog();
    assert_eq!(reader::text(&catalog.get("Lang").unwrap()), "fr");
    let view: hayro_syntax::object::Dict = catalog.get("ViewerPreferences").unwrap();
    assert_eq!(view.get::<bool>("DisplayDocTitle"), Some(true));
    let packet: hayro_syntax::object::Stream = catalog.get("Metadata").unwrap();
    let packet = String::from_utf8(packet.decoded().unwrap().into_owned()).unwrap();
    assert!(packet.contains("A &lt;b&gt; &amp; 中"));
    assert!(packet.contains("2000-02-29T12:34:56Z"));
    options.language = Some("not a tag".into());
    assert_eq!(
        job.pdf_with(&options, &mut || false),
        Err(PdfError::InvalidLanguage)
    );
    options.language = None;
    options.properties.author = Some("\u{1}".into());
    assert_eq!(
        job.pdf_with(&options, &mut || false),
        Err(PdfError::InvalidProperty)
    );
}

/// The Latin sample with a restrictive license and glyphs a quarter wider.
pub fn restricted() -> Arc<[u8]> {
    let mut data = LATIN.to_vec();
    let count = usize::from(u16::from_be_bytes([data[4], data[5]]));
    let find = |data: &[u8], tag: &[u8]| {
        let record = data[12..12 + 16 * count]
            .chunks(16)
            .find(|record| &record[..4] == tag)
            .unwrap();
        u32::from_be_bytes(record[8..12].try_into().unwrap()) as usize
    };
    let at = find(&data, b"OS/2") + 8;
    data[at..at + 2].copy_from_slice(&2u16.to_be_bytes());
    let at = find(&data, b"head") + 18;
    let units = u16::from_be_bytes([data[at], data[at + 1]]);
    data[at..at + 2].copy_from_slice(&(units / 5 * 4).to_be_bytes());
    // Its own family name, so that a request for the free font never gets this one.
    let wide = |name: &str| -> Vec<u8> { name.encode_utf16().flat_map(u16::to_be_bytes).collect() };
    let names = [
        (wide("EOC-Latn"), wide("EOC-Lock")),
        (b"EOC-Latn".to_vec(), b"EOC-Lock".to_vec()),
    ];
    let mut renamed = 0;
    for (old, new) in names {
        while let Some(at) = data.windows(old.len()).position(|part| part == old) {
            data[at..at + new.len()].copy_from_slice(&new);
            renamed += 1;
        }
    }
    assert!(renamed > 0);
    data.into()
}

#[test]
fn a_font_that_forbids_embedding_is_refused_or_replaced_with_a_layout_report() {
    let mut model = Model::default();
    let id = paragraph(&mut model, "many words that wrap at the edge");
    change(&mut model, id, |p| {
        p.section = Some(Box::new(section(3440, 4000)));
    });
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let mut fonts = fonts();
    let locked = fonts.add_embedded_as("Locked", restricted()).unwrap()[0];
    let mut options = options();
    options.default_style.families.insert(0, "Locked".into());
    let before = {
        let output = DocumentOutput::new(&snapshot, &mut fonts, &options).unwrap();
        let job = output.select(&PageSelection::default()).unwrap();
        assert_eq!(
            job.pdf(&mut || false),
            Err(PdfError::EmbeddingDenied(locked))
        );
        output.preview()[0].lines.len()
    };
    let (output, report) =
        DocumentOutput::with_embeddable_fonts(&snapshot, &mut fonts, &options).unwrap();
    assert_eq!(report.replaced.len(), 1);
    assert_eq!(report.replaced[0].font, locked);
    assert_eq!(report.replaced[0].pages, [1]);
    assert_eq!((report.original_pages, report.pages), (1, 1));
    assert_eq!(report.changed, [1]);
    assert_eq!(report.rebroken, [1]);
    assert_eq!(report.replaced[0].replacements.len(), 1);
    assert!(output.preview()[0].lines.len() < before);
    let job = output.select(&PageSelection::default()).unwrap();
    let file = File::open(job.pdf(&mut || false).unwrap());
    matches_preview(&file, 0, &output.preview()[0]);
    drop(output);
    let (_, report) =
        DocumentOutput::with_embeddable_fonts(&snapshot, &mut fonts, &options).unwrap();
    assert!(report.replaced.is_empty() && report.changed.is_empty());
}

#[test]
fn text_output_follows_the_same_order_with_the_chosen_line_ends_and_a_loss_report() {
    let snapshot = report();
    let mut fonts = fonts();
    let output = DocumentOutput::new(&snapshot, &mut fonts, &options()).unwrap();
    let job = output.select(&PageSelection::default()).unwrap();
    let options = TextOptions {
        newline: Newline::Lf,
        bom: false,
    };
    let result = job.text(&options, &mut || false).unwrap();
    assert_eq!(
        std::str::from_utf8(&result.bytes).unwrap(),
        "1. Title*\n* First\nSee1 site, 中文.\n1 Note\n1. One\na) Inner\n2. Two\n\
         Head\nA\tB\n\tC D\nPart\nPic!\n"
    );
    assert_eq!(result.report.version, snapshot.version());
    assert_eq!((result.report.pages, result.report.pictures), (1, 1));
    assert_eq!(result.report.joined_breaks, 1);
    let options = TextOptions {
        newline: Newline::CrLf,
        bom: true,
    };
    let windows = job.text(&options, &mut || false).unwrap();
    assert!(windows.bytes.starts_with(b"\xef\xbb\xbf1. Title*\r\n"));
    assert_eq!(job.text(&options, &mut || true), Err(TextError::Cancelled));
}
