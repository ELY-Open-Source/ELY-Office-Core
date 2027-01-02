use super::*;
use crate::Conformance::{Strict, Transitional};
use crate::opc::{CONTENT_TYPES, blank, override_xml};

const MAIN: &str = "xl/workbook.xml";
const SECOND: &str = "xl/worksheets/sheet2.xml";

fn with_copy(parts: &Parts) -> Result<Parts> {
    let mut out = parts.clone();
    let rels = relationship::path(MAIN);
    let kind = Strict.rel();
    out.set(
        MAIN,
        parts.text(MAIN)?.replace(
            "</sheets>",
            r#"<sheet name="Sheet2" sheetId="2" r:id="rId2"/></sheets>"#,
        ),
    )?;
    out.set(&rels, parts.text(&rels)?.replace("</Relationships>", &format!(
        r#"<Relationship Id="rId2" Type="{kind}/worksheet" Target="/{SECOND}"/></Relationships>"#)))?;
    out.set(
        TYPES,
        parts.text(TYPES)?.replace(
            "</Types>",
            &format!("{}</Types>", override_xml(SECOND, WORKSHEET)?),
        ),
    )?;
    out.add(SECOND, parts.text("xl/worksheets/sheet1.xml")?.into())?;
    Ok(out)
}

#[test]
fn sheet_delta_requires_a_matching_edge_type_and_part() -> Result<()> {
    let parts = blank(DocumentApp::Table, Strict)?;
    let book = Opc::open(&parts)?;
    let copy = with_copy(&parts)?;
    check(&book, &copy, &[])?;
    check(&Opc::open(&copy)?, &parts, &[])?;
    for path in [TYPES, MAIN, &relationship::path(MAIN)] {
        let mut altered = copy.clone();
        altered.set(path, parts.text(path)?.into())?;
        assert_eq!(check(&book, &altered, &[]), Err(Error::Unrepresentable));
    }
    let mut dangling = copy.clone();
    dangling.remove(SECOND)?;
    assert_eq!(check(&book, &dangling, &[]), Err(Error::Unrepresentable));
    Ok(())
}

#[test]
fn secondary_incoming_edge_blocks_sheet_deletion_even_with_fragment() -> Result<()> {
    let mut parts = blank(DocumentApp::Table, Strict)?;
    parts.add("custom/item.xml", "<x/>".into())?;
    parts.add(&relationship::path("custom/item.xml"), format!(
        r#"<Relationships xmlns="{}"><Relationship Id="a" Type="urn:test" Target="../{SECOND}#A1"/></Relationships>"#,
        relationship::NS))?;
    let copy = with_copy(&parts)?;
    assert_eq!(
        check(&Opc::open(&copy)?, &parts, &[]),
        Err(Error::Unrepresentable)
    );
    assert_eq!(
        check(&Opc::open(&parts)?, &copy, &[]),
        Err(Error::Unrepresentable)
    );
    Ok(())
}

#[test]
fn preserve_undeclared_binary_properties_and_existing_bad_links() -> Result<()> {
    let mut parts = blank(DocumentApp::Doc, Transitional)?;
    let rels = relationship::path("word/document.xml");
    parts.add("word/embeddings/a.bin", "\0".into())?;
    parts.add("docProps/custom.xml", "<p/>".into())?;
    parts.add(&rels, format!(r#"<Relationships xmlns="{}">
        <Relationship Id="a" Type="urn:test" Target="missing.xml"/>
        <Relationship Id="b" Type="urn:test" TargetMode="External" Target="https://example.invalid/"/>
        </Relationships>"#, relationship::NS))?;
    let book = Opc::open(&parts)?;
    let mut out = parts.clone();
    out.set(
        book.main,
        book.xml(book.main)?.replace("<w:p/>", "<w:p/><w:p/>"),
    )?;
    check(&book, &out, &[])?;
    for path in ["word/embeddings/a.bin", "docProps/custom.xml", &rels] {
        let mut changed = out.clone();
        changed.remove(path)?;
        assert_eq!(check(&book, &changed, &[]), Err(Error::Unrepresentable));
    }
    out.set(
        &rels,
        parts
            .text(&rels)?
            .replace("example.invalid", "test.invalid"),
    )?;
    assert_eq!(check(&book, &out, &[]), Err(Error::Unrepresentable));
    Ok(())
}

#[test]
fn default_template_keeps_the_original_default() -> Result<()> {
    let mut parts = blank(DocumentApp::Doc, Strict)?;
    let (_, native, template, _) = CONTENT_TYPES[DocumentApp::Doc as usize];
    let path = "word/document.xml";
    parts.set(
        TYPES,
        parts.text(TYPES)?.replace(
            &override_xml(path, native)?,
            &format!(r#"<Default Extension="xml" ContentType="{template}"/>"#),
        ),
    )?;
    let book = Opc::open(&parts)?;
    let mut out = parts.clone();
    out.set(
        TYPES,
        parts.text(TYPES)?.replace(
            "</Types>",
            &format!("{}</Types>", override_xml(path, native)?),
        ),
    )?;
    check(&book, &out, &[])?;
    out.set(TYPES, parts.text(TYPES)?.replace(template, native))?;
    assert_eq!(check(&book, &out, &[]), Err(Error::Unrepresentable));
    Ok(())
}

#[test]
fn template_conversion_is_limited_to_the_main_declaration() -> Result<()> {
    for (app, native, template, _) in CONTENT_TYPES {
        let original = blank(app, Transitional)?;
        let mut parts = original.clone();
        parts.set(TYPES, original.text(TYPES)?.replace(native, template))?;
        let book = Opc::open(&parts)?;
        check(&book, &original, &[])?;
        let mut altered = original.clone();
        altered.set(
            TYPES,
            original.text(TYPES)?.replace(
                "</Types>",
                r#"<Default Extension="bin" ContentType="application/octet-stream"/></Types>"#,
            ),
        )?;
        assert_eq!(check(&book, &altered, &[]), Err(Error::Unrepresentable));
    }
    Ok(())
}
