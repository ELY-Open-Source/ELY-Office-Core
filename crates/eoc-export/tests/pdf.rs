#[path = "support/places.rs"]
mod places;
#[path = "support/plain.rs"]
mod plain;
#[path = "pdf/review.rs"]
mod review;

use std::collections::BTreeMap;

use eoc_doc::{OutputPage, PrintOptions, ReviewView};
use eoc_export::{DocumentOutput, OutputError, PageParity, PageSelection, PdfError};
use eoc_model::{
    Break, Comment, CommentTarget, Document, EMU_PER_PT, Format, Model, Object, ObjectId,
    ParagraphFlow, ParagraphProperties, ReferenceKind, TextReference,
};
use eoc_text::{Fonts, TextStyle};

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    for data in [
        include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
        include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf").as_slice(),
        include_bytes!("../../../tests/fixtures/fonts/Hebr/font.ttf").as_slice(),
    ] {
        fonts.add_embedded(data.into()).unwrap();
    }
    fonts
}

fn options() -> PrintOptions {
    PrintOptions {
        default_style: TextStyle {
            families: ["EOC-Latn", "EOC-Hans", "EOC-Hebr"]
                .map(str::to_owned)
                .into(),
            ..TextStyle::default()
        },
        ..PrintOptions::default()
    }
}

fn paragraph(model: &mut Model, text: &str, references: Vec<TextReference>) -> ObjectId {
    let next = !model.order().is_empty();
    let id = model.insert(Object::Paragraph(text.into())).unwrap();
    model
        .set_paragraph_properties(
            id,
            ParagraphProperties {
                flow: ParagraphFlow {
                    page_break_before: next.then_some(true),
                    ..ParagraphFlow::default()
                },
                references,
                ..ParagraphProperties::default()
            },
        )
        .unwrap();
    id
}

fn field(record: &str, key: &str) -> usize {
    record
        .split_once(key)
        .unwrap()
        .1
        .split_ascii_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

fn utf16(hex: &str) -> String {
    assert!(hex.len().is_multiple_of(4));
    let data: Vec<_> = hex
        .as_bytes()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|unit| u16::from_str_radix(std::str::from_utf8(unit).unwrap(), 16).unwrap())
        .collect();
    String::from_utf16(&data).unwrap()
}

// Independently follow the classic xref, page tree, resources, glyph programs and Unicode maps.
struct File<'a> {
    objects: BTreeMap<usize, &'a str>,
    pages: Vec<usize>,
    catalog: &'a str,
}

impl<'a> File<'a> {
    fn open(bytes: &[u8]) -> Self {
        let bytes: &'a [u8] = Box::leak(plain::plain(bytes).into_boxed_slice());
        assert!(bytes.starts_with(b"%PDF-1.7\n%"));
        let ascii = std::str::from_utf8(&bytes[15..]).unwrap();
        let (_, end) = ascii.rsplit_once("\nstartxref\n").unwrap();
        let at: usize = end.strip_suffix("\n%%EOF\n").unwrap().parse().unwrap();
        let tail = std::str::from_utf8(&bytes[at..]).unwrap();
        let (table, trailer) = tail.split_once("trailer\n").unwrap();
        let mut rows = table.split_inclusive('\n');
        assert_eq!(rows.next(), Some("xref\n"));
        let count = field(rows.next().unwrap(), "0 ");
        assert_eq!(field(trailer, "/Size "), count);
        assert_eq!(rows.next(), Some("0000000000 65535 f \n"));
        let mut entries = Vec::new();
        for (i, row) in rows.enumerate() {
            assert_eq!(row.len(), 20);
            assert!(row.ends_with(" 00000 n \n"));
            entries.push((row[..10].parse::<usize>().unwrap(), i + 1));
        }
        assert_eq!(entries.len() + 1, count);
        entries.sort_unstable();
        assert_eq!(entries[0].0, 15);
        entries.push((at, 0));
        let mut objects = BTreeMap::new();
        for pair in entries.windows(2) {
            let (start, id) = pair[0];
            let chunk = std::str::from_utf8(&bytes[start..pair[1].0]).unwrap();
            let record = chunk
                .strip_prefix(&format!("{id} 0 obj\n"))
                .unwrap()
                .strip_suffix("\nendobj\n")
                .unwrap();
            if let Some((dict, stream)) = record.split_once("\nstream\n") {
                assert_eq!(
                    field(dict, "/Length "),
                    stream.strip_suffix("\nendstream").unwrap().len()
                );
            }
            objects.insert(id, record);
        }
        let catalog = objects[&field(trailer, "/Root ")];
        assert!(catalog.contains("/Type /Catalog") && catalog.contains("/Marked true"));
        let structure = objects[&field(catalog, "/StructTreeRoot ")];
        assert!(structure.contains("/Type /StructTreeRoot"));
        assert!(objects[&field(structure, "/ParentTree ")].contains("/Nums ["));
        let tree = objects[&field(catalog, "/Pages ")];
        let kids: Vec<_> = tree
            .split_once("/Kids [")
            .unwrap()
            .1
            .split_once(']')
            .unwrap()
            .0
            .split_ascii_whitespace()
            .collect();
        let count = field(tree, "/Count ");
        assert_eq!(kids.len(), count * 3);
        let mut pages = Vec::new();
        for child in kids.as_chunks::<3>().0 {
            assert_eq!(child[1..], ["0", "R"]);
            let id = child[0].parse::<usize>().unwrap();
            assert!(objects[&id].contains("/Type /Page "));
            assert_eq!(field(objects[&id], "/Parent "), field(catalog, "/Pages "));
            pages.push(id);
        }
        Self {
            objects,
            pages,
            catalog,
        }
    }

    fn stream(&self, id: usize) -> &str {
        self.objects[&id]
            .split_once("\nstream\n")
            .unwrap()
            .1
            .strip_suffix("\nendstream")
            .unwrap()
    }

    fn character(&self, font: usize, code: &str) -> (String, f64) {
        let record = self.objects[&font];
        assert!(record.contains("/Subtype /Type3 "));
        let index = usize::from_str_radix(&code[1..3], 16).unwrap();
        let low = field(record, "/FirstChar ");
        let high = field(record, "/LastChar ");
        assert!((low..=high).contains(&index));
        let widths = record
            .split_once("/Widths [")
            .unwrap()
            .1
            .split_once(']')
            .unwrap()
            .0;
        let width: f64 = widths
            .split_ascii_whitespace()
            .nth(index - low)
            .unwrap()
            .parse()
            .unwrap();
        let program = field(record, &format!("/g{index} "));
        let first = self.stream(program).lines().next().unwrap();
        assert!(first.ends_with(" d1"));
        assert_eq!(
            first
                .split_ascii_whitespace()
                .next()
                .unwrap()
                .parse::<f64>()
                .unwrap(),
            width
        );
        let cmap = self.stream(field(record, "/ToUnicode "));
        let entry = cmap.lines().find(|s| s.starts_with(code)).unwrap();
        let target = entry.split_ascii_whitespace().nth(1).unwrap();
        (utf16(&target[1..target.len() - 1]), width)
    }

    fn verify(&self, number: usize, preview: &OutputPage) -> String {
        let page = self.objects[&self.pages[number]];
        let media = page
            .split_once("/MediaBox [0 0 ")
            .unwrap()
            .1
            .split_once(']')
            .unwrap()
            .0;
        let points = |s: &str| s.parse::<f64>().unwrap() * EMU_PER_PT as f64;
        let mut media = media.split_ascii_whitespace().map(points);
        assert!((media.next().unwrap() - preview.width as f64).abs() < 0.01);
        assert!((media.next().unwrap() - preview.height as f64).abs() < 0.01);
        let content = self.stream(field(page, "/Contents "));
        let mut expected = preview.lines.iter().flat_map(|line| {
            let clusters = line.line.clusters.iter();
            let starts = places::starts(
                preview.width,
                clusters.clone().map(|c| {
                    let look = (c.font, c.x_size_emu, c.size_emu);
                    let drawn = c.glyphs.iter().map(|glyph| glyph.x_advance).sum();
                    let place = [line.x + c.start, c.advance, c.x_size_emu, drawn];
                    (place, &line.text[c.bytes.clone()], look, c.rtl)
                }),
            );
            clusters
                .zip(starts)
                .map(move |(cluster, start)| (line, cluster, start))
        });
        let mut font = None;
        let mut result = String::new();
        for command in content.lines() {
            if command.ends_with(" Tf") {
                let name = command.split_ascii_whitespace().next().unwrap();
                font = Some(field(page, &format!("{name} ")));
                continue;
            }
            if !command.ends_with(" Tj") {
                continue;
            }
            let fields: Vec<_> = command.split_ascii_whitespace().collect();
            let (line, cluster, start) = expected.next().unwrap();
            let (text, width) = self.character(font.unwrap(), fields[7]);
            assert_eq!(fields[6], "Tm");
            assert_eq!(&line.text[cluster.bytes.clone()], text);
            let [wide, high] = [cluster.x_size_emu, cluster.size_emu].map(places::size);
            assert!((points(fields[0]) - wide as f64).abs() < 0.01);
            assert!((points(fields[3]) - high as f64).abs() < 0.01);
            assert!((points(fields[4]) - start as f64).abs() < 0.01);
            let down = places::baseline(
                line.baseline,
                line.line.ascent,
                line.line.thickness,
                preview.height,
            );
            assert!((points(fields[5]) - (preview.height - down) as f64).abs() < 0.01);
            let advance = cluster.advance as f64 * wide as f64 / cluster.x_size_emu as f64;
            assert!((points(fields[0]) * width / 1000.0 - advance).abs() < 0.01);
            result.push_str(&text);
        }
        assert!(expected.next().is_none());
        result
    }
}

#[test]
fn preview_print_and_pdf_share_the_shaped_ligatures_variable_faces_and_logical_reading_order() {
    let mut model = Model::default();
    paragraph(&mut model, "ffi", Vec::new());
    let han = paragraph(&mut model, "初版", Vec::new());
    model
        .set_text_format(
            han,
            0..3,
            Format {
                bold: Some(true),
                color_rgb: Some([255, 0, 0]),
                highlight_rgb: Some([0, 255, 0]),
                ..Format::default()
            },
        )
        .unwrap();
    paragraph(&mut model, "Aאב12B", Vec::new());
    let doc = Document::new(model).unwrap();
    let snapshot = doc.snapshot().unwrap();
    let mut fonts = fonts();
    let output = DocumentOutput::new(&snapshot, &mut fonts, &options()).unwrap();
    let preview = output.preview();
    assert_eq!(preview.len(), 3);
    assert_eq!(preview[0].lines[0].line.clusters.len(), 1);
    let job = output.select(&PageSelection::default()).unwrap();
    assert!(
        job.pages()
            .iter()
            .zip(preview)
            .all(|(a, b)| std::ptr::eq(*a, b))
    );
    let bytes = job.pdf(&mut || false).unwrap();
    let file = File::open(&bytes);
    assert_eq!(file.pages.len(), 3);
    for (index, text) in ["ffi", "初版", "Aאב12B"].into_iter().enumerate() {
        assert_eq!(file.verify(index, &preview[index]), text);
    }
    let bytes = plain::plain(&bytes);
    let source = std::str::from_utf8(&bytes[15..]).unwrap();
    assert!(source.contains("<006600660069>"));
    assert!(source.contains("/ActualText <FEFF004105D005D1003100320042>"));
    assert!(source.contains("0 1 0 rg\n") && source.contains("1 0 0 rg\n"));
    assert!(!source.contains("/Subtype /Image"));
    let subset = output
        .select(&PageSelection {
            ranges: vec![3..=3, 2..=3, 2..=2],
            allow_clipping: false,
            allow_omissions: false,
            parity: PageParity::Even,
        })
        .unwrap();
    let bytes = subset.pdf(&mut || false).unwrap();
    let file = File::open(&bytes);
    assert_eq!(file.pages.len(), 1);
    assert_eq!(file.verify(0, &preview[1]), "初版");
    let bytes = plain::plain(&bytes);
    let source = std::str::from_utf8(&bytes[15..]).unwrap();
    assert!(!source.contains("<006600660069>") && !source.contains("05D0"));
    assert_eq!(doc.snapshot().unwrap().version(), snapshot.version());
}

#[test]
fn selections_validate_all_endpoints_before_filtering_and_hold_the_preview_revision() {
    let mut model = Model::default();
    let first = paragraph(&mut model, "A", Vec::new());
    paragraph(&mut model, "B", Vec::new());
    paragraph(&mut model, "D", Vec::new());
    let doc = Document::new(model).unwrap();
    let initial = doc.snapshot().unwrap();
    let mut fonts = fonts();
    let output = DocumentOutput::new(&initial, &mut fonts, &options()).unwrap();
    let selection = |ranges| {
        output.select(&PageSelection {
            ranges,
            allow_clipping: false,
            allow_omissions: false,
            parity: PageParity::Odd,
        })
    };
    for invalid in [
        0..=1,
        std::ops::RangeInclusive::new(3, 2),
        2..=4,
        1..=u32::MAX,
    ] {
        assert!(matches!(
            selection(vec![1..=1, invalid]),
            Err(OutputError::InvalidRange)
        ));
    }
    assert!(matches!(
        selection(std::iter::once(2..=2).collect()),
        Err(OutputError::EmptySelection)
    ));
    let job = selection(vec![3..=3, 1..=1, 1..=2, 1..=1]).unwrap();
    assert_eq!(
        job.pages().iter().map(|p| p.physical).collect::<Vec<_>>(),
        [1, 3]
    );
    let next = doc
        .edit(initial.version(), |tx| {
            tx.replace(first, Object::Paragraph("8000".into()))
        })
        .unwrap();
    assert_ne!(next.version(), job.snapshot().version());
    assert_eq!(job.snapshot().version(), initial.version());
    let stats = output.statistics().unwrap();
    assert_eq!((stats.pages, stats.characters), (Some(3), 3));
    let bytes = job.pdf(&mut || false).unwrap();
    let pdf = File::open(&bytes);
    assert_eq!(pdf.pages.len(), 2);
    assert_eq!(pdf.verify(0, job.pages()[0]), "A");
    assert_eq!(pdf.verify(1, job.pages()[1]), "D");
    assert_eq!(doc.snapshot().unwrap().version(), next.version());
}

#[test]
fn cancelling_before_during_or_after_writing_exposes_no_partial_bytes_and_does_not_consume_the_job()
{
    let mut model = Model::default();
    paragraph(&mut model, "A", Vec::new());
    paragraph(&mut model, "B", Vec::new());
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let mut fonts = fonts();
    let output = DocumentOutput::new(&snapshot, &mut fonts, &options()).unwrap();
    let job = output.select(&PageSelection::default()).unwrap();
    let mut checks = 0;
    let bytes = job
        .pdf(&mut || {
            checks += 1;
            false
        })
        .unwrap();
    assert!(checks > 4);
    for stop in [1, checks / 2, checks] {
        let mut count = 0;
        let result = job.pdf(&mut || {
            count += 1;
            count == stop
        });
        assert_eq!(result, Err(PdfError::Cancelled));
        assert_eq!(count, stop);
    }
    assert_eq!(job.pdf(&mut || false).unwrap(), bytes);
    assert_eq!(job.snapshot().version(), snapshot.version());
}

#[test]
fn only_selected_bookmarks_are_included_and_links_use_printed_source_positions() {
    let mut model = Model::default();
    let id = paragraph(
        &mut model,
        "A B",
        vec![
            TextReference {
                bytes: 0..1,
                kind: ReferenceKind::Bookmark("P1".into()),
            },
            TextReference {
                bytes: 0..1,
                kind: ReferenceKind::Hyperlink("#P2".into()),
            },
            TextReference {
                bytes: 2..3,
                kind: ReferenceKind::Hyperlink("https://example.invalid/".into()),
            },
        ],
    );
    paragraph(
        &mut model,
        "C",
        vec![TextReference {
            bytes: 0..1,
            kind: ReferenceKind::Bookmark("P2".into()),
        }],
    );
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let mut fonts = fonts();
    let output = DocumentOutput::new(&snapshot, &mut fonts, &options()).unwrap();
    let bytes = output
        .select(&PageSelection::default())
        .unwrap()
        .pdf(&mut || false)
        .unwrap();
    let file = File::open(&bytes);
    let outlines = file.objects[&field(file.catalog, "/Outlines ")];
    assert_eq!(field(outlines, "/Count "), 2);
    let first = file.objects[&field(outlines, "/First ")];
    let last = file.objects[&field(outlines, "/Last ")];
    assert!(first.contains("/Title <FEFF00500031>"));
    assert!(last.contains("/Title <FEFF00500032>"));
    assert_eq!(field(first, "/Dest ["), file.pages[0]);
    assert_eq!(field(last, "/Dest ["), file.pages[1]);
    let links: Vec<_> = file
        .objects
        .values()
        .filter(|s| s.contains("/Subtype /Link "))
        .collect();
    assert_eq!(links.len(), 2);
    assert_eq!(field(links[0], "/Dest ["), file.pages[1]);
    assert!(links[1].contains("/URI <68747470733A2F2F6578616D706C652E696E76616C69642F>"));
    assert!(
        links
            .iter()
            .all(|item| item.contains("/StructParent ") && item.contains("/Rect ["))
    );
    let first_page = output
        .select(&PageSelection {
            parity: PageParity::Odd,
            ..PageSelection::default()
        })
        .unwrap();
    assert_eq!(
        first_page.pdf(&mut || false),
        Err(PdfError::MissingDestination(id))
    );
    let last_page = output
        .select(&PageSelection {
            parity: PageParity::Even,
            ..PageSelection::default()
        })
        .unwrap();
    let selected = plain::plain(&last_page.pdf(&mut || false).unwrap());
    let selected = std::str::from_utf8(&selected[15..]).unwrap();
    assert!(!selected.contains("/URI ") && !selected.contains("/Title <FEFF00500031>"));
    assert!(selected.contains("/Title <FEFF00500032>"));
}

#[test]
fn a_link_and_bookmark_inside_a_ligature_use_its_grapheme_stops() {
    let mut model = Model::default();
    paragraph(
        &mut model,
        "ffi",
        vec![
            TextReference {
                bytes: 1..2,
                kind: ReferenceKind::Bookmark("P1".into()),
            },
            TextReference {
                bytes: 1..2,
                kind: ReferenceKind::Hyperlink("#P1".into()),
            },
        ],
    );
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let mut fonts = fonts();
    let output = DocumentOutput::new(&snapshot, &mut fonts, &options()).unwrap();
    let page = &output.preview()[0];
    let line = &page.lines[0];
    let [cluster] = line.line.clusters.as_slice() else {
        panic!()
    };
    assert_eq!(cluster.graphemes, 0..3);
    let start = (line.x + cluster.start) as f64;
    let width = cluster.advance as f64 / 3.0;
    let bytes = output
        .select(&PageSelection::default())
        .unwrap()
        .pdf(&mut || false)
        .unwrap();
    let file = File::open(&bytes);
    assert_eq!(file.verify(0, page), "ffi");
    let outlines = file.objects[&field(file.catalog, "/Outlines ")];
    let bookmark = file.objects[&field(outlines, "/First ")];
    let link = file
        .objects
        .values()
        .find(|s| s.contains("/Subtype /Link "))
        .unwrap();
    let emu = |value: &str| value.parse::<f64>().unwrap() * EMU_PER_PT as f64;
    for record in [bookmark, *link] {
        let x = record
            .split_once("/XYZ ")
            .unwrap()
            .1
            .split_ascii_whitespace()
            .next()
            .unwrap();
        assert!((emu(x) - start - width).abs() < 0.01);
    }
    let mut rect = link
        .split_once("/Rect [")
        .unwrap()
        .1
        .split_ascii_whitespace()
        .map(emu);
    assert!((rect.next().unwrap() - start - width).abs() < 0.01);
    assert!((rect.nth(1).unwrap() - start - 2.0 * width).abs() < 0.01);
}

#[test]
fn a_terminal_bookmark_belongs_only_to_the_empty_line_after_a_page_break() {
    let mut model = Model::default();
    let id = paragraph(
        &mut model,
        "A\n",
        vec![TextReference {
            bytes: 2..2,
            kind: ReferenceKind::Bookmark("P1".into()),
        }],
    );
    let mut props = model.paragraph_properties(id).unwrap().clone();
    props.breaks.push((1, Break::Page));
    model.set_paragraph_properties(id, props).unwrap();
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let mut fonts = fonts();
    let output = DocumentOutput::new(&snapshot, &mut fonts, &options()).unwrap();
    let pages = output.preview();
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[0].lines[0].source, Some(0..2));
    assert_eq!(pages[1].lines[0].source, Some(2..2));
    for (parity, target) in [
        (PageParity::All, Some(1)),
        (PageParity::Odd, None),
        (PageParity::Even, Some(0)),
    ] {
        let job = output
            .select(&PageSelection {
                parity,
                ..PageSelection::default()
            })
            .unwrap();
        let bytes = job.pdf(&mut || false).unwrap();
        let file = File::open(&bytes);
        let Some(index) = target else {
            assert!(!file.catalog.contains("/Outlines "));
            continue;
        };
        let outlines = file.objects[&field(file.catalog, "/Outlines ")];
        assert_eq!(field(outlines, "/Count "), 1);
        let bookmark = file.objects[&field(outlines, "/First ")];
        assert_eq!(field(bookmark, "/Dest ["), file.pages[index]);
        assert_eq!(file.verify(index, &pages[1]), "");
    }
}

#[test]
fn revision_and_comment_choices_also_control_the_embedded_unicode_maps() {
    let mut model = Model::default();
    let id = paragraph(&mut model, "A", Vec::new());
    let doc = Document::new(model).unwrap();
    let base = doc.snapshot().unwrap();
    let changed = doc
        .track_text(base.version(), id, 0..1, "B", "EOC", Some(0))
        .unwrap();
    let annotated = doc
        .edit(changed.version(), |tx| {
            tx.insert_comment(Comment {
                target: CommentTarget::Text {
                    paragraph: id,
                    bytes: 0..1,
                },
                author: "EOC".into(),
                created_unix_ms: 1,
                text: "X".into(),
            })?;
            Ok(())
        })
        .unwrap();
    let mut fonts = fonts();
    for (review, comments, text) in [
        (ReviewView::Original, false, "A"),
        (ReviewView::Final, false, "B"),
        (ReviewView::Markup, true, "ABEOC\tX"),
    ] {
        let options = PrintOptions {
            review,
            comments,
            ..options()
        };
        let output = DocumentOutput::new(&annotated, &mut fonts, &options).unwrap();
        let bytes = output
            .select(&PageSelection::default())
            .unwrap()
            .pdf(&mut || false)
            .unwrap();
        let file = File::open(&bytes);
        assert_eq!(file.verify(0, &output.preview()[0]), text);
        let bytes = plain::plain(&bytes);
        let source = std::str::from_utf8(&bytes[15..]).unwrap();
        assert_eq!(source.contains("<0058>"), comments);
        assert_eq!(source.contains("<0041>"), review != ReviewView::Final);
        assert_eq!(source.contains("<0042>"), review != ReviewView::Original);
    }
    assert_eq!(doc.snapshot().unwrap().version(), annotated.version());
}

#[test]
fn a_colored_formula_keeps_the_preview_paths_reading_order_and_linear_alternative() {
    use eoc_model::{Equation, Style};

    let mut model = Model::default();
    paragraph(&mut model, "A", Vec::new());
    model.insert(Object::Paragraph("B".into())).unwrap();
    let id = model
        .insert(Object::Equation(Equation::Fraction {
            numerator: Equation::Atom("13".into()).into(),
            denominator: Equation::Radical {
                degree: None,
                radicand: Equation::Atom("g".into()).into(),
            }
            .into(),
        }))
        .unwrap();
    model.move_to(id, 1).unwrap();
    let style = model
        .insert_style(Style {
            parent: None,
            format: Format {
                color_rgb: Some([255, 0, 0]),
                ..Format::default()
            },
        })
        .unwrap();
    model.set_style(id, Some(style)).unwrap();
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let mut fonts = fonts();
    let output = DocumentOutput::new(&snapshot, &mut fonts, &options()).unwrap();
    assert_eq!(output.preview().len(), 1);
    let page = &output.preview()[0];
    assert_eq!(page.equations.len(), 1);
    let item = &page.equations[0];
    assert_eq!(item.object, id);
    assert_eq!(item.color, [255, 0, 0]);
    assert_eq!(item.y + item.layout.baseline_emu(), item.baseline);
    assert!(page.lines[0].baseline < item.baseline && item.baseline < page.lines[1].baseline);
    let job = output.select(&PageSelection::default()).unwrap();
    let mut checks = 0;
    let bytes = job
        .pdf(&mut || {
            checks += 1;
            false
        })
        .unwrap();
    let file = File::open(&bytes);
    assert_eq!(file.verify(0, page), "AB");
    assert!(
        file.objects
            .values()
            .all(|value| !value.contains("/Subtype /Image"))
    );
    let stream = file.stream(field(file.objects[&file.pages[0]], "/Contents "));
    let (before, rest) = stream.split_once("/Formula << /MCID 1 >> BDC\n").unwrap();
    let (formula, after) = rest.split_once("EMC\n").unwrap();
    assert!(before.contains(" Tj\n") && after.contains(" Tj\n"));
    assert!(formula.starts_with("1 0 0 rg\n"));
    assert!(!formula.contains(" Tj\n"));
    assert!(formula.contains(" c\n"));
    assert_eq!(formula.lines().filter(|&s| s == "f").count(), 6);

    // The first nonzero fill is the fraction bar. Compare in preview coordinates.
    let points: Vec<_> = formula
        .lines()
        .take_while(|&s| s != "f")
        .filter(|s| s.ends_with(" m") || s.ends_with(" l"))
        .map(|s| {
            let mut pair = s
                .split_ascii_whitespace()
                .map(|v| v.parse::<f64>().unwrap());
            let x = pair.next().unwrap() * EMU_PER_PT as f64 - item.x as f64;
            let y = (page.height - item.y) as f64 - pair.next().unwrap() * EMU_PER_PT as f64;
            (x, y)
        })
        .collect();
    let numerator = item.layout.bounds(&[0]).unwrap();
    let denominator = item.layout.bounds(&[1]).unwrap();
    assert!(points.len() >= 4);
    assert!(points.iter().any(|p| p.0.abs() < 0.01));
    assert!(
        points
            .iter()
            .any(|p| (p.0 - item.layout.width_emu() as f64).abs() < 0.01)
    );
    assert!(points.iter().all(|p| {
        p.1 > (numerator.top_emu + numerator.height_emu) as f64 && p.1 < denominator.top_emu as f64
    }));
    let structure = file
        .objects
        .values()
        .find(|s| s.contains("/S /Formula "))
        .unwrap();
    let alt = structure
        .split_once("/Alt <FEFF")
        .unwrap()
        .1
        .split_once('>')
        .unwrap()
        .0;
    assert_eq!(utf16(alt), "(13)/(√(g))");
    let mut current = 0;
    assert_eq!(
        job.pdf(&mut || {
            current += 1;
            current == checks / 2
        }),
        Err(PdfError::Cancelled)
    );
    assert_eq!(job.pdf(&mut || false).unwrap(), bytes);
}

#[test]
fn exact_height_clipping_and_annotation_use_one_measured_baseline() {
    let mut model = Model::default();
    let id = paragraph(
        &mut model,
        "A",
        vec![TextReference {
            bytes: 0..1,
            kind: ReferenceKind::Hyperlink("https://example.invalid/".into()),
        }],
    );
    let mut props = model.paragraph_properties(id).unwrap().clone();
    props.flow.line = Some(eoc_model::LineSpacing::Exact(120));
    model.set_paragraph_properties(id, props).unwrap();
    model.insert(Object::Paragraph("B".into())).unwrap();
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let mut fonts = fonts();
    let output = DocumentOutput::new(&snapshot, &mut fonts, &options()).unwrap();
    let preview = &output.preview()[0];
    let line = &preview.lines[0];
    assert!(line.clip && !preview.lines[1].clip);
    assert_eq!(line.line.thickness, 6 * EMU_PER_PT);
    let top = preview.height - line.baseline + line.line.ascent;
    let bottom = top - line.line.thickness;
    assert!(matches!(output.select(&PageSelection::default()),
        Err(eoc_export::OutputError::BodyOverflow { physical:1, first, .. })
        if first.object == id && first.bytes == (0..1) && first.cause == eoc_doc::OverflowCause::ExactLine));
    let job = output
        .select(&PageSelection {
            allow_clipping: true,
            ..PageSelection::default()
        })
        .unwrap();
    let bytes = job.pdf(&mut || false).unwrap();
    let file = File::open(&bytes);
    assert_eq!(file.verify(0, preview), "AB");
    let content = file.stream(field(file.objects[&file.pages[0]], "/Contents "));
    assert_eq!(content.matches(" re W n\n").count(), 1);
    let (clipped, after) = content.split_once("\nQ\n").unwrap();
    assert!(after.contains(" Tj\n"));
    let emu = |s: &str| s.parse::<f64>().unwrap() * EMU_PER_PT as f64;
    let clip = clipped
        .split_once("\nq\n")
        .unwrap()
        .1
        .split_once(" re W n")
        .unwrap()
        .0;
    let coords: Vec<_> = clip.split_ascii_whitespace().map(emu).collect();
    assert_eq!(coords.len(), 4);
    for (value, expected) in coords
        .iter()
        .zip([0, bottom, preview.width, line.line.thickness])
    {
        assert!((value - expected as f64).abs() < 0.01);
    }
    let link = file
        .objects
        .values()
        .find(|s| s.contains("/Subtype /Link "))
        .unwrap();
    let rect = link
        .split_once("/Rect [")
        .unwrap()
        .1
        .split_once(']')
        .unwrap()
        .0;
    let coords: Vec<_> = rect.split_ascii_whitespace().map(emu).collect();
    assert!((coords[1] - bottom as f64).abs() < 0.01);
    assert!((coords[3] - top as f64).abs() < 0.01);
}

#[test]
fn overflowing_text_box_reports_unprinted_utf8_and_only_blocks_affected_pages() {
    use eoc_model::{Drawing, Shape};
    let mut model = Model::default();
    paragraph(&mut model, "A", vec![]);
    paragraph(&mut model, "B", vec![]);
    let full = "X\n中\nZ";
    let id = model
        .insert(Object::Drawing(Drawing {
            left_emu: 90 * EMU_PER_PT,
            top_emu: 120 * EMU_PER_PT,
            width_emu: (80 * EMU_PER_PT) as u64,
            height_emu: (17 * EMU_PER_PT) as u64,
            shape: Shape::TextBox(full.into()),
        }))
        .unwrap();
    let document = Document::new(model).unwrap();
    let snap = document.snapshot().unwrap();
    let mut catalog = fonts();
    let original = DocumentOutput::new(&snap, &mut catalog, &options()).unwrap();
    assert_eq!(original.preview().len(), 2);
    let lost = &original.preview()[1].overflow;
    assert_eq!(lost.len(), 1);
    assert_eq!(lost[0].object, id);
    assert_eq!(lost[0].cause, eoc_doc::OverflowCause::TextBox);
    assert_eq!(&full[lost[0].bytes.clone()], "中\nZ");
    assert!(
        matches!(original.select(&PageSelection::default()),Err(OutputError::BodyOverflow{physical:2,first,..}) if first==lost[0])
    );
    let odd = original
        .select(&PageSelection {
            parity: PageParity::Odd,
            ..PageSelection::default()
        })
        .unwrap();
    let bytes = odd.pdf(&mut || false).unwrap();
    assert_eq!(File::open(&bytes).verify(0, &original.preview()[0]), "A");
    let allowed = original
        .select(&PageSelection {
            allow_clipping: true,
            ..PageSelection::default()
        })
        .unwrap();
    let bytes = allowed.pdf(&mut || false).unwrap();
    let clipped = File::open(&bytes).verify(1, &original.preview()[1]);
    assert_eq!(clipped.trim_end(), "BX");
    assert!(!clipped.contains('中'));
    let mut expanded_catalog = fonts();
    let expanded = DocumentOutput::new(
        &snap,
        &mut expanded_catalog,
        &PrintOptions {
            show_full_content: true,
            ..options()
        },
    )
    .unwrap();
    assert!(
        expanded
            .preview()
            .iter()
            .all(|page| page.overflow.is_empty())
    );
    let bytes = expanded
        .select(&PageSelection::default())
        .unwrap()
        .pdf(&mut || false)
        .unwrap();
    let expanded_pdf = File::open(&bytes);
    let text = expanded
        .preview()
        .iter()
        .enumerate()
        .map(|(i, p)| expanded_pdf.verify(i, p))
        .collect::<String>();
    assert_eq!(text.replace('\n', ""), "ABX中Z");
    let latest = document.snapshot().unwrap();
    assert_eq!(snap.version(), latest.version());
    assert_eq!(
        eoc_model::EditTarget::Object(id)
            .text(latest.model())
            .unwrap(),
        full
    );
    assert_eq!(original.preview()[1].overflow, lost.as_slice());
}

#[test]
fn full_content_preview_relaxes_exact_line_clipping_for_this_output_only() {
    let mut model = Model::default();
    let id = paragraph(&mut model, "ABC", vec![]);
    let mut props = model.paragraph_properties(id).unwrap().clone();
    props.flow.line = Some(eoc_model::LineSpacing::Exact(60));
    model.set_paragraph_properties(id, props).unwrap();
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let mut catalog = fonts();
    let expanded = DocumentOutput::new(
        &snapshot,
        &mut catalog,
        &PrintOptions {
            show_full_content: true,
            ..options()
        },
    )
    .unwrap();
    let page = &expanded.preview()[0];
    assert!(page.overflow.is_empty() && !page.lines[0].clip);
    assert!(page.lines[0].line.thickness > 3 * EMU_PER_PT);
    let bytes = expanded
        .select(&PageSelection::default())
        .unwrap()
        .pdf(&mut || false)
        .unwrap();
    assert_eq!(File::open(&bytes).verify(0, page), "ABC");
    assert_eq!(
        snapshot.model().paragraph_properties(id).unwrap().flow.line,
        Some(eoc_model::LineSpacing::Exact(60))
    );
}
