use eoc_model::{CellAddress, EditTarget, Model};

use super::*;
use crate::odf::{blank, slides};
use crate::{DocumentApp, OdfVersion, Package};

const FONT: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/fonts/Hans/font.ttf"
));
const FILE: &str = "Fonts/Family 1.ttf";
const URI: &str = "./Fonts/Family%201.ttf";
const ENTRY: &str = r#"<manifest:file-entry manifest:full-path="Fonts/Family 1.ttf" manifest:media-type="font/ttf"/>"#;

fn face(href: &str) -> String {
    format!(
        r#"<s:font-face s:name="Ref" v:font-family="'Declared Family'">
        <v:font-face-src><v:font-face-name v:name="Local"/>
        <v:font-face-uri x:type="simple" x:href="{href}">
        <v:font-face-format v:string="truetype"/></v:font-face-uri>
        </v:font-face-src></s:font-face>"#
    )
}

fn declare(parts: &mut Parts, part: &str, faces: &str) -> Result<()> {
    let source = parts.text(part)?;
    let at = if source.contains("<office:automatic-styles") {
        "<office:automatic-styles"
    } else {
        "<office:body>"
    };
    let xml = format!(
        r#"<office:font-face-decls xmlns:s="{STYLE}" xmlns:v="{SVG}" xmlns:x="{XLINK}">{faces}</office:font-face-decls>{at}"#
    );
    parts.set(part, source.replace(at, &xml))
}

fn sample(app: DocumentApp, faces: &str) -> Result<Parts> {
    let mut parts = blank(app, OdfVersion::V1_4)?;
    let part = if app == DocumentApp::Show {
        STYLES
    } else {
        CONTENT
    };
    declare(&mut parts, part, faces)?;
    parts.add_bytes(FILE, FONT.to_vec())?;
    let manifest = parts.text(INDEX)?.replace(
        "</manifest:manifest>",
        &format!("{ENTRY}</manifest:manifest>"),
    );
    parts.set(INDEX, manifest)?;
    let p = r#"<text:p text:style-name="P">中</text:p>"#;
    let content = parts.text(CONTENT)?.replace(
        "<office:body>",
        &format!(
            r#"<office:automatic-styles xmlns:s="{STYLE}"><s:style s:name="P" s:family="paragraph">
            <s:text-properties s:font-name-asian="Ref"/></s:style></office:automatic-styles><office:body>"#
        ),
    );
    let content = match app {
        DocumentApp::Doc => content.replace("<text:p/>", p),
        DocumentApp::Table => content.replace(
            "<table:table-cell/>",
            &format!(r#"<table:table-cell office:value-type="string">{p}</table:table-cell>"#),
        ),
        DocumentApp::Show => content.replace(
            slides::blank(),
            &format!(
                r#"<draw:page draw:master-page-name="Default"><draw:frame svg:width="5cm" svg:height="2cm">
                <draw:text-box>{p}</draw:text-box></draw:frame></draw:page>"#
            ),
        ),
    };
    parts.set(CONTENT, content)?;
    Ok(parts)
}

fn target(model: &Model, app: DocumentApp) -> EditTarget {
    let id = model.order()[0];
    if app == DocumentApp::Table {
        EditTarget::Cell(CellAddress {
            table: id,
            row: 0,
            column: 0,
        })
    } else {
        EditTarget::Object(id)
    }
}

#[test]
fn odt_ods_odp_borrow_the_declared_font_and_keep_it_through_edits() -> Result<()> {
    for app in [DocumentApp::Doc, DocumentApp::Table, DocumentApp::Show] {
        let faces = face(URI);
        let parts = sample(app, &faces)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let fonts = package.embedded_fonts()?;
        assert_eq!(fonts, [("Declared Family".into(), FONT)]);
        assert!(std::ptr::eq(fonts[0].1, package.part(FILE)?));
        let snapshot = doc.snapshot()?;
        let at = target(snapshot.model(), app);
        let formats = snapshot.model().layout_formats(at)?;
        assert_eq!(
            formats[0].format.font_family.as_deref(),
            Some("Declared Family")
        );
        let edited = doc.edit(snapshot.version(), |tx| {
            tx.replace_utf8(at, &[(0.."中".len(), "文")])
        })?;
        let (copy, reopened) = Package::open(&package.encode(&edited)?)?;
        assert_eq!(copy.embedded_fonts()?, fonts);
        assert_eq!(copy.part(INDEX)?, package.part(INDEX)?);
        assert_eq!(copy.part(FILE)?, FONT);
        if app == DocumentApp::Show {
            assert_eq!(copy.part(STYLES)?, package.part(STYLES)?);
        } else {
            assert!(copy.parts.text(CONTENT)?.contains(&faces));
        }
        let after = reopened.snapshot()?;
        let at = target(after.model(), app);
        assert_eq!(at.text(after.model())?, "文");
        assert_eq!(after.model().layout_formats(at)?, formats);
    }
    Ok(())
}

#[test]
fn repeated_declarations_and_equal_parts_keep_each_family_once() -> Result<()> {
    let mut parts = sample(DocumentApp::Show, &face(URI))?;
    let second = face("Fonts/copy.ttf").replace("Ref", "Second");
    let alias = face("Fonts/copy.ttf")
        .replace("Ref", "Third")
        .replace("'Declared Family'", "&quot;Other Family&quot;");
    declare(
        &mut parts,
        CONTENT,
        &format!("{}{second}{alias}", face(URI)),
    )?;
    parts.add_bytes("Fonts/copy.ttf", FONT.to_vec())?;
    let entry = ENTRY
        .replace(FILE, "Fonts/copy.ttf")
        .replace("font/ttf", "application/x-font-ttf");
    let xml = parts
        .text(INDEX)?
        .replace(ENTRY, &format!("{ENTRY}{entry}"));
    parts.set(INDEX, xml)?;
    let fonts = embedded_fonts(&parts)?;
    assert_eq!(
        fonts,
        [
            ("Declared Family".into(), FONT),
            ("Other Family".into(), FONT)
        ]
    );
    assert!(std::ptr::eq(fonts[0].1, fonts[1].1));
    Ok(())
}

#[test]
fn external_sources_and_unrelated_parts_are_preserved_without_loading() -> Result<()> {
    let mut faces = String::new();
    for (i, href) in [
        "https://example.invalid/Fonts/Family%201.ttf",
        "file:///Fonts/Family%201.ttf",
        "/Fonts/Family%201.ttf",
        "C:/Fonts/Family%201.ttf",
        "../Fonts/Family%201.ttf",
        "//example.invalid/Fonts/Family%201.ttf",
        "#local",
    ]
    .iter()
    .enumerate()
    {
        faces.push_str(&face(href).replace("Ref", &format!("Ref{i}")));
    }
    faces.push_str(&face(URI).replace(
        r#"s:name="Ref""#,
        r#"s:name="Base" xml:base="https://example.invalid/""#,
    ));
    faces.push_str(&face(URI).replace("s:font-face", "v:font-face"));
    let parts = sample(DocumentApp::Doc, &faces)?;
    let (package, doc) = Package::open_first_bytes(&parts.encode()?, 1)?;
    assert!(package.embedded_fonts()?.is_empty());
    assert!(!package.parts.loaded(FILE));
    let (copy, _) = Package::open(&package.encode(&doc.snapshot()?)?)?;
    assert_eq!(copy.part(CONTENT)?, package.part(CONTENT)?);
    assert_eq!(copy.part(FILE)?, FONT);
    assert!(copy.embedded_fonts()?.is_empty());
    Ok(())
}

#[test]
fn stale_duplicate_missing_and_contradictory_entries_fail() -> Result<()> {
    let original = sample(DocumentApp::Doc, &face(URI))?;
    for entry in [
        String::new(),
        ENTRY.repeat(2),
        ENTRY.replace(FILE, "Fonts/stale.ttf"),
        ENTRY.replace("font/ttf", "image/png"),
        ENTRY.replace("font/ttf", "font/unknown"),
        ENTRY.replace("/>", r#" manifest:size="3"/>"#),
    ] {
        let mut parts = original.clone();
        parts.set(INDEX, original.text(INDEX)?.replace(ENTRY, &entry))?;
        assert_eq!(embedded_fonts(&parts), Err(Error::InvalidPackage));
    }
    let mut missing = original.clone();
    missing.remove(FILE)?;
    assert_eq!(embedded_fonts(&missing), Err(Error::InvalidPackage));
    for bytes in [&[][..], &FONT[..4], b"not a font file"] {
        let mut parts = original.clone();
        parts.set_bytes(FILE, bytes.to_vec())?;
        assert_eq!(embedded_fonts(&parts), Err(Error::InvalidPackage));
    }
    Ok(())
}

#[test]
fn unsafe_or_broken_local_uris_and_unknown_declarations_fail() -> Result<()> {
    for href in [
        "",
        "Fonts/%2e%2e/Family%201.ttf",
        "Fonts%2fFamily%201.ttf",
        "Fonts%5cFamily%201.ttf",
        "Fonts/%00.ttf",
        "Fonts/%XX.ttf",
        "Fonts/missing.ttf",
        "META-INF/manifest.xml",
    ] {
        let parts = sample(DocumentApp::Doc, &face(href))?;
        assert_eq!(embedded_fonts(&parts), Err(Error::InvalidPackage));
    }
    for invalid in [
        face(URI).replace("x:href", "v:href"),
        face(URI).replace("simple", "extended"),
        face(URI).replace("'Declared Family'", "sans-serif"),
        face(URI).replace("v:font-family", "s:font-family"),
    ] {
        let parts = sample(DocumentApp::Doc, &invalid)?;
        assert_eq!(embedded_fonts(&parts), Err(Error::InvalidPackage));
    }
    let unknown = face(URI).replace("truetype", "unknown");
    let parts = sample(DocumentApp::Doc, &unknown)?;
    assert_eq!(embedded_fonts(&parts), Err(Error::Unsupported));
    Ok(())
}
