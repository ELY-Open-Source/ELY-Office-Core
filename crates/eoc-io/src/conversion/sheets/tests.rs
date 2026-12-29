use super::*;
use crate::{Conformance, OdfVersion};

fn three_sheets(format: FileFormat) -> Result<Parts> {
    let (package, document) = Package::create(format)?;
    let before = document.snapshot()?;
    let first = before.model().order()[0];
    let edited = document.edit(before.version(), |tx| {
        tx.duplicate(first)?;
        tx.duplicate(first)?;
        Ok(())
    })?;
    Parts::read(&package.encode(&edited)?)
}

fn tab(name: &str, visibility: Visibility) -> Sheet {
    Sheet {
        name: name.to_owned(),
        visibility,
    }
}

fn check_identity(parts: &Parts, first: Visibility) -> Result<()> {
    let (package, document) = Package::open(&parts.encode()?)?;
    let before = document.snapshot()?;
    let original = [
        tab("Sheet1", first),
        tab("Sheet12", Visibility::Hidden),
        tab("Sheet13", Visibility::Visible),
    ];
    assert_eq!(read(&package, before.model())?, original);
    let ids = before.model().order();
    let edited = document.edit(before.version(), |tx| {
        let copy = tx.duplicate(ids[0])?;
        let next = tx.duplicate(copy)?;
        tx.remove(ids[0])?;
        tx.move_to(next, 0)?;
        tx.move_to(ids[2], 1)
    })?;
    assert_eq!(
        read(&package, edited.model())?,
        [
            tab("Sheet14", first),
            tab("Sheet13", Visibility::Visible),
            tab("Sheet12", Visibility::Hidden),
            tab("Sheet15", first),
        ]
    );
    let restored = document.undo(edited.version())?;
    assert_eq!(read(&package, restored.model())?, original);
    Ok(())
}

#[test]
fn xlsx_sheet_states_and_decoded_names_follow_source_ids() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let mut parts = three_sheets(FileFormat::Xlsx(class))?;
        let path = "xl/workbook.xml";
        let book = parts
            .text(path)?
            .replace(
                r#"name="Sheet1""#,
                r#"name="Sheet_x0031_" state="veryHidden""#,
            )
            .replace(r#"name="Sheet12""#, r#"name="Sheet12" state="hidden""#);
        parts.set(path, book)?;
        check_identity(&parts, Visibility::VeryHidden)?;
    }
    Ok(())
}

#[test]
fn ods_direct_inherited_and_overridden_visibility_follow_source_ids() -> Result<()> {
    let mut parts = three_sheets(FileFormat::Ods(OdfVersion::V1_3))?;
    let content = parts
        .text(odf::CONTENT)?
        .replace(
            "<office:body>",
            &format!(
                r#"<office:automatic-styles xmlns:s="{STYLE}">
                <s:style s:family="table" s:name="s2" s:parent-style-name="s1"/>
                <s:style s:family="table" s:name="s3" s:parent-style-name="s1">
                  <s:table-properties table:display="1"/>
                </s:style></office:automatic-styles><office:body>"#
            ),
        )
        .replace(
            r#"table:name="Sheet1""#,
            r#"table:name="Sheet1" table:style-name="s2""#,
        )
        .replace(
            r#"table:name="Sheet12""#,
            r#"table:name="Sheet12" table:display="0""#,
        )
        .replace(
            r#"table:name="Sheet13""#,
            r#"table:name="Sheet13" table:style-name="s3""#,
        );
    parts.set(odf::CONTENT, content)?;
    parts.set(
        odf::INDEX,
        parts.text(odf::INDEX)?.replace(
            "</manifest:manifest>",
            r#"<manifest:file-entry manifest:full-path="styles.xml" manifest:media-type="text/xml"/>
            </manifest:manifest>"#,
        ),
    )?;
    parts.add(
        odf::STYLES,
        format!(
            r#"<o:document-styles xmlns:o="{OFFICE}" xmlns:s="{STYLE}" xmlns:t="{TABLE}" o:version="1.3">
            <o:styles><s:style s:family="table" s:name="s1">
              <s:table-properties t:display="false"/>
            </s:style></o:styles></o:document-styles>"#
        ),
    )?;
    check_identity(&parts, Visibility::Hidden)
}

#[test]
fn ods_default_and_unresolved_styles_never_silently_reveal_sheets() -> Result<()> {
    let mut parts = odf::blank(DocumentApp::Table, OdfVersion::V1_4)?;
    let content = parts.text(odf::CONTENT)?.replace(
        "<office:body>",
        &format!(
            r#"<office:automatic-styles xmlns:s="{STYLE}">
            <s:default-style s:family="table"><s:table-properties table:display="false"/></s:default-style>
            <s:style s:family="table" s:name="s1" s:parent-style-name="s2"/>
            <s:style s:family="table" s:name="s2" s:parent-style-name="s1"/>
            </office:automatic-styles><office:body>"#
        ),
    );
    parts.set(odf::CONTENT, content.clone())?;
    let (package, document) = Package::open(&parts.encode()?)?;
    assert_eq!(
        read(&package, document.snapshot()?.model())?,
        [tab("Sheet1", Visibility::Hidden)]
    );
    for name in ["s1", "s3"] {
        parts.set(
            odf::CONTENT,
            content.replace(
                "<table:table ",
                &format!(r#"<table:table table:style-name="{name}" "#),
            ),
        )?;
        let (package, document) = Package::open(&parts.encode()?)?;
        assert_eq!(
            read(&package, document.snapshot()?.model()),
            Err(Error::Unrepresentable)
        );
    }
    Ok(())
}

#[test]
fn invalid_visibility_values_stop_conversion() -> Result<()> {
    for (format, path, attr) in [
        (
            FileFormat::Xlsx(Conformance::Strict),
            "xl/workbook.xml",
            r#"state="9""#,
        ),
        (
            FileFormat::Ods(OdfVersion::V1_4),
            odf::CONTENT,
            r#"table:display="9""#,
        ),
    ] {
        let (package, _) = Package::create(format)?;
        let mut parts = package.parts;
        parts.set(
            path,
            parts
                .text(path)?
                .replace(r#"name="Sheet1""#, &format!(r#"name="Sheet1" {attr}"#)),
        )?;
        let (package, document) = Package::open(&parts.encode()?)?;
        assert_eq!(
            read(&package, document.snapshot()?.model()),
            Err(Error::InvalidXml)
        );
    }
    Ok(())
}
