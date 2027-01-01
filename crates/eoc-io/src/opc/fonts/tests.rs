use super::FontEntry;
use eoc_model::{Drawing, Object, Shape};

use crate::Conformance::{self, Strict, Transitional};
use crate::DocumentApp::{Doc, Show, Table};
use crate::opc::{self, Opc, TYPES, relationship};
use crate::{Error, Package, Parts, Result, slides, word};

const MAIN: &str = "word/document.xml";
const TABLE: &str = "word/fontTable.xml";
const FILE: &str = "word/fonts/regular.ttf";
const DECK: &str = "ppt/presentation.xml";
const FONT: &str = "application/x-font-ttf";
const FONT_TABLE: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.fontTable+xml";
const REGULAR: &str = r#"<w:embedRegular r:id="f1"/>"#;
const ZERO: &str = "00000000-0000-0000-0000-000000000000";

macro_rules! font {
    ($family:literal) => {
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/fonts/",
            $family,
            "/font.ttf"
        ))
    };
}

const FACES: [(&str, &[u8]); 4] = [
    ("regular", font!("Hans")),
    ("bold", font!("Hant")),
    ("italic", font!("Jpan")),
    ("boldItalic", font!("Kore")),
];

fn replace(parts: &mut Parts, path: &str, old: &str, new: &str) -> Result<()> {
    let xml = parts.text(path)?;
    assert!(xml.contains(old));
    parts.set(path, xml.replace(old, new))
}

fn docx(class: Conformance, slots: &str) -> Result<Parts> {
    let mut parts = opc::build(Doc, class, |b| {
        word::blank(b)?;
        let xml = format!(
            r#"<w:fonts xmlns:w="{}" xmlns:r="{}"><w:font w:name="Word Family">{slots}</w:font></w:fonts>"#,
            class.word(),
            class.rel()
        );
        b.part(TABLE, FONT_TABLE, xml)?;
        b.rel(MAIN, "table", "fontTable", TABLE)?;
        b.part(FILE, FONT, String::new())?;
        b.rel(TABLE, "f1", "font", FILE)
    })?;
    parts.set_bytes(FILE, FACES[0].1.to_vec())?;
    replace(
        &mut parts,
        &relationship::path(TABLE),
        "/word/fonts/",
        "fonts/",
    )?;
    Ok(parts)
}

fn pptx(class: Conformance) -> Result<Parts> {
    let mut slots = String::new();
    let mut parts = opc::build(Show, class, |b| {
        slides::blank(b)?;
        for (style, _) in FACES {
            let path = format!("ppt/fonts/{style}.ttf");
            b.part(&path, FONT, String::new())?;
            b.rel(DECK, style, "font", &path)?;
            slots.push_str(&format!(r#"<p:{style} r:id="{style}"/>"#));
        }
        Ok(())
    })?;
    for (style, bytes) in FACES {
        parts.set_bytes(&format!("ppt/fonts/{style}.ttf"), bytes.to_vec())?;
    }
    let list = format!(
        r#"<p:embeddedFontLst><p:embeddedFont><p:font typeface="Slide Family"/>{slots}</p:embeddedFont></p:embeddedFontLst>"#
    );
    replace(
        &mut parts,
        DECK,
        "</p:presentation>",
        &format!("{list}</p:presentation>"),
    )?;
    Ok(parts)
}

#[test]
fn ordinary_packages_without_embedded_fonts_return_no_faces() -> Result<()> {
    for class in [Strict, Transitional] {
        for app in [Doc, Show, Table] {
            let (package, _) = Package::create(app.ooxml(class))?;
            assert!(package.embedded_fonts()?.is_empty());
        }
        let parts = docx(class, "")?;
        let (package, _) = Package::open_first_bytes(&parts.encode()?, 1)?;
        assert!(package.embedded_fonts()?.is_empty());
        assert!(!package.parts.loaded(FILE));
    }
    Ok(())
}

#[test]
fn docx_zero_keys_and_shared_faces_survive_paragraph_edits() -> Result<()> {
    let bold = format!(r#"<w:embedBold r:id="f1" w:fontKey="{ZERO}"/>"#);
    let italic = format!(r#"<w:embedItalic r:id="f1" w:fontKey="{{{ZERO}}}"/>"#);
    let both = r#"<w:embedBoldItalic r:id="f1"/>"#;
    let slots = [REGULAR, &bold, &italic, both];
    for class in [Strict, Transitional] {
        for slot in slots {
            let parts = docx(class, slot)?;
            let fonts = Opc::open(&parts)?.embedded_fonts()?;
            assert_eq!(fonts, [("Word Family".into(), FACES[0].1)]);
        }
        let parts = docx(class, &slots.concat())?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let fonts = package.embedded_fonts()?;
        assert_eq!(fonts, [("Word Family".into(), FACES[0].1)]);
        assert!(std::ptr::eq(fonts[0].1, package.part(FILE)?));
        let first = doc.snapshot()?;
        let edited = doc.edit(first.version(), |tx| {
            tx.replace(first.model().order()[0], Object::Paragraph("中".into()))
        })?;
        let (copy, _) = Package::open(&package.encode(&edited)?)?;
        assert_ne!(copy.part(MAIN)?, package.part(MAIN)?);
        assert_eq!(copy.embedded_fonts()?, fonts);
        for path in [TABLE, FILE, TYPES, &relationship::path(TABLE)] {
            assert_eq!(copy.part(path)?, package.part(path)?);
        }
    }
    Ok(())
}

#[test]
fn pptx_four_style_relationships_survive_a_text_box_edit() -> Result<()> {
    for class in [Strict, Transitional] {
        let parts = pptx(class)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let fonts = package.embedded_fonts()?;
        assert_eq!(fonts.len(), FACES.len());
        for ((family, data), (style, bytes)) in fonts.iter().zip(FACES) {
            let path = format!("ppt/fonts/{style}.ttf");
            assert_eq!(family, "Slide Family");
            assert_eq!(*data, bytes);
            assert!(std::ptr::eq(*data, package.part(&path)?));
        }
        let edited = doc.edit(doc.snapshot()?.version(), |tx| {
            tx.insert(Object::Drawing(Drawing {
                left_emu: 0,
                top_emu: 0,
                width_emu: 360000,
                height_emu: 720000,
                shape: Shape::TextBox("中".into()),
            }))?;
            Ok(())
        })?;
        let (copy, reopened) = Package::open(&package.encode(&edited)?)?;
        assert_eq!(reopened.snapshot()?.model().order().len(), 1);
        assert_eq!(copy.embedded_fonts()?, fonts);
        for path in [DECK, TYPES, &relationship::path(DECK)] {
            assert_eq!(copy.part(path)?, package.part(path)?);
        }
    }
    Ok(())
}

#[test]
fn ambiguous_or_missing_declarations_and_broken_relationships_fail() -> Result<()> {
    let original = docx(Strict, REGULAR)?;
    let mut duplicate = original.clone();
    let extra = format!(
        r#"<Relationship Id="second" Type="{}/fontTable" Target="fontTable.xml"/></Relationships>"#,
        Strict.rel()
    );
    replace(
        &mut duplicate,
        &relationship::path(MAIN),
        "</Relationships>",
        &extra,
    )?;
    assert_eq!(
        Opc::open(&duplicate)?.embedded_fonts(),
        Err(Error::InvalidPackage)
    );
    let rels = relationship::path(TABLE);
    for (part, old, new) in [
        (TABLE, REGULAR, REGULAR.repeat(2)),
        (TABLE, "Word Family", String::new()),
        (TABLE, r#"r:id="f1""#, String::new()),
        (TABLE, "f1", "missing".into()),
        (TYPES, FONT_TABLE, "text/xml".into()),
        (&rels, "/font\"", "/image\"".into()),
        (&rels, "fonts/regular.ttf", "fonts/missing.ttf".into()),
        (&rels, "Target=", r#"TargetMode="External" Target="#.into()),
    ] {
        let mut parts = original.clone();
        replace(&mut parts, part, old, &new)?;
        assert_eq!(
            Opc::open(&parts)?.embedded_fonts(),
            Err(Error::InvalidPackage)
        );
    }
    let original = pptx(Transitional)?;
    for tag in [
        r#"<p:font typeface="Slide Family"/>"#,
        r#"<p:boldItalic r:id="boldItalic"/>"#,
        r#"<p:embeddedFontLst>"#,
    ] {
        let mut parts = original.clone();
        let extra = if tag == "<p:embeddedFontLst>" {
            "<p:embeddedFontLst/><p:embeddedFontLst>".into()
        } else {
            tag.repeat(2)
        };
        replace(&mut parts, DECK, tag, &extra)?;
        assert_eq!(
            Opc::open(&parts)?.embedded_fonts(),
            Err(Error::InvalidPackage)
        );
    }
    Ok(())
}

#[test]
fn opaque_or_protected_fonts_are_unsupported_and_preserved_on_save() -> Result<()> {
    let key = r#"<w:embedRegular r:id="f1" w:fontKey="{11111111-2222-3333-4444-555555555555}"/>"#;
    let keyed = docx(Strict, key)?;
    let mut protected = docx(Transitional, REGULAR)?;
    replace(
        &mut protected,
        TYPES,
        FONT,
        "application/vnd.openxmlformats-officedocument.obfuscatedFont",
    )?;
    protected.set_bytes(FILE, vec![42; 128])?;
    let mut opaque = pptx(Strict)?;
    replace(&mut opaque, TYPES, FONT, "application/octet-stream")?;
    for parts in [keyed, protected, opaque] {
        let (package, doc) = Package::open(&parts.encode()?)?;
        assert_eq!(package.embedded_fonts(), Err(Error::Unsupported));
        let (copy, _) = Package::open(&package.encode(&doc.snapshot()?)?)?;
        assert_eq!(copy.embedded_fonts(), Err(Error::Unsupported));
        for name in parts.names() {
            assert_eq!(copy.part(name)?, parts.bytes(name)?);
        }
    }
    let mut broken = docx(Strict, REGULAR)?;
    broken.set_bytes(FILE, vec![0; 12])?;
    assert_eq!(
        Opc::open(&broken)?.embedded_fonts(),
        Err(Error::InvalidPackage)
    );
    Ok(())
}

#[test]
fn files_describe_their_fonts_in_the_numbers_of_windows() -> Result<()> {
    for class in [Strict, Transitional] {
        let inner =
            r#"<w:charset w:val="86"/><w:family w:val="roman"/><w:pitch w:val="variable"/>"#;
        let entries = Opc::open(&docx(class, inner)?)?.font_entries()?;
        let expected = FontEntry {
            name: "Word Family".into(),
            charset: Some(134),
            family: Some(1),
        };
        assert_eq!(entries, [expected]);
        // A value that is no number, and a font without any.
        for inner in [r#"<w:charset w:val="x"/>"#, ""] {
            let entries = Opc::open(&docx(class, inner)?)?.font_entries()?;
            assert_eq!((entries[0].charset, entries[0].family), (None, None));
        }
    }
    Ok(())
}
