//! ODT files as Word writes them convert to DOCX with everything that both formats hold.
use std::io::{Cursor, Write};

use eoc::model::{
    Alignment, Break, DiagnosticKind, EditTarget, LineSpacing, Location, Marker, ModelError,
    NumberFormat, Object, PreferredWidth, Snapshot, Table,
};
use eoc::{FileError, FileFormat, Session};
use eoc_io::Conformance;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

const NAMES: &str = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" office:version="1.4""#;
const MIME: &str = "application/vnd.oasis.opendocument.text";

fn odt(automatic: &str, body: &str) -> Vec<u8> {
    odt_with_styles(automatic, "", body)
}

fn odt_with_styles(automatic: &str, common: &str, body: &str) -> Vec<u8> {
    let manifest = "urn:oasis:names:tc:opendocument:xmlns:manifest:1.0";
    let parts = [
        ("mimetype", MIME.to_owned()),
        (
            "META-INF/manifest.xml",
            format!(
                r#"<manifest:manifest xmlns:manifest="{manifest}" manifest:version="1.4"><manifest:file-entry manifest:full-path="/" manifest:version="1.4" manifest:media-type="{MIME}"/><manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/><manifest:file-entry manifest:full-path="styles.xml" manifest:media-type="text/xml"/></manifest:manifest>"#
            ),
        ),
        (
            "content.xml",
            format!(
                "<office:document-content {NAMES}><office:automatic-styles>{automatic}</office:automatic-styles><office:body><office:text>{body}</office:text></office:body></office:document-content>"
            ),
        ),
        (
            "styles.xml",
            format!(
                r#"<office:document-styles {NAMES}><office:styles><style:default-style style:family="table"><style:table-properties fo:margin-left="0in" table:border-model="collapsing" style:writing-mode="lr-tb" table:align="left"/></style:default-style><style:default-style style:family="table-cell"><style:table-cell-properties fo:background-color="transparent" style:glyph-orientation-vertical="auto" style:vertical-align="top" fo:wrap-option="wrap"/></style:default-style><style:style style:name="Normal" style:family="paragraph"/>{common}</office:styles></office:document-styles>"#
            ),
        ),
    ];
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in parts {
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        zip.start_file(name, options).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn open(bytes: &[u8]) -> (Session<'_>, Snapshot) {
    let mut session = Session::default();
    let id = session.open_bytes(bytes).unwrap();
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    (session, snapshot)
}

fn to_word(bytes: &[u8]) -> Vec<u8> {
    let (session, snapshot) = open(bytes);
    let target = FileFormat::Docx(Conformance::Transitional);
    let plan = session.plan_conversion(&snapshot, target).unwrap();
    plan.encode_confirmed().unwrap()
}

fn table(snapshot: &Snapshot, index: usize) -> &Table {
    let model = snapshot.model();
    match model.object(model.order()[index]).unwrap() {
        Object::Table(table) => table,
        other => panic!("{other:?}"),
    }
}

/// Row, column and the text of each paragraph of all cells.
fn cells(snapshot: &Snapshot, table: &Table) -> Vec<(u32, u32, String)> {
    let model = snapshot.model();
    let mut found = Vec::new();
    for ((row, column), story) in table.stories() {
        for &id in story {
            let Object::Paragraph(text) = model.object(id).unwrap() else {
                panic!("no paragraph");
            };
            found.push((row, column, text.to_string()));
        }
    }
    found
}

#[test]
fn tables_of_word_are_read_and_converted() {
    let side = r##"fo:border="0.0069in solid #000000" style:writing-mode="lr-tb" fo:padding-top="0in" fo:padding-left="0.075in" fo:padding-bottom="0in" fo:padding-right="0.075in""##;
    let styles = format!(
        r##"<style:style style:name="T" style:family="table"><style:table-properties style:width="3.001in" fo:margin-left="0in" table:align="left"/></style:style><style:style style:name="C" style:family="table-column"><style:table-column-properties style:column-width="1.5in"/></style:style><style:style style:name="R" style:family="table-row"><style:table-row-properties fo:keep-together="always"/></style:style><style:style style:name="A" style:family="table-cell"><style:table-cell-properties {side}/></style:style><style:style style:name="B" style:family="table-cell"><style:table-cell-properties fo:background-color="#FFFF00" {side}/></style:style>"##
    );
    let cell = |settings: &str, text: &str| {
        format!(
            r#"<table:table-cell table:style-name="A"{settings}><text:p text:style-name="Normal">{text}</text:p></table:table-cell>"#
        )
    };
    let wide = r#" table:number-columns-spanned="2""#;
    let body = format!(
        r#"<text:p>before</text:p><table:table table:style-name="T"><table:table-columns><table:table-column table:style-name="C"/><table:table-column table:style-name="C"/></table:table-columns><table:table-header-rows><table:table-row table:style-name="R">{}{}</table:table-row></table:table-header-rows><text:soft-page-break/><table:table-row>{}<table:covered-table-cell/></table:table-row><table:table-row><table:table-cell table:style-name="B"><text:p>c</text:p><text:p><text:span>d</text:span></text:p></table:table-cell>{}</table:table-row></table:table><text:p>after</text:p>"#,
        cell("", "a"),
        cell("", "b"),
        cell(wide, "wide"),
        cell("", "e"),
    );
    let source = odt(&styles, &body);
    let (_, read) = open(&source);
    let saved = to_word(&source);
    let (_, written) = open(&saved);
    for snapshot in [&read, &written] {
        assert_eq!(snapshot.model().order().len(), 3);
        let table = table(snapshot, 1);
        assert_eq!((table.rows(), table.columns()), (3, 2));
        let expected = [
            (0, 0, "a"),
            (0, 1, "b"),
            (1, 0, "wide"),
            (2, 0, "c"),
            (2, 0, "d"),
            (2, 1, "e"),
        ];
        let expected = expected.map(|(row, column, text)| (row, column, text.to_owned()));
        assert_eq!(cells(snapshot, table), expected);
        assert_eq!(table.cell(1, 0).unwrap().column_span, 2);
        let layout = table.document_layout().unwrap();
        assert_eq!(layout.widths, [2160, 2160]);
        assert_eq!(layout.header_rows, 1);
        assert!(layout.rows[&0].keep_together);
        let marked = &layout.cells[&(2, 0)];
        assert_eq!(marked.fill, Some([255, 255, 0]));
        assert_eq!(marked.margins, [0, 108, 0, 108].map(Some));
        assert_eq!(marked.borders[0].unwrap().width_eighth_pt, 4);
    }
    // Word fits columns to their content unless the cells prefer a width.
    let layout = table(&written, 1).document_layout().unwrap();
    assert_eq!(layout.preferred_width, Some(PreferredWidth::Twips(4320)));
    let wide = |row, column| layout.cells[&(row, column)].preferred_width;
    assert_eq!(wide(0, 1), Some(PreferredWidth::Twips(2160)));
    assert_eq!(wide(1, 0), Some(PreferredWidth::Twips(4320)));
    // What is left out is not silent: the table is marked and cannot be edited.
    let model = read.model();
    let id = model.order()[1];
    let marked = model.diagnostics().any(|found| {
        let object = match &found.location {
            Location::Source { object, .. } => *object,
            _ => None,
        };
        found.kind == DiagnosticKind::UnsupportedObject && object == Some(id)
    });
    assert!(marked);
}

#[test]
fn a_table_with_unknown_rows_is_not_read_in_part() {
    let row = |text: &str| {
        format!(
            "<table:table-row><table:table-cell><text:p>{text}</text:p></table:table-cell></table:table-row>"
        )
    };
    let body = format!(
        "<table:table><table:table-column/>{}<table:table-row-group>{}</table:table-row-group></table:table><text:p>after</text:p>",
        row("a"),
        row("b")
    );
    let source = odt("", &body);
    let (_, read) = open(&source);
    assert_eq!(read.model().order().len(), 1);
    assert!(read.model().diagnostics().next().is_some());
}

#[test]
fn lists_of_word_keep_their_markers() {
    let level = |depth: u32, marker: &str, settings: &str| {
        format!(
            r#"<text:list-level-style-{marker} text:level="{depth}" {settings}><style:list-level-properties text:space-before="0.25in" text:min-label-width="0.25in" text:list-level-position-and-space-mode="label-alignment"><style:list-level-label-alignment text:label-followed-by="listtab" fo:margin-left="0.5in" fo:text-indent="-0.25in"/></style:list-level-properties></text:list-level-style-{marker}>"#
        )
    };
    let bullets = format!(
        r#"<text:list-style style:name="L1">{}</text:list-style>"#,
        level(
            1,
            "bullet",
            r#"text:style-name="Mark" text:bullet-char="•""#
        )
    );
    let named = r#"style:num-list-format-name="N""#;
    let numbers = format!(
        r#"<text:list-style style:name="L2">{}{}</text:list-style>"#,
        level(
            1,
            "number",
            &format!(r#"{named} style:num-suffix="、" style:num-format="一, 十, 一○○(简), ...""#)
        ),
        level(
            2,
            "number",
            &format!(
                r#"{named} style:num-suffix=")" style:num-format="a" style:num-letter-sync="true""#
            )
        ),
    );
    let lists = [bullets, numbers].concat();
    let body = r#"<text:list text:style-name="L1"><text:list-item><text:p>a</text:p></text:list-item></text:list><text:list text:style-name="L2"><text:list-item><text:p>b</text:p><text:list><text:list-item><text:p>c</text:p></text:list-item></text:list></text:list-item></text:list>"#;
    // Word writes the same lists into both parts.
    let source = odt_with_styles(&lists, &lists, body);
    let (_, read) = open(&source);
    let saved = to_word(&source);
    let (_, written) = open(&saved);
    for snapshot in [&read, &written] {
        let model = snapshot.model();
        let found: Vec<_> = model
            .order()
            .iter()
            .map(|&id| {
                let flow = model.resolved_paragraph(id).unwrap().1;
                let number = flow.numbering.unwrap();
                let level = &number.levels[usize::from(number.level)];
                (
                    level.marker,
                    level.pattern.clone(),
                    level.indent,
                    level.first_line,
                )
            })
            .collect();
        let expected = [
            (Marker::Bullet, "•"),
            (Marker::Number(NumberFormat::ChineseCounting), "%1、"),
            (Marker::Number(NumberFormat::LowerLetter), "%2)"),
        ];
        let expected =
            expected.map(|(marker, pattern)| (marker, pattern.to_owned(), Some(720), Some(-360)));
        assert_eq!(found, expected);
    }
}

#[test]
fn a_column_break_before_a_paragraph_stands_in_its_text() {
    let styles = r#"<style:style style:name="B" style:family="paragraph" style:parent-style-name="Normal"><style:paragraph-properties fo:break-before="column"/></style:style><style:style style:name="P" style:family="paragraph" style:parent-style-name="Normal"><style:paragraph-properties fo:break-before="page"/></style:style>"#;
    let body = r#"<text:p>a</text:p><text:p text:style-name="B">b</text:p><text:p text:style-name="B"/><text:p text:style-name="P">c</text:p>"#;
    let saved = to_word(&odt(styles, body));
    let (_, written) = open(&saved);
    let model = written.model();
    let found: Vec<_> = model
        .order()
        .iter()
        .map(|&id| {
            let Object::Paragraph(text) = model.object(id).unwrap() else {
                panic!("no paragraph");
            };
            let properties = model.paragraph_properties(id).unwrap();
            let page = properties.flow.page_break_before == Some(true);
            (text.to_string(), properties.breaks.clone(), page)
        })
        .collect();
    let column = vec![(0, Break::Column)];
    let expected = [
        ("a", vec![], false),
        ("\nb", column.clone(), false),
        ("\n", column, false),
        ("c", vec![], true),
    ];
    assert_eq!(
        found,
        expected.map(|(text, breaks, page)| (text.to_owned(), breaks, page))
    );
}

#[test]
fn defaults_and_fonts_of_each_script_come_along() {
    let faces = |names: &[&str]| -> String {
        let face = |name: &&str| {
            format!(r#"<style:font-face style:name="{name}" svg:font-family="{name}"/>"#)
        };
        names.iter().map(face).collect()
    };
    let faces = faces(&["Georgia", "KaiTi", "David", "Impact", "SimHei", "Arial"]);
    let default = r#"<style:default-style style:family="paragraph"><style:paragraph-properties fo:margin-bottom="0.3in" fo:line-height="150%" fo:text-align="justify" fo:widows="0" fo:orphans="0"/><style:text-properties style:font-name="Georgia" style:font-name-asian="KaiTi" style:font-name-complex="David" fo:font-size="15pt" style:font-size-asian="15pt" style:font-size-complex="15pt" fo:language="de" fo:country="DE"/></style:default-style>"#;
    let styles = r#"<style:style style:name="Head" style:family="paragraph" style:parent-style-name="Normal"><style:text-properties style:font-name="Impact" style:font-name-asian="SimHei"/></style:style>"#;
    let direct = r#"<style:style style:name="T" style:family="text"><style:text-properties style:font-name="Arial" style:font-name-asian="SimHei"/></style:style><style:style style:name="B" style:family="paragraph" style:parent-style-name="Normal"><style:paragraph-properties fo:break-before="column"/></style:style>"#;
    let body = r#"<text:p text:style-name="Normal">ab中文</text:p><text:p text:style-name="Head">ab中文</text:p><text:p text:style-name="B"><text:span text:style-name="T">ab中文</text:span>中</text:p>"#;
    let svg = r#"xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0""#;
    let source = odt_with_styles(direct, &format!("{default}{styles}"), body);
    let declared = format!("<office:font-face-decls {svg}>{faces}</office:font-face-decls>");
    let source = with_text(
        &source,
        "styles.xml",
        "<office:styles>",
        &format!("{declared}<office:styles>"),
    );
    let source = with_text(
        &source,
        "content.xml",
        "<office:automatic-styles>",
        &format!("{declared}<office:automatic-styles>"),
    );
    let saved = to_word(&source);
    let (_, written) = open(&saved);
    let model = written.model();
    let settings = model.word_settings();
    assert_eq!(settings.default_flow.after, Some(432));
    assert_eq!(settings.default_flow.line, Some(LineSpacing::Auto(360)));
    assert_eq!(settings.default_flow.widow_control, Some(false));
    assert_eq!(
        settings.default_paragraph.alignment,
        Some(Alignment::Justify)
    );
    let size = settings.default_format.font_size_hundredths_pt;
    assert_eq!(size.map(|size| size.get()), Some(1500));
    assert_eq!(model.document_language(), Some("de-DE"));
    let fonts = model.default_fonts().unwrap();
    let named = [&fonts.ascii, &fonts.ansi, &fonts.asian, &fonts.complex];
    let named = named.map(|name| name.as_deref().unwrap_or_default());
    assert_eq!(named, ["Georgia", "Georgia", "KaiTi", "David"]);
    let shown: Vec<_> = model
        .order()
        .iter()
        .map(|&id| {
            let Object::Paragraph(text) = model.object(id).unwrap() else {
                panic!("no paragraph");
            };
            let runs = model.layout_formats(EditTarget::Object(id)).unwrap();
            let family = |at: char| {
                let at = text.find(at).unwrap();
                let run = runs.iter().find(|run| run.bytes.contains(&at)).unwrap();
                run.format.font_family.clone().unwrap()
            };
            let last = runs.last().unwrap().format.font_family.clone().unwrap();
            [family('a'), family('中'), last]
        })
        .collect();
    assert_eq!(
        shown,
        [
            ["Georgia", "KaiTi", "KaiTi"],
            ["Impact", "SimHei", "SimHei"],
            ["Arial", "SimHei", "KaiTi"],
        ]
    );
}

#[test]
fn text_in_cells_keeps_its_own_fonts() {
    let names = ["Georgia", "SimHei", "Arial", "KaiTi"];
    let faces: String = names
        .iter()
        .map(|name| format!(r#"<style:font-face style:name="{name}" svg:font-family="{name}"/>"#))
        .collect();
    let svg = r#"xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0""#;
    let declared = format!("<office:font-face-decls {svg}>{faces}</office:font-face-decls>");
    let default = r#"<style:default-style style:family="paragraph"><style:text-properties style:font-name="Georgia" style:font-name-asian="SimHei"/></style:default-style>"#;
    let direct = r#"<style:style style:name="T" style:family="text"><style:text-properties style:font-name="Arial" style:font-name-asian="KaiTi"/></style:style><style:style style:name="A" style:family="table-cell"><style:table-cell-properties fo:wrap-option="wrap"/></style:style>"#;
    let body = r#"<table:table><table:table-column/><table:table-row><table:table-cell table:style-name="A"><text:p text:style-name="Normal"><text:span text:style-name="T">ab中文</text:span>cd中</text:p></table:table-cell></table:table-row></table:table><text:p>after</text:p>"#;
    let source = odt_with_styles(direct, default, body);
    let source = with_text(
        &source,
        "styles.xml",
        "<office:styles>",
        &format!("{declared}<office:styles>"),
    );
    let source = with_text(
        &source,
        "content.xml",
        "<office:automatic-styles>",
        &format!("{declared}<office:automatic-styles>"),
    );
    let saved = to_word(&source);
    let (_, written) = open(&saved);
    let model = written.model();
    let id = table(&written, 0).story(0, 0)[0];
    let Object::Paragraph(text) = model.object(id).unwrap() else {
        panic!("no paragraph");
    };
    let mut found: Vec<(String, String)> = Vec::new();
    for run in model.layout_formats(EditTarget::Object(id)).unwrap() {
        let family = run.format.font_family.unwrap_or_default();
        let part = &text[run.bytes];
        match found.last_mut() {
            Some((last, text)) if *last == family => text.push_str(part),
            _ => found.push((family, part.to_owned())),
        }
    }
    let expected = [
        ("Arial", "ab"),
        ("KaiTi", "中文"),
        ("Georgia", "cd"),
        ("SimHei", "中"),
    ];
    assert_eq!(
        found,
        expected.map(|(font, part)| (font.to_owned(), part.to_owned()))
    );
}

#[test]
fn protected_parts_stop_a_conversion_by_name_until_they_are_open() {
    let section = r#"<text:p>free</text:p><text:section text:name="S" text:protected="true"><text:p>locked</text:p></text:section>"#;
    let table = r#"<text:p>free</text:p><table:table table:name="T" table:protected="true"><table:table-column/><table:table-row><table:table-cell><text:p>locked</text:p></table:table-cell></table:table-row></table:table>"#;
    // LibreOffice Writer protects each cell and not the table.
    let cell = r#"<text:p>free</text:p><table:table table:name="T"><table:table-column table:number-columns-repeated="2"/><table:table-row><table:table-cell><text:p>open</text:p></table:table-cell><table:table-cell table:protected="true"><text:p>locked</text:p></table:table-cell></table:table-row></table:table>"#;
    let target = FileFormat::Docx(Conformance::Transitional);
    for (body, flag) in [
        (section, "text:protected"),
        (table, "table:protected"),
        (cell, "table:protected"),
    ] {
        let source = odt("", body);
        let (session, snapshot) = open(&source);
        let locked = snapshot.model().order()[1];
        let refused = session.plan_conversion(&snapshot, target).err();
        assert!(
            matches!(
                refused,
                Some(FileError::Model(ModelError::Restricted {
                    object: Some(id),
                    reason: DiagnosticKind::ProtectedRegion,
                    ..
                })) if id == locked
            ),
            "{flag} {refused:?}"
        );
        let (from, to) = (format!(r#"{flag}="true""#), format!(r#"{flag}="false""#));
        let saved = to_word(&with_text(&source, "content.xml", &from, &to));
        let (_, written) = open(&saved);
        assert_eq!(written.model().order().len(), 2, "{flag}");
    }
}

/// A text with these page styles, in the order that the paragraphs of the body name them.
fn with_pages(automatic: &str, header: &str, footer: &str) -> Vec<u8> {
    let first = r#"<style:style style:name="P0" style:family="paragraph" style:parent-style-name="Normal" style:master-page-name="M"/>"#;
    let common = r#"<style:style style:name="Header" style:family="paragraph" style:parent-style-name="Normal"/><style:style style:name="Footer" style:family="paragraph" style:parent-style-name="Normal"/><style:style style:name="PageNumber" style:family="text"/><style:style style:name="Loud" style:family="text"><style:text-properties fo:font-weight="bold"/></style:style>"#;
    let body = r#"<text:p text:style-name="P0">one</text:p>"#;
    let source = odt_with_styles(first, common, body);
    let drawn = r#"xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0" office:version"#;
    let source = with_text(&source, "styles.xml", "office:version", drawn);
    let pages = format!(
        r#"</office:styles><office:automatic-styles><style:page-layout style:name="L"><style:page-layout-properties fo:page-width="8in" fo:page-height="11in" fo:margin-top="0.5in" fo:margin-bottom="0.5in" fo:margin-left="1in" fo:margin-right="1in"/><style:header-style><style:header-footer-properties fo:min-height="0.5in"/></style:header-style><style:footer-style><style:header-footer-properties fo:min-height="0.5in"/></style:footer-style></style:page-layout>{automatic}</office:automatic-styles><office:master-styles><style:master-page style:name="M" style:page-layout-name="L"><style:header>{header}</style:header><style:footer>{footer}</style:footer></style:master-page></office:master-styles>"#
    );
    with_text(&source, "styles.xml", "</office:styles>", &pages)
}

/// The XML of the only header or footer, and whether the conversion names lost formats.
fn running(source: &[u8], kind: &str) -> (String, bool) {
    let (session, snapshot) = open(source);
    let target = FileFormat::Docx(Conformance::Transitional);
    let plan = session.plan_conversion(&snapshot, target).unwrap();
    let lost = format!("{:?}", plan.differences()).contains("header-format");
    let bytes = plan.encode_confirmed().unwrap();
    let mut archive = zip::ZipArchive::new(Cursor::new(&bytes[..])).unwrap();
    let mut text = String::new();
    let mut part = archive.by_name(&format!("word/{kind}1.xml")).unwrap();
    std::io::Read::read_to_string(&mut part, &mut text).unwrap();
    (text, lost)
}

#[test]
fn a_page_number_in_a_frame_of_word_is_one_line_with_its_style() {
    let frame = |place: &str| {
        format!(
            r#"<style:style style:name="F" style:family="graphic"><style:graphic-properties style:wrap="parallel" style:vertical-rel="paragraph" style:horizontal-rel="page-content" {place} style:vertical-pos="from-top"/></style:style>"#
        )
    };
    let number = |y: &str, span: &str| {
        format!(
            r#"<text:p text:style-name="Footer"><draw:frame draw:style-name="F" text:anchor-type="paragraph" svg:y="{y}"><draw:text-box fo:min-height="0in"><text:p text:style-name="Footer"><text:span text:style-name="{span}"><text:page-number text:fixed="false">1</text:page-number></text:span></text:p></draw:text-box></draw:frame></text:p>"#
        )
    };
    let field = r#"<w:fldSimple w:instr=" PAGE " w:dirty="true"/>"#;
    let footer = |align: &str| {
        let align = match align {
            "" => String::new(),
            _ => format!(r#"<w:jc w:val="{align}"/>"#),
        };
        format!(r#"<w:p><w:pPr><w:pStyle w:val="Footer"/>{align}</w:pPr>{field}</w:p></w:ftr>"#)
    };
    let center = r#"style:horizontal-pos="center""#;
    for (place, y, span, align, lost) in [
        (center, "0.0006in", "PageNumber", "center", false),
        (
            r#"style:horizontal-pos="right""#,
            "0in",
            "PageNumber",
            "end",
            false,
        ),
        (center, "0in", "Loud", "center", true),
        (center, "1in", "PageNumber", "", true),
        (
            r#"style:horizontal-pos="from-left""#,
            "0in",
            "PageNumber",
            "",
            true,
        ),
    ] {
        let header = r#"<text:p text:style-name="Header">name</text:p>"#;
        let source = with_pages(&frame(place), header, &number(y, span));
        let (xml, named) = running(&source, "footer");
        assert!(xml.ends_with(&footer(align)), "{place} {y} {span}: {xml}");
        assert_eq!(xml.matches("<w:p>").count(), 1, "{xml}");
        assert_eq!(named, lost, "{place} {y} {span}");
        let (xml, _) = running(&source, "header");
        assert!(xml.contains(r#"<w:pStyle w:val="Header"/>"#), "{xml}");
    }
}

#[test]
fn paragraphs_of_a_header_stay_apart_with_their_own_sides() {
    let automatic = r#"<style:style style:name="H1" style:family="paragraph" style:parent-style-name="Header"><style:paragraph-properties fo:text-align="end"/></style:style><style:style style:name="H2" style:family="paragraph" style:parent-style-name="Header"><style:paragraph-properties fo:margin-left="1in"/></style:style>"#;
    for (second, lost) in [("Header", false), ("H2", true)] {
        let header = format!(
            r#"<text:p text:style-name="H1">one</text:p><text:p text:style-name="{second}">two</text:p>"#
        );
        let source = with_pages(automatic, &header, "<text:p>x</text:p>");
        let (xml, named) = running(&source, "header");
        let (one, two) = xml.split_once("</w:p>").unwrap();
        let style = r#"<w:pStyle w:val="Header"/>"#;
        assert!(
            one.contains(&format!(r#"{style}<w:jc w:val="end"/>"#)),
            "{xml}"
        );
        assert!(one.contains("one") && two.contains("two"), "{xml}");
        assert!(two.contains(style) && !two.contains("<w:jc"), "{xml}");
        assert_eq!(named, lost);
    }
}

/// The file with one text of a part replaced by another.
fn with_text(bytes: &[u8], name: &str, from: &str, to: &str) -> Vec<u8> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let mut part = archive.by_index(index).unwrap();
        let own = part.name().unwrap().into_owned();
        let mut text = String::new();
        std::io::Read::read_to_string(&mut part, &mut text).unwrap();
        if own == name {
            assert!(text.contains(from));
            text = text.replace(from, to);
        }
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        zip.start_file(own, options).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}
