//! DOCX files convert to ODT, and what ODT does not hold is named.
use std::io::{Cursor, Write};

use eoc::model::{Alignment, LineSpacing, Object, ParagraphFlow, Snapshot};
use eoc::{ConversionSubject, FileError, FileFormat, OdfVersion, Session};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
/// The defaults and the two styles that Word writes into every new document.
const STYLES: &str = r#"<w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Base" w:hAnsi="Base" w:eastAsia="宋体" w:cs="Base"/><w:sz w:val="24"/><w:lang w:val="en-US"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="160" w:line="278" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Title"><w:name w:val="Title"/><w:basedOn w:val="Normal"/><w:rPr><w:rFonts w:ascii="Head" w:hAnsi="Head" w:eastAsia="黑体"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="ListParagraph"><w:name w:val="List Paragraph"/><w:basedOn w:val="Normal"/><w:pPr><w:ind w:left="720"/><w:contextualSpacing/></w:pPr></w:style>"#;

fn docx(body: &str) -> Vec<u8> {
    docx_with_notes(body, "")
}

fn docx_with_notes(body: &str, notes: &str) -> Vec<u8> {
    docx_with_parts(body, notes, &[])
}

/// `running` holds headers and footers as kind and content. The body names them h0, h1 and so on.
fn docx_with_parts(body: &str, notes: &str, running: &[(&str, String)]) -> Vec<u8> {
    let mime = "application/vnd.openxmlformats-officedocument.wordprocessingml";
    let office = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let package = "http://schemas.openxmlformats.org/package/2006";
    let mut kinds = String::new();
    let mut links = String::new();
    let mut extra = Vec::new();
    for (index, (kind, text)) in running.iter().enumerate() {
        let root = if *kind == "header" { "hdr" } else { "ftr" };
        kinds.push_str(&format!(
            r#"<Override PartName="/word/running{index}.xml" ContentType="{mime}.{kind}+xml"/>"#
        ));
        links.push_str(&format!(
            r#"<Relationship Id="h{index}" Type="{office}/{kind}" Target="running{index}.xml"/>"#
        ));
        extra.push((
            format!("word/running{index}.xml"),
            format!(r#"<w:{root} xmlns:w="{W}">{text}</w:{root}>"#),
        ));
    }
    let parts = [
        (
            "[Content_Types].xml",
            format!(
                r#"<Types xmlns="{package}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/word/document.xml" ContentType="{mime}.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="{mime}.styles+xml"/><Override PartName="/word/footnotes.xml" ContentType="{mime}.footnotes+xml"/>{kinds}</Types>"#
            ),
        ),
        (
            "_rels/.rels",
            format!(
                r#"<Relationships xmlns="{package}/relationships"><Relationship Id="r1" Type="{office}/officeDocument" Target="word/document.xml"/></Relationships>"#
            ),
        ),
        (
            "word/_rels/document.xml.rels",
            format!(
                r#"<Relationships xmlns="{package}/relationships"><Relationship Id="r1" Type="{office}/styles" Target="styles.xml"/><Relationship Id="r2" Type="{office}/footnotes" Target="footnotes.xml"/>{links}</Relationships>"#
            ),
        ),
        (
            "word/styles.xml",
            format!(r#"<w:styles xmlns:w="{W}">{STYLES}</w:styles>"#),
        ),
        (
            "word/footnotes.xml",
            format!(r#"<w:footnotes xmlns:w="{W}">{notes}</w:footnotes>"#),
        ),
        (
            "word/document.xml",
            format!(r#"<w:document xmlns:w="{W}"><w:body>{body}</w:body></w:document>"#),
        ),
    ];
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let parts = parts.map(|(name, text)| (name.to_owned(), text));
    for (name, text) in parts.into_iter().chain(extra) {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn p(properties: &str, run: &str, text: &str) -> String {
    format!(
        "<w:p><w:pPr>{properties}</w:pPr><w:r><w:rPr>{run}</w:rPr><w:t>{text}</w:t></w:r></w:p>"
    )
}

fn open(bytes: &[u8]) -> (Session<'_>, Snapshot) {
    let mut session = Session::default();
    let id = session.open_bytes(bytes).unwrap();
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    (session, snapshot)
}

struct Converted {
    before: Snapshot,
    after: Snapshot,
    content: String,
    /// Lost paragraph settings with the place of the paragraph, or none for a style.
    lost: Vec<(Option<usize>, &'static str)>,
}

fn convert(body: &str, version: OdfVersion) -> Converted {
    let bytes = docx(body);
    let (session, before) = open(&bytes);
    let plan = session
        .plan_conversion(&before, FileFormat::Odt(version))
        .unwrap();
    let order = before.model().order();
    let lost = plan
        .differences()
        .iter()
        .filter_map(|change| match change.subject {
            ConversionSubject::Layout {
                object,
                setting: name,
            } => Some((
                object.and_then(|id| order.iter().position(|other| *other == id)),
                name,
            )),
            _ => None,
        })
        .collect();
    assert_eq!(plan.encode(), Err(FileError::ConfirmationRequired));
    let saved = plan.encode_confirmed().unwrap();
    drop(plan);
    let (_, after) = open(&saved);
    let mut content = String::new();
    let mut archive = zip::ZipArchive::new(Cursor::new(&saved)).unwrap();
    let mut part = archive.by_name("content.xml").unwrap();
    std::io::Read::read_to_string(&mut part, &mut content).unwrap();
    Converted {
        before,
        after,
        content,
        lost,
    }
}

fn texts(snapshot: &Snapshot) -> Vec<String> {
    let model = snapshot.model();
    let text = |id| match model.object(id).unwrap() {
        Object::Paragraph(text) => text.to_string(),
        other => panic!("{other:?}"),
    };
    model.order().iter().map(|&id| text(id)).collect()
}

fn flow(snapshot: &Snapshot, index: usize) -> (Option<Alignment>, ParagraphFlow) {
    let model = snapshot.model();
    let (format, flow) = model.resolved_paragraph(model.order()[index]).unwrap();
    (format.alignment, flow)
}

fn size(snapshot: &Snapshot, index: usize) -> Option<u32> {
    let model = snapshot.model();
    let target = eoc::model::EditTarget::Object(model.order()[index]);
    let formats = model.layout_formats(target).unwrap();
    assert_eq!(formats.len(), 1);
    formats[0].format.font_size_hundredths_pt.map(|n| n.get())
}

#[test]
fn defaults_and_settings_of_word_keep_their_effect() {
    let body = [
        p("", "", "plain"),
        p(r#"<w:pStyle w:val="ListParagraph"/>"#, "", "list"),
        p(r#"<w:bidi/><w:jc w:val="center"/>"#, r#"<w:sz w:val="40"/>"#, "right"),
        p(
            r#"<w:kinsoku w:val="0"/><w:overflowPunct w:val="0"/><w:autoSpaceDE w:val="0"/><w:autoSpaceDN w:val="0"/><w:snapToGrid w:val="0"/><w:spacing w:before="40" w:after="0"/>"#,
            "",
            "grid",
        ),
    ]
    .concat();
    let made = convert(&body, OdfVersion::V1_4);
    assert_eq!(made.lost, []);
    assert_eq!(texts(&made.after), ["plain", "list", "right", "grid"]);
    for index in 0..4 {
        assert_eq!(
            flow(&made.after, index),
            flow(&made.before, index),
            "{index}"
        );
        assert_eq!(
            size(&made.after, index),
            size(&made.before, index),
            "{index}"
        );
    }
    let (_, plain) = flow(&made.after, 0);
    assert_eq!(plain.after, Some(160));
    assert_eq!(plain.line, Some(LineSpacing::Auto(278)));
    assert_eq!(size(&made.after, 0), Some(1200));
    assert_eq!(flow(&made.after, 1).1.contextual_spacing, Some(true));
}

#[test]
fn settings_without_a_form_in_odt_are_named() {
    let body = [
        p(
            r#"<w:spacing w:before="0" w:beforeAutospacing="1" w:afterLines="50"/>"#,
            "",
            "a",
        ),
        p(
            r#"<w:wordWrap w:val="0"/><w:jc w:val="distribute"/>"#,
            "",
            "b",
        ),
        p(
            r#"<w:tabs><w:tab w:val="bar" w:pos="300"/><w:tab w:val="left" w:pos="900"/></w:tabs>"#,
            "",
            "c",
        ),
        p(r#"<w:autoSpaceDE w:val="0"/>"#, "", "d"),
    ]
    .concat();
    let made = convert(&body, OdfVersion::V1_4);
    assert_eq!(
        made.lost,
        [
            (Some(0), "automatic-spacing"),
            (Some(0), "line-spacing-unit"),
            (Some(1), "word-wrap"),
            (Some(1), "distributed-text"),
            (Some(2), "tab-kind"),
            (Some(3), "east-asian-spacing"),
        ]
    );
    assert_eq!(texts(&made.after), ["a", "b", "c", "d"]);
    assert_eq!(flow(&made.after, 0).1.before, Some(280));
    assert_eq!(flow(&made.after, 1).0, Some(Alignment::Justify));
    let stops: Vec<_> = flow(&made.after, 2)
        .1
        .tabs
        .iter()
        .map(|t| t.position)
        .collect();
    assert_eq!(stops, [900]);

    let old = convert(&p("", "", "a"), OdfVersion::V1_2);
    assert_eq!(old.lost, [(None, "contextual-spacing")]);
}

#[test]
fn an_object_that_is_only_kept_does_not_stop_the_rest() {
    let field = r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:t>open field</w:t></w:r></w:p>"#;
    let body = [p(r#"<w:bidi/>"#, "", "a"), field.to_owned(), p("", "", "b")].concat();
    let made = convert(&body, OdfVersion::V1_4);
    assert!(
        made.before
            .model()
            .diagnostics()
            .any(|issue| issue.kind == eoc::model::DiagnosticKind::UnsupportedObject)
    );
    assert_eq!(texts(&made.after), ["a", "open field", "b"]);
}

#[test]
fn the_format_of_a_paragraph_end_is_named_when_it_differs_from_the_text() {
    let big = r#"<w:rPr><w:sz w:val="40"/></w:rPr>"#;
    let body = [p(big, r#"<w:sz w:val="40"/>"#, "same"), p(big, "", "other")].concat();
    let made = convert(&body, OdfVersion::V1_4);
    assert_eq!(made.lost, [(Some(1), "paragraph-mark")]);
    assert_eq!(size(&made.after, 0), Some(2000));
    assert_eq!(size(&made.after, 1), Some(1200));
}

/// Text, nested tables and blocks of every cell, with the bold text in stars.
fn cells(snapshot: &Snapshot, blocks: &[eoc::model::ObjectId]) -> String {
    let model = snapshot.model();
    let mut out = String::new();
    for &id in blocks {
        match model.object(id).unwrap() {
            Object::Paragraph(text) => {
                let properties = model.paragraph_properties(id).unwrap();
                if let Some(number) = &properties.flow.numbering {
                    out.push_str(&format!("{}.", number.level));
                }
                let mut text = text.to_string();
                for run in model.text_formats(id).unwrap().iter().rev() {
                    if run.format.bold == Some(true) {
                        text.insert(run.bytes.end, '*');
                        text.insert(run.bytes.start, '*');
                    }
                }
                out.push_str(&text);
                out.push_str(&"^".repeat(properties.references.len()));
            }
            Object::Table(table) => {
                out.push('[');
                for ((row, column), story) in table.stories() {
                    out.push_str(&format!("{row}{column}:{}", cells(snapshot, story)));
                }
                out.push(']');
            }
            other => panic!("{other:?}"),
        }
        out.push('|');
    }
    out
}

#[test]
fn cells_keep_their_blocks() {
    let bold = p("", "<w:b/>", "bold");
    let cell = |settings: &str, blocks: &str| {
        format!(
            r#"<w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/>{settings}</w:tcPr>{blocks}</w:tc>"#
        )
    };
    let table = |rows: &str| {
        format!(
            r#"<w:tbl><w:tblPr><w:tblW w:w="5000" w:type="pct"/><w:tblCellMar><w:left w:w="100" w:type="dxa"/></w:tblCellMar></w:tblPr><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>{rows}</w:tbl>"#
        )
    };
    let mixed = r#"<w:p><w:r><w:t xml:space="preserve">one </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>two</w:t></w:r></w:p>"#;
    let inner = table(&format!(
        "<w:tr>{}{}</w:tr>",
        cell("", &bold),
        cell("", &p("", "", "in"))
    ));
    let rows = format!(
        "<w:tr>{}{}</w:tr><w:tr>{}</w:tr>",
        cell(
            r#"<w:shd w:val="clear" w:fill="FFFF00"/>"#,
            &format!("{mixed}{}", p(r#"<w:jc w:val="center"/>"#, "", "b"))
        ),
        cell(
            r#"<w:vAlign w:val="center"/>"#,
            &format!("{inner}{}", p("", "", "after"))
        ),
        cell(
            r#"<w:gridSpan w:val="2"/>"#,
            &p(r#"<w:pStyle w:val="ListParagraph"/>"#, "", "wide")
        ),
    );
    let body = [p("", "", "a"), table(&rows), p("", "", "z")].concat();
    for version in [OdfVersion::V1_2, OdfVersion::V1_4] {
        let made = convert(&body, version);
        let [before, after] = [&made.before, &made.after].map(|s| cells(s, s.model().order()));
        assert_eq!(before, after);
        assert_eq!(
            after,
            "a|[00:one *two*|b|01:[00:*bold*|01:in|]|after|10:wide|]|z|"
        );
        let model = made.after.model();
        let Object::Table(table) = model.object(model.order()[1]).unwrap() else {
            panic!("no table");
        };
        let layout = table.document_layout().unwrap();
        assert_eq!(layout.widths, [2000, 2000]);
        assert_eq!(layout.cells[&(0, 0)].fill, Some([255, 255, 0]));
        assert_eq!(layout.cells[&(0, 0)].margins, [0, 10, 0, 100].map(Some));
        assert_eq!(table.cell(1, 0).unwrap().column_span, 2);
        let centered = table.story(0, 0)[1];
        let format = model.paragraph_format(centered).unwrap();
        assert_eq!(format.alignment, Some(Alignment::Center));
        let wide = model.resolved_paragraph(table.story(1, 0)[0]).unwrap().1;
        assert_eq!(wide.start, Some(720));
        assert_eq!(wide.after, Some(160));
    }
}

#[test]
fn a_table_at_the_start_has_the_page_of_the_document() {
    let page = r#"<w:sectPr><w:pgSz w:w="8000" w:h="9000"/><w:pgMar w:top="1000" w:right="700" w:bottom="1000" w:left="600" w:header="300" w:footer="400" w:gutter="0"/></w:sectPr>"#;
    let cell = format!("<w:tc><w:tcPr/>{}</w:tc>", p("", "<w:b/>", "cell"));
    let table = format!(
        r#"<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr>{cell}</w:tr></w:tbl>"#
    );
    for body in [
        format!("{table}{}{page}", p("", "", "after")),
        format!("{}{table}{}{page}", p("", "", "a"), p("", "", "after")),
    ] {
        let made = convert(&body, OdfVersion::V1_4);
        let sections = |snapshot: &Snapshot| {
            let model = snapshot.model();
            let paragraphs = model.order().iter().filter_map(|&id| {
                let properties = model.paragraph_properties(id).ok()?;
                let section = properties.section.as_deref()?;
                Some((id, section.page.width, section.page.left, section.page.top))
            });
            let found: Vec<_> = paragraphs.collect();
            let place = model.order().iter().position(|id| *id == found[0].0);
            assert_eq!(found.len(), 1);
            (place, found[0].1, found[0].2, found[0].3)
        };
        assert_eq!(sections(&made.after), sections(&made.before));
        assert_eq!(sections(&made.after).1, 8000);
        // Any second one would begin a new page.
        assert_eq!(
            made.content.matches("style:master-page-name").count(),
            1 + usize::from(body.starts_with("<w:tbl>"))
        );
    }
}

/// The text in parts of one font, as a layout of the file sees it.
fn shown_fonts(snapshot: &Snapshot, index: usize) -> Vec<(String, String)> {
    let model = snapshot.model();
    let id = model.order()[index];
    let Object::Paragraph(text) = model.object(id).unwrap() else {
        panic!("no paragraph");
    };
    let formats = model.layout_formats(eoc::model::EditTarget::Object(id));
    let mut parts: Vec<(String, String)> = Vec::new();
    for run in formats.unwrap() {
        let family = run.format.font_family.unwrap_or_default();
        let text = text[run.bytes].to_owned();
        match parts.last_mut() {
            Some((last, part)) if *last == family => part.push_str(&text),
            _ => parts.push((family, text)),
        }
    }
    parts
}

#[test]
fn every_script_keeps_its_font() {
    let body = [
        p("", "", "Latin中文"),
        p(r#"<w:pStyle w:val="Title"/>"#, "", "Latin中文"),
        p("", r#"<w:rFonts w:eastAsia="楷体"/>"#, "Latin中文"),
        p(
            "",
            r#"<w:rFonts w:ascii="One" w:hAnsi="One" w:eastAsia="One" w:cs="One"/>"#,
            "Latin中文",
        ),
    ]
    .concat();
    let made = convert(&body, OdfVersion::V1_4);
    let part = |font: &str, text: &str| (font.to_owned(), text.to_owned());
    let expected = [
        vec![part("Base", "Latin"), part("宋体", "中文")],
        vec![part("Head", "Latin"), part("黑体", "中文")],
        vec![part("Base", "Latin"), part("楷体", "中文")],
        vec![part("One", "Latin中文")],
    ];
    for (index, expected) in expected.iter().enumerate() {
        assert_eq!(
            &shown_fonts(&made.before, index),
            expected,
            "{index} in Word"
        );
        assert_eq!(&shown_fonts(&made.after, index), expected, "{index} in ODT");
    }
    // Only the third text has a font that neither the defaults nor its style give.
    let model = made.after.model();
    let direct = |index: usize| model.text_formats(model.order()[index]).unwrap().len();
    assert_eq!([direct(0), direct(1), direct(2)], [0, 0, 1]);
}

#[test]
fn notes_keep_the_style_of_their_paragraphs() {
    let mark = r#"<w:p><w:r><w:t>text</w:t></w:r><w:r><w:footnoteReference w:id="2"/></w:r></w:p>"#;
    let note = format!(
        r#"<w:footnote w:id="2">{}{}</w:footnote>"#,
        p(r#"<w:pStyle w:val="Title"/>"#, "", "one"),
        p("", "", "two")
    );
    let bytes = docx_with_notes(mark, &note);
    let (session, before) = open(&bytes);
    let plan = session
        .plan_conversion(&before, FileFormat::Odt(OdfVersion::V1_4))
        .unwrap();
    let lost = plan.differences().iter().any(|change| {
        matches!(change.subject, ConversionSubject::Layout { setting, .. } if setting == "note-format")
    });
    assert!(!lost);
    let saved = plan.encode_confirmed().unwrap();
    let mut archive = zip::ZipArchive::new(Cursor::new(&saved)).unwrap();
    let mut content = String::new();
    let mut part = archive.by_name("content.xml").unwrap();
    std::io::Read::read_to_string(&mut part, &mut content).unwrap();
    let body = content.split("<text:note-body>").nth(1).unwrap();
    let styles: Vec<_> = body
        .split("</text:note-body>")
        .next()
        .unwrap()
        .split("text:style-name=\"")
        .skip(1)
        .map(|rest| rest.split('"').next().unwrap())
        .collect();
    assert_eq!(styles, ["Title", "Normal"]);
}

/// The styles of the paragraphs in each header or footer with this tag, and the lost settings.
fn running_styles(
    sections: &[(&str, &str)],
    running: &[(&str, String)],
    tag: &str,
) -> (Vec<Vec<String>>, Vec<&'static str>, String) {
    let link = |kind: &str, id: &str| {
        format!(
            r#"<w:{kind}Reference xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" w:type="default" r:id="{id}"/>"#
        )
    };
    let body: String = sections
        .iter()
        .map(|(header, footer)| {
            let links = [link("header", header), link("footer", footer)].concat();
            p(&format!("<w:sectPr>{links}</w:sectPr>"), "", "text")
        })
        .collect();
    let bytes = docx_with_parts(&body, "", running);
    let (session, before) = open(&bytes);
    let plan = session
        .plan_conversion(&before, FileFormat::Odt(OdfVersion::V1_4))
        .unwrap();
    let lost = plan
        .differences()
        .iter()
        .filter_map(|change| match change.subject {
            ConversionSubject::Layout { setting, .. } => Some(setting),
            _ => None,
        })
        .collect();
    let saved = plan.encode_confirmed().unwrap();
    let mut archive = zip::ZipArchive::new(Cursor::new(&saved)).unwrap();
    let mut styles = String::new();
    let mut part = archive.by_name("styles.xml").unwrap();
    std::io::Read::read_to_string(&mut part, &mut styles).unwrap();
    let found = styles
        .split(&format!("<style:{tag}>"))
        .skip(1)
        .map(|rest| {
            let part = rest.split(&format!("</style:{tag}>")).next().unwrap();
            part.split("<text:p")
                .skip(1)
                .filter(|p| p.starts_with([' ', '>']))
                .map(|p| {
                    let start = p.split('>').next().unwrap();
                    let name = start.split("style-name=\"").nth(1);
                    name.map_or("", |rest| rest.split('"').next().unwrap())
                        .to_owned()
                })
                .collect()
        })
        .collect();
    (found, lost, styles)
}

#[test]
fn headers_and_footers_keep_the_styles_of_their_paragraphs() {
    let title = r#"<w:pStyle w:val="Title"/>"#;
    let list = r#"<w:pStyle w:val="ListParagraph"/>"#;
    let pages = r#"<w:p><w:pPr><w:pStyle w:val="ListParagraph"/></w:pPr><w:fldSimple w:instr=" NUMPAGES  \* MERGEFORMAT "><w:r><w:t>7</w:t></w:r></w:fldSimple></w:p>"#;
    let two_lines = r#"<w:p><w:pPr><w:pStyle w:val="Title"/></w:pPr><w:r><w:t>a</w:t><w:br/><w:t>b</w:t></w:r></w:p>"#;
    let running = [
        (
            "header",
            [p(title, "", "head"), p("", "", "plain")].concat(),
        ),
        ("footer", [two_lines, pages].concat()),
        ("header", p(list, "", "other")),
        ("footer", p(r#"<w:pStyle w:val="Missing"/>"#, "", "foot")),
    ];
    let sections = [("h0", "h1"), ("h2", "h3")];
    let (heads, lost, styles) = running_styles(&sections, &running, "header");
    assert_eq!(heads, [vec!["Title", ""], vec!["ListParagraph"]]);
    assert!(
        lost.iter()
            .all(|name| !matches!(*name, "header-format" | "field"))
    );
    assert!(styles.contains("<text:page-count"));
    let (feet, ..) = running_styles(&sections, &running, "footer");
    assert_eq!(feet, [vec!["Title", "Title", "ListParagraph"], vec![""]]);
}

#[test]
fn manual_breaks_stand_before_the_paragraph_that_follows() {
    let at = |kind: &str| format!(r#"<w:r><w:br w:type="{kind}"/></w:r>"#);
    let text = |text: &str| format!("<w:r><w:t>{text}</w:t></w:r>");
    let body = [
        format!("<w:p>{}{}</w:p>", at("page"), text("first")),
        format!("<w:p>{}{}</w:p>", text("end"), at("page")),
        p("", "", "after"),
        format!("<w:p>{}</w:p>", at("column")),
        p("", "", "column"),
        format!("<w:p>{}{}</w:p>", at("page"), text("start")),
        format!("<w:p>{}{}{}</w:p>", text("a"), at("page"), text("b")),
        format!("<w:p>{}</w:p>", at("page")),
    ]
    .concat();
    let bytes = docx(&body);
    let (session, before) = open(&bytes);
    let plan = session
        .plan_conversion(&before, FileFormat::Odt(OdfVersion::V1_4))
        .unwrap();
    let order = before.model().order();
    let named: Vec<_> = plan
        .differences()
        .iter()
        .filter_map(|change| match change.subject {
            ConversionSubject::ManualBreak { object, byte } => {
                Some((order.iter().position(|id| *id == object).unwrap(), byte))
            }
            _ => None,
        })
        .collect();
    assert_eq!(named, [(0, 0), (6, 1), (7, 0)]);
    let saved = plan.encode_confirmed().unwrap();
    let (_, after) = open(&saved);
    assert_eq!(
        texts(&after),
        [
            "\nfirst", "end", "after", "", "column", "start", "a\nb", "\n"
        ]
    );
    let breaks: Vec<_> = (0..8)
        .map(|index| {
            let flow = flow(&after, index).1;
            let page = flow.page_break_before == Some(true);
            (page, flow.column_break_before == Some(true))
        })
        .collect();
    let (none, page, column) = ((false, false), (true, false), (false, true));
    assert_eq!(breaks, [none, none, page, none, column, page, none, none]);
}

#[test]
fn text_after_a_manual_break_keeps_its_fonts() {
    let run = |fonts: &str, text: &str| {
        format!(r#"<w:r><w:rPr><w:rFonts {fonts}/></w:rPr><w:t>{text}</w:t></w:r>"#)
    };
    let own = run(
        r#"w:ascii="Head" w:hAnsi="Head" w:eastAsia="黑体""#,
        "中文ab",
    );
    let plain = "<w:r><w:t>中</w:t></w:r>";
    let broken = format!(r#"<w:p><w:r><w:br w:type="page"/></w:r>{own}{plain}</w:p>"#);
    let body = [p("", "", "a"), format!("<w:p>{own}{plain}</w:p>"), broken].concat();
    let made = convert(&body, OdfVersion::V1_4);
    assert_eq!(texts(&made.after), ["a", "中文ab中", "中文ab中"]);
    let fonts = shown_fonts(&made.after, 1);
    assert_eq!(fonts, shown_fonts(&made.before, 1));
    assert_eq!(fonts, shown_fonts(&made.after, 2));
}

/// Each letter of a paragraph with the font that it shows.
fn letters(snapshot: &Snapshot, index: usize) -> Vec<(char, String)> {
    let parts = shown_fonts(snapshot, index).into_iter();
    parts
        .flat_map(|(family, text)| {
            let letters: Vec<_> = text.chars().filter(|c| c.is_alphabetic()).collect();
            letters.into_iter().map(move |c| (c, family.clone()))
        })
        .collect()
}

#[test]
fn every_letter_after_a_manual_break_has_its_font_in_odt_and_back() {
    let own =
        r#"<w:r><w:rPr><w:rFonts w:ascii="Head" w:hAnsi="Head"/></w:rPr><w:t>abc</w:t></w:r>"#;
    let expected: Vec<_> = [('a', "Head"), ('b', "Head"), ('c', "Head")]
        .into_iter()
        .chain(['d', 'e', 'f'].map(|c| (c, "Base")))
        .map(|(c, family)| (c, family.to_owned()))
        .collect();
    for kind in ["page", "column"] {
        let broken = format!(
            r#"<w:p><w:r><w:br w:type="{kind}"/></w:r>{own}<w:r><w:t>def</w:t></w:r></w:p>"#
        );
        let bytes = docx(&[p("", "", "first"), broken].concat());
        let (session, before) = open(&bytes);
        assert_eq!(letters(&before, 1), expected, "{kind} source");
        let odt = FileFormat::Odt(OdfVersion::V1_4);
        let plan = session.plan_conversion(&before, odt).unwrap();
        let saved = plan.encode_confirmed().unwrap();
        let (session, there) = open(&saved);
        assert_eq!(texts(&there)[1], "abcdef");
        assert_eq!(letters(&there, 1), expected, "{kind} in ODT");
        let docx = FileFormat::Docx(eoc_io::Conformance::Transitional);
        let plan = session.plan_conversion(&there, docx).unwrap();
        let saved = plan.encode_confirmed().unwrap();
        let (_, back) = open(&saved);
        assert_eq!(letters(&back, 1), expected, "{kind} back in DOCX");
    }
}

/// The file with one text of a part replaced by another.
fn replaced(bytes: &[u8], name: &str, from: &str, to: &str) -> Vec<u8> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let mut part = archive.by_index(index).unwrap();
        let own = part.name().unwrap().into_owned();
        let mut data = Vec::new();
        std::io::Read::read_to_end(&mut part, &mut data).unwrap();
        if own == name {
            let text = String::from_utf8(data).unwrap();
            assert!(text.contains(from));
            data = text.replace(from, to).into_bytes();
        }
        let options = SimpleFileOptions::default().compression_method(part.compression());
        zip.start_file(own, options).unwrap();
        zip.write_all(&data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn sections_begin_on_the_side_of_the_page_that_word_names() {
    let section = |kind: &str| format!(r#"<w:sectPr><w:type w:val="{kind}"/></w:sectPr>"#);
    let body = [
        p(&section("nextPage"), "", "a"),
        p(&section("oddPage"), "", "b"),
        p("<w:pageBreakBefore/>", "", "c"),
        section("evenPage"),
    ]
    .concat();
    let bytes = docx(&body);
    let (session, before) = open(&bytes);
    let starts = |snapshot: &Snapshot| -> Vec<_> {
        let model = snapshot.model();
        let start = |&id| {
            let properties = model.paragraph_properties(id).unwrap();
            let start = properties.section.as_ref().map(|section| section.start);
            (start, properties.flow.page_break_before)
        };
        model.order().iter().map(start).collect()
    };
    for version in [OdfVersion::V1_2, OdfVersion::V1_3, OdfVersion::V1_4] {
        let plan = session
            .plan_conversion(&before, FileFormat::Odt(version))
            .unwrap();
        let saved = plan.encode_confirmed().unwrap();
        let (_, after) = open(&saved);
        assert_eq!(starts(&after), starts(&before));
        let mut archive = zip::ZipArchive::new(Cursor::new(&saved)).unwrap();
        let mut content = String::new();
        let mut part = archive.by_name("content.xml").unwrap();
        std::io::Read::read_to_string(&mut part, &mut content).unwrap();
        let named = version == OdfVersion::V1_4;
        assert_eq!(content.contains(r#"fo:break-before="odd-page""#), named);
        // The last one has a break of its own, and the page style still holds the side.
        assert!(!content.contains("even-page"));
        if named {
            // Word itself names the side only here.
            let usage = r#"style:page-usage="right""#;
            let other = replaced(&saved, "styles.xml", usage, r#"style:page-usage="all""#);
            let (_, after) = open(&other);
            assert_eq!(starts(&after), starts(&before));
        }
    }
}

#[test]
fn headers_with_the_same_text_and_other_styles_are_named() {
    let running = [
        ("header", p(r#"<w:pStyle w:val="Title"/>"#, "", "same")),
        ("footer", p("", "", "foot")),
        ("header", p("", "", "same")),
    ];
    let (heads, lost, _) = running_styles(&[("h0", "h1"), ("h2", "h1")], &running, "header");
    assert_eq!(heads, [[""], [""]]);
    assert_eq!(
        lost.iter().filter(|name| **name == "header-format").count(),
        2
    );
}

#[test]
fn columns_within_a_page_stay_around_their_text() {
    let paper = r#"<w:pgSz w:w="12000" w:h="15000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000" w:header="500" w:footer="500" w:gutter="0"/>"#;
    let section = |kind: &str, columns: &str| {
        format!(r#"<w:sectPr><w:type w:val="{kind}"/>{paper}<w:cols {columns}</w:sectPr>"#)
    };
    let two = r#"w:num="2" w:equalWidth="0"><w:col w:w="4000" w:space="1000"/><w:col w:w="5000"/></w:cols>"#;
    let three = r#"w:num="3" w:space="500"/>"#;
    let one = r#"w:space="500"/>"#;
    for (first, second) in [(one, two), (three, one), (two, three)] {
        let body = [
            p("", "", "a"),
            p(&section("nextPage", first), "", "b"),
            p("", "", "c"),
            p(&section("continuous", second), "", "d"),
            p("", "", "e"),
            section("continuous", one),
        ]
        .concat();
        let made = convert(&body, OdfVersion::V1_4);
        assert_eq!(texts(&made.after), ["a", "b", "c", "d", "e"]);
        assert_eq!(made.lost, []);
        let columns = |snapshot: &Snapshot| -> Vec<_> {
            let model = snapshot.model();
            let mut current = Vec::new();
            model
                .order()
                .iter()
                .map(|&id| {
                    let properties = model.paragraph_properties(id).unwrap();
                    if let Some(section) = properties.section.as_deref() {
                        current = section.columns.iter().map(|c| c.width).collect();
                        if current.len() == 1 {
                            current.clear();
                        }
                    }
                    current.clone()
                })
                .collect()
        };
        assert_eq!(columns(&made.after), columns(&made.before));
        // All five paragraphs share one page.
        assert_eq!(made.content.matches("style:master-page-name").count(), 1);
    }
}

#[test]
fn formulas_stay_in_their_paragraphs_as_files_of_their_own() {
    let math = "http://schemas.openxmlformats.org/officeDocument/2006/math";
    let formula = |text: &str| {
        format!(
            r#"<w:p><m:oMathPara xmlns:m="{math}"><m:oMath><m:r><m:t>{text}</m:t></m:r></m:oMath></m:oMathPara></w:p>"#
        )
    };
    let body = [p("", "", "a"), formula("x"), formula("y"), p("", "", "b")].concat();
    let made = convert(&body, OdfVersion::V1_4);
    let objects = |snapshot: &Snapshot| -> Vec<Object> {
        let model = snapshot.model();
        let all = model.order().iter().map(|&id| model.object(id).unwrap());
        all.cloned().collect()
    };
    assert_eq!(objects(&made.after), objects(&made.before));
    let text = made.content.split("<office:text").nth(1).unwrap();
    assert_eq!(text.matches("<text:p").count(), 4);
    assert_eq!(text.matches("<math").count(), 0);
    assert!(text.contains(r#"xlink:href="Object 2/""#));
}

#[test]
fn indents_counted_in_characters_become_the_distances_of_word() {
    let wide = r#"<w:sz w:val="32"/>"#;
    let body = [
        p(
            r#"<w:ind w:firstLineChars="200" w:firstLine="10"/>"#,
            wide,
            "中文",
        ),
        p(
            r#"<w:ind w:leftChars="100" w:left="10" w:rightChars="50" w:right="10"/>"#,
            "",
            "中文",
        ),
        p(r#"<w:ind w:left="300" w:firstLine="40"/>"#, "", "plain"),
    ]
    .concat();
    let made = convert(&body, OdfVersion::V1_4);
    let indents = |index| {
        let flow = flow(&made.after, index).1;
        [flow.start, flow.end, flow.first_line].map(Option::unwrap_or_default)
    };
    // Two characters of 16 points. The sides count in the 12 points of normal text.
    assert_eq!(indents(0), [0, 0, 640]);
    assert_eq!(indents(1), [240, 120, 0]);
    assert_eq!(indents(2), [300, 0, 40]);
    let named: Vec<_> = made
        .lost
        .iter()
        .filter(|(_, name)| *name == "character-indent")
        .map(|(index, _)| *index)
        .collect();
    assert_eq!(named, [Some(0), Some(1)]);
}
