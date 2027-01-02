use eoc::doc::PrintOptions;
use eoc::export::{DocumentOutput, OutputError, PageSelection};
use eoc::model::{
    Cell, Comment, CommentTarget, Crop, DocumentId, Drawing, EditTarget, Format, HeaderFooter,
    HeaderRun, NamedStyle, Note, Object, ObjectId, ParagraphFlow, ParagraphProperties, Picture,
    ReferenceKind, Section, Shape, Snapshot, Style, StyleKind, Table, TableLayout, TextReference,
};
use eoc::render::{ImageFormat, picture_data};
use eoc::{
    Conformance::{Strict, Transitional},
    DocumentDependencyKind as Kind, DocumentOmission, DocumentRangeOptions, DocumentSelection,
    FileError,
    FileFormat::{self, Docx, Odt},
    Input,
    OdfVersion::{V1_2, V1_3, V1_4, V1_4Extended},
    SaveTarget, Session,
};
use eoc_text::{Fonts, TextStyle};

#[path = "range_support/pdf.rs"]
mod pdf_reader;
#[path = "range_support/scan.rs"]
mod scan;

const FORMATS: [FileFormat; 6] = [
    Docx(Strict),
    Docx(Transitional),
    Odt(V1_2),
    Odt(V1_3),
    Odt(V1_4),
    Odt(V1_4Extended),
];
const FIRST: &str = "746185001";
const CHOSEN: &str = "746185002";
const LAST: &str = "746185003";
const HIDDEN: &str = "746185004";
const MARK: &str = "Secret746185005";
const STYLE: &str = "Secret746185006";
const NOTE: &str = "746185007";
const REMARK: &str = "746185008";
const PRIVATE_REMARK: &str = "746185009";
const TAIL: &str = "746185013";

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    for data in [
        include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
        include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf").as_slice(),
    ] {
        fonts.add_embedded(data.into()).unwrap();
    }
    fonts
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

fn pages(snapshot: &Snapshot, pages: &[u32]) -> DocumentSelection {
    let mut fonts = fonts();
    let output = DocumentOutput::new(snapshot, &mut fonts, &options()).unwrap();
    output
        .range(&PageSelection {
            ranges: pages.iter().map(|&p| p..=p).collect(),
            ..PageSelection::default()
        })
        .unwrap()
}

fn reopen(bytes: &[u8], target: FileFormat) -> Snapshot {
    let mut session = Session::default();
    let id = session.open_bytes(bytes).unwrap();
    assert_eq!(session.input(id).unwrap(), Input::Document(target));
    session.document(id).unwrap().snapshot().unwrap()
}

fn texts(snapshot: &Snapshot) -> Vec<&str> {
    let model = snapshot.model();
    model
        .order()
        .iter()
        .filter_map(|&id| match model.object(id).unwrap() {
            Object::Paragraph(text) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn next_page() -> ParagraphFlow {
    ParagraphFlow {
        page_break_before: Some(true),
        ..ParagraphFlow::default()
    }
}

fn remark(paragraph: ObjectId, bytes: std::ops::Range<usize>, text: &str) -> Comment {
    Comment {
        target: CommentTarget::Text { paragraph, bytes },
        author: "EOC".into(),
        text: text.into(),
        created_unix_ms: 1_714_000_000_000,
    }
}

/// Three pages. The middle one is what the tests select.
fn source(session: &mut Session<'_>, format: FileFormat) -> DocumentId {
    let id = session.create(format).unwrap();
    let doc = session.document(id).unwrap();
    let start = doc.snapshot().unwrap();
    let first = start.model().order()[0];
    let comments = !matches!(format, Odt(V1_2 | V1_3));
    let edited = doc
        .edit(start.version(), |tx| {
            let style = tx.insert_named_style(
                NamedStyle::new(STYLE, StyleKind::Paragraph),
                Style::default(),
            )?;
            tx.replace(first, Object::Paragraph(FIRST.into()))?;
            tx.set_style(first, Some(style))?;
            tx.set_paragraph_properties(
                first,
                ParagraphProperties {
                    references: vec![TextReference {
                        bytes: 0..FIRST.len(),
                        kind: ReferenceKind::Bookmark(MARK.into()),
                    }],
                    ..ParagraphProperties::default()
                },
            )?;
            let middle = tx.insert(Object::Paragraph(format!("{CHOSEN}{HIDDEN}")))?;
            tx.set_text_format(
                middle,
                CHOSEN.len()..CHOSEN.len() + HIDDEN.len(),
                Format {
                    hidden: Some(true),
                    ..Format::default()
                },
            )?;
            tx.set_paragraph_properties(
                middle,
                ParagraphProperties {
                    flow: next_page(),
                    ..ParagraphProperties::default()
                },
            )?;
            let last = tx.insert(Object::Paragraph(LAST.into()))?;
            tx.set_paragraph_properties(
                last,
                ParagraphProperties {
                    flow: next_page(),
                    references: vec![TextReference {
                        bytes: 1..1,
                        kind: ReferenceKind::Footnote(Note {
                            citation: None,
                            body: NOTE.into(),
                            format: Default::default(),
                        }),
                    }],
                    ..ParagraphProperties::default()
                },
            )?;
            // The writer does not store a comment and a note in the same paragraph.
            let tail = tx.insert(Object::Paragraph(TAIL.into()))?;
            if comments {
                tx.insert_comment(remark(middle, 0..3, REMARK))?;
                tx.insert_comment(remark(tail, 0..1, PRIVATE_REMARK))?;
            }
            Ok(())
        })
        .unwrap();
    let bytes = session.encode(&edited, SaveTarget::NewFile).unwrap();
    for value in [FIRST, LAST, HIDDEN, MARK, STYLE, NOTE] {
        assert!(scan::find(&bytes, value).is_some(), "{format:?} {value}");
    }
    session.close(id).unwrap();
    session.open_bytes(&bytes).unwrap()
}

#[test]
fn one_page_leaves_no_trace_of_its_neighbours_in_any_format_pair() {
    for from in FORMATS {
        let mut session = Session::default();
        let id = source(&mut session, from);
        let doc = session.document(id).unwrap();
        let snap = doc.snapshot().unwrap();
        let middle = snap.model().order()[1];
        let commented = snap.model().comments().next().is_some();
        for target in [from, Docx(Transitional), Odt(V1_4Extended)] {
            let plan = session
                .plan_document_range(&snap, pages(&snap, &[2]), target, Default::default())
                .unwrap();
            assert_eq!(plan.dependencies(), [], "{from:?} {target:?}");
            assert!(
                plan.omitted()
                    .contains(&DocumentOmission::HiddenText(middle))
            );
            assert_eq!(
                plan.omitted()
                    .iter()
                    .any(|o| matches!(o, DocumentOmission::Comment(_))),
                commented
            );
            let bytes = plan.encode().unwrap();
            scan::absent(
                &bytes,
                &[
                    FIRST,
                    LAST,
                    HIDDEN,
                    MARK,
                    STYLE,
                    NOTE,
                    REMARK,
                    PRIVATE_REMARK,
                ],
            );
            assert_eq!(texts(&reopen(&bytes, target)), [CHOSEN]);
        }
        let options = DocumentRangeOptions {
            hidden: true,
            comments: commented,
        };
        let bytes = session
            .plan_document_range(&snap, pages(&snap, &[2]), from, options)
            .unwrap()
            .encode()
            .unwrap();
        scan::absent(&bytes, &[FIRST, LAST, TAIL, NOTE, PRIVATE_REMARK]);
        assert!(scan::find(&bytes, HIDDEN).is_some());
        assert_eq!(scan::find(&bytes, REMARK).is_some(), commented);
        assert_eq!(doc.snapshot().unwrap().version(), snap.version());
        assert!(!doc.needs_write(&snap).unwrap());
    }
}

#[test]
fn separate_pages_keep_their_order_and_start_on_new_pages() {
    for format in [Docx(Strict), Odt(V1_4)] {
        let mut session = Session::default();
        let id = source(&mut session, format);
        let snap = session.document(id).unwrap().snapshot().unwrap();
        let plan = session
            .plan_document_range(&snap, pages(&snap, &[1, 3]), format, Default::default())
            .unwrap();
        assert_eq!(plan.dependencies(), []);
        let bytes = plan.encode().unwrap();
        scan::absent(&bytes, &[CHOSEN, HIDDEN, MARK]);
        assert!(scan::find(&bytes, NOTE).is_some());
        let copy = reopen(&bytes, format);
        assert_eq!(texts(&copy), [FIRST, LAST, TAIL]);
        let mut fonts = fonts();
        let output = DocumentOutput::new(&copy, &mut fonts, &options()).unwrap();
        assert_eq!(output.preview().len(), 2);
    }
}

#[test]
fn a_paragraph_cut_by_the_page_edge_keeps_only_the_printed_lines() {
    let mut session = Session::default();
    let id = session.create(Docx(Transitional)).unwrap();
    let doc = session.document(id).unwrap();
    let start = doc.snapshot().unwrap();
    let first = start.model().order()[0];
    let text: String = (0..2400).map(|i| format!("{i:05} ")).collect();
    let snap = doc
        .edit(start.version(), |tx| {
            tx.replace(first, Object::Paragraph(text.clone()))
        })
        .unwrap();
    let mut fonts = fonts();
    let output = DocumentOutput::new(&snap, &mut fonts, &options()).unwrap();
    let count = output.preview().len() as u32;
    assert!(count > 2);
    let mut joined = String::new();
    for page in 1..=count {
        let plan = session
            .plan_document_range(
                &snap,
                pages(&snap, &[page]),
                Docx(Transitional),
                Default::default(),
            )
            .unwrap();
        assert_eq!(plan.dependencies(), []);
        let bytes = plan.encode().unwrap();
        if page != 1 {
            scan::absent(&bytes, &["00000 "]);
        }
        if page != count {
            scan::absent(&bytes, &["02399 "]);
        }
        joined.push_str(texts(&reopen(&bytes, Docx(Transitional)))[0]);
    }
    assert_eq!(joined.replace(' ', ""), text.replace(' ', ""));
}

#[test]
fn links_to_other_pages_are_listed_then_widened_or_flattened() {
    for format in [Docx(Transitional), Odt(V1_4)] {
        let mut session = Session::default();
        let id = source(&mut session, format);
        let doc = session.document(id).unwrap();
        let base = doc.snapshot().unwrap();
        let middle = base.model().order()[1];
        let snap = doc
            .edit(base.version(), |tx| {
                let mut props = tx.model().paragraph_properties(middle)?.clone();
                props.references = vec![TextReference {
                    bytes: 0..3,
                    kind: ReferenceKind::Hyperlink(format!("#{MARK}")),
                }];
                tx.set_paragraph_properties(middle, props)
            })
            .unwrap();
        let plan = session
            .plan_document_range(&snap, pages(&snap, &[2]), format, Default::default())
            .unwrap();
        assert_eq!(plan.dependencies().len(), 1);
        assert_eq!(plan.dependencies()[0].object, Some(middle));
        assert_eq!(plan.dependencies()[0].kind, Kind::Bookmark(MARK.into()));
        assert_eq!(plan.encode(), Err(FileError::Unrepresentable));
        let flat = plan.encode_flattened().unwrap();
        scan::absent(&flat, &[FIRST, MARK, LAST]);
        assert_eq!(texts(&reopen(&flat, format)), [CHOSEN]);
        let wide = plan.widen().unwrap();
        assert_eq!(wide.dependencies(), []);
        let live = wide.encode().unwrap();
        scan::absent(&live, &[LAST, TAIL, NOTE, HIDDEN]);
        assert!(scan::find(&live, MARK).is_some());
        assert_eq!(texts(&reopen(&live, format)), [FIRST, CHOSEN]);
        assert_eq!(doc.snapshot().unwrap().version(), snap.version());
    }
}

#[test]
fn only_header_variants_printed_on_the_pages_are_written() {
    const COVER: &str = "746185010";
    const USUAL: &str = "746185011";
    for format in [Docx(Transitional), Odt(V1_4)] {
        let mut session = Session::default();
        let id = source(&mut session, format);
        let doc = session.document(id).unwrap();
        let base = doc.snapshot().unwrap();
        let first = base.model().order()[0];
        let run = |text: &str| Some(vec![HeaderRun::Text(text.into())]);
        let snap = doc
            .edit(base.version(), |tx| {
                let mut props = tx.model().paragraph_properties(first)?.clone();
                props.section = Some(Box::new(Section {
                    different_first: true,
                    header: HeaderFooter {
                        first: run(COVER),
                        odd: run(USUAL),
                        even: None,
                    },
                    ..Section::default()
                }));
                tx.set_paragraph_properties(first, props)
            })
            .unwrap();
        for (page, shown, private) in [(1, COVER, USUAL), (2, USUAL, COVER)] {
            let plan = session
                .plan_document_range(&snap, pages(&snap, &[page]), format, Default::default())
                .unwrap();
            assert_eq!(plan.dependencies(), []);
            let bytes = plan.encode().unwrap();
            scan::absent(&bytes, &[private]);
            assert!(scan::find(&bytes, shown).is_some(), "{format:?} {page}");
        }
    }
}

#[test]
fn a_later_section_without_headers_stays_exportable_and_inherits_none() {
    const USUAL: &str = "746185011";
    for headed in [false, true] {
        let mut session = Session::default();
        let id = source(&mut session, Docx(Transitional));
        let doc = session.document(id).unwrap();
        let base = doc.snapshot().unwrap();
        let order = base.model().order().to_vec();
        let run = |text: &str| Some(vec![HeaderRun::Text(text.into())]);
        let snap = doc
            .edit(base.version(), |tx| {
                let paragraphs = order
                    .iter()
                    .filter(|&&id| matches!(base.model().object(id), Ok(Object::Paragraph(_))));
                for (index, &id) in paragraphs.enumerate().take(2) {
                    if index == 0 && !headed {
                        continue;
                    }
                    let mut props = tx.model().paragraph_properties(id)?.clone();
                    let mut section = Section::default();
                    if index == 0 {
                        section.header.odd = run(USUAL);
                    } else {
                        section.header.odd = headed.then_some(Vec::new());
                    }
                    props.section = Some(Box::new(section));
                    tx.set_paragraph_properties(id, props)?;
                }
                Ok(())
            })
            .unwrap();
        for target in [Docx(Transitional), Odt(V1_4)] {
            let bytes = session
                .plan_document_range(&snap, pages(&snap, &[1, 2]), target, Default::default())
                .unwrap()
                .encode_flattened()
                .unwrap_or_else(|error| panic!("{headed} {target:?} {error:?}"));
            let copy = reopen(&bytes, target);
            let sections: Vec<_> = copy
                .model()
                .order()
                .iter()
                .filter_map(|&id| copy.model().paragraph_properties(id).ok()?.section.clone())
                .collect();
            let last = sections.last().unwrap();
            assert_eq!(last.header.odd.is_some(), headed, "{target:?}");
            assert!(last.header.odd.iter().all(Vec::is_empty));
            assert_eq!((&last.header.even, &last.header.first), (&None, &None));
        }
    }
}

#[test]
fn cropped_pixels_and_picture_metadata_need_consent_or_are_cut_away() {
    const SECRET: &str = "746185012";
    let data = scan::png(
        4,
        1,
        &[
            [1, 2, 3, 255],
            [4, 5, 6, 255],
            [7, 8, 9, 255],
            [10, 11, 12, 255],
        ],
        SECRET,
    );
    let mut session = Session::default();
    let id = session.create(Docx(Transitional)).unwrap();
    let doc = session.document(id).unwrap();
    let start = doc.snapshot().unwrap();
    let snap = doc
        .edit(start.version(), |tx| {
            tx.insert(Object::Drawing(Drawing {
                left_emu: 0,
                top_emu: 0,
                width_emu: 914_400,
                height_emu: 914_400,
                shape: Shape::Picture(Picture {
                    data: picture_data(data.clone().into()).unwrap(),
                    crop: Crop::new(25_000, 0, 25_000, 0)?,
                    alt_text: "EOC".into(),
                }),
            }))?;
            Ok(())
        })
        .unwrap();
    let image = snap.model().order()[1];
    let plan = session
        .plan_document_range(
            &snap,
            pages(&snap, &[1]),
            Docx(Transitional),
            Default::default(),
        )
        .unwrap();
    assert_eq!(plan.dependencies().len(), 1);
    assert_eq!(plan.dependencies()[0].object, Some(image));
    assert_eq!(plan.dependencies()[0].kind, Kind::OriginalImage);
    assert_eq!(plan.encode(), Err(FileError::Unrepresentable));
    let flat = plan.encode_flattened().unwrap();
    scan::absent(&flat, &[SECRET]);
    let copy = reopen(&flat, Docx(Transitional));
    let model = copy.model();
    let Object::Drawing(Drawing {
        shape: Shape::Picture(picture),
        ..
    }) = model.object(*model.order().last().unwrap()).unwrap()
    else {
        panic!()
    };
    assert_eq!(picture.crop, Crop::default());
    let decoded = eoc::render::decode_picture(&picture.data).unwrap();
    assert_eq!(decoded.format, ImageFormat::Png);
    assert_eq!((decoded.page.width, decoded.page.height), (2, 1));
    assert_eq!(decoded.page.rgba, [4, 5, 6, 255, 7, 8, 9, 255]);
    let wide = plan.widen().unwrap();
    assert_eq!(wide.dependencies(), []);
    assert_eq!(wide.accepted().len(), 1);
    assert!(scan::find(&wide.encode().unwrap(), SECRET).is_some());
}

#[test]
fn table_rows_outside_the_page_stay_out_and_repeated_headers_stay_in() {
    let mut session = Session::default();
    let id = session.create(Docx(Transitional)).unwrap();
    let doc = session.document(id).unwrap();
    let start = doc.snapshot().unwrap();
    let mut table = Table::new(120, 2).unwrap();
    for row in 0..120 {
        for column in 0..2 {
            let text = format!("R{row:03}C{column}");
            table
                .set(
                    row,
                    column,
                    Cell {
                        text,
                        ..Cell::default()
                    },
                )
                .unwrap();
        }
    }
    table
        .set_document_layout(TableLayout {
            widths: vec![3000, 3000],
            header_rows: 1,
            ..TableLayout::default()
        })
        .unwrap();
    let edited = doc
        .edit(start.version(), |tx| {
            tx.insert(Object::Table(table))?;
            tx.insert(Object::Paragraph(LAST.into()))?;
            Ok(())
        })
        .unwrap();
    let bytes = session.encode(&edited, SaveTarget::NewFile).unwrap();
    let id = session.open_bytes(&bytes).unwrap();
    let snap = session.document(id).unwrap().snapshot().unwrap();
    let plan = session
        .plan_document_range(
            &snap,
            pages(&snap, &[2]),
            Docx(Transitional),
            Default::default(),
        )
        .unwrap();
    assert_eq!(plan.dependencies(), []);
    let bytes = plan.encode().unwrap();
    scan::absent(&bytes, &["R001C0", "R119C1", LAST]);
    let copy = reopen(&bytes, Docx(Transitional));
    let rows: Vec<_> = copy
        .model()
        .order()
        .iter()
        .find_map(|&id| match copy.model().object(id).unwrap() {
            Object::Table(_) => {
                let table = copy.model().plain_table(id).unwrap();
                Some(table.cells().map(|(_, c)| c.text.clone()).collect())
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(rows[0], "R000C0");
    assert!(rows.len() > 10 && rows.len() < 238);
}

#[test]
fn stale_or_marked_up_pages_cannot_describe_a_range() {
    let mut session = Session::default();
    let id = source(&mut session, Docx(Strict));
    let doc = session.document(id).unwrap();
    let snap = doc.snapshot().unwrap();
    let old = pages(&snap, &[2]);
    let first = snap.model().order()[0];
    let edited = doc
        .edit(snap.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(first), &[(0..1, "8")])
        })
        .unwrap();
    assert!(matches!(
        session.plan_document_range(&edited, old.clone(), Docx(Strict), Default::default()),
        Err(FileError::InvalidRange)
    ));
    assert!(matches!(
        session.plan_document_range(&snap, old, FileFormat::Xlsx(Strict), Default::default()),
        Err(FileError::Unsupported)
    ));
    let mut fonts = fonts();
    let marked = PrintOptions {
        print_revisions: true,
        ..options()
    };
    let output = DocumentOutput::new(&snap, &mut fonts, &marked).unwrap();
    assert!(matches!(
        output.range(&PageSelection::default()),
        Err(OutputError::ReviewMarkup)
    ));
}

#[test]
fn list_numbers_continue_and_counted_fields_keep_their_printed_text() {
    use eoc::model::{BodyField, ListLevel, ListSuffix, Marker, NumberFormat, Numbering};
    let numbering = Numbering {
        instance: "1".into(),
        levels: vec![ListLevel {
            marker: Marker::Number(NumberFormat::Decimal),
            pattern: "%1.".into(),
            start: 1,
            restart_after: None,
            suffix: ListSuffix::Tab,
            alignment: None,
            tab: None,
            format: Format::default(),
            indent: Some(720),
            first_line: Some(-360),
        }]
        .into(),
        level: 0,
        restart: None,
    };
    let format = Docx(Transitional);
    let mut session = Session::default();
    let id = session.create(format).unwrap();
    let doc = session.document(id).unwrap();
    let start = doc.snapshot().unwrap();
    let first = start.model().order()[0];
    let snap = doc
        .edit(start.version(), |tx| {
            for (index, text) in [FIRST, CHOSEN, LAST].into_iter().enumerate() {
                let id = if index == 0 {
                    tx.replace(first, Object::Paragraph(text.into()))?;
                    first
                } else {
                    tx.insert(Object::Paragraph(text.into()))?
                };
                let mut flow = next_page();
                flow.page_break_before = (index > 0).then_some(true);
                flow.numbering = Some(numbering.clone());
                let references = vec![TextReference {
                    bytes: 0..1,
                    kind: ReferenceKind::Field(BodyField {
                        instruction: "SEQ F".into(),
                        locked: false,
                        dirty: false,
                    }),
                }];
                tx.set_paragraph_properties(
                    id,
                    ParagraphProperties {
                        flow,
                        references: if index == 1 { references } else { Vec::new() },
                        ..ParagraphProperties::default()
                    },
                )?;
            }
            Ok(())
        })
        .unwrap();
    let plan = session
        .plan_document_range(&snap, pages(&snap, &[2]), format, Default::default())
        .unwrap();
    assert_eq!(plan.dependencies().len(), 1);
    assert_eq!(plan.dependencies()[0].kind, Kind::Field(0..1));
    let bytes = plan.encode_flattened().unwrap();
    scan::absent(&bytes, &[FIRST, LAST, "SEQ"]);
    let copy = reopen(&bytes, format);
    assert_eq!(texts(&copy), [CHOSEN]);
    let labels = eoc::doc::list_labels(copy.model()).unwrap();
    assert_eq!(labels[0].text, "2.");
}

#[test]
fn a_printed_page_range_holds_no_text_of_the_other_pages() {
    let mut session = Session::default();
    let id = source(&mut session, Docx(Transitional));
    let snap = session.document(id).unwrap().snapshot().unwrap();
    let mut fonts = fonts();
    let output = DocumentOutput::new(&snap, &mut fonts, &options()).unwrap();
    let pdf = |page: Option<u32>| {
        let selection = PageSelection {
            ranges: page.map(|p| p..=p).into_iter().collect(),
            ..PageSelection::default()
        };
        let job = output.select(&selection).unwrap();
        job.pdf(&mut || false).unwrap()
    };
    let private = [
        FIRST,
        LAST,
        TAIL,
        HIDDEN,
        MARK,
        STYLE,
        NOTE,
        REMARK,
        PRIVATE_REMARK,
    ];
    pdf_reader::check(&pdf(Some(2)), &[CHOSEN], &private);
    pdf_reader::check(&pdf(None), &[FIRST, CHOSEN, TAIL, NOTE], &[HIDDEN]);
}
