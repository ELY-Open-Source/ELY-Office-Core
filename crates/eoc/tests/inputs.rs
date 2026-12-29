use std::io::{Cursor, Read, Seek, SeekFrom, Write};

use eoc::{SaveTarget, Session, Source};

use eoc_io::Conformance::{self, Strict, Transitional};
use eoc_io::DocumentApp::{self, Doc, Show, Table};
use eoc_io::FileFormat::{self, Docx, Odp, Ods, Odt, Pptx, Xlsx};
use eoc_io::{Error, Input, OdfVersion, Package, Result};
use eoc_model::{Drawing, ModelError, Object, ObjectId, Shape, Snapshot};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const ORIGINAL: &str = "初版往返校验文本";
const REVISED: &str = "修订后往返校验文本";
const TYPES: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
const RELS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const MANIFEST: &str = "urn:oasis:names:tc:opendocument:xmlns:manifest:1.0";

fn pack(parts: Vec<(&str, String)>) -> Result<Vec<u8>> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (path, body) in parts {
        let method = if path == "mimetype" {
            CompressionMethod::Stored
        } else {
            CompressionMethod::Deflated
        };
        zip.start_file(
            path,
            SimpleFileOptions::default().compression_method(method),
        )?;
        zip.write_all(body.as_bytes())?;
    }
    Ok(zip.finish()?.into_inner())
}

fn part(bytes: &[u8], path: &str) -> Result<String> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    let mut value = String::new();
    archive.by_name(path)?.read_to_string(&mut value)?;
    Ok(value)
}

fn links(ns: &str, entries: &[(&str, &str, &str)]) -> String {
    let mut result = format!(r#"<k:Relationships xmlns:k="{RELS}">"#);
    for (id, kind, path) in entries {
        result.push_str(&format!(
            r#"<k:Relationship Id="{id}" Type="{ns}/{kind}" Target="{path}"/>"#
        ));
    }
    result.push_str("</k:Relationships>");
    result
}

fn theme(ns: &str) -> String {
    let colors = [
        "dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3", "accent4", "accent5",
        "accent6", "hlink", "folHlink",
    ]
    .iter()
    .enumerate()
    .map(|(n, name)| format!(r#"<{name}><srgbClr val="{n:06X}"/></{name}>"#))
    .collect::<String>();
    let fonts = r#"<latin typeface=""/><ea typeface=""/><cs typeface=""/>"#;
    let fills = "<noFill/>".repeat(3);
    let effects = "<effectStyle><effectLst/></effectStyle>".repeat(3);
    format!(
        r#"<theme xmlns="{ns}"><themeElements><clrScheme name="">{colors}</clrScheme>
        <fontScheme name=""><majorFont>{fonts}</majorFont><minorFont>{fonts}</minorFont></fontScheme>
        <fmtScheme name=""><fillStyleLst>{fills}</fillStyleLst><lnStyleLst><ln/><ln/><ln/></lnStyleLst>
        <effectStyleLst>{effects}</effectStyleLst><bgFillStyleLst>{fills}</bgFillStyleLst></fmtScheme>
        </themeElements></theme>"#
    )
}

fn openxml(app: DocumentApp, class: Conformance, mime: &str) -> Result<Vec<u8>> {
    let (word, grid, slides, drawing, rel, mode) = match class {
        Strict => (
            "http://purl.oclc.org/ooxml/wordprocessingml/main",
            "http://purl.oclc.org/ooxml/spreadsheetml/main",
            "http://purl.oclc.org/ooxml/presentationml/main",
            "http://purl.oclc.org/ooxml/drawingml/main",
            "http://purl.oclc.org/ooxml/officeDocument/relationships",
            "strict",
        ),
        Transitional => (
            "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
            "http://schemas.openxmlformats.org/spreadsheetml/2006/main",
            "http://schemas.openxmlformats.org/presentationml/2006/main",
            "http://schemas.openxmlformats.org/drawingml/2006/main",
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
            "transitional",
        ),
    };
    let mut files = vec![(
        "_rels/.rels",
        links(rel, &[("start", "officeDocument", "entry/body.xml")]),
    )];
    let mut declarations = format!(
        r#"<m:Types xmlns:m="{TYPES}">
        <m:Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
        <m:Override PartName="/entry/body.xml" ContentType="{mime}"/>"#
    );
    let mut parts = Vec::new();
    let main = match app {
        Doc => format!(
            r#"<d:document xmlns:d="{word}" d:conformance="{mode}">
            <d:body><d:p><d:r><d:t>{ORIGINAL}</d:t></d:r></d:p><d:sectPr/></d:body></d:document>"#
        ),
        Table => {
            files.push((
                "entry/_rels/body.xml.rels",
                links(
                    rel,
                    &[
                        ("back", "worksheet", "../grid/b.xml"),
                        ("text", "sharedStrings", "../grid/s.xml"),
                        ("front", "worksheet", "../grid/z.xml"),
                    ],
                ),
            ));
            parts.push(("grid/s.xml", "spreadsheetml.sharedStrings", format!(
                r#"<x:sst xmlns:x="{grid}" count="1" uniqueCount="1"><x:si><x:t>{ORIGINAL}</x:t></x:si></x:sst>"#
            )));
            parts.push((
                "grid/b.xml",
                "spreadsheetml.worksheet",
                format!(r#"<x:worksheet xmlns:x="{grid}"><x:sheetData/></x:worksheet>"#),
            ));
            parts.push((
                "grid/z.xml",
                "spreadsheetml.worksheet",
                format!(
                    r#"<x:worksheet xmlns:x="{grid}"><x:sheetData><x:row r="3"><x:c r="B3" t="s">
                <x:v>0</x:v></x:c></x:row></x:sheetData></x:worksheet>"#
                ),
            ));
            format!(
                r#"<x:workbook xmlns:x="{grid}" xmlns:k="{rel}" conformance="{mode}">
                <x:sheets><x:sheet name="{ORIGINAL}" sheetId="9" k:id="front"/>
                <x:sheet name="{REVISED}" sheetId="3" k:id="back"/></x:sheets></x:workbook>"#
            )
        }
        Show => {
            files.push((
                "entry/_rels/body.xml.rels",
                links(
                    rel,
                    &[
                        ("view", "slide", "../view/p.xml"),
                        ("design", "slideMaster", "../view/m.xml"),
                        ("theme", "theme", "../view/t.xml"),
                        ("settings", "presProps", "opts.xml"),
                    ],
                ),
            ));
            files.push((
                "view/_rels/p.xml.rels",
                links(rel, &[("base", "slideLayout", "l.xml")]),
            ));
            files.push((
                "view/_rels/l.xml.rels",
                links(rel, &[("master", "slideMaster", "m.xml")]),
            ));
            files.push((
                "view/_rels/m.xml.rels",
                links(
                    rel,
                    &[
                        ("style", "theme", "t.xml"),
                        ("layout", "slideLayout", "l.xml"),
                    ],
                ),
            ));
            let group =
                r#"<nvGrpSpPr><cNvPr id="1" name=""/><cNvGrpSpPr/><nvPr/></nvGrpSpPr><grpSpPr/>"#;
            parts.push((
                "entry/opts.xml",
                "presentationml.presProps",
                format!(r#"<presentationPr xmlns="{slides}"/>"#),
            ));
            parts.push(("view/t.xml", "theme", theme(drawing)));
            parts.push(("view/l.xml", "presentationml.slideLayout", format!(
                r#"<sldLayout xmlns="{slides}" type="blank"><cSld><spTree>{group}</spTree></cSld></sldLayout>"#
            )));
            parts.push(("view/m.xml", "presentationml.slideMaster", format!(
                r#"<sldMaster xmlns="{slides}" xmlns:k="{rel}"><cSld><spTree>{group}</spTree></cSld>
                <clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3"
                accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/>
                <sldLayoutIdLst><sldLayoutId id="2147483660" k:id="layout"/></sldLayoutIdLst></sldMaster>"#
            )));
            parts.push(("view/p.xml", "presentationml.slide", format!(
                r#"<sld xmlns="{slides}" xmlns:g="{drawing}"><cSld><spTree>{group}<sp><nvSpPr>
                <cNvPr id="3" name=""/><cNvSpPr txBox="1"/><nvPr/></nvSpPr>
                <spPr><g:xfrm><g:off x="360000" y="720000"/><g:ext cx="3600000" cy="1440000"/></g:xfrm>
                <g:prstGeom prst="rect"><g:avLst/></g:prstGeom></spPr>
                <txBody><g:bodyPr/><g:p><g:r><g:t>{ORIGINAL}</g:t></g:r></g:p></txBody></sp>
                </spTree></cSld></sld>"#
            )));
            format!(
                r#"<presentation xmlns="{slides}" xmlns:k="{rel}" conformance="{mode}">
                <sldMasterIdLst><sldMasterId id="2147483650" k:id="design"/></sldMasterIdLst>
                <sldIdLst><sldId id="292" k:id="view"/></sldIdLst>
                <sldSz cx="9144000" cy="6858000"/><notesSz cx="6858000" cy="9144000"/></presentation>"#
            )
        }
    };
    for (path, kind, xml) in parts {
        declarations.push_str(&format!(
            r#"<m:Override PartName="/{path}" ContentType="application/vnd.openxmlformats-officedocument.{kind}+xml"/>"#
        ));
        files.push((path, xml));
    }
    declarations.push_str("</m:Types>");
    files.push(("entry/body.xml", main));
    files.push(("[Content_Types].xml", declarations));
    pack(files)
}

fn odf(app: DocumentApp, mime: &str, version: &str) -> Result<Vec<u8>> {
    let body = match app {
        Doc => format!(r#"<o:text><t:p>{ORIGINAL}</t:p></o:text>"#),
        Table => format!(
            r#"<o:spreadsheet><b:table b:name="{ORIGINAL}"><b:table-column b:number-columns-repeated="2"/>
            <b:table-row b:number-rows-repeated="2"><b:table-cell b:number-columns-repeated="2"/></b:table-row>
            <b:table-row><b:table-cell/><b:table-cell o:value-type="string"><t:p>{ORIGINAL}</t:p></b:table-cell></b:table-row>
            </b:table><b:table b:name="{REVISED}"><b:table-column/><b:table-row><b:table-cell/></b:table-row>
            </b:table></o:spreadsheet>"#
        ),
        Show => format!(
            r#"<o:presentation><d:page d:name="{ORIGINAL}" d:master-page-name="m">
            <d:frame v:x="1cm" v:y="2cm" v:width="10cm" v:height="4cm">
            <d:text-box><t:p>{ORIGINAL}</t:p></d:text-box></d:frame></d:page></o:presentation>"#
        ),
    };
    let office = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
    let styles = format!(
        r#"<o:document-styles xmlns:o="{office}" xmlns:s="urn:oasis:names:tc:opendocument:xmlns:style:1.0"
        xmlns:f="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" o:version="{version}">
        <o:automatic-styles><s:page-layout s:name="p"><s:page-layout-properties f:page-width="25cm" f:page-height="19cm"/>
        </s:page-layout></o:automatic-styles>
        <o:master-styles><s:master-page s:name="m" s:page-layout-name="p"/></o:master-styles></o:document-styles>"#
    );
    let content = format!(
        r#"<o:document-content xmlns:o="{office}" o:version="{version}"
        xmlns:b="urn:oasis:names:tc:opendocument:xmlns:table:1.0"
        xmlns:t="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
        xmlns:d="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"
        xmlns:v="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0">
        <o:body>{body}</o:body></o:document-content>"#
    );
    let manifest = format!(
        r#"<k:manifest xmlns:k="{MANIFEST}" k:version="{version}">
        <k:file-entry k:full-path="/" k:version="{version}" k:media-type="{mime}-template"/>
        <k:file-entry k:full-path="content.xml" k:media-type="text/xml"/>
        <k:file-entry k:full-path="styles.xml" k:media-type="text/xml"/></k:manifest>"#
    );
    pack(vec![
        ("mimetype", format!("{mime}-template")),
        ("META-INF/manifest.xml", manifest),
        ("styles.xml", styles),
        ("content.xml", content),
    ])
}

fn revision(snapshot: &Snapshot, app: DocumentApp) -> Result<(ObjectId, Object)> {
    let model = snapshot.model();
    assert_eq!(model.order().len(), if app == Table { 2 } else { 1 });
    let id = model.order()[0];
    let mut object = model.object(id)?.clone();
    match (app, &mut object) {
        (Doc, Object::Paragraph(text))
        | (
            Show,
            Object::Drawing(Drawing {
                shape: Shape::TextBox(text),
                ..
            }),
        ) => {
            assert_eq!(text.as_str(), ORIGINAL);
            *text = REVISED.into();
        }
        (Table, Object::Table(sheet)) => {
            let mut cell = sheet.cell(2, 1).unwrap().clone();
            assert_eq!(cell.text, ORIGINAL);
            cell.text = REVISED.into();
            sheet.set(2, 1, cell)?;
            let Object::Table(back) = model.object(model.order()[1])? else {
                return Err(Error::InvalidPackage);
            };
            assert_eq!(back.cells().count(), 0);
        }
        _ => return Err(Error::InvalidPackage),
    }
    Ok((id, object))
}

fn with_file<T>(bytes: &[u8], run: impl FnOnce(&std::fs::File) -> Result<T>) -> Result<T> {
    use std::fs::{self, File};
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = std::env::current_exe()?.with_extension(format!("{}-{id}.zip", std::process::id()));
    let mut created = File::create_new(&path)?;
    let result = (|| {
        created.write_all(bytes)?;
        drop(created);
        let mut file = File::open(&path)?;
        file.seek(SeekFrom::Start(11))?;
        let result = run(&file)?;
        assert_eq!(file.stream_position()?, 11);
        assert_eq!(fs::read(&path)?, bytes);
        Ok(result)
    })();
    fs::remove_file(path)?;
    result
}

fn edited_template(bytes: &[u8], format: FileFormat) -> Result<Vec<u8>> {
    with_file(bytes, |file| {
        let mut session = Session::default();
        let doc_id = session.open(Source {
            file,
            credential: None,
        })?;
        assert_eq!(session.input(doc_id)?, Input::Template(format));
        assert!(session.source(doc_id)?.is_none());
        let document = session.document(doc_id)?;
        assert!(!document.is_read_only());
        let before = document.snapshot()?;
        let (id, edited) = revision(&before, format.app())?;
        let after = document.edit(before.version(), |tx| tx.replace(id, edited.clone()))?;
        assert_eq!(
            session.encode(&after, SaveTarget::Original),
            Err(Error::NeedsNewFile)
        );
        let output = session.encode(&after, SaveTarget::NewFile)?;
        assert!(document.is_modified()?);
        assert_eq!(document.saved_revision()?, 0);
        let (saved, reopened) = Package::open(&output)?;
        assert_eq!(saved.input(), Input::Document(format));
        assert!(!reopened.is_read_only());
        let snapshot = reopened.snapshot()?;
        let model = snapshot.model();
        assert_eq!(model.order().len(), before.model().order().len());
        assert_eq!(model.object(model.order()[0])?, &edited);
        if format.app() == Table {
            assert_eq!(
                model.object(model.order()[1])?,
                before.model().object(before.model().order()[1])?
            );
        }
        Ok(output)
    })
}

#[test]
fn openxml_templates_keep_conformance_and_change_the_main_type() -> Result<()> {
    for class in [Strict, Transitional] {
        for (target, family, native) in [
            (Docx(class), "wordprocessingml", "document"),
            (Xlsx(class), "spreadsheetml", "sheet"),
            (Pptx(class), "presentationml", "presentation"),
        ] {
            let base = format!("application/vnd.openxmlformats-officedocument.{family}");
            let source = openxml(target.app(), class, &format!("{base}.template.main+xml"))?;
            let output = edited_template(&source, target)?;
            let xml = part(&output, "[Content_Types].xml")?;
            let types = roxmltree::Document::parse(&xml).map_err(|_| Error::InvalidXml)?;
            let main: Vec<_> = types
                .root_element()
                .children()
                .filter(|node| {
                    node.has_tag_name((TYPES, "Override"))
                        && node.attribute("PartName") == Some("/entry/body.xml")
                })
                .collect();
            assert_eq!(main.len(), 1);
            assert_eq!(
                main[0].attribute("ContentType").unwrap(),
                format!("{base}.{native}.main+xml")
            );
            for path in ["_rels/.rels", "entry/_rels/body.xml.rels"] {
                if path == "_rels/.rels" || target.app() != Doc {
                    assert_eq!(part(&source, path)?, part(&output, path)?);
                }
            }
        }
    }
    Ok(())
}

#[test]
fn opendocument_templates_update_both_media_types_and_keep_version() -> Result<()> {
    for (version, profile) in [
        ("1.2", OdfVersion::V1_2),
        ("1.3", OdfVersion::V1_3),
        ("1.4", OdfVersion::V1_4),
    ] {
        for (target, kind) in [
            (Odt(profile), "text"),
            (Ods(profile), "spreadsheet"),
            (Odp(profile), "presentation"),
        ] {
            let mime = format!("application/vnd.oasis.opendocument.{kind}");
            let source = odf(target.app(), &mime, version)?;
            let output = edited_template(&source, target)?;
            assert_eq!(part(&output, "mimetype")?, mime);
            let xml = part(&output, "META-INF/manifest.xml")?;
            let manifest = roxmltree::Document::parse(&xml).map_err(|_| Error::InvalidXml)?;
            let root = manifest
                .root_element()
                .children()
                .find(|node| {
                    node.has_tag_name((MANIFEST, "file-entry"))
                        && node.attribute((MANIFEST, "full-path")) == Some("/")
                })
                .unwrap();
            assert_eq!(
                root.attribute((MANIFEST, "media-type")),
                Some(mime.as_str())
            );
            assert_eq!(root.attribute((MANIFEST, "version")), Some(version));
            assert_eq!(part(&output, "styles.xml")?, part(&source, "styles.xml")?);
        }
    }
    Ok(())
}

#[test]
fn macro_enabled_main_parts_alone_block_edit_and_encode() -> Result<()> {
    for (app, mime) in [
        (
            Doc,
            "application/vnd.ms-word.document.macroEnabled.main+xml",
        ),
        (
            Table,
            "application/vnd.ms-excel.sheet.macroEnabled.main+xml",
        ),
        (
            Show,
            "application/vnd.ms-powerpoint.presentation.macroEnabled.main+xml",
        ),
    ] {
        let bytes = openxml(app, Transitional, mime)?;
        let (package, document) = Package::open(&bytes)?;
        assert_eq!(package.input(), Input::MacroEnabled(app));
        assert!(document.is_read_only());
        let before = document.snapshot()?;
        let (id, replacement) = revision(&before, app)?;
        let mut called = false;
        let edit = document.edit(before.version(), |tx| {
            called = true;
            tx.replace(id, replacement)
        });
        assert!(matches!(edit, Err(ModelError::ReadOnly)));
        assert!(!called);
        let after = document.snapshot()?;
        assert_eq!(after.version(), before.version());
        assert_eq!(after.model().object(id)?, before.model().object(id)?);
        assert_eq!(package.encode(&after), Err(Error::ReadOnly));
        assert_eq!(document.mark_saved(&after), Err(ModelError::ReadOnly));
        assert!(matches!(
            document.undo(after.version()),
            Err(ModelError::ReadOnly)
        ));
        assert!(matches!(
            document.redo(after.version()),
            Err(ModelError::ReadOnly)
        ));
        assert!(matches!(
            document.restore_insertions(0, 0, vec![]),
            Err(ModelError::ReadOnly)
        ));
        with_file(&bytes, |file| {
            let mut session = Session::default();
            let doc_id = session.open(Source {
                file,
                credential: None,
            })?;
            let snap = session.document(doc_id)?.snapshot()?;
            assert_eq!(
                session.encode(&snap, SaveTarget::Original),
                Err(Error::ReadOnly)
            );
            assert_eq!(
                session.encode(&snap, SaveTarget::NewFile),
                Err(Error::ReadOnly)
            );
            Ok(())
        })?;
    }
    Ok(())
}

fn formats() -> impl Iterator<Item = FileFormat> {
    [Doc, Table, Show].into_iter().flat_map(|app| {
        [Strict, Transitional]
            .map(|class| app.ooxml(class))
            .into_iter()
            .chain(
                [
                    OdfVersion::V1_2,
                    OdfVersion::V1_3,
                    OdfVersion::V1_4,
                    OdfVersion::V1_4Extended,
                ]
                .map(|v| app.odf(v)),
            )
    })
}

fn object(app: DocumentApp, value: &str) -> Result<Object> {
    Ok(match app {
        Doc => Object::Paragraph(value.into()),
        Table => {
            let mut table = eoc_model::Table::new(1_048_576, 16_384)?;
            table.set(
                2,
                1,
                eoc_model::Cell {
                    text: value.into(),
                    ..Default::default()
                },
            )?;
            Object::Table(table)
        }
        Show => Object::Drawing(Drawing {
            left_emu: 31_877,
            top_emu: 188_003,
            width_emu: 4_017_023,
            height_emu: 841_039,
            shape: Shape::TextBox(value.into()),
        }),
    })
}

fn check_contents(snapshot: &Snapshot, app: DocumentApp, value: Option<&str>) -> Result<()> {
    let model = snapshot.model();
    match value {
        Some(text) => {
            assert_eq!(model.order().len(), 1);
            assert_eq!(model.object(model.order()[0])?, &object(app, text)?);
        }
        None => match app {
            Doc => {
                assert_eq!(model.order().len(), 1);
                assert_eq!(
                    model.object(model.order()[0])?,
                    &Object::Paragraph(String::new())
                );
            }
            Table => {
                assert_eq!(model.order().len(), 1);
                let Object::Table(table) = model.object(model.order()[0])? else {
                    return Err(Error::InvalidPackage);
                };
                assert_eq!(table.cells().count(), 0);
                assert_eq!((table.rows(), table.columns()), (1_048_576, 16_384));
            }
            Show => assert!(model.order().is_empty()),
        },
    }
    Ok(())
}

fn verify(bytes: &[u8], format: FileFormat, text: Option<&str>) -> Result<()> {
    let mut session = Session::default();
    let id = session.open_bytes(bytes)?;
    assert_eq!(session.input(id)?, Input::Document(format));
    let doc = session.document(id)?;
    assert!(!doc.is_modified()? && !doc.is_read_only());
    check_contents(&doc.snapshot()?, format.app(), text)?;
    session.close(id)?;
    Ok(())
}

fn blank_and_first(format: FileFormat, value: &str) -> Result<(Vec<u8>, Vec<u8>)> {
    let mut session = Session::default();
    let id = session.create(format)?;
    let app = format.app();
    assert!(session.source(id)?.is_none());
    assert_eq!(session.input(id)?, Input::Document(format));
    let doc = session.document(id)?;
    let initial = doc.snapshot()?;
    check_contents(&initial, app, None)?;
    assert_eq!(
        session.encode(&initial, SaveTarget::Original),
        Err(Error::NeedsNewFile)
    );
    let blank = session.encode(&initial, SaveTarget::NewFile)?;
    verify(&blank, format, None)?;
    let new = object(app, value)?;
    let first = doc.edit(initial.version(), |tx| {
        if app == Show {
            tx.insert(new)?;
            Ok(())
        } else {
            tx.replace(initial.model().order()[0], new)
        }
    })?;
    assert!(doc.is_modified()?);
    let first_bytes = session.encode(&first, SaveTarget::NewFile)?;
    verify(&first_bytes, format, Some(value))?;
    let undone = doc.undo(first.version())?;
    assert!(!doc.is_modified()?);
    verify(&session.encode(&undone, SaveTarget::NewFile)?, format, None)?;
    let redone = doc.redo(undone.version())?;
    verify(
        &session.encode(&redone, SaveTarget::NewFile)?,
        format,
        Some(value),
    )?;
    Ok((blank, first_bytes))
}

#[test]
fn application_defaults_match_native_formats() {
    for (app, expected, alternative) in [
        (Doc, Docx(Transitional), Odt(OdfVersion::V1_4)),
        (Table, Xlsx(Transitional), Ods(OdfVersion::V1_4)),
        (Show, Pptx(Transitional), Odp(OdfVersion::V1_4)),
    ] {
        assert_eq!(app.default_format(), expected);
        assert_eq!(app.odf(OdfVersion::default()), alternative);
    }
}

#[test]
fn all_native_profiles_save_from_file_and_reopen_each_snapshot() -> Result<()> {
    for format in formats() {
        let (_, first) = blank_and_first(format, ORIGINAL)?;
        with_file(&first, |file| {
            let mut session = Session::default();
            let id = session.open(Source {
                file,
                credential: None,
            })?;
            assert!(std::ptr::eq(session.source(id)?.unwrap().file, file));
            let document = session.document(id)?;
            let before = document.snapshot()?;
            check_contents(&before, format.app(), Some(ORIGINAL))?;
            let replacement = object(format.app(), REVISED)?;
            let after = document.edit(before.version(), |tx| {
                tx.replace(before.model().order()[0], replacement)
            })?;
            let original = session.encode(&after, SaveTarget::Original)?;
            let copy = session.encode(&after, SaveTarget::NewFile)?;
            for bytes in [&original, &copy] {
                verify(bytes, format, Some(REVISED))?;
            }
            verify(
                &session.encode(&before, SaveTarget::NewFile)?,
                format,
                Some(ORIGINAL),
            )?;
            assert!(document.is_modified()?);
            assert_eq!(document.saved_revision()?, 0);
            session.close(id)?;
            assert_eq!(
                session.encode(&after, SaveTarget::Original),
                Err(Error::Model(ModelError::WrongDocument))
            );
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn native_text_preserves_xml_delimiters_whitespace_and_unicode() -> Result<()> {
    for format in formats() {
        blank_and_first(format, "  初版\t往返<&\"'> \n校验文本  \u{1f642}e\u{301}  ")?;
    }
    Ok(())
}

#[test]
fn refuse_cross_document_encodes_and_unsupported_content_without_mutation() -> Result<()> {
    for format in formats() {
        let (package, doc) = Package::create(format)?;
        let (other, _) = Package::create(format)?;
        let blank = doc.snapshot()?;
        assert_eq!(
            other.encode(&blank),
            Err(Error::Model(ModelError::WrongDocument))
        );
        let with_style = doc.edit(blank.version(), |tx| {
            tx.insert_style(Default::default())?;
            Ok(())
        })?;
        assert_eq!(package.encode(&with_style), Err(Error::Unrepresentable));
        let undone = doc.undo(with_style.version())?;
        let with_equation = doc.edit(undone.version(), |tx| {
            tx.insert(Object::Equation(eoc_model::Equation::Atom("1".into())))?;
            Ok(())
        })?;
        assert_eq!(package.encode(&with_equation), Err(Error::Unrepresentable));
        assert_eq!(doc.snapshot()?.version(), with_equation.version());
        assert!(doc.is_modified()?);
        assert_eq!(doc.saved_revision()?, 0);
        verify(&package.encode(&blank)?, format, None)?;
    }
    Ok(())
}

#[test]
fn extended_templates_preserve_local_extensions_in_either_xml_part() -> Result<()> {
    let ns = "urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0";
    let style = format!(
        r#"<s:style xmlns:s="urn:oasis:names:tc:opendocument:xmlns:style:1.0"
        s:name="g1" s:family="graphic"><s:graphic-properties xmlns:ext="{ns}" ext:allow-overlap="true"/></s:style>"#
    );
    for (app, kind) in [
        (Doc, "text"),
        (Table, "spreadsheet"),
        (Show, "presentation"),
    ] {
        let mime = format!("application/vnd.oasis.opendocument.{kind}");
        let source = odf(app, &mime, "1.4")?;
        for location in ["styles.xml", "content.xml"] {
            let mut styles = part(&source, "styles.xml")?;
            let mut content = part(&source, "content.xml")?;
            if location == "styles.xml" {
                styles = styles.replace(
                    "</o:automatic-styles>",
                    &format!("{style}</o:automatic-styles>"),
                );
            } else {
                content = content.replace(
                    "<o:body>",
                    &format!("<o:automatic-styles>{style}</o:automatic-styles><o:body>"),
                );
            }
            let bytes = pack(vec![
                ("mimetype", part(&source, "mimetype")?),
                (
                    "META-INF/manifest.xml",
                    part(&source, "META-INF/manifest.xml")?,
                ),
                ("styles.xml", styles),
                ("content.xml", content),
            ])?;
            let output = edited_template(&bytes, app.odf(OdfVersion::V1_4Extended))?;
            assert_eq!(part(&bytes, "styles.xml")?, part(&output, "styles.xml")?);
            assert!(part(&output, location)?.contains(&style));
        }
    }
    Ok(())
}

#[test]
fn invalid_archive_or_content_does_not_change_the_source_or_file_position() -> Result<()> {
    let original = openxml(
        Doc,
        Strict,
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml",
    )?;
    let malformed = pack(vec![
        ("_rels/.rels", part(&original, "_rels/.rels")?),
        (
            "[Content_Types].xml",
            part(&original, "[Content_Types].xml")?,
        ),
        ("entry/body.xml", "<x>".into()),
    ])?;
    for (bytes, error) in [
        (&original[..original.len() / 2], Error::InvalidPackage),
        (malformed.as_slice(), Error::InvalidXml),
    ] {
        with_file(bytes, |file| {
            let mut session = Session::default();
            let first = session.open_bytes(&original)?;
            let before = session.document(first)?.snapshot()?;
            assert_eq!(
                session.open(Source {
                    file,
                    credential: None
                }),
                Err(error)
            );
            assert_eq!(
                session.document(first)?.snapshot()?.version(),
                before.version()
            );
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn xlsx_escape_boundary_does_not_consume_the_following_character() -> Result<()> {
    for class in [Strict, Transitional] {
        for value in ["_x0041\r", "_xD800\r", "_x0041\0_x005f\u{ffff}"] {
            blank_and_first(Xlsx(class), value)?;
        }
    }
    Ok(())
}

#[test]
fn odf_local_extension_on_a_space_survives_replacing_the_text() -> Result<()> {
    let ext = "urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0";
    for app in [Doc, Table, Show] {
        let (blank, edited) = blank_and_first(app.odf(OdfVersion::V1_4), "A B")?;
        let content = if app == Doc {
            part(&blank, "content.xml")?.replace(
                "<text:p/>",
                &format!(r#"<text:p>A<text:s xmlns:ext="{ext}"/>B</text:p>"#),
            )
        } else {
            part(&edited, "content.xml")?
                .replace("<text:s ", &format!(r#"<text:s xmlns:ext="{ext}" "#))
        };
        let mut files = vec![
            ("mimetype", part(&edited, "mimetype")?),
            (
                "META-INF/manifest.xml",
                part(&edited, "META-INF/manifest.xml")?,
            ),
            ("content.xml", content),
        ];
        if app == Show {
            files.push(("styles.xml", part(&edited, "styles.xml")?));
        }
        let source = pack(files)?;
        let format = app.odf(OdfVersion::V1_4Extended);
        verify(&source, format, Some("A B"))?;
        let mut session = Session::default();
        let id = session.open_bytes(&source)?;
        let doc = session.document(id)?;
        let first = doc.snapshot()?;
        for value in ["C D", REVISED, ""] {
            let replacement = object(app, value)?;
            let next = doc.edit(doc.snapshot()?.version(), |tx| {
                tx.replace(first.model().order()[0], replacement)
            })?;
            let bytes = session.encode(&next, SaveTarget::NewFile)?;
            verify(&bytes, format, Some(value))?;
        }
    }
    Ok(())
}

#[test]
fn deleting_a_local_extension_does_not_overwrite_root_namespace_bindings() -> Result<()> {
    let ext = "urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0";
    let (blank, _) = blank_and_first(Odt(OdfVersion::V1_4), ORIGINAL)?;
    let base = part(&blank, "content.xml")?.replace(
        "<office:document-content ",
        r#"<office:document-content xmlns:ext="urn:other" xmlns:loext="urn:old" xmlns:loext1="urn:first" "#,
    );
    for (attr, retain) in [("xmlns:ext", false), ("xmlns", false), ("xmlns:ext", true)] {
        let kept = if retain {
            format!(r#" xmlns:k="{ext}""#)
        } else {
            String::new()
        };
        let content = base.replace(
            "<text:p/>",
            &format!(
                r#"<text:p><text:tab {attr}="{ext}"/></text:p><text:p{kept}>{REVISED}</text:p>"#
            ),
        );
        let source = pack(vec![
            ("mimetype", part(&blank, "mimetype")?),
            (
                "META-INF/manifest.xml",
                part(&blank, "META-INF/manifest.xml")?,
            ),
            ("content.xml", content),
        ])?;
        let mut session = Session::default();
        let id = session.open_bytes(&source)?;
        let doc = session.document(id)?;
        let first = doc.snapshot()?;
        let after = doc.edit(first.version(), |tx| {
            tx.remove(first.model().order()[0])?;
            Ok(())
        })?;
        let result = session.encode(&after, SaveTarget::NewFile)?;
        verify(&result, Odt(OdfVersion::V1_4Extended), Some(REVISED))?;
        let xml = part(&result, "content.xml")?;
        let tree = roxmltree::Document::parse(&xml).map_err(|_| Error::InvalidXml)?;
        let root = tree.root_element();
        for (prefix, uri) in [
            ("ext", "urn:other"),
            ("loext", "urn:old"),
            ("loext1", "urn:first"),
        ] {
            assert_eq!(root.lookup_namespace_uri(Some(prefix)), Some(uri));
        }
        assert_eq!(xml.matches(ext).count(), 1);
        assert_eq!(root.namespaces().any(|n| n.uri() == ext), !retain);
    }
    Ok(())
}
