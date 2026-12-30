use eoc_model::{Cell, Object};

use super::*;
use crate::{FileFormat, MAX_EXPANDED_BYTES};

const FIRST: &str = "初版往返校验文本";
const NEXT: &str = "修订后往返校验文本";

fn indexed(
    app: DocumentApp,
    version: &str,
    inner: &str,
    extra: &[(&str, &str, &str)],
) -> Result<Parts> {
    let mut parts = Parts::default();
    let mime = media(app);
    let tag = name(app);
    parts.add(MIME, mime.into())?;
    parts.add(CONTENT, format!(
        r#"<o:document-content xmlns:o="{OFFICE}" xmlns:t="{TEXT}" xmlns:b="{TABLE}" xmlns:d="{DRAW}"
        xmlns:s="{SVG}" xmlns:x="{XLINK}" xmlns:p="{}" o:version="{version}">
        <o:body><o:{tag}>{inner}</o:{tag}></o:body></o:document-content>"#,
        slides::PRESENTATION
    ))?;
    let mut manifest = format!(
        r#"<m:manifest xmlns:m="{MANIFEST}" m:version="{version}">
        <m:file-entry m:full-path="/" m:media-type="{mime}" m:version="{version}"/>
        <m:file-entry m:full-path="content.xml" m:media-type="text/xml"/>"#
    );
    for &(path, kind, value) in extra {
        parts.add(path, value.into())?;
        if !path.starts_with("META-INF/") {
            manifest.push_str(&format!(
                r#"<m:file-entry m:full-path="{path}" m:media-type="{kind}"/>"#
            ));
        }
    }
    manifest.push_str("</m:manifest>");
    parts.add(INDEX, manifest)?;
    Parts::read(&parts.encode()?)
}

#[test]
fn inspect_reports_signatures_without_decoding_paragraphs() -> Result<()> {
    let data = format!(
        r#"<t:h t:outline-level="1">{FIRST}</t:h>
        <t:list><t:list-item><t:p><t:s t:c="0"/></t:p></t:list-item></t:list>
        <t:p><t:s t:c="0"/></t:p><t:p>{NEXT}</t:p>"#
    );
    let signature = "META-INF/documentsignatures-1.xml";
    let parts = indexed(
        DocumentApp::Doc,
        "1.3",
        &data,
        &[(signature, "text/xml", "<s/>")],
    )?;
    assert_eq!(
        inspect(&parts)?,
        (Input::Document(FileFormat::Odt(OdfVersion::V1_3)), true)
    );
    assert!(!parts.loaded(signature));
    let mut model = Model::default();
    let mut left = 2 * size_of::<Object>() + FIRST.len() + NEXT.len();
    for (range, expected) in [(0..1, FIRST), (3..usize::MAX, NEXT)] {
        assert_eq!(
            read_range(&parts, DocumentApp::Doc, range, &mut model, &mut left)?,
            4
        );
        let id = *model.order().last().unwrap();
        assert_eq!(model.object(id)?, &Object::Paragraph(expected.into()));
    }
    assert_eq!(model.order().len(), 2);
    assert_eq!(left, 0);
    assert_eq!(
        read_range(
            &parts,
            DocumentApp::Doc,
            usize::MAX..usize::MAX,
            &mut model,
            &mut left
        )?,
        4
    );
    let mut left = MAX_EXPANDED_BYTES;
    for malformed in [1..2, 2..3] {
        assert_eq!(
            read_range(
                &parts,
                DocumentApp::Doc,
                malformed,
                &mut Model::default(),
                &mut left
            ),
            Err(Error::InvalidXml)
        );
        assert!(!parts.loaded(signature));
    }
    Ok(())
}

#[test]
fn sheet_budget_charges_actual_repetitions_in_the_selected_range() -> Result<()> {
    let data = format!(
        r#"<b:table b:name="{FIRST}"><b:table-column b:number-columns-repeated="2"/>
        <b:table-row b:number-rows-repeated="2"><b:table-cell b:number-columns-repeated="2" o:value-type="string">
        <t:p>{FIRST}</t:p></b:table-cell></b:table-row></b:table>
        <b:table b:name="{NEXT}"><b:table-column/><b:table-row b:number-rows-repeated="0"/></b:table>"#
    );
    let parts = indexed(DocumentApp::Table, "1.2", &data, &[])?;
    assert_eq!(
        inspect(&parts)?,
        (Input::Document(FileFormat::Ods(OdfVersion::V1_2)), false)
    );
    let cost = size_of::<Object>() + 4 * (size_of::<Cell>() + FIRST.len());
    let mut model = Model::default();
    assert_eq!(
        read_range(
            &parts,
            DocumentApp::Table,
            0..1,
            &mut model,
            &mut (cost - 1)
        ),
        Err(Error::Limit)
    );
    assert!(model.order().is_empty());
    let mut left = cost;
    assert_eq!(
        read_range(&parts, DocumentApp::Table, 0..1, &mut model, &mut left)?,
        2
    );
    assert_eq!(left, 0);
    let Object::Table(table) = model.object(model.order()[0])? else {
        return Err(Error::InvalidPackage);
    };
    assert_eq!(table.cells().count(), 4);
    assert_eq!(table.cell(1, 1).unwrap().text, FIRST);
    let mut left = MAX_EXPANDED_BYTES;
    assert_eq!(
        read_range(
            &parts,
            DocumentApp::Table,
            1..usize::MAX,
            &mut Model::default(),
            &mut left
        ),
        Err(Error::InvalidXml)
    );
    Ok(())
}

#[test]
fn page_count_includes_empty_pages_and_excludes_nested_frames() -> Result<()> {
    let data = format!(
        r#"<d:page d:master-page-name="Default">
        <d:frame s:width="1cm" s:height="2cm"><d:text-box><t:p>{FIRST}</t:p></d:text-box></d:frame>
        <d:frame s:width="3cm" s:height="4cm"><d:text-box><t:p>{NEXT}</t:p></d:text-box></d:frame>
        <p:notes><d:frame><d:text-box/></d:frame></p:notes></d:page>
        <d:page d:master-page-name="Default"/>
        <d:page d:master-page-name="Default"><d:frame s:width="-2cm" s:height="2cm"><d:text-box/></d:frame></d:page>"#
    );
    let source = blank(DocumentApp::Show, OdfVersion::V1_3)?;
    let parts = indexed(
        DocumentApp::Show,
        "1.3",
        &data,
        &[(STYLES, "text/xml", source.text(STYLES)?)],
    )?;
    inspect(&parts)?;
    let mut model = Model::default();
    let mut left = 2 * size_of::<Object>() + FIRST.len() + NEXT.len();
    assert_eq!(
        read_range(&parts, DocumentApp::Show, 0..1, &mut model, &mut left)?,
        3
    );
    assert_eq!(left, 0);
    assert_eq!(
        read_range(&parts, DocumentApp::Show, 1..2, &mut model, &mut left)?,
        3
    );
    assert_eq!(model.order().len(), 2);
    assert_eq!(crate::textbox(&model, model.order()[1])?.1, NEXT);
    let mut left = MAX_EXPANDED_BYTES;
    assert_eq!(
        read_range(
            &parts,
            DocumentApp::Show,
            2..3,
            &mut Model::default(),
            &mut left
        ),
        Err(Error::InvalidXml)
    );
    Ok(())
}

#[test]
fn only_selected_local_images_and_referenced_styles_load() -> Result<()> {
    let data = r#"<t:p><d:frame><d:image x:href="./Pictures/a%20b.svg#view"/></d:frame>
        <d:frame><d:image x:href="https://example.invalid/Pictures/c.svg"/></d:frame>
        <d:frame><d:image x:href="../Pictures/c.svg"/></d:frame></t:p>
        <t:p t:style-name="p1"><d:frame><d:image x:href="Pictures/c.svg"/></d:frame></t:p>
        <t:p><d:frame><d:image x:href="./Pictures/absent.svg"/></d:frame></t:p>"#;
    let styles = format!(
        r#"<o:document-styles xmlns:o="{OFFICE}" xmlns:s="{STYLE}" o:version="1.3">
        <o:styles><s:style s:name="p1" s:family="paragraph"/></o:styles></o:document-styles>"#
    );
    let image = r#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>"#;
    let parts = indexed(
        DocumentApp::Doc,
        "1.3",
        data,
        &[
            ("styles.xml", "text/xml", &styles),
            ("Pictures/a b.svg", "image/svg+xml", image),
            ("Pictures/c.svg", "image/svg+xml", image),
            ("Objects/z/content.xml", "text/xml", "<z/>"),
            ("Media/z.bin", "application/octet-stream", "0"),
        ],
    )?;
    inspect(&parts)?;
    assert!(!parts.loaded("styles.xml"));
    assert!(!parts.loaded("Pictures/a b.svg"));
    let mut left = MAX_EXPANDED_BYTES;
    let mut model = Model::default();
    assert_eq!(
        read_range(&parts, DocumentApp::Doc, 0..1, &mut model, &mut left)?,
        3
    );
    assert!(parts.loaded("Pictures/a b.svg"));
    assert!(!parts.loaded("Pictures/c.svg"));
    assert!(!parts.loaded("styles.xml"));
    read_range(&parts, DocumentApp::Doc, 1..2, &mut model, &mut left)?;
    assert!(parts.loaded("Pictures/c.svg"));
    assert!(parts.loaded("styles.xml"));
    assert_eq!(
        read_range(
            &parts,
            DocumentApp::Doc,
            2..3,
            &mut Model::default(),
            &mut left
        ),
        Err(Error::InvalidPackage)
    );
    assert!(!parts.loaded("Objects/z/content.xml"));
    assert!(!parts.loaded("Media/z.bin"));
    Ok(())
}

#[test]
fn automatic_style_in_content_needs_no_styles_part() -> Result<()> {
    let mut parts = indexed(
        DocumentApp::Doc,
        "1.3",
        &format!(r#"<t:p t:style-name="p1">{FIRST}</t:p>"#),
        &[],
    )?;
    let content = parts.text(CONTENT)?.replace("<o:body>", &format!(
        r#"<o:automatic-styles xmlns:sx="{STYLE}"><sx:style sx:name="p1" sx:family="paragraph"/></o:automatic-styles><o:body>"#
    ));
    parts.set(CONTENT, content)?;
    let parts = Parts::read(&parts.encode()?)?;
    assert!(!parts.contains("styles.xml"));
    inspect(&parts)?;
    let mut left = MAX_EXPANDED_BYTES;
    let mut model = Model::default();
    assert_eq!(
        read_range(&parts, DocumentApp::Doc, 0..1, &mut model, &mut left)?,
        1
    );
    assert_eq!(
        model.object(model.order()[0])?,
        &Object::Paragraph(FIRST.into())
    );
    Ok(())
}

#[test]
fn styles_load_for_version_detection_or_on_demand() -> Result<()> {
    let styles =
        format!(r#"<o:document-styles xmlns:o="{OFFICE}" xmlns:e="{LOEXT}" o:version="1.4"/>"#);
    let parts = indexed(
        DocumentApp::Doc,
        "1.4",
        "<t:p/>",
        &[("styles.xml", "text/xml", &styles)],
    )?;
    assert_eq!(
        inspect(&parts)?,
        (
            Input::Document(FileFormat::Odt(OdfVersion::V1_4Extended)),
            false
        )
    );
    assert!(parts.loaded("styles.xml"));
    let parts = indexed(
        DocumentApp::Doc,
        "1.2",
        r#"<t:p/><t:p t:style-name="p1"/>"#,
        &[("styles.xml", "text/xml", "<")],
    )?;
    inspect(&parts)?;
    let mut left = MAX_EXPANDED_BYTES;
    let mut model = Model::default();
    read_range(&parts, DocumentApp::Doc, 0..1, &mut model, &mut left)?;
    assert!(!parts.loaded("styles.xml"));
    assert_eq!(
        read_range(&parts, DocumentApp::Doc, 1..2, &mut model, &mut left),
        Err(Error::InvalidXml)
    );
    Ok(())
}

#[test]
fn image_references_do_not_alias_external_or_invalid_paths() -> Result<()> {
    for link in [
        "",
        "#id",
        "?v",
        "//example.invalid/x",
        "/x",
        "file:///x",
        "../x",
        "a/../../x",
    ] {
        assert_eq!(image_path(link)?, None);
    }
    for link in [
        "a/%2f",
        "%00",
        "%ff",
        "a/%5C",
        "%2e%2e/x",
        "a/%",
        "./a//b",
        "a.svg/.",
        "a.svg/b/..#view",
    ] {
        assert_eq!(image_path(link), Err(Error::InvalidPackage));
    }
    assert_eq!(
        image_path("./a/../b/%C3%A9.svg?v#id")?.as_deref(),
        Some("b/é.svg")
    );
    Ok(())
}

#[test]
fn manifest_and_styles_must_agree_before_probing() -> Result<()> {
    let source = blank(DocumentApp::Show, OdfVersion::V1_4)?;
    let styles = source.text(STYLES)?;
    let page = r#"<d:page d:master-page-name="Default"/>"#;
    let entry = r#"<m:file-entry m:full-path="styles.xml" m:media-type="text/xml"/>"#;
    for other in [
        String::new(),
        entry.repeat(2),
        entry.replace("text/xml", "image/svg+xml"),
    ] {
        let mut parts = indexed(
            DocumentApp::Show,
            "1.4",
            page,
            &[(STYLES, "text/xml", styles)],
        )?;
        let xml = parts.text(INDEX)?;
        assert!(xml.contains(entry));
        parts.set(INDEX, xml.replace(entry, &other))?;
        assert_eq!(
            crate::probe(&parts.encode()?, None),
            Err(Error::InvalidPackage)
        );
    }
    let mut parts = indexed(DocumentApp::Show, "1.4", page, &[])?;
    parts.set(INDEX, source.text(INDEX)?.to_owned())?;
    assert_eq!(
        crate::probe(&parts.encode()?, None),
        Err(Error::InvalidPackage)
    );
    let mismatched = styles.replace(r#"office:version="1.4""#, r#"office:version="9.9""#);
    let parts = indexed(
        DocumentApp::Show,
        "1.4",
        page,
        &[(STYLES, "text/xml", &mismatched)],
    )?;
    assert_eq!(
        crate::probe(&parts.encode()?, None),
        Err(Error::InvalidPackage)
    );
    Ok(())
}

#[test]
fn page_dependencies_are_checked_at_their_batch_boundary() -> Result<()> {
    let page = r#"<d:page d:master-page-name="Default"/>"#;
    let no_styles = indexed(DocumentApp::Show, "1.3", page, &[])?;
    assert!(matches!(
        crate::Package::open_first_bytes(&no_styles.encode()?, 1),
        Err(Error::InvalidPackage)
    ));
    let source = blank(DocumentApp::Show, OdfVersion::V1_3)?;
    for next in [
        r#"<d:page/>"#,
        r#"<d:page d:master-page-name=""/>"#,
        r#"<d:page d:master-page-name="m2"/>"#,
    ] {
        let bytes = indexed(
            DocumentApp::Show,
            "1.3",
            &format!("{page}{next}"),
            &[(STYLES, "text/xml", source.text(STYLES)?)],
        )?
        .encode()?;
        let (package, document) = crate::Package::open_first_bytes(&bytes, 1)?;
        let before = document.snapshot()?;
        let progress = package.load_progress();
        assert_eq!(
            progress.body,
            crate::Progress {
                loaded: 1,
                total: 2
            }
        );
        assert!(matches!(
            package.prepare_load(1),
            Err(Error::InvalidPackage)
        ));
        assert_eq!(package.load_progress(), progress);
        assert_eq!(document.snapshot()?.version(), before.version());
        assert!(matches!(
            crate::Package::open(&bytes),
            Err(Error::InvalidPackage)
        ));
    }
    Ok(())
}

#[test]
fn only_selected_master_images_are_inflated() -> Result<()> {
    let source = blank(DocumentApp::Show, OdfVersion::V1_3)?;
    let image = "Pictures/master.svg";
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>"#;
    let slides = r#"<d:page d:master-page-name="Default"/><d:page d:master-page-name="m2"/>"#;
    let styles = source.text(STYLES)?.replace("</office:master-styles>", &format!(
        r#"<style:master-page style:name="m2" style:page-layout-name="pm1" xmlns:d="{DRAW}" xmlns:x="{XLINK}">
        <d:frame><d:image x:href="{image}"/></d:frame></style:master-page></office:master-styles>"#
    ));
    for present in [false, true] {
        let mut extras = vec![(STYLES, "text/xml", styles.as_str())];
        if present {
            extras.push((image, "image/svg+xml", svg));
        }
        let bytes = indexed(DocumentApp::Show, "1.3", slides, &extras)?.encode()?;
        let (mut package, doc) = crate::Package::open_first_bytes(&bytes, 1)?;
        assert!(package.parts.loaded(STYLES));
        assert!(!package.parts.loaded(image));
        if present {
            let batch = package.prepare_load(1)?.unwrap();
            assert!(package.parts.loaded(image));
            package.publish_load(&doc, batch)?;
            let output = package.encode(&doc.snapshot()?)?;
            assert_eq!(
                crate::Package::open(&output)?.0.part(image)?,
                svg.as_bytes()
            );
        } else {
            assert!(matches!(
                package.prepare_load(1),
                Err(Error::InvalidPackage)
            ));
            assert!(matches!(
                crate::Package::open(&bytes),
                Err(Error::InvalidPackage)
            ));
        }
    }
    Ok(())
}
