//! Private data stored beside the content: properties, thumbnails, attachments and ZIP comments.
use std::io::{Cursor, Read, Write};

use eoc::doc::PrintOptions;
use eoc::export::{DocumentOutput, PageSelection};
use eoc::model::{CellRange, CellValue, Drawing, Object, Shape};
use eoc::{
    Conformance::Transitional,
    FileFormat::{self, Docx, Odp, Ods, Odt, Pptx, Xlsx},
    OdfVersion::V1_4,
    SaveTarget, Session,
};
use eoc_text::{Fonts, TextStyle};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

#[allow(dead_code)]
#[path = "range_support/scan.rs"]
mod scan;

const SHOWN: &str = "746188001";
const AUTHOR: &str = "746188002";
const THUMBNAIL: &str = "746188003";
const ATTACHED: &str = "746188004";
const TAIL: &str = "746188005";

fn attachment() -> Vec<u8> {
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    out.start_file("xl/sharedStrings.xml", SimpleFileOptions::default())
        .unwrap();
    out.write_all(ATTACHED.as_bytes()).unwrap();
    out.finish().unwrap().into_inner()
}

fn before_end(xml: &str, extra: &str) -> String {
    let at = xml.rfind("</").unwrap();
    format!("{}{extra}{}", &xml[..at], &xml[at..])
}

fn plant(bytes: &[u8], open: bool) -> Vec<u8> {
    const REL: &str = "http://schemas.openxmlformats.org";
    let mut source = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..source.len() {
        let mut file = source.by_index(i).unwrap();
        let name = file.name().unwrap().into_owned();
        let extra = match name.as_str() {
            "[Content_Types].xml" => format!(
                r#"<Default xmlns="{REL}/package/2006/content-types" Extension="png" ContentType="image/png"/><Default xmlns="{REL}/package/2006/content-types" Extension="bin" ContentType="application/octet-stream"/><Override xmlns="{REL}/package/2006/content-types" PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>"#
            ),
            "_rels/.rels" => format!(
                r#"<Relationship xmlns="{REL}/package/2006/relationships" Id="rIdCore" Type="{REL}/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/><Relationship xmlns="{REL}/package/2006/relationships" Id="rIdThumb" Type="{REL}/package/2006/relationships/metadata/thumbnail" Target="docProps/thumbnail.png"/>"#
            ),
            "META-INF/manifest.xml" => [
                ("meta.xml", "text/xml"),
                ("Thumbnails/thumbnail.png", "image/png"),
                ("attachment.bin", "application/octet-stream"),
            ]
            .map(|(path, mime)| {
                format!(
                    r#"<m:file-entry xmlns:m="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" m:full-path="{path}" m:media-type="{mime}"/>"#
                )
            })
            .concat(),
            "meta.xml" => continue,
            _ => {
                out.raw_copy_file(file).unwrap();
                continue;
            }
        };
        let mut xml = String::new();
        file.read_to_string(&mut xml).unwrap();
        if name.ends_with("manifest.xml") && xml.contains("\"meta.xml\"") {
            panic!("the blank package already declares its properties");
        }
        out.start_file(name, SimpleFileOptions::default()).unwrap();
        out.write_all(before_end(&xml, &extra).as_bytes()).unwrap();
    }
    let picture = scan::png(1, 1, &[[1, 2, 3, 255]], THUMBNAIL);
    let (meta, thumb, file) = if open {
        ("meta.xml", "Thumbnails/thumbnail.png", "attachment.bin")
    } else {
        (
            "docProps/core.xml",
            "docProps/thumbnail.png",
            "custom/attachment.bin",
        )
    };
    let properties = if open {
        format!(
            r#"<o:document-meta xmlns:o="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:d="http://purl.org/dc/elements/1.1/" o:version="1.4"><o:meta><d:creator>{AUTHOR}</d:creator></o:meta></o:document-meta>"#
        )
    } else {
        format!(
            r#"<c:coreProperties xmlns:c="{REL}/package/2006/metadata/core-properties" xmlns:d="http://purl.org/dc/elements/1.1/"><d:creator>{AUTHOR}</d:creator></c:coreProperties>"#
        )
    };
    for (name, data) in [
        (meta, properties.into_bytes()),
        (thumb, picture),
        (file, attachment()),
    ] {
        out.start_file(name, SimpleFileOptions::default()).unwrap();
        out.write_all(&data).unwrap();
    }
    out.set_raw_comment(TAIL.as_bytes().into()).unwrap();
    out.finish().unwrap().into_inner()
}

fn source(format: FileFormat) -> Vec<u8> {
    let mut session = Session::default();
    let id = session.create(format).unwrap();
    let doc = session.document(id).unwrap();
    let start = doc.snapshot().unwrap();
    let edited = doc
        .edit(start.version(), |tx| {
            match format {
                Docx(_) | Odt(_) => {
                    let id = tx.model().order()[0];
                    tx.replace(id, Object::Paragraph(SHOWN.into()))?;
                }
                Xlsx(_) | Ods(_) => {
                    let id = tx.model().order()[0];
                    let Object::Table(table) = tx.model().object(id)? else {
                        panic!()
                    };
                    let mut table = table.clone();
                    table
                        .set_value(0, 0, CellValue::Text(SHOWN.into()))
                        .unwrap();
                    tx.replace(id, Object::Table(table))?;
                }
                Pptx(_) | Odp(_) => {
                    let page = tx.model().slides()[0];
                    tx.insert_on_slide(
                        page,
                        Drawing {
                            left_emu: 180_000,
                            top_emu: 360_000,
                            width_emu: 3_600_000,
                            height_emu: 720_000,
                            shape: Shape::TextBox(SHOWN.into()),
                        },
                    )?;
                }
            }
            Ok(())
        })
        .unwrap();
    session.encode(&edited, SaveTarget::NewFile).unwrap()
}

#[test]
fn properties_thumbnails_attachments_and_archive_comments_never_enter_a_range() {
    for format in [
        Docx(Transitional),
        Odt(V1_4),
        Xlsx(Transitional),
        Ods(V1_4),
        Pptx(Transitional),
        Odp(V1_4),
    ] {
        let open = matches!(format, Odt(_) | Ods(_) | Odp(_));
        let bytes = plant(&source(format), open);
        for value in [SHOWN, AUTHOR, THUMBNAIL, ATTACHED, TAIL] {
            assert!(scan::find(&bytes, value).is_some(), "{format:?} {value}");
        }
        let mut session = Session::default();
        let id = session.open_bytes(&bytes).unwrap();
        let snap = session.document(id).unwrap().snapshot().unwrap();
        let copy = match format {
            Docx(_) | Odt(_) => {
                let mut fonts = Fonts::default();
                fonts
                    .add_embedded(
                        include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf")
                            .as_slice()
                            .into(),
                    )
                    .unwrap();
                let options = PrintOptions {
                    default_style: TextStyle {
                        families: vec!["EOC-Latn".into()],
                        ..TextStyle::default()
                    },
                    ..PrintOptions::default()
                };
                let selection = DocumentOutput::new(&snap, &mut fonts, &options)
                    .unwrap()
                    .range(&PageSelection::default())
                    .unwrap();
                session
                    .plan_document_range(&snap, selection, format, Default::default())
                    .unwrap()
                    .encode()
            }
            Xlsx(_) | Ods(_) => {
                let area = CellRange {
                    table: snap.model().order()[0],
                    first_row: 0,
                    first_column: 0,
                    row_count: 1,
                    column_count: 1,
                };
                session
                    .plan_sheet_range(&snap, &[area], format, Default::default())
                    .unwrap()
                    .encode()
            }
            Pptx(_) | Odp(_) => session
                .plan_slide_range(&snap, snap.model().slides(), format, Default::default())
                .unwrap()
                .encode(),
        }
        .unwrap();
        scan::absent(&copy, &[AUTHOR, THUMBNAIL, ATTACHED, TAIL]);
        assert!(scan::find(&copy, SHOWN).is_some(), "{format:?}");
    }
}
