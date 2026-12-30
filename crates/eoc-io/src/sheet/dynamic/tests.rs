use super::*;
use crate::DocumentApp;

const CLASSES: [Conformance; 2] = [Conformance::Strict, Conformance::Transitional];
const RELS: &str = "xl/_rels/workbook.xml.rels";
const TARGET: &str = "other/meta.xml";
const TYPE_XML: &str =
    r#"<m:metadataType name="XLDAPR" minSupportedVersion="120000" cellMeta="true"/>"#;
const OTHER_TYPE: &str = r#"<m:metadataType name="XLRICHVALUE" minSupportedVersion="120000"/>"#;
const OTHER_DATA: &str = r#"<m:futureMetadata name="XLRICHVALUE" count="1"><m:bk><m:extLst><m:ext uri="urn:x"><k:data k:v="1"/></m:ext></m:extLst></m:bk></m:futureMetadata>"#;
const OTHER_VALUES: &str =
    r#"<m:valueMetadata count="1"><m:bk><m:rc t="1" v="0"/></m:bk></m:valueMetadata>"#;
const EXTRA: &str = r#"<m:extLst><m:ext uri="urn:x"><k:extra/></m:ext></m:extLst>"#;

fn marker(dynamic: &str) -> String {
    format!(
        r#"<m:bk><m:extLst><m:ext uri="{{BDBB8CDC-FA1E-496E-A857-3C3F30C029C3}}"><d:dynamicArrayProperties fDynamic="{dynamic}" fCollapsed="false"/></m:ext></m:extLst></m:bk>"#
    )
}

fn fixture(class: Conformance, body: &str) -> Result<Parts> {
    let mut parts = opc::blank(DocumentApp::Table, class)?;
    let types = parts.text(opc::TYPES)?.replace(
        "</Types>",
        &format!(r#"<Override PartName="/{TARGET}" ContentType="{MIME}"/></Types>"#),
    );
    parts.set(opc::TYPES, types)?;
    let rels = parts.text(RELS)?.replace("</Relationships>", &format!(
        r#"<Relationship Id="rId9" Type="{}/sheetMetadata" Target="../{TARGET}"/></Relationships>"#,
        class.rel()
    ));
    parts.set(RELS, rels)?;
    parts.add(TARGET, format!(
        r#"<m:metadata xmlns:m="{}" xmlns="urn:x" xmlns:k="urn:x" xmlns:d="{XDA}">{body}</m:metadata>"#,
        class.sheet()
    ))?;
    Ok(parts)
}

fn array(metadata: &Metadata, cm: &str) -> Result<bool> {
    let xml = format!(
        r#"<c xmlns="{}" r="A1" cm="{cm}"><f t="array" ref="A1">_xlfn.SEQUENCE(1)</f><v>1</v></c>"#,
        metadata.ns
    );
    metadata.dynamic(xml::parse(&xml)?.root_element())
}

fn unchanged(original: &Parts, after: &Parts) {
    assert!(original.names().eq(after.names()));
    for path in original.names() {
        assert!(original.unchanged(after, path), "{path}");
    }
}

fn reject(mut parts: Parts, error: Error) -> Result<()> {
    let original = parts.clone();
    assert_eq!(Metadata::read(&Opc::open(&parts)?).err(), Some(error));
    assert_eq!(ensure(&mut parts), Err(error));
    unchanged(&original, &parts);
    Ok(())
}

#[test]
fn new_metadata_round_trips_with_one_implicit_relationship_and_no_filename_assumption() -> Result<()>
{
    for class in CLASSES {
        let mut parts = opc::blank(DocumentApp::Table, class)?;
        parts.add("xl/sheetMetadata1.xml", "<x/>".into())?;
        let without = Metadata::read(&Opc::open(&parts)?)?;
        let ns = class.sheet();
        for cell in [
            r#"<c cm="1"/>"#,
            r#"<c cm="invalid"><v>7</v></c>"#,
            r#"<c cm="1"><f>1</f></c>"#,
            r#"<c><f t="array" ref="A1">1</f></c>"#,
            r#"<c xmlns:k="urn:x" k:cm="1"><f t="array">1</f></c>"#,
        ] {
            let xml = format!(r#"<row xmlns="{ns}">{cell}</row>"#);
            assert!(
                !without.dynamic(
                    xml::parse(&xml)?
                        .root_element()
                        .first_element_child()
                        .unwrap()
                )?
            );
        }
        assert_eq!(array(&without, "1"), Err(Error::InvalidXml));
        assert_eq!(ensure(&mut parts)?, 1);
        let mut reopened = Parts::read(&parts.encode()?)?;
        let book = Opc::open(&reopened)?;
        let path = book
            .single_related(book.main, REL)?
            .ok_or(Error::InvalidPackage)?;
        assert_ne!(path, "xl/sheetMetadata1.xml");
        assert_eq!(book.xml("xl/sheetMetadata1.xml")?, "<x/>");
        let doc = xml::parse(book.xml(&path)?)?;
        let root = doc.root_element();
        assert!(root.has_tag_name((ns, "metadata")));
        let record = root
            .descendants()
            .find(|n| n.has_tag_name((ns, "rc")))
            .unwrap();
        assert_eq!(
            (attr(record, "t"), attr(record, "v")),
            (Some("1"), Some("0"))
        );
        let props = root
            .descendants()
            .find(|n| n.has_tag_name((XDA, "dynamicArrayProperties")))
            .unwrap();
        assert_eq!(
            (attr(props, "fDynamic"), attr(props, "fCollapsed")),
            (Some("1"), Some("0"))
        );
        let metadata = Metadata::read(&book)?;
        assert!(array(&metadata, "1")?);
        for invalid in ["0", "2", "-1", "4294967296"] {
            assert_eq!(array(&metadata, invalid), Err(Error::InvalidXml));
        }
        let conflicting = format!(r#"<c xmlns="{ns}" cm="1" vm="1"><f t="array">1</f></c>"#);
        assert!(!metadata.dynamic(xml::parse(&conflicting)?.root_element())?);
        let original = reopened.clone();
        assert_eq!(ensure(&mut reopened)?, 1);
        unchanged(&original, &reopened);
    }
    Ok(())
}

fn catalog(records: &str) -> String {
    format!(
        r#"<m:metadataTypes count="2">{OTHER_TYPE}{TYPE_XML}</m:metadataTypes>{OTHER_DATA}<m:futureMetadata name="XLDAPR" count="2">{}{}</m:futureMetadata><m:cellMetadata>{records}</m:cellMetadata>{OTHER_VALUES}{EXTRA}"#,
        marker("0"),
        marker("true")
    )
}

#[test]
fn distinct_type_value_and_block_indices_are_reused_without_rewriting() -> Result<()> {
    let content = catalog(r#"<m:bk><m:rc t="2" v="0"/></m:bk><m:bk><m:rc t="2" v="1"/></m:bk>"#);
    for class in CLASSES {
        let mut parts = fixture(class, &content)?;
        let before = parts.clone();
        let metadata = Metadata::read(&Opc::open(&parts)?)?;
        assert!(!array(&metadata, "1")?);
        assert!(array(&metadata, "2")?);
        assert_eq!(ensure(&mut parts)?, 2);
        unchanged(&before, &parts);
    }
    Ok(())
}

#[test]
fn mixed_blocks_are_never_attached_to_a_new_cell() -> Result<()> {
    let mixed = r#"<m:bk><m:rc t="1" v="0"/><m:rc t="2" v="1"/></m:bk>"#;
    for class in CLASSES {
        let mut parts = fixture(class, &catalog(mixed))?;
        let before = parts.clone();
        assert_eq!(ensure(&mut parts)?, 2);
        let xml = parts.text(TARGET)?;
        for original in [mixed, OTHER_TYPE, OTHER_DATA, OTHER_VALUES, EXTRA] {
            assert!(xml.contains(original));
        }
        assert_eq!(xml.matches("dynamicArrayProperties").count(), 2);
        assert_eq!(xml.matches(r#"t="2" v="1""#).count(), 2);
        assert!(before.unchanged(&parts, RELS) && before.unchanged(&parts, opc::TYPES));
        let metadata = Metadata::read(&Opc::open(&parts)?)?;
        assert!(!array(&metadata, "1")?);
        assert!(array(&metadata, "2")?);
        let before = parts.clone();
        assert_eq!(ensure(&mut parts)?, 2);
        unchanged(&before, &parts);
    }
    Ok(())
}

#[test]
fn appended_sections_respect_schema_order_foreign_namespaces_and_inactive_flags() -> Result<()> {
    for class in CLASSES {
        let mut parts = fixture(
            class,
            &format!(
                r#"<m:metadataTypes count="1">{OTHER_TYPE}</m:metadataTypes>{OTHER_DATA}{OTHER_VALUES}{EXTRA}"#
            ),
        )?;
        assert_eq!(ensure(&mut parts)?, 1);
        let xml = parts.text(TARGET)?;
        let doc = xml::parse(xml)?;
        let names: Vec<_> = doc
            .root_element()
            .children()
            .filter(Node::is_element)
            .map(|n| n.tag_name().name())
            .collect();
        assert_eq!(
            names,
            [
                "metadataTypes",
                "futureMetadata",
                "futureMetadata",
                "cellMetadata",
                "valueMetadata",
                "extLst"
            ]
        );
        assert!(xml.contains(r#"<m:metadataTypes count="2">"#));
        assert!(xml.contains(r#"<rc t="2" v="0"/>"#));
        assert!(xml.contains(OTHER_DATA) && xml.contains(OTHER_VALUES) && xml.contains(EXTRA));

        let inactive = marker("false");
        let mut parts = fixture(
            class,
            &format!(
                r#"<m:metadataTypes>{TYPE_XML}</m:metadataTypes><m:futureMetadata k:count="9" name="XLDAPR">{inactive}{EXTRA}</m:futureMetadata><m:cellMetadata count="1"><m:bk><m:rc t="1" v="0"/></m:bk></m:cellMetadata>"#
            ),
        )?;
        assert_eq!(ensure(&mut parts)?, 2);
        let xml = parts.text(TARGET)?;
        assert!(xml.contains(&inactive) && xml.contains(EXTRA) && xml.contains(r#"k:count="9""#));
        let doc = xml::parse(xml)?;
        let future = child(doc.root_element(), "futureMetadata")?.unwrap();
        assert_eq!(attr(future, "count"), Some("2"));
        assert!(
            future
                .last_element_child()
                .unwrap()
                .has_tag_name((class.sheet(), "extLst"))
        );
        assert_eq!(xml.matches("XLDAPR").count(), 2);
        assert!(xml.contains(r#"<rc t="1" v="1"/>"#));
        let metadata = Metadata::read(&Opc::open(&parts)?)?;
        assert!(!array(&metadata, "1")?);
        assert!(array(&metadata, "2")?);
    }
    Ok(())
}

#[test]
fn malformed_links_counts_ranges_and_dynamic_markers_cannot_publish_edits() -> Result<()> {
    let content = catalog(r#"<m:bk><m:rc t="2" v="1"/></m:bk>"#);
    for class in CLASSES {
        for (old, new) in [
            (r#"t="2" v="1""#, r#"t="3" v="1""#),
            (r#"t="2" v="1""#, r#"t="0" v="1""#),
            (r#"t="2" v="1""#, r#"t="2" v="2""#),
            (r#"cellMeta="true""#, r#"cellMeta="0""#),
            (r#"fDynamic="true""#, r#"fDynamic="on""#),
            (r#"fCollapsed="false""#, r#"fCollapsed="true""#),
            ("d:dynamicArrayProperties", "k:dynamicArrayProperties"),
            ("metadataTypes count=\"2\"", "metadataTypes count=\"1\""),
            ("<m:cellMetadata>", "<m:cellMetadata count=\"2\">"),
            ("<m:cellMetadata>", "<m:cellMetadata/><m:cellMetadata>"),
            ("XLDAPR\" count=\"2\"", "XLDAPR\" count=\"4294967295\""),
        ] {
            let xml = content.replacen(old, new, 1);
            assert_ne!(xml, content);
            reject(fixture(class, &xml)?, Error::InvalidXml)?;
        }
        let base = fixture(class, &content)?;
        let other = match class {
            Conformance::Strict => Conformance::Transitional,
            Conformance::Transitional => Conformance::Strict,
        };
        let wrong_rel = format!("{}/sheetMetadata", other.rel());
        let rel = format!("{}/sheetMetadata", class.rel());
        let duplicate = format!(
            r#"<Relationship Id="rId10" Type="{rel}" Target="../{TARGET}"/></Relationships>"#
        );
        for (part, old, new) in [
            (opc::TYPES, MIME, "application/xml"),
            (RELS, rel.as_str(), wrong_rel.as_str()),
            (RELS, "</Relationships>", duplicate.as_str()),
            (RELS, r#"Id="rId9""#, r#"Id="rId9" TargetMode="External""#),
            (RELS, "../other/meta.xml", "../other/meta2.xml"),
        ] {
            let mut parts = base.clone();
            let text = parts.text(part)?.replace(old, new);
            assert_ne!(text, parts.text(part)?);
            parts.set(part, text)?;
            reject(parts, Error::InvalidPackage)?;
        }
    }
    Ok(())
}

#[test]
fn compatibility_choices_cannot_acquire_divergent_metadata_indices() -> Result<()> {
    let mut parts = fixture(
        Conformance::Strict,
        &format!(
            r#"<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:Choice Requires="m"><m:metadataTypes>{TYPE_XML}</m:metadataTypes></mc:Choice><mc:Fallback/></mc:AlternateContent>"#
        ),
    )?;
    Metadata::read(&Opc::open(&parts)?)?;
    let before = parts.clone();
    assert_eq!(ensure(&mut parts), Err(Error::Unrepresentable));
    unchanged(&before, &parts);
    Ok(())
}
