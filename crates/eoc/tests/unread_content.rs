//! Content that the model cannot hold is listed, keeps its room and never leaves an output silently.

use std::io::{Cursor, Read, Write};

use eoc::doc::{PrintOptions, paginate};
use eoc::export::image::{ImageOptions, PageSet};
use eoc::export::screen::{self, Window};
use eoc::export::{DocumentOutput, OutputError, PageSelection};
use eoc::model::{EMU_PER_TWIP, Object, RunningPages, Snapshot, UnreadKind, UnreadPlace};
use eoc::text::Fonts;
use eoc::{
    Conformance::Transitional, ConversionEffect, DocumentDependencyKind, DocumentRangeOptions,
    FileError, FileFormat, OdfVersion, Session,
};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const FONT: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const WP: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const WPS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";
const MC: &str = r#"xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006""#;
const PAPER: &str = r#"<w:pgSz w:w="6000" w:h="6000"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720" w:header="360" w:footer="360" w:gutter="0"/>"#;
const PAGE_BREAK: &str = r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#;

fn p(text: &str) -> String {
    format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>")
}

fn cell_table(first: &str, second: &str) -> String {
    format!(
        r#"<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:trPr><w:trHeight w:val="900"/></w:trPr><w:tc><w:p>{first}<w:r><w:t>one</w:t></w:r></w:p><w:p>{second}<w:r><w:t>two</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#
    )
}

/// A covered cell with text, which a table of the model has no place for.
fn covered() -> String {
    format!(
        r#"<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="1000"/><w:gridCol w:w="1000"/></w:tblGrid><w:tr><w:trPr><w:trHeight w:val="900"/></w:trPr><w:tc><w:tcPr><w:hMerge w:val="restart"/></w:tcPr>{}</w:tc><w:tc><w:tcPr><w:hMerge/></w:tcPr>{}</w:tc></w:tr></w:tbl>"#,
        p("one"),
        p("two")
    )
}

fn drawing(wrap: &str) -> String {
    format!(
        r#"<w:drawing><wp:{wrap}><wp:extent cx="1270000" cy="635000"/><a:graphic><a:graphicData uri="{WPS}"><wps:wsp><wps:txbx><w:txbxContent>{}</w:txbxContent></wps:txbx></wps:wsp></a:graphicData></a:graphic></wp:{wrap}></w:drawing>"#,
        p("boxed")
    )
}

fn text_box(wrap: &str) -> String {
    format!("<w:r>{}</w:r>", drawing(wrap))
}

struct Extra {
    header: Option<String>,
    footnote: Option<String>,
}

const NONE: Extra = Extra {
    header: None,
    footnote: None,
};

fn docx(body: &str, extra: &Extra) -> Vec<u8> {
    // ODT keeps the distance of a header only together with one.
    let paper = match extra.header {
        Some(_) => PAPER.to_owned(),
        None => PAPER.replace("\"360\"", "\"720\""),
    };
    let root = format!(
        r#"xmlns:w="{W}" xmlns:r="{R}" xmlns:a="{A}" xmlns:wp="{WP}" xmlns:wps="{WPS}" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office""#
    );
    let mime = "application/vnd.openxmlformats-officedocument.wordprocessingml";
    let mut types = format!(
        r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/word/document.xml" ContentType="{mime}.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="{mime}.styles+xml"/>"#
    );
    let mut links = format!(r#"<Relationship Id="s" Type="{R}/styles" Target="styles.xml"/>"#);
    let mut parts = vec![(
        "word/styles.xml",
        format!(
            r#"<w:styles {root}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="EOC-Latn" w:hAnsi="EOC-Latn" w:eastAsia="EOC-Latn" w:cs="EOC-Latn"/><w:sz w:val="24"/></w:rPr></w:rPrDefault></w:docDefaults></w:styles>"#
        ),
    )];
    let mut reference = String::new();
    if let Some(header) = &extra.header {
        types +=
            &format!(r#"<Override PartName="/word/header.xml" ContentType="{mime}.header+xml"/>"#);
        links += &format!(r#"<Relationship Id="h" Type="{R}/header" Target="header.xml"/>"#);
        reference += r#"<w:headerReference w:type="default" r:id="h"/>"#;
        parts.push(("word/header.xml", format!("<w:hdr {root}>{header}</w:hdr>")));
    }
    if let Some(note) = &extra.footnote {
        types += &format!(
            r#"<Override PartName="/word/footnotes.xml" ContentType="{mime}.footnotes+xml"/>"#
        );
        links += &format!(r#"<Relationship Id="f" Type="{R}/footnotes" Target="footnotes.xml"/>"#);
        parts.push((
            "word/footnotes.xml",
            format!(
                r#"<w:footnotes {root}><w:footnote w:id="1">{note}</w:footnote></w:footnotes>"#
            ),
        ));
    }
    let package = "http://schemas.openxmlformats.org/package/2006";
    parts.extend([
        (
            "[Content_Types].xml",
            format!(r#"<Types xmlns="{package}/content-types">{types}</Types>"#),
        ),
        (
            "_rels/.rels",
            format!(
                r#"<Relationships xmlns="{package}/relationships"><Relationship Id="d" Type="{R}/officeDocument" Target="word/document.xml"/></Relationships>"#
            ),
        ),
        (
            "word/_rels/document.xml.rels",
            format!(r#"<Relationships xmlns="{package}/relationships">{links}</Relationships>"#),
        ),
        (
            "word/document.xml",
            format!(
                "<w:document {root}><w:body>{body}<w:sectPr>{reference}{paper}</w:sectPr></w:body></w:document>"
            ),
        ),
    ]);
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in parts {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(data.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// A new ODT with its text body and master page replaced.
fn odt(body: &str, header: &str) -> Vec<u8> {
    let mut session = Session::default();
    let id = session.create(FileFormat::Odt(OdfVersion::V1_4)).unwrap();
    let document = session.document(id).unwrap();
    let base = document.snapshot().unwrap();
    let first = base.model().order()[0];
    let edited = document
        .edit(base.version(), |tx| {
            tx.replace(first, Object::Paragraph("BODY".into()))?;
            let mut properties = eoc::model::ParagraphProperties::default();
            let mut section = eoc::model::Section::default();
            section.header.odd = Some(vec![eoc::model::HeaderRun::Text("HEAD".into())]);
            properties.section = Some(Box::new(section));
            tx.set_paragraph_properties(first, properties)
        })
        .unwrap();
    let bytes = session.encode(&edited, eoc::SaveTarget::NewFile).unwrap();
    let mut source = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let space = r#" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0""#;
    for index in 0..source.len() {
        let mut file = source.by_index(index).unwrap();
        let name = file.name().unwrap().into_owned();
        let mut data = Vec::new();
        file.read_to_end(&mut data).unwrap();
        for (part, mark, value) in [
            ("content.xml", "BODY", body),
            ("styles.xml", "HEAD", header),
        ] {
            if name == part && !value.is_empty() {
                let text = String::from_utf8(data).unwrap();
                assert_eq!(text.matches(mark).count(), 1);
                let value = format!("{mark}<text:span{space}>{value}</text:span>");
                data = text.replace(mark, &value).into_bytes();
            }
        }
        let method = if name == "mimetype" {
            CompressionMethod::Stored
        } else {
            CompressionMethod::Deflated
        };
        let options = SimpleFileOptions::default().compression_method(method);
        zip.start_file(name, options).unwrap();
        zip.write_all(&data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn open(bytes: &[u8]) -> (Session<'static>, Snapshot) {
    let mut session = Session::default();
    let id = session.open_bytes(bytes).unwrap();
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    (session, snapshot)
}

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    fonts.add_embedded(FONT.into()).unwrap();
    fonts
}

fn kinds(snapshot: &Snapshot) -> Vec<UnreadKind> {
    snapshot.model().unread().iter().map(|u| u.kind).collect()
}

fn allowed() -> PageSelection {
    PageSelection {
        allow_omissions: true,
        ..PageSelection::default()
    }
}

/// Every output refuses with the full list, and continues only when told to.
fn refused(snapshot: &Snapshot, name: &str) {
    let items = snapshot.model().unread();
    let mut fonts = fonts();
    let output = DocumentOutput::new(snapshot, &mut fonts, &PrintOptions::default()).unwrap();
    let Err(OutputError::Unread(listed)) = output.select(&PageSelection::default()) else {
        panic!("{name}: printed without its content");
    };
    assert_eq!(listed, items, "{name}");
    assert!(PageSet::document(&output, &PageSelection::default()).is_err());
    assert!(matches!(
        output.range(&PageSelection::default()),
        Err(OutputError::Unread(_))
    ));
    let job = output.select(&allowed()).unwrap();
    assert_eq!(job.unread(), items, "{name}");
    assert!(job.pdf(&mut || false).unwrap().starts_with(b"%PDF"));
    let mut pages = PageSet::document(&output, &allowed()).unwrap();
    assert_eq!(pages.unread(), items, "{name}");
    pages
        .image(0, &ImageOptions::default(), &mut || false)
        .unwrap();
}

/// An object that cannot be drawn takes its place as a marked box. It is listed and stops nothing.
fn boxed(snapshot: &Snapshot, name: &str) {
    let items = snapshot.model().unread();
    let mut fonts = fonts();
    let output = DocumentOutput::new(snapshot, &mut fonts, &PrintOptions::default()).unwrap();
    let job = output.select(&PageSelection::default()).unwrap();
    assert_eq!(job.unread(), items, "{name}");
    assert!(job.pdf(&mut || false).unwrap().starts_with(b"%PDF"));
    let mut pages = PageSet::document(&output, &PageSelection::default()).unwrap();
    assert_eq!(pages.unread(), items, "{name}");
    let image = pages
        .image(0, &ImageOptions::default(), &mut || false)
        .unwrap();
    let mut pixels = image.pixels.chunks_exact(image.layout.channels());
    assert!(pixels.any(|p| p[..3] == [238; 3]), "{name}");
}

#[test]
fn every_kind_of_docx_content_outside_the_model_is_listed_and_refused() {
    use UnreadKind::*;
    let run = |inner: &str| format!("<w:p><w:r><w:t>before</w:t></w:r>{inner}</w:p>");
    let cases: Vec<(&str, String, Vec<UnreadKind>)> = vec![
        ("text in a covered cell", covered(), vec![Table]),
        (
            "vml in a cell",
            cell_table(
                "",
                r##"<w:r><w:pict><v:rect style="width:50pt;height:20pt"/></w:pict></w:r>"##,
            ),
            vec![Drawing],
        ),
        ("text box", run(&text_box("inline")), vec![TextBox]),
        (
            "alternate content",
            run(&format!(
                r#"<w:r><mc:AlternateContent {MC}><mc:Choice Requires="wps">{}</mc:Choice><mc:Fallback/></mc:AlternateContent></w:r>"#,
                drawing("anchor")
            )),
            vec![TextBox],
        ),
        (
            "alternate content between paragraphs",
            format!(
                "<mc:AlternateContent {MC}><mc:Choice Requires=\"wps\">{}</mc:Choice></mc:AlternateContent>",
                p("lost")
            ),
            vec![Block],
        ),
        (
            "alternate content in a cell",
            cell_table("", "").replace(
                "<w:r><w:t>two</w:t></w:r>",
                &format!("<w:r><mc:AlternateContent {MC}><mc:Choice Requires=\"wps\">{}</mc:Choice></mc:AlternateContent></w:r>", drawing("inline")),
            ),
            vec![TextBox],
        ),
        (
            "symbol in a cell",
            cell_table("", r#"<w:r><w:sym w:font="Wingdings" w:char="F0FC"/></w:r>"#),
            vec![Text],
        ),
        (
            "vml",
            run(r##"<w:r><w:pict><v:rect style="width:50pt;height:20pt"/></w:pict></w:r>"##),
            vec![Drawing],
        ),
        (
            "shape with an empty text box",
            run(&text_box("inline").replace("boxed", "")),
            vec![Drawing],
        ),
        (
            "ole",
            run(
                r#"<w:r><w:object w:dxaOrig="1000" w:dyaOrig="500"><o:OLEObject ProgID="X"/></w:object></w:r>"#,
            ),
            vec![Embedded],
        ),
        (
            "symbol",
            run(r#"<w:r><w:sym w:font="Wingdings" w:char="F0FC"/></w:r>"#),
            vec![Text],
        ),
        (
            "ruby",
            run(
                "<w:r><w:ruby><w:rt><w:r><w:t>x</w:t></w:r></w:rt><w:rubyBase><w:r><w:t>y</w:t></w:r></w:rubyBase></w:ruby></w:r>",
            ),
            vec![Text],
        ),
        (
            "custom xml block",
            format!(
                r#"{}<w:customXml w:element="x">{}</w:customXml>"#,
                p("a"),
                p("lost")
            ),
            vec![Block],
        ),
    ];
    for (name, body, expected) in cases {
        let bytes = docx(&format!("{}{body}{}", p("start"), p("end")), &NONE);
        let (_, snapshot) = open(&bytes);
        assert_eq!(kinds(&snapshot), expected, "{name}");
        if expected.iter().all(|kind| kind.is_object()) {
            boxed(&snapshot, name);
        } else {
            refused(&snapshot, name);
        }
    }
    let complete = docx(
        &format!(
            "{}{}{}{}{}<w:sdt><w:sdtPr/><w:sdtContent>{}</w:sdtContent></w:sdt>{}",
            p("a"),
            cell_table("", ""),
            cell_table(r#"<w:pPr><w:jc w:val="center"/></w:pPr>"#, ""),
            cell_table(
                r#"<w:pPr><w:spacing w:before="100" w:after="200"/></w:pPr>"#,
                r#"<w:pPr><w:spacing w:before="100" w:after="200"/></w:pPr>"#
            ),
            cell_table(r#"<w:pPr><w:ind w:left="400"/></w:pPr>"#, ""),
            p("controlled"),
            run("<w:del w:id=\"1\" w:author=\"x\"><w:r><w:delText>gone</w:delText></w:r></w:del>"),
        ),
        &NONE,
    );
    let (_, snapshot) = open(&complete);
    assert!(snapshot.model().unread().is_empty());
    let mut fonts = fonts();
    DocumentOutput::new(&snapshot, &mut fonts, &PrintOptions::default())
        .unwrap()
        .select(&PageSelection::default())
        .unwrap();
}

#[test]
fn notes_and_headers_report_what_they_cannot_show() {
    let noted = format!(
        r#"<w:p><w:r><w:t>text</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p>{}"#,
        p("end")
    );
    let symbol =
        r#"<w:p><w:r><w:t>note</w:t></w:r><w:r><w:sym w:font="Symbol" w:char="F0B1"/></w:r></w:p>"#;
    let (_, snapshot) = open(&docx(
        &noted,
        &Extra {
            header: None,
            footnote: Some(symbol.into()),
        },
    ));
    assert_eq!(kinds(&snapshot), [UnreadKind::Note]);
    refused(&snapshot, "note");
    let (_, snapshot) = open(&docx(
        &noted,
        &Extra {
            header: None,
            footnote: Some(p("plain")),
        },
    ));
    assert!(snapshot.model().unread().is_empty());

    let header = format!(
        r#"<w:sdt><w:sdtPr/><w:sdtContent><w:p><w:r><w:t xml:space="preserve">Page </w:t></w:r><w:fldSimple w:instr="PAGE"><w:r><w:t>1</w:t></w:r></w:fldSimple>{}</w:p></w:sdtContent></w:sdt>"#,
        text_box("inline")
    );
    let (_, snapshot) = open(&docx(
        &p("body"),
        &Extra {
            header: Some(header),
            footnote: None,
        },
    ));
    let owner = snapshot.model().order()[0];
    let [item] = snapshot.model().unread() else {
        panic!("{:?}", snapshot.model().unread());
    };
    assert_eq!(item.part.as_ref(), "word/header.xml");
    assert_eq!(
        item.place,
        UnreadPlace::Running {
            section: owner,
            footer: false,
            pages: RunningPages::Odd
        }
    );
    refused(&snapshot, "header");
    let pages = paginate(&snapshot, &mut fonts(), &PrintOptions::default()).unwrap();
    assert_eq!(pages[0].unread.len(), 1);
    // The page number inside a content control is read and printed.
    assert!(pages[0].lines.iter().any(|l| l.text.contains("Page 1")));
}

/// Borders, shading and frames are not drawn yet. The text around them stays, and each place is named.
#[test]
fn layout_that_is_not_drawn_yet_is_named_and_stops_nothing() {
    let edge = |kind: &str| format!(r#"<w:pBdr><w:top w:val="{kind}" w:sz="4"/></w:pBdr>"#);
    let p = |pr: &str| format!("<w:p><w:pPr>{pr}</w:pPr><w:r><w:t>text</w:t></w:r></w:p>");
    let shown = [
        edge("dashDotStroked"),
        edge("apples"),
        r#"<w:framePr w:w="900" w:vAnchor="margin" w:yAlign="bottom"/>"#.to_owned(),
        r#"<w:shd w:val="horzStripe" w:color="auto" w:fill="FFFF00"/>"#.to_owned(),
        r#"<w:textAlignment w:val="top"/>"#.to_owned(),
    ];
    let plain = [
        edge("nil"),
        edge("wave"),
        r#"<w:pBdr><w:bar w:val="single" w:sz="4"/></w:pBdr>"#.to_owned(),
        r#"<w:shd w:val="clear" w:color="auto" w:fill="FFFF00"/>"#.to_owned(),
        r#"<w:framePr w:dropCap="drop" w:lines="3" w:vAnchor="text"/>"#.to_owned(),
        r#"<w:shd w:val="clear" w:color="auto" w:fill="auto"/>"#.to_owned(),
        r#"<w:textAlignment w:val="auto"/>"#.to_owned(),
    ];
    let borders = r#"<w:pgBorders><w:left w:val="double" w:sz="4"/></w:pgBorders>"#;
    let section = format!(r#"<w:sectPr>{PAPER}{borders}<w:lnNumType w:countBy="5"/></w:sectPr>"#);
    let mut body: String = shown.iter().chain(&plain).map(|pr| p(pr)).collect();
    // Cells show no border of a paragraph yet, so there every kind is named.
    body += &cell_table(&format!("<w:pPr>{}</w:pPr>", edge("double")), "");
    body += &p(&section);
    body += &p("");
    let bytes = docx(
        &body,
        &Extra {
            // Headers draw the borders of their paragraphs, so only a style drawn in another way is named.
            header: Some(p(&edge("dashDotStroked"))),
            footnote: None,
        },
    );
    let mut archive = ZipArchive::new(Cursor::new(&bytes)).unwrap();
    let mut part = |name: &str| {
        let mut text = String::new();
        let mut file = archive.by_name(name).unwrap();
        file.read_to_string(&mut text).unwrap();
        text
    };
    let (main, header) = (part("word/document.xml"), part("word/header.xml"));
    let (_, snapshot) = open(&bytes);
    let mut named = Vec::new();
    for issue in snapshot.model().diagnostics() {
        if issue.kind == eoc::model::DiagnosticKind::UnknownLayoutOption
            && let eoc::model::Location::Source { part, bytes, .. } = &issue.location
        {
            match part.as_ref() {
                "word/document.xml" => named.push(main[bytes.clone()].to_owned()),
                "word/header.xml" => named.push(header[bytes.clone()].to_owned()),
                other => panic!("{other}"),
            }
        }
    }
    let mut wanted = shown.to_vec();
    wanted.extend([
        borders.to_owned(),
        r#"<w:lnNumType w:countBy="5"/>"#.to_owned(),
        edge("dashDotStroked"),
        edge("double"),
    ]);
    named.sort();
    wanted.sort();
    assert_eq!(named, wanted);
    assert!(snapshot.model().unread().is_empty());
    let mut fonts = fonts();
    DocumentOutput::new(&snapshot, &mut fonts, &PrintOptions::default())
        .unwrap()
        .select(&PageSelection::default())
        .unwrap();
    // ODT cannot keep the paper of these sections, so the paragraphs are converted without them.
    let (session, snapshot) = open(&docx(
        &shown
            .iter()
            .chain(&plain)
            .map(|pr| p(pr))
            .collect::<String>(),
        &NONE,
    ));
    let plan = session.plan_conversion(&snapshot, FileFormat::Odt(OdfVersion::V1_4));
    let plan = plan.unwrap();
    let lost = plan.differences().iter().filter(|d| {
        d.effect == ConversionEffect::Discard
            && matches!(
                d.subject,
                eoc::ConversionSubject::Diagnostic(eoc::model::Location::Source { .. })
            )
    });
    assert_eq!(lost.count(), shown.len());
    plan.encode_confirmed().unwrap();
}

/// A comment and a table row of an RTF file. The importer lists both among its own losses.
#[test]
fn lost_layout_of_an_old_file_does_not_stop_its_conversion() {
    let source = br"{\rtf1 A{\*\annotation Note}\par\trowd\cellx900\intbl B\cell\row C\par}";
    let (session, snapshot) = open(source);
    assert!(snapshot.model().unread().is_empty());
    assert!(
        snapshot
            .model()
            .diagnostics()
            .any(|issue| { issue.kind == eoc::model::DiagnosticKind::UnknownLayoutOption })
    );
    for target in [
        FileFormat::Docx(eoc::Conformance::Transitional),
        FileFormat::Odt(OdfVersion::V1_4),
    ] {
        let plan = session.plan_conversion(&snapshot, target).unwrap();
        plan.encode_confirmed().unwrap();
    }
}

#[test]
fn a_page_range_is_refused_only_when_lost_content_can_reach_it() {
    let bytes = docx(
        &format!(
            "{}{PAGE_BREAK}{}{}{PAGE_BREAK}{}",
            p("first"),
            p("second"),
            covered(),
            p("third")
        ),
        &NONE,
    );
    let (_, snapshot) = open(&bytes);
    let mut fonts = fonts();
    let output = DocumentOutput::new(&snapshot, &mut fonts, &PrintOptions::default()).unwrap();
    let marked = output
        .preview()
        .iter()
        .find(|page| !page.unread.is_empty())
        .unwrap()
        .physical;
    assert!(marked > 1);
    let select = |page| {
        output.select(&PageSelection {
            ranges: std::iter::once(page..=page).collect(),
            ..PageSelection::default()
        })
    };
    assert!(select(1).is_ok());
    for page in marked..=output.preview().len() as u32 {
        assert!(matches!(select(page), Err(OutputError::Unread(items)) if items.len() == 1));
    }
}

#[test]
fn the_stored_height_is_reserved_in_full_incremental_and_batched_layouts() {
    let body = format!("{}{}{}", p("above"), covered(), p("below"));
    let bytes = docx(&body, &NONE);
    let plain = docx(&format!("{}{}", p("above"), p("below")), &NONE);
    let top = |snapshot: &Snapshot| {
        let pages = paginate(snapshot, &mut fonts(), &PrintOptions::default()).unwrap();
        let line = pages[0].lines.last().unwrap();
        assert_eq!(line.text.as_ref(), "below");
        line.baseline - line.line.ascent
    };
    let (_, snapshot) = open(&bytes);
    assert_eq!(top(&snapshot) - top(&open(&plain).1), 900 * EMU_PER_TWIP);
    let pages = paginate(&snapshot, &mut fonts(), &PrintOptions::default()).unwrap();
    let mark = pages[0].unread[0].bounds;
    assert_eq!(mark.bottom - mark.top, 900 * EMU_PER_TWIP);
    assert_eq!(mark.right - mark.left, 2000 * EMU_PER_TWIP);
    let mut incremental = eoc::doc::Pagination::default();
    let found = incremental
        .finish(&snapshot, &mut fonts(), &PrintOptions::default())
        .unwrap();
    assert_eq!(found, pages);

    let mut session = Session::default();
    let id = session.open_first_bytes(&bytes, 1).unwrap();
    while let Some(batch) = session.prepare_load(id, 1).unwrap() {
        session.publish_load(id, batch).unwrap();
    }
    let loaded = session.document(id).unwrap().snapshot().unwrap();
    let first = loaded.model().order()[0];
    assert_eq!(
        loaded.model().unread()[0].place,
        UnreadPlace::After(Some(first))
    );
    let again = paginate(&loaded, &mut fonts(), &PrintOptions::default()).unwrap();
    assert_eq!(again[0].unread, pages[0].unread);

    // Without text around it, the block still has a page to stand on.
    let (_, alone) = open(&docx(&format!("{}{}", covered(), p("")), &NONE));
    let pages = paginate(&alone, &mut fonts(), &PrintOptions::default()).unwrap();
    assert_eq!(pages[0].unread[0].bounds.top, 720 * EMU_PER_TWIP);
}

#[test]
fn views_draw_a_grey_frame_where_content_is_missing() {
    let (_, snapshot) = open(&docx(&format!("{}{}", covered(), p("x")), &NONE));
    let mut fonts = fonts();
    let pages = paginate(&snapshot, &mut fonts, &PrintOptions::default()).unwrap();
    let mark = pages[0].unread[0].bounds;
    let scale = 96. / 914_400.;
    let window = Window {
        origin: [0, 0],
        width: 400,
        height: 400,
        scale,
    };
    let image = screen::page(&snapshot, &fonts, &pages[0], &window, [255; 4], &mut || {
        false
    })
    .unwrap();
    let pixel = |x: i64, y: i64| {
        let (x, y) = ((x as f64 * scale) as usize, (y as f64 * scale) as usize);
        let at = (y * 400 + x) * 4;
        [image.rgba[at], image.rgba[at + 1], image.rgba[at + 2]]
    };
    let middle = (mark.top + mark.bottom) / 2;
    assert_eq!(pixel((mark.left + mark.right) / 2, middle), [238; 3]);
    assert_eq!(pixel(mark.right + 200_000, middle), [255; 3]);
}

#[test]
fn conversion_and_page_range_copies_name_the_loss() {
    let bytes = docx(&format!("{}{}{}", p("a"), covered(), p("b")), &NONE);
    let (session, snapshot) = open(&bytes);
    let location = snapshot.model().unread()[0].location();
    let plan = session
        .plan_conversion(&snapshot, FileFormat::Odt(OdfVersion::V1_4))
        .unwrap();
    let losses: Vec<_> = plan
        .differences()
        .iter()
        .filter(|d| d.subject == eoc::ConversionSubject::Diagnostic(location.clone()))
        .map(|d| d.effect)
        .collect();
    assert_eq!(losses, [ConversionEffect::Discard]);
    assert_eq!(plan.encode(), Err(FileError::ConfirmationRequired));
    plan.encode_confirmed().unwrap();

    let mut fonts = fonts();
    let output = DocumentOutput::new(&snapshot, &mut fonts, &PrintOptions::default()).unwrap();
    let range = output.range(&allowed()).unwrap();
    let plan = session
        .plan_document_range(
            &snapshot,
            range,
            FileFormat::Docx(Transitional),
            DocumentRangeOptions::default(),
        )
        .unwrap();
    assert!(
        plan.dependencies()
            .iter()
            .any(|d| matches!(&d.kind, DocumentDependencyKind::Unread(_)))
    );
    assert_eq!(plan.encode(), Err(FileError::Unrepresentable));
}

#[test]
fn odt_content_outside_the_model_is_listed_and_refused() {
    use UnreadKind::*;
    let frame = r#"<draw:frame text:anchor-type="as-char" svg:width="2cm" svg:height="1cm"><draw:text-box><text:p>boxed</text:p></draw:text-box></draw:frame>"#;
    for (name, inline, expected) in [
        ("text box", frame, vec![TextBox]),
        (
            "shape",
            r#"<draw:custom-shape svg:width="2cm" svg:height="1cm"/>"#,
            vec![Drawing],
        ),
        (
            "shape with text",
            r#"<draw:custom-shape svg:width="2cm" svg:height="1cm"><text:p>inside</text:p></draw:custom-shape>"#,
            vec![TextBox],
        ),
        (
            "ruby",
            "<text:ruby><text:ruby-base>a</text:ruby-base><text:ruby-text>b</text:ruby-text></text:ruby>",
            vec![Text],
        ),
        (
            "note",
            r#"<text:note text:note-class="footnote"><text:note-citation>1</text:note-citation><text:note-body><text:list><text:list-item><text:p>n</text:p></text:list-item></text:list></text:note-body></text:note>"#,
            vec![Note],
        ),
    ] {
        let (_, snapshot) = open(&odt(inline, ""));
        assert_eq!(kinds(&snapshot), expected, "{name}");
        if expected.iter().all(|kind| kind.is_object()) {
            boxed(&snapshot, name);
        } else {
            refused(&snapshot, name);
        }
    }
    let (_, snapshot) = open(&odt("", frame));
    let [item] = snapshot.model().unread() else {
        panic!("{:?}", snapshot.model().unread());
    };
    assert_eq!(item.part.as_ref(), "styles.xml");
    assert!(matches!(
        item.place,
        UnreadPlace::Running { footer: false, .. }
    ));
    refused(&snapshot, "odt header");
    assert!(open(&odt("", "")).1.model().unread().is_empty());
}
