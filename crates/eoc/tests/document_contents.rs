//! Contents lists whose entries are separate paragraphs, as Word and ODF producers write them.
use std::io::{Cursor, Read, Write};
use std::num::NonZeroU32;

use eoc::doc::{
    FieldCommand, FieldId, PaginationError, PrintOptions, ReferenceError, paginate_for_print,
    reference_index, refresh_fields,
};
use eoc::model::{
    BodyField, Capability, DiagnosticKind, Document, DocumentId, FieldCode, ModelError, Object,
    ObjectId, ParagraphFormat, ParagraphProperties, ReferenceKind, Snapshot, TextReference,
};
use eoc::text::{Fonts, TextStyle};
use eoc::{Conformance, EditTarget, FileError, FileFormat, OdfVersion, SaveTarget, Session};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

type Result<T> = std::result::Result<T, FileError>;

const CLASSES: [Conformance; 2] = [Conformance::Strict, Conformance::Transitional];
const CODE: &str = r#" TOC \o "1-2" \h \z \u "#;

#[derive(Clone, Copy, PartialEq)]
enum End {
    LastEntry,
    OwnParagraph,
}

fn rewrite(bytes: &[u8], name: &str, change: impl Fn(String) -> String) -> Vec<u8> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).unwrap();
        let path = file.name().unwrap().into_owned();
        let options = SimpleFileOptions::default().compression_method(file.compression());
        let mut data = Vec::new();
        file.read_to_end(&mut data).unwrap();
        if path == name {
            data = change(String::from_utf8(data).unwrap()).into_bytes();
        }
        out.start_file(path, options).unwrap();
        out.write_all(&data).unwrap();
    }
    out.finish().unwrap().into_inner()
}

fn part(bytes: &[u8], name: &str) -> String {
    let mut text = String::new();
    ZipArchive::new(Cursor::new(bytes))
        .unwrap()
        .by_name(name)
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    text
}

fn blank(format: FileFormat) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let key = session.create(format)?;
    let snapshot = session.document(key)?.snapshot()?;
    session.encode(&snapshot, SaveTarget::NewFile)
}

fn mark(kind: &str) -> String {
    format!(
        r#"<w:r><w:rPr><w:noProof/><w:webHidden/></w:rPr><w:fldChar w:fldCharType="{kind}"/></w:r>"#
    )
}

fn code(text: &str) -> String {
    format!(
        r#"<w:r><w:rPr><w:noProof/><w:webHidden/></w:rPr><w:instrText xml:space="preserve">{text}</w:instrText></w:r>"#
    )
}

const HEADINGS: [&str; 4] = ["AB", "形式", "CD", "形势"];

fn docx(class: Conformance, end: End) -> Result<Vec<u8>> {
    let mut body = String::new();
    for (index, title) in HEADINGS.iter().enumerate() {
        let start = if index == 0 {
            [mark("begin"), code(CODE), mark("separate")].concat()
        } else {
            String::new()
        };
        let last = index + 1 == HEADINGS.len() && end == End::LastEntry;
        body.push_str(&format!(
            r#"<w:p>{start}<w:hyperlink w:anchor="_Toc{index}" w:history="1"><w:r><w:rPr><w:noProof/></w:rPr><w:t>{title}</w:t></w:r><w:r><w:rPr><w:noProof/><w:webHidden/></w:rPr><w:tab/></w:r>{}{}{}<w:r><w:rPr><w:noProof/><w:webHidden/></w:rPr><w:t>9</w:t></w:r>{}</w:hyperlink>{}</w:p>"#,
            mark("begin"),
            code(&format!(r" PAGEREF _Toc{index} \h ")),
            mark("separate"),
            mark("end"),
            if last { mark("end") } else { String::new() }
        ));
    }
    if end == End::OwnParagraph {
        body.push_str(&format!("<w:p>{}</w:p>", mark("end")));
    }
    for (index, title) in HEADINGS.iter().enumerate() {
        body.push_str(&format!(
            r#"<w:p><w:pPr><w:pageBreakBefore/><w:outlineLvl w:val="{}"/></w:pPr><w:bookmarkStart w:id="{index}" w:name="_Toc{index}"/><w:r><w:t>{title}</w:t></w:r><w:bookmarkEnd w:id="{index}"/></w:p><w:p><w:r><w:t>1</w:t></w:r></w:p><w:p><w:r><w:t>2</w:t></w:r></w:p>"#,
            index % 2
        ));
    }
    Ok(rewrite(
        &blank(FileFormat::Docx(class))?,
        "word/document.xml",
        |xml| xml.replace("<w:p/>", &body),
    ))
}

fn odt(version: OdfVersion, protected: bool) -> Result<Vec<u8>> {
    let mut body = format!(
        r#"<text:table-of-content text:name="C" text:protected="{protected}"><text:table-of-content-source text:outline-level="2"><text:index-title-template>T</text:index-title-template></text:table-of-content-source><text:index-body><text:index-title text:name="H"><text:p>T</text:p></text:index-title>"#,
    );
    for (index, title) in HEADINGS.iter().enumerate() {
        body.push_str(&format!(
            r##"<text:p><text:a xlink:type="simple" xlink:href="#H{index}">{title}<text:tab/>9</text:a></text:p>"##
        ));
    }
    body.push_str("</text:index-body></text:table-of-content>");
    for (index, title) in HEADINGS.iter().enumerate() {
        body.push_str(&format!(
            r#"<text:h text:style-name="B" text:outline-level="{}"><text:bookmark text:name="H{index}"/>{title}</text:h><text:p>1</text:p><text:p>2</text:p>"#,
            1 + index % 2
        ));
    }
    let style = r#"<office:automatic-styles xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0"><style:style style:name="B" style:family="paragraph"><style:paragraph-properties fo:break-before="page"/></style:style></office:automatic-styles>"#;
    Ok(rewrite(
        &blank(FileFormat::Odt(version))?,
        "content.xml",
        |xml| {
            let start = xml.find("<office:text").unwrap();
            let open = start + xml[start..].find('>').unwrap();
            let close = xml.find("</office:text>");
            let tail = close.map_or(&xml[open + 1..], |at| &xml[at + "</office:text>".len()..]);
            let head = xml[..start].replace("<office:body>", &format!("{style}<office:body>"));
            format!(
                r#"{head}<office:text xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:xlink="http://www.w3.org/1999/xlink">{body}</office:text>{tail}"#
            )
        },
    ))
}

fn fonts(session: &Session<'_>, key: DocumentId) -> Fonts {
    let mut fonts = session.document_fonts(key).unwrap();
    for font in [
        include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
        include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf").as_slice(),
    ] {
        fonts.add_embedded(font.into()).unwrap();
    }
    fonts
}

fn options() -> PrintOptions {
    PrintOptions {
        default_style: TextStyle {
            families: vec!["EOC-Latn".into(), "EOC-Hans".into()],
            ..TextStyle::default()
        },
        ..PrintOptions::default()
    }
}

fn contents(snapshot: &Snapshot) -> FieldId {
    let model = snapshot.model();
    let index = reference_index(model).unwrap();
    index
        .fields
        .into_iter()
        .find(|id| {
            let kind = &model.paragraph_properties(id.paragraph).unwrap().references[id.index].kind;
            matches!(kind, ReferenceKind::Field(body)
                if matches!(body.code(), Some(FieldCode::TableOfContents { .. })))
        })
        .unwrap()
}

fn rows(snapshot: &Snapshot) -> Vec<String> {
    let model = snapshot.model();
    model
        .contents_paragraphs(contents(snapshot).paragraph)
        .unwrap()
        .into_iter()
        .map(|id| {
            let target = EditTarget::Object(id);
            target.text(model).unwrap().to_owned()
        })
        .collect()
}

fn reopen(session: &Session<'_>, snapshot: &Snapshot) -> Result<(Vec<u8>, Vec<String>)> {
    let bytes = session.encode(snapshot, SaveTarget::NewFile)?;
    let mut copy = Session::default();
    let key = copy.open_bytes(&bytes)?;
    let saved = copy.document(key)?.snapshot()?;
    assert_eq!(saved.model().order().len(), snapshot.model().order().len());
    let list = rows(&saved);
    Ok((bytes, list))
}

fn heading(snapshot: &Snapshot, title: &str) -> usize {
    let model = snapshot.model();
    model
        .order()
        .iter()
        .position(|&id| {
            model
                .resolved_paragraph(id)
                .unwrap()
                .0
                .heading_level
                .is_some()
                && EditTarget::Object(id).text(model).unwrap() == title
        })
        .unwrap()
}

/// Runs the same edits on every source and returns the saved bytes of each step.
fn exercise(source: &[u8]) -> Result<Vec<Vec<u8>>> {
    let mut session = Session::default();
    let key = session.open_bytes(source)?;
    let doc = session.document(key)?;
    let mut fonts = fonts(&session, key);
    let options = options();
    let base = doc.snapshot()?;
    assert_eq!(rows(&base), ["AB\t9", "形式\t9", "CD\t9", "形势\t9"]);
    let mut saved = Vec::new();

    let command = FieldCommand::ContentsPages(contents(&base));
    let numbered = refresh_fields(doc, &base, &mut fonts, &options, command).unwrap();
    let expected = ["AB\t2", "形式\t3", "CD\t4", "形势\t5"];
    assert_eq!(rows(&numbered), expected);
    let (bytes, list) = reopen(&session, &numbered)?;
    assert_eq!(list, expected);
    saved.push(bytes);
    let command = FieldCommand::RebuildContents(contents(&numbered));
    let same = refresh_fields(doc, &numbered, &mut fonts, &options, command).unwrap();
    assert_eq!(same.version(), numbered.version());

    // A new heading between two plain paragraphs adds an entry inside the list.
    let place = heading(&numbered, "形式") + 2;
    let added = doc.edit(numbered.version(), |tx| {
        let id = tx.insert(Object::Paragraph("EF".into()))?;
        tx.move_to(id, place)?;
        tx.set_paragraph_format(
            id,
            ParagraphFormat {
                heading_level: NonZeroU32::new(1),
                ..ParagraphFormat::default()
            },
        )
    })?;
    let command = FieldCommand::ContentsPages(contents(&added));
    assert!(matches!(
        refresh_fields(doc, &added, &mut fonts, &options, command),
        Err(PaginationError::Reference(ReferenceError::InvalidContents(
            _
        )))
    ));
    let command = FieldCommand::RebuildContents(contents(&added));
    let grown = refresh_fields(doc, &added, &mut fonts, &options, command).unwrap();
    let expected = ["AB\t2", "形式\t3", "EF\t3", "CD\t4", "形势\t5"];
    assert_eq!(rows(&grown), expected);
    let (bytes, list) = reopen(&session, &grown)?;
    assert_eq!(list, expected);
    saved.push(bytes);
    let back = doc.undo(grown.version())?;
    assert_eq!(rows(&back), ["AB\t2", "形式\t3", "CD\t4", "形势\t5"]);

    // Entries disappear together with their headings, down to a single one.
    let mut current = back;
    for (gone, expected) in [
        ("形式", vec!["AB\t2", "EF\t3", "CD\t4", "形势\t5"]),
        ("形势", vec!["AB\t2", "EF\t3", "CD\t4"]),
        ("AB", vec!["EF\t3", "CD\t4"]),
        ("CD", vec!["EF\t3"]),
    ] {
        let id = current.model().order()[heading(&current, gone)];
        // Level three lies outside the list.
        let plain = doc.edit(current.version(), |tx| {
            tx.set_paragraph_format(
                id,
                ParagraphFormat {
                    heading_level: NonZeroU32::new(3),
                    ..ParagraphFormat::default()
                },
            )
        })?;
        let command = FieldCommand::RebuildContents(contents(&plain));
        current = refresh_fields(doc, &plain, &mut fonts, &options, command).unwrap();
        assert_eq!(rows(&current), expected, "without {gone}");
        let (bytes, list) = reopen(&session, &current)?;
        assert_eq!(list, expected, "saved without {gone}");
        saved.push(bytes);
    }
    while doc.can_undo(current.version())? {
        current = doc.undo(current.version())?;
    }
    assert_eq!(rows(&current), rows(&base));
    Ok(saved)
}

#[test]
fn a_field_across_word_paragraphs_updates_grows_shrinks_and_keeps_both_ends() -> Result<()> {
    for class in CLASSES {
        for end in [End::LastEntry, End::OwnParagraph] {
            for bytes in exercise(&docx(class, end)?)? {
                let xml = part(&bytes, "word/document.xml");
                assert_eq!(xml.matches(CODE).count(), 1);
                let count = |kind: &str| xml.matches(&format!(r#""{kind}""#)).count();
                assert_eq!(count("begin"), count("end"));
                assert_eq!(count("begin"), count("separate"));
            }
        }
    }
    Ok(())
}

#[test]
fn an_open_document_contents_list_reads_as_entries_and_updates_in_its_index_body() -> Result<()> {
    for version in [OdfVersion::V1_2, OdfVersion::V1_3, OdfVersion::V1_4] {
        for protected in [false, true] {
            for bytes in exercise(&odt(version, protected)?)? {
                let xml = part(&bytes, "content.xml");
                assert_eq!(xml.matches("<text:table-of-content ").count(), 1);
                assert!(xml.contains(&format!(r#"text:protected="{protected}""#)));
                assert!(xml.contains(r#"<text:index-title text:name="H"><text:p>T</text:p>"#));
                let body = xml.split_once("</text:index-title>").unwrap().1;
                let (body, rest) = body.split_once("</text:index-body>").unwrap();
                assert!(body.contains("<text:p") && !rest.contains("<text:tab/>"));
            }
        }
    }
    Ok(())
}

fn refuses_typing(doc: &Document, snapshot: &Snapshot) -> Result<()> {
    let model = snapshot.model();
    for id in model.contents_paragraphs(contents(snapshot).paragraph)? {
        assert_eq!(model.capability(id)?, Capability::ReadOnly);
        let refused = Some(ModelError::Restricted {
            object: Some(id),
            level: Capability::ReadOnly,
            reason: DiagnosticKind::ProtectedRegion,
        });
        let typed = doc.edit(snapshot.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(0..0, "1")])
        });
        assert_eq!(typed.err(), refused);
        let replaced = doc.edit(snapshot.version(), |tx| {
            tx.replace(id, Object::Paragraph("1".into()))
        });
        assert_eq!(replaced.err(), refused);
        let removed = doc.edit(snapshot.version(), |tx| tx.remove(id).map(drop));
        assert_eq!(removed.err(), refused);
    }
    Ok(())
}

#[test]
fn updates_write_the_entries_of_a_protected_list_but_typing_does_not() -> Result<()> {
    let stored = ["AB\t9", "形式\t9", "CD\t9", "形势\t9"];
    let current = ["AB\t2", "形式\t3", "CD\t4", "形势\t5"];
    for version in [OdfVersion::V1_2, OdfVersion::V1_3, OdfVersion::V1_4] {
        let mut session = Session::default();
        let key = session.open_bytes(&odt(version, true)?)?;
        let doc = session.document(key)?;
        let mut fonts = fonts(&session, key);
        let base = doc.snapshot()?;
        refuses_typing(doc, &base)?;
        let print = PrintOptions {
            update_fields: true,
            ..options()
        };
        let (printed, _) = paginate_for_print(&base, &mut fonts, &print).unwrap();
        assert_eq!(rows(&printed), current);
        assert_eq!(rows(&doc.snapshot()?), stored);

        let command = FieldCommand::ContentsPages(contents(&base));
        let numbered = refresh_fields(doc, &base, &mut fonts, &options(), command).unwrap();
        assert_eq!(rows(&numbered), current);
        refuses_typing(doc, &numbered)?;
        let back = doc.undo(numbered.version())?;
        assert_eq!(rows(&back), stored);
        refuses_typing(doc, &back)?;
        let again = doc.redo(back.version())?;
        assert_eq!(rows(&again), current);

        let place = heading(&again, "形式") + 2;
        let added = doc.edit(again.version(), |tx| {
            let id = tx.insert(Object::Paragraph("EF".into()))?;
            tx.move_to(id, place)?;
            tx.set_paragraph_format(
                id,
                ParagraphFormat {
                    heading_level: NonZeroU32::new(1),
                    ..ParagraphFormat::default()
                },
            )
        })?;
        let command = FieldCommand::RebuildContents(contents(&added));
        let grown = refresh_fields(doc, &added, &mut fonts, &options(), command).unwrap();
        assert_eq!(
            rows(&grown),
            ["AB\t2", "形式\t3", "EF\t3", "CD\t4", "形势\t5"]
        );
        refuses_typing(doc, &grown)?;
    }
    Ok(())
}

fn in_protected_section(bytes: &[u8]) -> Vec<u8> {
    rewrite(bytes, "content.xml", |xml| {
        xml.replace(
            "<text:table-of-content ",
            r#"<text:section text:name="S" text:protected="true"><text:table-of-content "#,
        )
        .replace(
            "</text:table-of-content>",
            "</text:table-of-content></text:section>",
        )
    })
}

#[test]
fn a_contents_list_in_a_protected_section_stays_as_stored_in_updates_and_print() -> Result<()> {
    let stored = ["AB\t9", "形式\t9", "CD\t9", "形势\t9"];
    for version in [OdfVersion::V1_2, OdfVersion::V1_3, OdfVersion::V1_4] {
        let mut session = Session::default();
        let key = session.open_bytes(&in_protected_section(&odt(version, false)?))?;
        let doc = session.document(key)?;
        let mut fonts = fonts(&session, key);
        let base = doc.snapshot()?;
        let list = contents(&base);
        for command in [
            FieldCommand::ContentsPages(list),
            FieldCommand::RebuildContents(list),
        ] {
            let same = refresh_fields(doc, &base, &mut fonts, &options(), command).unwrap();
            assert_eq!(same.version(), base.version());
        }
        let options = PrintOptions {
            update_fields: true,
            ..options()
        };
        let (printed, pages) = paginate_for_print(&base, &mut fonts, &options).unwrap();
        assert_eq!(pages.len(), 5);
        assert_eq!(rows(&printed), stored);
        let text = base.model().order()[heading(&base, "CD") + 1];
        let edited = doc.edit(base.version(), |tx| {
            tx.replace(text, Object::Paragraph("3".into()))
        })?;
        let (bytes, saved) = reopen(&session, &edited)?;
        assert_eq!(saved, stored);
        assert!(part(&bytes, "content.xml").contains(r#"text:protected="true""#));
    }
    Ok(())
}

#[test]
fn printing_updates_every_entry_without_touching_the_open_document() -> Result<()> {
    let mut session = Session::default();
    let key = session.open_bytes(&docx(Conformance::Transitional, End::LastEntry)?)?;
    let doc = session.document(key)?;
    let base = doc.snapshot()?;
    let options = PrintOptions {
        update_fields: true,
        ..options()
    };
    let (printed, pages) = paginate_for_print(&base, &mut fonts(&session, key), &options).unwrap();
    assert_eq!(pages.len(), 5);
    assert_eq!(rows(&printed), ["AB\t2", "形式\t3", "CD\t4", "形势\t5"]);
    assert_eq!(doc.snapshot()?.version(), base.version());
    assert_eq!(rows(&base), ["AB\t9", "形式\t9", "CD\t9", "形势\t9"]);
    Ok(())
}

fn field(instruction: &str, bytes: std::ops::Range<usize>) -> TextReference {
    TextReference {
        bytes,
        kind: ReferenceKind::Field(BodyField {
            instruction: instruction.into(),
            locked: false,
            dirty: false,
        }),
    }
}

#[test]
fn a_list_built_in_the_model_is_written_as_one_field_across_its_paragraphs() -> Result<()> {
    for class in CLASSES {
        let mut session = Session::default();
        let key = session.create(FileFormat::Docx(class))?;
        let doc = session.document(key)?;
        let start = doc.snapshot()?;
        let first = start.model().order()[0];
        let entry = |tx: &mut eoc::model::Transaction<'_>, id: ObjectId, n: usize| {
            let references = if n == 0 {
                vec![field(CODE, 0..3)]
            } else {
                Vec::new()
            };
            tx.set_paragraph_properties(
                id,
                ParagraphProperties {
                    references,
                    continues_contents: n > 0,
                    ..ParagraphProperties::default()
                },
            )
        };
        let edited = doc.edit(start.version(), |tx| {
            tx.replace(first, Object::Paragraph("A\t9".into()))?;
            entry(tx, first, 0)?;
            for (n, text) in ["B\t9", "C\t9"].into_iter().enumerate() {
                let id = tx.insert(Object::Paragraph(text.into()))?;
                entry(tx, id, n + 1)?;
            }
            tx.insert(Object::Paragraph("D".into())).map(drop)
        })?;
        let (bytes, list) = reopen(&session, &edited)?;
        assert_eq!(list, ["A\t9", "B\t9", "C\t9"]);
        let xml = part(&bytes, "word/document.xml");
        assert_eq!(xml.matches(r#"w:fldCharType="begin""#).count(), 1);
        assert_eq!(xml.matches(r#"w:fldCharType="end""#).count(), 1);
    }
    Ok(())
}
