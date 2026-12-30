#[path = "inputs/array_conversion.rs"]
mod array_conversion;
#[path = "inputs/book_protection.rs"]
mod book_protection;
#[path = "inputs/calculation_settings.rs"]
mod calculation_settings;
#[path = "inputs/calendar_conversion.rs"]
mod calendar_conversion;
#[path = "inputs/calendar_output.rs"]
mod calendar_output;
#[path = "inputs/clean.rs"]
mod clean;
#[path = "inputs/convert.rs"]
mod convert;
#[path = "inputs/delimited.rs"]
mod delimited;
#[path = "inputs/encrypted_session.rs"]
mod encrypted_session;
#[path = "inputs/external.rs"]
mod external;
#[path = "inputs/find.rs"]
mod find;
#[path = "inputs/font_layout.rs"]
mod font_layout;
#[path = "inputs/formula_booleans.rs"]
mod formula_booleans;
#[path = "inputs/function_caches.rs"]
mod function_caches;
#[path = "inputs/function_perf.rs"]
mod function_perf;
#[path = "inputs/functions_ods.rs"]
mod functions_ods;
#[path = "inputs/functions_xlsx.rs"]
mod functions_xlsx;
#[path = "inputs/grid_bold.rs"]
mod grid_bold;
#[path = "inputs/legacy.rs"]
mod legacy;
#[path = "inputs/link_object.rs"]
mod link_object;
#[path = "inputs/link_odf.rs"]
mod link_odf;
#[path = "inputs/link_workbook.rs"]
mod link_workbook;
#[path = "inputs/mail_merge.rs"]
mod mail_merge;
#[path = "inputs/notes_conversion.rs"]
mod notes_conversion;
#[path = "inputs/notes_ods.rs"]
mod notes_ods;
#[path = "inputs/notes_xlsx.rs"]
mod notes_xlsx;
#[path = "inputs/number_storage.rs"]
mod number_storage;
#[path = "inputs/odf_merge.rs"]
mod odf_merge;
#[path = "inputs/odp_order.rs"]
mod odp_order;
#[path = "inputs/ods_arrays.rs"]
mod ods_arrays;
#[path = "inputs/ods_filters.rs"]
mod ods_filters;
#[path = "inputs/ods_numbers.rs"]
mod ods_numbers;
#[path = "inputs/ods_order.rs"]
mod ods_order;
#[path = "inputs/ods_pivot.rs"]
mod ods_pivot;
#[path = "inputs/ods_rules.rs"]
mod ods_rules;
#[path = "inputs/ods_scenario.rs"]
mod ods_scenario;
#[path = "inputs/odt_order.rs"]
mod odt_order;
#[path = "inputs/opaque_parts.rs"]
mod opaque_parts;
#[path = "inputs/organization_conversion.rs"]
mod organization_conversion;
#[path = "inputs/pivot.rs"]
mod pivot;
#[path = "inputs/precision.rs"]
mod precision;
#[path = "inputs/print_conversion.rs"]
mod print_conversion;
#[path = "inputs/print_ods.rs"]
mod print_ods;
#[path = "inputs/print_output.rs"]
mod print_output;
#[path = "inputs/print_xlsx.rs"]
mod print_xlsx;
#[path = "inputs/region_permissions.rs"]
mod region_permissions;
#[path = "inputs/save_plan.rs"]
mod save_plan;
#[path = "inputs/script.rs"]
mod script;
#[path = "inputs/sheet_annotations.rs"]
mod sheet_annotations;
#[path = "inputs/sheet_calculation.rs"]
mod sheet_calculation;
#[path = "inputs/sheet_choice.rs"]
mod sheet_choice;
#[path = "inputs/sheet_edit.rs"]
mod sheet_edit;
#[path = "inputs/sheet_export_scenario.rs"]
mod sheet_export_scenario;
#[path = "inputs/sheet_filters.rs"]
mod sheet_filters;
#[path = "inputs/sheet_numbers.rs"]
mod sheet_numbers;
#[path = "inputs/sheet_order.rs"]
mod sheet_order;
#[path = "inputs/signature.rs"]
mod signature;
#[path = "inputs/slide_choice.rs"]
mod slide_choice;
#[path = "inputs/slide_order.rs"]
mod slide_order;
#[path = "inputs/slide_readonly.rs"]
mod slide_readonly;
#[path = "inputs/slide_scenario.rs"]
mod slide_scenario;
#[path = "inputs/slide_settings.rs"]
mod slide_settings;
#[path = "inputs/slide_tail.rs"]
mod slide_tail;
#[path = "inputs/spelling.rs"]
mod spelling;
#[path = "inputs/structured.rs"]
mod structured;
#[path = "inputs/text_export.rs"]
mod text_export;
#[path = "inputs/word_choice.rs"]
mod word_choice;
#[path = "inputs/word_layout.rs"]
mod word_layout;
#[path = "inputs/word_merge.rs"]
mod word_merge;
#[path = "inputs/word_numbering.rs"]
mod word_numbering;
#[path = "inputs/word_order.rs"]
mod word_order;
#[path = "inputs/word_page_settings.rs"]
mod word_page_settings;
#[path = "inputs/word_policy.rs"]
mod word_policy;
#[path = "inputs/word_scripts.rs"]
mod word_scripts;
#[path = "inputs/word_settings.rs"]
mod word_settings;
#[path = "inputs/word_table_geometry.rs"]
mod word_table_geometry;
#[path = "inputs/word_table_styles.rs"]
mod word_table_styles;
#[path = "inputs/workbook_save.rs"]
mod workbook_save;
#[path = "inputs/xlsx_arrays.rs"]
mod xlsx_arrays;
#[path = "inputs/xlsx_groups.rs"]
mod xlsx_groups;
#[path = "inputs/xlsx_sparse.rs"]
mod xlsx_sparse;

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

fn with_parts(bytes: &[u8], changes: &[(&str, &[u8])]) -> Result<Vec<u8>> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    zip.set_raw_comment(archive.comment().into())?;
    for index in 0..archive.len() {
        let file = archive.by_index(index)?;
        let name = file.name()?;
        if let Some((_, data)) = changes.iter().find(|(key, _)| *key == name) {
            zip.start_file(
                name,
                SimpleFileOptions::default().compression_method(file.compression()),
            )?;
            zip.write_all(data)?;
        } else {
            zip.raw_copy_file(file)?;
        }
    }
    let names = archive
        .file_names()
        .collect::<std::result::Result<std::collections::BTreeSet<_>, _>>()?;
    for &(name, data) in changes {
        if !names.contains(name) {
            zip.start_file(name, SimpleFileOptions::default())?;
            zip.write_all(data)?;
        }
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
    with_path(bytes, |file, path| {
        let result = run(file)?;
        assert_eq!(std::fs::read(path)?, bytes);
        Ok(result)
    })
}

fn with_path<T>(
    bytes: &[u8],
    run: impl FnOnce(&std::fs::File, &std::path::Path) -> Result<T>,
) -> Result<T> {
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
        let result = run(&file, &path)?;
        assert_eq!(file.stream_position()?, 11);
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
        if matches!(format, Docx(_) | Odt(_)) {
            let (_, reopened) = Package::open(&package.encode(&with_equation)?)?;
            let snap = reopened.snapshot()?;
            assert_eq!(
                snap.model()
                    .object(*snap.model().order().last().ok_or(Error::Unrepresentable)?)?,
                &Object::Equation(eoc_model::Equation::Atom("1".into()))
            );
        } else {
            assert_eq!(package.encode(&with_equation), Err(Error::Unrepresentable));
        }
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

fn fixture_sheet(format: FileFormat, text: &str) -> Result<Object> {
    let mut expected = object(Table, text)?;
    if let Ods(_) = format {
        let Object::Table(sheet) = &mut expected else {
            return Err(Error::InvalidPackage);
        };
        sheet.set_print_settings(eoc_model::SheetPrintSettings {
            paper: eoc_model::PrintPaper {
                width: 25 * 360_000,
                height: 19 * 360_000,
            },
            ..Default::default()
        })?;
    }
    Ok(expected)
}

fn check_first_sheet(snapshot: &Snapshot, format: FileFormat, text: &str) -> Result<()> {
    let model = snapshot.model();
    assert_eq!(model.order().len(), 1);
    assert_eq!(
        model.object(model.order()[0])?,
        &fixture_sheet(format, text)?
    );
    Ok(())
}

fn two_sheet_inputs() -> Result<[(FileFormat, Vec<u8>); 3]> {
    let xlsx = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml";
    let ods = "application/vnd.oasis.opendocument.spreadsheet";
    let template = odf(Table, ods, "1.4")?;
    let manifest =
        part(&template, "META-INF/manifest.xml")?.replace(&format!("{ods}-template"), ods);
    let spreadsheet = pack(vec![
        ("mimetype", ods.into()),
        ("META-INF/manifest.xml", manifest),
        ("styles.xml", part(&template, "styles.xml")?),
        ("content.xml", part(&template, "content.xml")?),
    ])?;
    Ok([
        (Xlsx(Strict), openxml(Table, Strict, xlsx)?),
        (Xlsx(Transitional), openxml(Table, Transitional, xlsx)?),
        (Ods(OdfVersion::V1_4), spreadsheet),
    ])
}

#[test]
fn later_sheets_preserve_early_edits_history_and_reopened_content() -> Result<()> {
    for (format, bytes) in two_sheet_inputs()? {
        let entries = ZipArchive::new(Cursor::new(&bytes))?.len();
        let mut session = Session::default();
        let id = session.open_first_bytes(&bytes, 1)?;
        assert_eq!(session.input(id)?, Input::Document(format));
        let first = session.load_progress(id)?;
        assert_eq!((first.body.loaded, first.body.total), (1, 2));
        assert_eq!(first.parts.total, entries);
        assert!((1..=entries).contains(&first.parts.loaded));
        if matches!(format, Xlsx(_)) {
            assert!(first.parts.loaded < entries);
        }
        let initial = session.document(id)?.snapshot()?;
        check_first_sheet(&initial, format, ORIGINAL)?;
        assert!(!session.document(id)?.is_modified()?);
        let batch = session.prepare_load(id, 1)?.ok_or(Error::Incomplete)?;
        let prepared = session.load_progress(id)?;
        assert_eq!(prepared.body.loaded, 1);
        assert!((first.parts.loaded..=entries).contains(&prepared.parts.loaded));
        let front = initial.model().order()[0];
        let replacement = fixture_sheet(format, REVISED)?;
        let early = session
            .document(id)?
            .edit(initial.version(), |tx| tx.replace(front, replacement))?;
        check_first_sheet(&early, format, REVISED)?;
        for snapshot in [&initial, &early] {
            assert_eq!(
                session.encode(snapshot, SaveTarget::NewFile),
                Err(Error::Incomplete)
            );
        }

        session.publish_load(id, batch)?;
        let done = session.load_progress(id)?;
        assert_eq!((done.body.loaded, done.body.total), (2, 2));
        assert_eq!((done.parts.loaded, done.parts.total), (entries, entries));
        assert!(session.prepare_load(id, 1)?.is_none());
        for snapshot in [&initial, &early] {
            assert_eq!(
                session.encode(snapshot, SaveTarget::NewFile),
                Err(Error::Incomplete)
            );
        }
        check_first_sheet(&initial, format, ORIGINAL)?;
        check_first_sheet(&early, format, REVISED)?;
        let doc = session.document(id)?;
        let merged = doc.snapshot()?;
        assert_eq!(merged.version().revision, early.version().revision);
        assert!(merged.version().external > early.version().external);
        assert_eq!(merged.content_id(), early.content_id());
        assert!(doc.is_modified()?);
        let order = merged.model().order();
        assert_eq!(order.len(), 2);
        assert_eq!(order[0], front);
        let undone = doc.undo(merged.version())?;
        assert!(!doc.is_modified()?);
        assert_eq!(revision(&undone, Table)?.0, front);
        let redone = doc.redo(undone.version())?;
        assert!(doc.is_modified()?);
        assert_eq!(doc.saved_revision()?, 0);
        for (snapshot, value) in [(&merged, REVISED), (&undone, ORIGINAL), (&redone, REVISED)] {
            assert_eq!(snapshot.model().order(), order);
            assert_eq!(
                snapshot.model().object(front)?,
                &fixture_sheet(format, value)?
            );
            assert_eq!(
                snapshot.model().object(order[1])?,
                undone.model().object(order[1])?
            );
            let saved = session.encode(snapshot, SaveTarget::NewFile)?;
            let mut reopened = Session::default();
            let new_id = reopened.open_bytes(&saved)?;
            assert_eq!(reopened.input(new_id)?, Input::Document(format));
            let copy = reopened.document(new_id)?.snapshot()?;
            assert_eq!(copy.model().order().len(), 2);
            for (&old, &new) in order.iter().zip(copy.model().order()) {
                assert_eq!(snapshot.model().object(old)?, copy.model().object(new)?);
            }
        }
        assert_eq!(doc.snapshot()?.version(), redone.version());
        assert!(doc.is_modified()?);
    }
    Ok(())
}

#[test]
fn competing_batches_publish_once_and_cannot_follow_closed_or_foreign_documents() -> Result<()> {
    for (_, bytes) in two_sheet_inputs()? {
        let mut session = Session::default();
        let first = session.open_first_bytes(&bytes, 1)?;
        let other = session.open_first_bytes(&bytes, 1)?;
        let before = session.document(other)?.snapshot()?;
        let foreign = session.prepare_load(first, 1)?.ok_or(Error::Incomplete)?;
        let wrong = Err(Error::Model(ModelError::WrongDocument));
        assert_eq!(session.publish_load(other, foreign), wrong);
        assert_eq!(session.load_progress(first)?.body.loaded, 1);
        let closing = session.prepare_load(first, 1)?.ok_or(Error::Incomplete)?;
        session.close(first)?;
        assert_eq!(session.publish_load(first, closing), wrong);
        assert_eq!(
            session.document(other)?.snapshot()?.version(),
            before.version()
        );
        assert_eq!(session.load_progress(other)?.body.loaded, 1);

        let gate = std::sync::Barrier::new(2);
        let [earlier, later] = std::thread::scope(|scope| {
            [(), ()]
                .map(|_| {
                    scope.spawn(|| {
                        gate.wait();
                        session.prepare_load(other, 1)
                    })
                })
                .map(|task| task.join().unwrap())
        });
        let earlier = earlier?.ok_or(Error::Incomplete)?;
        let later = later?.ok_or(Error::Incomplete)?;
        assert_eq!(session.load_progress(other)?.body.loaded, 1);
        session.publish_load(other, later)?;
        let accepted = session.document(other)?.snapshot()?;
        assert_eq!(revision(&accepted, Table)?.0, before.model().order()[0]);
        assert_eq!(session.publish_load(other, earlier), Err(Error::StaleLoad));
        let current = session.document(other)?.snapshot()?;
        assert_eq!(current.version(), accepted.version());
        assert!(std::ptr::eq(current.model(), accepted.model()));
        assert_eq!(session.load_progress(other)?.body.loaded, 2);
        assert!(session.prepare_load(other, 1)?.is_none());
        assert!(!session.document(other)?.is_modified()?);
    }
    Ok(())
}

#[test]
fn progressive_file_reads_survive_truncation_and_same_length_rewrite() -> Result<()> {
    use eoc::{CheckProgress, Progress};
    for (format, bytes) in two_sheet_inputs()? {
        for truncate in [true, false] {
            with_path(&bytes, |mut file, path| {
                let detected = eoc::probe_file(file, Some("dotx"))?;
                assert!(detected.extension_conflict);
                assert_eq!(detected.input, Input::Document(format));
                assert_eq!(file.stream_position()?, 11);
                let mut session = Session::default();
                let id = session.open_first(
                    Source {
                        file,
                        credential: None,
                    },
                    1,
                )?;
                session.check_source(id, file)?;
                let first = session.load_progress(id)?;
                let partial = CheckProgress::Loading(Progress {
                    loaded: 1,
                    total: 2,
                });
                assert_eq!(first.search, partial);
                assert_eq!(first.formulas, partial);
                assert_eq!(first.compatibility, partial);
                assert_eq!(first.page_count, partial);
                if matches!(format, Xlsx(_)) {
                    let back = session.parts(id)?.find(|p| p.name == "grid/b.xml").unwrap();
                    assert!(!back.loaded);
                    assert_eq!(back.size, part(&bytes, back.name)?.len());
                }
                let mut changed = bytes.clone();
                if truncate {
                    changed.truncate(bytes.len() / 2);
                } else {
                    let last = changed.len() - 1;
                    changed[last] ^= 1;
                }
                std::fs::write(path, &changed)?;
                assert_eq!(session.check_source(id, file), Err(Error::SourceChanged));
                let batch = session
                    .prepare_load(id, usize::MAX)?
                    .ok_or(Error::Incomplete)?;
                session.publish_load(id, batch)?;
                let all = session.document(id)?.snapshot()?;
                revision(&all, Table)?;
                assert_eq!(
                    session.encode(&all, SaveTarget::Original),
                    Err(Error::SourceChanged)
                );
                let copy = session.encode(&all, SaveTarget::NewFile)?;
                let (package, doc) = Package::open(&copy)?;
                assert_eq!(package.input(), Input::Document(format));
                revision(&doc.snapshot()?, Table)?;
                assert_eq!(std::fs::read(path)?, changed);
                assert_eq!(file.stream_position()?, 11);
                Ok(())
            })?;
        }
    }
    Ok(())
}

#[test]
fn replaced_path_is_checked_against_the_original_index_before_commit() -> Result<()> {
    use std::fs::{self, File};
    let [(_, bytes), (_, other), _] = two_sheet_inputs()?;
    with_path(&bytes, |file, path| {
        let mut session = Session::default();
        let id = session.open_first(
            Source {
                file,
                credential: None,
            },
            1,
        )?;
        let previous = path.with_extension("before");
        assert!(!previous.exists());
        fs::rename(path, &previous)?;
        let result = (|| {
            let mut current = File::create_new(path)?;
            current.write_all(&other)?;
            current.seek(SeekFrom::Start(5))?;
            assert_eq!(
                session.check_source(id, &current),
                Err(Error::SourceChanged)
            );
            assert_eq!(current.stream_position()?, 5);
            session.check_source(id, file)?;
            let batch = session.prepare_load(id, 1)?.ok_or(Error::Incomplete)?;
            session.publish_load(id, batch)?;
            let all = session.document(id)?.snapshot()?;
            revision(&all, Table)?;
            let copy = session.encode(&all, SaveTarget::NewFile)?;
            assert_eq!(
                eoc::probe(&copy, None)?.input,
                Input::Document(Xlsx(Strict))
            );
            assert_eq!(
                session.part(id, "grid/b.xml")?,
                part(&bytes, "grid/b.xml")?.as_bytes()
            );
            assert_eq!(fs::read(&previous)?, bytes);
            assert_eq!(fs::read(path)?, other);
            session.close(id)?;
            assert_eq!(
                session.part(id, "grid/b.xml"),
                Err(Error::Model(ModelError::WrongDocument))
            );
            Ok(())
        })();
        drop(session);
        fs::remove_file(previous)?;
        result
    })
}

#[test]
fn failed_later_unit_keeps_partial_edits_and_cannot_be_saved() -> Result<()> {
    let [(_, bytes), ..] = two_sheet_inputs()?;
    let mut damaged = bytes.clone();
    let at = ZipArchive::new(Cursor::new(&bytes))?
        .by_name("grid/b.xml")?
        .data_start()
        .unwrap();
    damaged[at as usize] ^= 0xff;
    let mut session = Session::default();
    assert!(session.open_bytes(&damaged).is_err());
    assert_eq!(
        session.open_first_bytes(&bytes, 0),
        Err(Error::InvalidRange)
    );
    let id = session.open_first_bytes(&damaged, 1)?;
    assert!(matches!(
        session.prepare_load(id, 0),
        Err(Error::InvalidRange)
    ));
    let doc = session.document(id)?;
    let initial = doc.snapshot()?;
    let front = initial.model().order()[0];
    let replacement = object(Table, REVISED)?;
    let edited = doc.edit(initial.version(), |tx| tx.replace(front, replacement))?;
    let before = session.load_progress(id)?;
    let error = session.prepare_load(id, 1).err().unwrap();
    assert!(matches!(error, Error::Io(_) | Error::InvalidPackage));
    assert_eq!(session.part(id, "grid/b.xml"), Err(error));
    assert_eq!(session.prepare_load(id, 1).err(), Some(error));
    assert_eq!(session.load_progress(id)?, before);
    assert_eq!(doc.snapshot()?.version(), edited.version());
    check_contents(&doc.snapshot()?, Table, Some(REVISED))?;
    assert_eq!(
        session.encode(&edited, SaveTarget::NewFile),
        Err(Error::Incomplete)
    );
    Ok(())
}

const CLIP: &[u8] = include_bytes!("../../../tests/fixtures/sync.mp4");
const POSTER: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8"/></svg>"#;

fn media_input(workbook: &[u8]) -> Result<Vec<u8>> {
    let data = openxml(
        Show,
        Transitional,
        "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml",
    )?;
    let mut input = ZipArchive::new(Cursor::new(data))?;
    let mut output = ZipWriter::new(Cursor::new(Vec::new()));
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    for i in 0..input.len() {
        let mut entry = input.by_index(i)?;
        let name = entry.name()?.into_owned();
        let mut xml = String::new();
        entry.read_to_string(&mut xml)?;
        let content = match name.as_str() {
            "view/p.xml" => xml.replace("</spTree>", &format!(r#"
                <pic xmlns:r="{rel}"><nvPicPr><cNvPr id="4" name="clip.mp4"/>
                <cNvPicPr/><nvPr><g:videoFile r:link="vid"/></nvPr></nvPicPr>
                <blipFill><g:blip r:embed="cover"/><g:stretch><g:fillRect/></g:stretch></blipFill>
                <spPr><g:xfrm><g:off x="0" y="0"/><g:ext cx="76200" cy="76200"/></g:xfrm>
                <g:prstGeom prst="rect"><g:avLst/></g:prstGeom></spPr></pic></spTree>"#)),
            "view/_rels/p.xml.rels" => links(rel, &[
                ("base", "slideLayout", "l.xml"),
                ("cover", "image", "poster.svg"),
                ("vid", "video", "clip.mp4"),
                ("book", "package", "data.xlsx"),
            ]),
            "[Content_Types].xml" => xml.replace("</m:Types>", r#"
                <m:Override PartName="/view/clip.mp4" ContentType="video/mp4"/>
                <m:Override PartName="/view/poster.svg" ContentType="image/svg+xml"/>
                <m:Override PartName="/view/data.xlsx" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"/>
                </m:Types>"#),
            _ => xml,
        };
        output.start_file(name, stored)?;
        output.write_all(content.as_bytes())?;
    }
    for (name, bytes) in [
        ("view/clip.mp4", CLIP),
        ("view/poster.svg", POSTER.as_bytes()),
        ("view/data.xlsx", workbook),
    ] {
        output.start_file(name, stored)?;
        output.write_all(bytes)?;
    }
    Ok(output.finish()?.into_inner())
}

#[test]
fn first_slide_loads_design_and_poster_but_defers_playback_and_embedded_workbook() -> Result<()> {
    use eoc::CheckProgress;
    let [(_, workbook), ..] = two_sheet_inputs()?;
    let mut bytes = media_input(&workbook)?;
    let mut session = Session::default();
    let id = session.open_first_bytes(&bytes, 1)?;
    bytes.fill(0);
    let loaded = |path| {
        session
            .parts(id)
            .unwrap()
            .find(|p| p.name == path)
            .unwrap()
            .loaded
    };
    for path in [
        "view/p.xml",
        "view/l.xml",
        "view/m.xml",
        "view/t.xml",
        "view/poster.svg",
    ] {
        assert!(loaded(path), "{path}");
    }
    for path in ["view/data.xlsx", "view/clip.mp4", "entry/opts.xml"] {
        assert!(!loaded(path), "{path}");
    }
    let progress = session.load_progress(id)?;
    assert_eq!(progress.page_count, CheckProgress::Complete);
    assert_eq!(progress.search, CheckProgress::Pending);
    assert_eq!(progress.formulas, CheckProgress::NotApplicable);
    assert_eq!(
        progress.compatibility,
        CheckProgress::Loading(progress.parts)
    );
    let a = session.part(id, "view/clip.mp4")?;
    let b = session.part(id, "view/clip.mp4")?;
    assert!(std::ptr::eq(a, b));
    assert_eq!(a, CLIP);
    assert!(loaded("view/clip.mp4"));
    assert!(!loaded("view/data.xlsx"));
    let embedded = session.part(id, "view/data.xlsx")?;
    assert_eq!(embedded, workbook);
    assert_eq!(
        eoc::probe(embedded, None)?.input,
        Input::Document(Xlsx(Strict))
    );
    assert_eq!(session.part(id, "../missing"), Err(Error::InvalidPackage));
    let after = session.load_progress(id)?;
    assert_eq!(after.parts.loaded, progress.parts.loaded + 2);
    let snapshot = session.document(id)?.snapshot()?;
    let copy = session.encode(&snapshot, SaveTarget::NewFile)?;
    let (reopened, _) = Package::open(&copy)?;
    assert_eq!(reopened.part("view/clip.mp4")?, CLIP);
    assert_eq!(reopened.part("view/data.xlsx")?, workbook);
    assert_eq!(
        session.load_progress(id)?.compatibility,
        CheckProgress::Pending
    );
    Ok(())
}

#[test]
fn corrupt_first_screen_dependency_fails_early_but_unrequested_media_is_checked_on_use()
-> Result<()> {
    let [(_, workbook), ..] = two_sheet_inputs()?;
    let bytes = media_input(&workbook)?;
    for name in [
        "view/poster.svg",
        "view/l.xml",
        "view/m.xml",
        "view/t.xml",
        "view/clip.mp4",
        "view/data.xlsx",
    ] {
        let at = ZipArchive::new(Cursor::new(&bytes))?
            .by_name(name)?
            .data_start()
            .unwrap() as usize;
        let mut broken = bytes.clone();
        broken[at] ^= 1;
        let mut session = Session::default();
        let result = session.open_first_bytes(&broken, 1);
        if matches!(name, "view/clip.mp4" | "view/data.xlsx") {
            let id = result?;
            let snapshot = session.document(id)?.snapshot()?;
            let error = session.part(id, name).unwrap_err();
            assert_eq!(session.encode(&snapshot, SaveTarget::NewFile), Err(error));
            assert_eq!(
                session.document(id)?.snapshot()?.version(),
                snapshot.version()
            );
        } else {
            assert!(result.is_err(), "{name}");
        }
    }
    Ok(())
}

#[test]
fn checking_and_encoding_the_same_file_preserve_its_position_and_unread_parts() -> Result<()> {
    let [(_, workbook), ..] = two_sheet_inputs()?;
    let mut archive = ZipWriter::new_append(Cursor::new(workbook))?;
    archive.set_raw_comment(vec![b'0'; u16::MAX as usize].into())?;
    let workbook = archive.finish()?.into_inner();
    let bytes = media_input(&workbook)?;
    with_file(&bytes, |mut file| {
        let mut session = Session::default();
        let id = session.open_first(
            Source {
                file,
                credential: None,
            },
            1,
        )?;
        let snapshot = session.document(id)?.snapshot()?;
        assert!(
            session
                .parts(id)?
                .any(|p| p.name == "view/data.xlsx" && !p.loaded)
        );
        let gate = std::sync::Barrier::new(3);
        let (check, copy, embedded) = std::thread::scope(|scope| {
            let check = scope.spawn(|| {
                gate.wait();
                session.check_source(id, file)
            });
            let copy = scope.spawn(|| {
                gate.wait();
                session.encode(&snapshot, SaveTarget::Original)
            });
            let embedded = scope.spawn(|| {
                gate.wait();
                session.part(id, "view/data.xlsx")
            });
            (
                check.join().unwrap(),
                copy.join().unwrap(),
                embedded.join().unwrap(),
            )
        });
        check?;
        assert_eq!(file.stream_position()?, 11);
        assert_eq!(embedded?, workbook);
        assert_eq!(Package::open(&copy?)?.0.part("view/data.xlsx")?, workbook);
        assert_eq!(
            session.document(id)?.snapshot()?.version(),
            snapshot.version()
        );
        Ok(())
    })
}

fn reject_damaged_odp_styles(change: impl Fn(&str, &str) -> Option<String>) -> Result<()> {
    use OdfVersion::*;
    for (version, number) in [
        (V1_4, "1.4"),
        (V1_2, "1.2"),
        (V1_3, "1.3"),
        (V1_4Extended, "1.4"),
    ] {
        let (package, doc) = Package::create(Odp(version))?;
        let source = package.encode(&doc.snapshot()?)?;
        let mut files = vec![
            ("mimetype", part(&source, "mimetype")?),
            (
                "META-INF/manifest.xml",
                part(&source, "META-INF/manifest.xml")?,
            ),
            ("content.xml", part(&source, "content.xml")?),
        ];
        let original = part(&source, "styles.xml")?;
        if let Some(styles) = change(&original, number) {
            assert_ne!(styles, original);
            files.push(("styles.xml", styles));
        }
        let bytes = pack(files)?;
        let mut session = Session::default();
        let id = session.open_bytes(&source)?;
        let before = session.document(id)?.snapshot()?;
        assert_eq!(
            session.open_first_bytes(&bytes, 1),
            Err(Error::InvalidPackage),
            "{version:?}"
        );
        assert_eq!(session.open_bytes(&bytes), Err(Error::InvalidPackage));
        assert_eq!(
            session.document(id)?.snapshot()?.version(),
            before.version()
        );
        assert_eq!(eoc::repair_copy(&bytes), Err(Error::InvalidPackage));
    }
    Ok(())
}

#[test]
fn missing_declared_master_styles_prevent_presentation_open() -> Result<()> {
    reject_damaged_odp_styles(|_, _| None)
}

#[test]
fn presentation_styles_must_use_the_content_version() -> Result<()> {
    for changed in [r#"office:version="9.9""#, "", r#"office:version="1.3""#] {
        reject_damaged_odp_styles(|xml, number| {
            let from = format!(r#"office:version="{number}""#);
            let to = if changed == from {
                r#"office:version="1.4""#
            } else {
                changed
            };
            Some(xml.replace(&from, to))
        })?;
    }
    Ok(())
}

#[test]
fn presentation_pages_require_their_named_master_and_layout() -> Result<()> {
    for name in ["Default", "pm1"] {
        reject_damaged_odp_styles(|xml, _| {
            Some(xml.replace(&format!(r#"style:name="{name}""#), r#"style:name="m2""#))
        })?;
    }
    Ok(())
}

fn doc_with_tail(class: Conformance, tail: &str, additional_type: &str) -> Result<Vec<u8>> {
    let mime = "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";
    let base = openxml(Doc, class, mime)?;
    let types = part(&base, "[Content_Types].xml")?
        .replace("</m:Types>", &format!("{additional_type}</m:Types>"));
    let body = part(&base, "entry/body.xml")?.replace("<d:sectPr/>", &format!("{tail}<d:sectPr/>"));
    pack(vec![
        ("_rels/.rels", part(&base, "_rels/.rels")?),
        ("[Content_Types].xml", types),
        ("entry/body.xml", body),
    ])
}

#[test]
fn late_diagnostics_constrain_changes_and_save_without_replacing_early_edits() -> Result<()> {
    use eoc::model::{Capability, DiagnosticAction, DiagnosticKind::*, Impact, Location};
    use std::collections::{BTreeMap, BTreeSet};
    let tail = format!(
        r#"<d:p><d:r><d:rPr><d:rFonts d:ascii="A" d:eastAsia="B"/></d:rPr><d:t>1{ORIGINAL}</d:t></d:r></d:p>
        <d:p><d:hyperlink d:anchor="Q"><d:r><d:t>0</d:t></d:r></d:hyperlink></d:p>
        <d:p><d:r><d:object/></d:r></d:p>
        <d:sdt><d:sdtPr><d:lock d:val="sdtContentLocked"/></d:sdtPr>
        <d:sdtContent><d:p><d:r><d:t>{ORIGINAL}</d:t></d:r></d:p></d:sdtContent></d:sdt>"#
    );
    for class in [Strict, Transitional] {
        let bytes = doc_with_tail(class, &tail, "")?;
        with_file(&bytes, |file| {
            let mut session = Session::default();
            let id = session.open_first(
                Source {
                    file,
                    credential: None,
                },
                1,
            )?;
            let doc = session.document(id)?;
            let first = doc.snapshot()?;
            let front = first.model().order()[0];
            let waiting = ModelError::Restricted {
                object: None,
                level: Capability::ReadOnly,
                reason: Loading,
            };
            let issued = first
                .model()
                .diagnostics()
                .next()
                .ok_or(Error::InvalidPackage)?;
            assert!(issued.actions.contains(&DiagnosticAction::LoadRemaining));
            assert_eq!(issued.impact, Impact::IncompleteDocument);
            assert_eq!(first.model().capability(front)?, Capability::Editable);
            assert_eq!(first.model().check_complete(), Err(waiting));
            assert_eq!(doc.mark_saved(&first), Err(waiting));
            assert_eq!(doc.begin_calculation(first.version()).err(), Some(waiting));
            assert_eq!(
                doc.edit(first.version(), |tx| tx.remove(front).map(drop))
                    .err(),
                Some(waiting)
            );
            assert_eq!(
                doc.edit(first.version(), |tx| tx
                    .insert(Object::Paragraph(String::new()))
                    .map(drop))
                    .err(),
                Some(waiting)
            );
            assert_eq!(doc.snapshot()?.version(), first.version());
            let batch = session.prepare_load(id, 2)?.ok_or(Error::Incomplete)?;
            let edited = doc.edit(first.version(), |tx| {
                tx.replace(front, Object::Paragraph(REVISED.into()))
            })?;
            assert_eq!(
                session.encode(&edited, SaveTarget::Original),
                Err(Error::Incomplete)
            );
            session.publish_load(id, batch)?;
            let middle = session.document(id)?.snapshot()?;
            assert_eq!(middle.model().check_complete(), Err(waiting));
            assert_eq!(
                middle
                    .model()
                    .diagnostics()
                    .filter(|d| d.kind == Loading)
                    .count(),
                1
            );
            assert_eq!(middle.model().order().len(), 3);
            let last = session.prepare_load(id, 2)?.ok_or(Error::Incomplete)?;
            session.publish_load(id, last)?;
            let doc = session.document(id)?;
            let full = doc.snapshot()?;
            let model = full.model();
            model.check_complete()?;
            assert_eq!(full.content_id(), edited.content_id());
            assert_eq!(model.object(front)?, &Object::Paragraph(REVISED.into()));
            let &[first_id, fonts, link, opaque, locked] = model.order() else {
                return Err(Error::InvalidPackage);
            };
            assert_eq!(front, first_id);
            assert_eq!(model.capability(opaque)?, Capability::Preserve);
            assert_eq!(model.capability(locked)?, Capability::ReadOnly);
            let mut catalog = BTreeMap::from([("B".to_owned(), BTreeSet::from(['0']))]);
            let issues = full.diagnostics(&catalog)?;
            assert_eq!(issues.len(), 5);
            for (kind, object, impact, blocked) in [
                (BrokenLink, link, Impact::TargetUnavailable, false),
                (UnsupportedObject, opaque, Impact::OriginalRequired, false),
                (ProtectedRegion, locked, Impact::EditingLocked, false),
                (MissingFont, fonts, Impact::FontUnavailable, false),
                (MissingGlyph, fonts, Impact::GlyphUnavailable, false),
            ] {
                let issue = issues
                    .iter()
                    .find(|d| d.kind == kind)
                    .ok_or(Error::InvalidPackage)?;
                assert_eq!(
                    (issue.location.object(), issue.impact, issue.blocks_save),
                    (Some(object), impact, blocked)
                );
                assert!(issue.actions.contains(&DiagnosticAction::Locate));
                match &issue.location {
                    Location::Source { part, bytes, .. } => {
                        assert!(issue.actions.contains(&DiagnosticAction::InspectSource));
                        let xml = session.part(id, part)?;
                        let prefix = match kind {
                            BrokenLink => b"<d:hyperlink".as_slice(),
                            ProtectedRegion => b"<d:p>",
                            UnsupportedObject => b"<d:object",
                            _ => return Err(Error::InvalidPackage),
                        };
                        assert!(xml[bytes.clone()].starts_with(prefix));
                    }
                    Location::Text { family, bytes, .. } => {
                        assert!(issue.actions.contains(&DiagnosticAction::CheckFontCoverage));
                        match kind {
                            MissingFont => {
                                assert_eq!((family.as_ref(), bytes.clone()), ("A", 0..1))
                            }
                            MissingGlyph => assert_eq!(
                                (family.as_ref(), bytes.clone()),
                                ("B", 1..1 + ORIGINAL.len())
                            ),
                            _ => return Err(Error::InvalidPackage),
                        }
                    }
                    _ => return Err(Error::InvalidPackage),
                }
            }
            catalog.insert("A".into(), BTreeSet::from(['1']));
            catalog.insert("B".into(), ORIGINAL.chars().collect());
            assert_eq!(full.diagnostics(&catalog)?.len(), 3);
            for (object, level, reason) in [
                (opaque, Capability::Preserve, UnsupportedObject),
                (locked, Capability::ReadOnly, ProtectedRegion),
            ] {
                let result = doc.edit(full.version(), |tx| {
                    tx.replace(front, Object::Paragraph(ORIGINAL.into()))?;
                    tx.replace(object, Object::Paragraph(REVISED.into()))
                });
                assert_eq!(
                    result.err(),
                    Some(ModelError::Restricted {
                        object: Some(object),
                        level,
                        reason
                    })
                );
            }
            assert_eq!(doc.snapshot()?.version(), full.version());
            for target in [SaveTarget::Original, SaveTarget::NewFile] {
                let output = session.encode(&full, target)?;
                assert!(part(&output, "entry/body.xml")?.contains(&tail));
                let (_, copy) = Package::open(&output)?;
                let after = copy.snapshot()?;
                let ids = after.model().order();
                assert_eq!(after.model().object(ids[0])?, model.object(front)?);
                assert_eq!(after.model().capability(ids[4])?, Capability::ReadOnly);
            }
            doc.mark_saved(&full)?;
            assert_eq!(doc.saved_revision()?, full.version().revision);
            let undone = doc.undo(full.version())?;
            assert_eq!(
                undone.model().object(front)?,
                &Object::Paragraph(ORIGINAL.into())
            );
            undone.model().check_save()?;
            let redone = doc.redo(undone.version())?;
            assert_eq!(redone.model().object(front)?, model.object(front)?);
            assert_eq!(redone.diagnostics(&catalog)?, full.diagnostics(&catalog)?);
            assert_eq!(middle.model().check_complete(), Err(waiting));
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn preserve_allows_an_unrelated_edit_and_keeps_its_source_after_reopen() -> Result<()> {
    use eoc::model::{Capability, DiagnosticKind, Location};
    let opaque = r#"<d:p><d:r><d:object><q:node xmlns:q="urn:q" id="A"/></d:object></d:r></d:p>"#;
    for class in [Strict, Transitional] {
        let bytes = doc_with_tail(class, opaque, "")?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let &[front, other] = start.model().order() else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(start.model().capability(front)?, Capability::Editable);
        assert_eq!(start.model().capability(other)?, Capability::Preserve);
        let changed = doc.edit(start.version(), |tx| {
            tx.replace(front, Object::Paragraph(REVISED.into()))
        })?;
        changed.model().check_save()?;
        let output = session.encode(&changed, SaveTarget::NewFile)?;
        assert!(part(&output, "entry/body.xml")?.contains(opaque));
        let reopened = session.open_bytes(&output)?;
        let copy = session.document(reopened)?.snapshot()?;
        let &[first, second] = copy.model().order() else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(copy.model().object(first)?, changed.model().object(front)?);
        assert_eq!(copy.model().capability(second)?, Capability::Preserve);
        let issue = copy
            .model()
            .diagnostics()
            .next()
            .ok_or(Error::InvalidPackage)?;
        let Location::Source {
            part,
            bytes,
            object: Some(id),
        } = &issue.location
        else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(*id, second);
        assert_eq!(issue.kind, DiagnosticKind::UnsupportedObject);
        assert!(session.part(reopened, part)?[bytes.clone()].starts_with(b"<d:object>"));
    }
    Ok(())
}

#[test]
fn signatures_and_macro_declarations_have_separate_read_only_reasons() -> Result<()> {
    use eoc::model::{Capability, DiagnosticKind, Location};
    let types = r#"<m:Override PartName="/m.bin" ContentType="application/vnd.ms-office.vbaProject"/>
         <m:Override PartName="/sig.xml" ContentType="application/vnd.openxmlformats-package.digital-signature-xmlsignature+xml"/>"#;
    let data = doc_with_tail(Transitional, "", types)?;
    let (package, doc) = Package::open(&data)?;
    let snapshot = doc.snapshot()?;
    assert!(doc.is_read_only());
    assert_eq!(
        snapshot.model().capability(snapshot.model().order()[0])?,
        Capability::ReadOnly
    );
    let issues: Vec<_> = snapshot.model().diagnostics().collect();
    assert_eq!(issues.len(), 2);
    assert!(
        issues
            .iter()
            .all(|d| d.blocks_save && d.location == Location::Document)
    );
    assert_eq!(issues[0].kind, DiagnosticKind::MacroEnabled);
    assert_eq!(issues[1].kind, DiagnosticKind::SignedDocument);
    assert_eq!(package.encode(&snapshot), Err(Error::ReadOnly));
    Ok(())
}
