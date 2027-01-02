//! Settings of text that no output draws are named. They refuse nothing and lock nothing.
use std::io::{Cursor, Read, Write};

use eoc::doc::PrintOptions;
use eoc::export::show::{Options, Output};
use eoc::export::{DocumentOutput, PageSelection};
use eoc::model::{
    Capability, Diagnostic, Drawing, EditTarget, Format, Impact, Location, Shape, Snapshot, Strike,
    Underline,
};
use eoc::text::Fonts;
use eoc::{
    Conformance::Transitional, ConversionSubject, DocumentOmission, DocumentRangeOptions,
    FileFormat, OdfVersion, SaveTarget, Session, SlideOmission,
};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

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

fn docx(body: &str, styles: &str, header: &str) -> Vec<u8> {
    let kind = "application/vnd.openxmlformats-officedocument.wordprocessingml";
    let parts = [
        (
            "[Content_Types].xml",
            format!(
                r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/word/document.xml" ContentType="{kind}.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="{kind}.styles+xml"/><Override PartName="/word/header1.xml" ContentType="{kind}.header+xml"/></Types>"#
            ),
        ),
        (
            "_rels/.rels",
            format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{R}/officeDocument" Target="word/document.xml"/></Relationships>"#
            ),
        ),
        (
            "word/_rels/document.xml.rels",
            format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{R}/styles" Target="styles.xml"/><Relationship Id="rId2" Type="{R}/header" Target="header1.xml"/></Relationships>"#
            ),
        ),
        (
            "word/document.xml",
            format!(
                r#"<w:document xmlns:w="{W}" xmlns:r="{R}"><w:body>{body}<w:sectPr><w:headerReference w:type="default" r:id="rId2"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>"#
            ),
        ),
        (
            "word/styles.xml",
            format!(r#"<w:styles xmlns:w="{W}">{styles}</w:styles>"#),
        ),
        (
            "word/header1.xml",
            format!(r#"<w:hdr xmlns:w="{W}"><w:p>{header}</w:p></w:hdr>"#),
        ),
    ];
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in parts {
        out.start_file(name, SimpleFileOptions::default()).unwrap();
        out.write_all(text.as_bytes()).unwrap();
    }
    out.finish().unwrap().into_inner()
}

fn open(session: &mut Session<'_>, bytes: &[u8]) -> Snapshot {
    let id = session.open_bytes(bytes).unwrap();
    session.document(id).unwrap().snapshot().unwrap()
}

fn settings(state: &Snapshot) -> Vec<&Diagnostic> {
    let all = state.model().diagnostics();
    all.filter(|issue| issue.setting.is_some()).collect()
}

fn source(issue: &Diagnostic) -> (&str, std::ops::Range<usize>) {
    let Location::Source { part, bytes, .. } = &issue.location else {
        panic!("{issue:?}");
    };
    (part, bytes.clone())
}

#[test]
fn word_text_names_the_settings_in_force_and_stays_open_to_editing_and_output() {
    let run =
        |props: &str, text: &str| format!("<w:r><w:rPr>{props}</w:rPr><w:t>{text}</w:t></w:r>");
    let p = |props: &str, runs: &str| format!("<w:p><w:pPr>{props}</w:pPr>{runs}</w:p>");
    let table = format!(
        r#"<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:tcPr/>{}</w:tc></w:tr></w:tbl>"#,
        p("", &run(r#"<w:bdr w:val="single"/>"#, "cell"))
    );
    let body = [
        p(
            "",
            &[
                run(r#"<w:bdr w:val="single"/>"#, "one"),
                run(r#"<w:outline/><w:bdr w:val="double"/>"#, "two"),
            ]
            .concat(),
        ),
        // Stated, but without any effect on the page.
        p(
            "",
            &[
                run(r#"<w:bdr w:val="none"/><w:outline w:val="0"/>"#, "plain"),
                run("<w:vanish/><w:outline/>", "hidden"),
            ]
            .concat(),
        ),
        // From styles. The second toggle turns the first one off, and a run can state its own.
        p(
            r#"<w:pStyle w:val="Loud"/>"#,
            &[
                run(r#"<w:rStyle w:val="Link"/>"#, "link"),
                run(r#"<w:rStyle w:val="Quiet"/>"#, "quiet"),
            ]
            .concat(),
        ),
        p(
            r#"<w:pStyle w:val="Loud"/>"#,
            &[
                run(r#"<w:rStyle w:val="Quiet"/>"#, "quiet"),
                run(r#"<w:emboss w:val="0"/>"#, "off"),
            ]
            .concat(),
        ),
        table.clone(),
        p("", &run("", "end")),
    ]
    .concat();
    let styles = r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Base"><w:name w:val="Base"/><w:basedOn w:val="Normal"/><w:rPr><w:emboss/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Loud"><w:name w:val="Loud"/><w:basedOn w:val="Base"/></w:style><w:style w:type="character" w:styleId="Link"><w:name w:val="Link"/><w:rPr><w:effect w:val="shimmer"/></w:rPr></w:style><w:style w:type="character" w:styleId="Quiet"><w:name w:val="Quiet"/><w:rPr><w:emboss/></w:rPr></w:style>"#;
    let bytes = docx(&body, styles, &run("<w:shadow/>", "head"));
    let mut session = Session::default();
    let state = open(&mut session, &bytes);
    let model = state.model();
    let order: Vec<_> = model.walk().collect();
    let named = settings(&state);
    let mut found: Vec<_> = named
        .iter()
        .map(|issue| {
            let object = issue.location.object();
            let at = object.map(|id| order.iter().position(|o| *o == id).unwrap());
            (at, issue.setting.unwrap(), source(issue).0.to_owned())
        })
        .collect();
    found.sort();
    let (main, sheet) = ("word/document.xml", "word/styles.xml");
    assert_eq!(
        found,
        [
            (None, "w:shadow", "word/header1.xml"),
            (Some(0), "w:bdr", main),
            (Some(0), "w:outline", main),
            (Some(2), "w:effect", sheet),
            (Some(2), "w:emboss", sheet),
            (Some(5), "w:bdr", main),
        ]
        .map(|(at, name, part)| (at, name, part.to_owned()))
    );
    let first = named
        .iter()
        .find(|issue| issue.location.object() == Some(order[0]) && issue.setting == Some("w:bdr"));
    let (_, bytes_of_first) = source(first.unwrap());
    let mut markup = String::new();
    ZipArchive::new(Cursor::new(&bytes[..]))
        .unwrap()
        .by_name(main)
        .unwrap()
        .read_to_string(&mut markup)
        .unwrap();
    assert_eq!(&markup[bytes_of_first], r#"<w:bdr w:val="single"/>"#);

    // Nothing else is reported, and none of these locks or refuses anything.
    assert_eq!(model.diagnostics().count(), found.len());
    assert!(model.diagnostics().all(|issue| {
        issue.impact == Impact::TextIncomplete
            && issue.level == Capability::Editable
            && !issue.blocks_save
    }));
    assert_eq!(model.capability(order[0]).unwrap(), Capability::Editable);
    let mut fonts = fonts();
    let output = DocumentOutput::new(&state, &mut fonts, &PrintOptions::default()).unwrap();
    let job = output.select(&PageSelection::default()).unwrap();
    assert_eq!(job.unfinished().len(), found.len());
    job.pdf(&mut || false).unwrap();

    // Another format, and a part of the document, lose them by name.
    let odt = FileFormat::Odt(OdfVersion::default());
    let named = |plan: &eoc::Conversion<'_>| {
        let names = plan.differences().iter().filter(
            |change| matches!(&change.subject, ConversionSubject::Markup { name, .. } if name.starts_with("w:")),
        );
        names.count()
    };
    let plan = session.plan_conversion(&state, odt).unwrap();
    assert_eq!(named(&plan), found.len());
    // ODT cannot be written yet with a table whose cells hold paragraphs of their own.
    let mut other = Session::default();
    let flowing = docx(
        &body.replace(&table, ""),
        styles,
        &run("<w:shadow/>", "head"),
    );
    let flowing = open(&mut other, &flowing);
    let plan = other.plan_conversion(&flowing, odt).unwrap();
    assert_eq!(named(&plan), found.len() - 1);
    let converted = open(&mut Session::default(), &plan.encode_confirmed().unwrap());
    let text = |state: &Snapshot| {
        let model = state.model();
        let all = model.order().iter();
        all.map(|&id| EditTarget::Object(id).text(model).unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(text(&converted), text(&flowing));
    // Only the first paragraph of the printed pages.
    let mut first = output.range(&PageSelection::default()).unwrap();
    first.parts.retain(|part| part.object == order[0]);
    assert_eq!(first.parts.len(), 1);
    let docx = FileFormat::Docx(Transitional);
    let range = session
        .plan_document_range(&state, first, docx, DocumentRangeOptions::default())
        .unwrap();
    let lost = |object, name| {
        range
            .omitted()
            .contains(&DocumentOmission::Undrawn { object, name })
    };
    assert!(lost(Some(order[0]), "w:outline") && lost(None, "w:shadow"));
    assert!(!lost(Some(order[2]), "w:emboss"));
    range.encode().unwrap();

    // An edit keeps the markup, and the saved file names it again.
    let document = session.document(state.version().document).unwrap();
    let edited = document
        .edit(state.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(order[0]), &[(1..1, "X")])
        })
        .unwrap();
    let saved = session.encode(&edited, SaveTarget::NewFile).unwrap();
    let again = open(&mut session, &saved);
    assert_eq!(settings(&again).len(), found.len());
}

#[test]
fn slide_text_names_upright_numbers_and_equal_heights_where_they_show() {
    let sample = |vertical: &str, runs: &str| {
        let mut session = Session::default();
        let id = session.create(FileFormat::Pptx(Transitional)).unwrap();
        let document = session.document(id).unwrap();
        let start = document.snapshot().unwrap();
        let page = start.model().slides()[0];
        let drawing = Drawing {
            left_emu: 360_000,
            top_emu: 360_000,
            width_emu: 3_600_000,
            height_emu: 1_440_000,
            shape: Shape::TextBox("text".into()),
        };
        let edited = document
            .edit(start.version(), |tx| {
                tx.insert_on_slide(page, drawing).map(drop)
            })
            .unwrap();
        let bytes = session.encode(&edited, SaveTarget::NewFile).unwrap();
        let mut input = ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut out = ZipWriter::new(Cursor::new(Vec::new()));
        for index in 0..input.len() {
            let mut file = input.by_index(index).unwrap();
            let name = file.name().unwrap().into_owned();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            if name == "ppt/slides/slide1.xml" {
                let text = String::from_utf8(data).unwrap();
                let from = text.find("<p:txBody").unwrap();
                let to = text.find("</p:txBody>").unwrap();
                data = format!(
                    r#"{}<p:txBody><a:bodyPr vert="{vertical}"/><a:p>{runs}</a:p>{}"#,
                    &text[..from],
                    &text[to..]
                )
                .into_bytes();
            }
            out.start_file(name, SimpleFileOptions::default()).unwrap();
            out.write_all(&data).unwrap();
        }
        out.finish().unwrap().into_inner()
    };
    let numbers = r#"<a:r><a:rPr kumimoji="1" lang="ja-JP"/><a:t>12</a:t></a:r>"#;
    let words = r#"<a:r><a:rPr kumimoji="1" lang="ja-JP"/><a:t>text</a:t></a:r>"#;
    let heights = r#"<a:r><a:rPr normalizeH="1"/><a:t>text</a:t></a:r>"#;
    let off = r#"<a:r><a:rPr normalizeH="0" kumimoji="0"/><a:t>12</a:t></a:r>"#;
    for (vertical, runs, expected) in [
        ("eaVert", numbers, &["kumimoji"][..]),
        ("horz", numbers, &[]),
        ("eaVert", words, &[]),
        ("eaVert", off, &[]),
        ("horz", heights, &["normalizeH"]),
    ] {
        let mut session = Session::default();
        let state = open(&mut session, &sample(vertical, runs));
        let model = state.model();
        let names: Vec<_> = model.diagnostics().map(|issue| issue.setting).collect();
        let expected_names: Vec<_> = expected.iter().copied().map(Some).collect();
        assert_eq!(names, expected_names, "{vertical} {runs}");
        let page = model.slides()[0];
        let text = model.slide_layers(page).unwrap()[0].id;
        assert_eq!(model.capability(text).unwrap(), Capability::Editable);
        let mut fonts = fonts();
        let output = Output::new(&state, &[page], &mut fonts, &Options::default()).unwrap();
        let shown: Vec<_> = output.unfinished().map(|issue| issue.setting).collect();
        assert_eq!(shown, expected_names);
        let odp = FileFormat::Odp(OdfVersion::default());
        let range = session
            .plan_slide_range(&state, &[page], odp, Default::default())
            .unwrap();
        for &name in expected {
            let lost = SlideOmission::Undrawn { object: text, name };
            assert!(range.omitted().contains(&lost), "{name}");
        }
    }
}

/// Underline with its color, strike and capitals are read, drawn, edited and written. Tracked changes
/// of such text can be read too.
#[test]
fn word_lines_and_capitals_are_drawn_and_survive_an_edit() {
    let run =
        |props: &str, text: &str| format!("<w:r><w:rPr>{props}</w:rPr><w:t>{text}</w:t></w:r>");
    let p = |runs: &str| format!("<w:p>{runs}</w:p>");
    let lined = r#"<w:u w:val="dashDotHeavy" w:color="C00000" w:themeColor="accent2"/>"#;
    let body = [
        p(&run(
            &format!("<w:smallCaps/><w:dstrike/>{lined}"),
            "Small letters",
        )),
        p(&run(r#"<w:rStyle w:val="Link"/>"#, "link")),
        p(&format!(
            r#"<w:ins w:id="1" w:author="A" w:date="2026-01-01T00:00:00Z">{}</w:ins>"#,
            run(r#"<w:strike/><w:u w:val="wave"/>"#, "new")
        )),
    ]
    .concat();
    let styles = r#"<w:style w:type="character" w:styleId="Link"><w:name w:val="Link"/><w:rPr><w:caps/><w:u w:val="single"/></w:rPr></w:style>"#;
    let bytes = docx(&body, styles, &run("", "head"));
    let mut session = Session::default();
    let state = open(&mut session, &bytes);
    let model = state.model();
    assert_eq!(model.diagnostics().count(), 0);
    let order = model.order();
    let expected = Format {
        underline: Some(Underline::DotDashHeavy),
        underline_rgb: Some([192, 0, 0]),
        strike: Some(Strike::Double),
        small_caps: Some(true),
        ..Format::default()
    };
    assert_eq!(model.text_formats(order[0]).unwrap()[0].format, expected);
    let linked = model.layout_formats(EditTarget::Object(order[1])).unwrap();
    assert_eq!(linked[0].format.underline, Some(Underline::Single));
    assert_eq!(linked[0].format.caps, Some(true));
    assert_eq!(model.revisions(order[2]).unwrap().len(), 1);

    let mut fonts = fonts();
    let output = DocumentOutput::new(&state, &mut fonts, &PrintOptions::default()).unwrap();
    let job = output.select(&PageSelection::default()).unwrap();
    let rules = |at: usize| {
        let lines = job.pages()[0].lines.iter();
        let own = lines.filter(|line| line.object == order[at]);
        own.map(|line| line.rules.len()).sum::<usize>()
    };
    assert!(rules(0) > 4 && rules(1) == 1 && rules(2) == 2);
    job.pdf(&mut || false).unwrap();

    let source = |bytes: &[u8]| {
        let mut text = String::new();
        let mut zip = ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut part = zip.by_name("word/document.xml").unwrap();
        part.read_to_string(&mut text).unwrap();
        text
    };
    let document = session.document(state.version().document).unwrap();
    let edited = document
        .edit(state.version(), |tx| {
            let plain = Format {
                strike: Some(Strike::None),
                ..Format::default()
            };
            tx.set_text_format(order[0], 0..5, plain)?;
            let blue = Format {
                underline: Some(Underline::Single),
                underline_rgb: Some([0, 0, 255]),
                ..Format::default()
            };
            tx.set_text_format(order[0], 6..13, blue)
        })
        .unwrap();
    let saved = session.encode(&edited, SaveTarget::NewFile).unwrap();
    let text = source(&saved);
    // The line of the first word keeps its theme color, the new line has a color of its own.
    assert_eq!(text.matches(lined).count(), 2, "{text}");
    assert_eq!(text.matches(r#"w:color="0000FF""#).count(), 1, "{text}");
    let again = open(&mut session, &saved);
    let formats = |state: &Snapshot| {
        let model = state.model();
        model.text_formats(model.order()[0]).unwrap().to_vec()
    };
    assert_eq!(formats(&again), formats(&edited));

    // ODT has the same properties. Only small details have other names there.
    let odt = FileFormat::Odt(OdfVersion::default());
    let plan = session.plan_conversion(&state, odt).unwrap();
    let text = |change: &eoc::ConversionDifference| {
        matches!(change.subject, ConversionSubject::TextProperty { .. })
    };
    assert!(!plan.differences().iter().any(text));
    let bytes = plan.encode_confirmed().unwrap();
    let converted = open(&mut session, &bytes);
    assert_eq!(formats(&converted), formats(&state));
}

/// Paragraphs in cells have the lines that their runs or the table style state.
#[test]
fn word_lines_reach_table_cells() {
    let cell = |runs: &str| format!("<w:tc><w:tcPr/><w:p>{runs}</w:p></w:tc>");
    let run = |props: &str| format!("<w:r><w:rPr>{props}</w:rPr><w:t>cell</w:t></w:r>");
    let row = [
        cell(&run("<w:strike/><w:smallCaps/>")),
        cell(&run("")),
        cell(&run(r#"<w:u w:val="none"/>"#)),
    ]
    .concat();
    let column = r#"<w:gridCol w:w="2000"/>"#.repeat(3);
    let body = format!(
        r#"<w:tbl><w:tblPr><w:tblStyle w:val="Lined"/></w:tblPr><w:tblGrid>{column}</w:tblGrid><w:tr>{row}</w:tr></w:tbl><w:p/>"#
    );
    let styles = r#"<w:style w:type="table" w:styleId="Lined"><w:name w:val="Lined"/><w:rPr><w:u w:val="single"/></w:rPr></w:style>"#;
    let mut session = Session::default();
    let state = open(&mut session, &docx(&body, styles, ""));
    let model = state.model();
    assert!(settings(&state).is_empty());
    let blocks: Vec<_> = model.walk().collect();
    let cells = &blocks[1..4];
    assert!(cells.iter().all(|&id| model.cell_of(id).is_some()));
    let struck = &model.text_formats(cells[0]).unwrap()[0].format;
    assert_eq!(struck.strike, Some(Strike::Single));
    assert_eq!(struck.small_caps, Some(true));
    let mut fonts = fonts();
    let output = DocumentOutput::new(&state, &mut fonts, &PrintOptions::default()).unwrap();
    let job = output.select(&PageSelection::default()).unwrap();
    let rules = |id| {
        let lines = job.pages()[0].lines.iter();
        let own = lines.filter(|line| line.object == id);
        own.map(|line| line.rules.len()).sum::<usize>()
    };
    assert_eq!([0, 1, 2].map(|at| rules(cells[at])), [2, 1, 0]);

    let document = session.document(state.version().document).unwrap();
    let edited = document
        .edit(state.version(), |tx| {
            let double = Format {
                underline: Some(Underline::Double),
                ..Format::default()
            };
            tx.set_text_format(cells[2], 0..4, double)
        })
        .unwrap();
    let saved = session.encode(&edited, SaveTarget::NewFile).unwrap();
    let again = open(&mut session, &saved);
    let model = again.model();
    let blocks: Vec<_> = model.walk().collect();
    let lined = &model.text_formats(blocks[3]).unwrap()[0].format;
    assert_eq!(lined.underline, Some(Underline::Double));
}
