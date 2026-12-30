use super::*;
use crate::odf::{INDEX, MANIFEST, STYLE, STYLES};
use crate::{OdfVersion, Package};
use eoc_model::{CellAddress, CellValue, ModelError};
use eoc_table::{edit, workbook};

const VERSIONS: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];

fn sample(version: OdfVersion, prefix: &str, extra: &str, cell: &str) -> Result<Parts> {
    let mut parts = odf::blank(DocumentApp::Table, version)?;
    let table = format!(
        r#"{prefix}<table:table table:name="Sheet1"><table:table-column/><table:table-row><table:table-cell office:value-type="float" office:value="1"><text:p>1</text:p></table:table-cell></table:table-row></table:table><table:table table:name="S2"><table:table-column/><table:table-row><table:table-cell {cell} office:value-type="float" office:value="2"><text:p>2</text:p></table:table-cell></table:table-row>{extra}</table:table>"#
    );
    let content = parts.text(CONTENT)?.replace(super::super::blank(), &table);
    parts.set(CONTENT, content)?;
    Ok(parts)
}

fn styles(version: OdfVersion, external: bool, condition: &str, base: &str) -> Result<Parts> {
    let mut parts = sample(version, "", "", r#"table:style-name="C1""#)?;
    let content = format!(
        r#"<style:style xmlns:style="{STYLE}" style:family="table-cell" style:name="C1"><style:map xmlns:of="{OF}" style:condition="{condition}" {base} style:apply-style-name="C2"/></style:style><style:style xmlns:style="{STYLE}" style:family="table-cell" style:name="C2"/>"#
    );
    if external {
        parts.add(STYLES,format!(r#"<office:document-styles xmlns:office="{OFFICE}" office:version="{}"><office:styles>{content}</office:styles></office:document-styles>"#,version.as_str()))?;
        let index = parts.text(INDEX)?.replace("</manifest:manifest>",&format!(
            r#"<manifest:file-entry xmlns:manifest="{MANIFEST}" manifest:full-path="styles.xml" manifest:media-type="text/xml"/></manifest:manifest>"#
        ));
        parts.set(INDEX, index)?;
    } else {
        let xml = parts.text(CONTENT)?.replace(
            "<office:body>",
            &format!("<office:automatic-styles>{content}</office:automatic-styles><office:body>"),
        );
        parts.set(CONTENT, xml)?;
    }
    Ok(parts)
}

#[test]
fn conditional_style_references_are_checked_in_both_style_collections() -> Result<()> {
    for version in VERSIONS {
        for external in [false, true] {
            for (condition, base) in [
                ("of:is-true-formula([$Sheet1.$A$1]&gt;0)", ""),
                (
                    "of:is-true-formula([.A1]&gt;0)",
                    r#"style:base-cell-address="$'Sheet1'.$A$1""#,
                ),
            ] {
                let parts = styles(version, external, condition, base)?;
                let (package, doc) = Package::open(&parts.encode()?)?;
                let before = doc.snapshot()?;
                let target = before.model().order()[0];
                let unrelated = before.model().order()[1];
                let local = doc.edit(before.version(), |tx| {
                    edit::set_value(
                        tx,
                        CellAddress {
                            table: target,
                            row: 0,
                            column: 0,
                        },
                        CellValue::Number(7.),
                    )
                })?;
                let (saved, _) = Package::open(&package.encode(&local)?)?;
                let path = if external { STYLES } else { CONTENT };
                assert!(saved.parts.text(path)?.contains(condition));
                let changed = doc.edit(local.version(), |tx| {
                    workbook::rename_sheet(tx, target, "S3")
                })?;
                assert_eq!(package.encode(&changed), Err(Error::Unrepresentable));
                let restored = doc.undo(changed.version())?;
                let removed = workbook::removal(&restored, target)?.confirm(&doc)?;
                assert_eq!(package.encode(&removed), Err(Error::Unrepresentable));
                let restored = doc.undo(removed.version())?;
                let allowed = doc.edit(restored.version(), |tx| {
                    workbook::rename_sheet(tx, unrelated, "S3")
                })?;
                let (saved, reopened) = Package::open(&package.encode(&allowed)?)?;
                assert!(saved.parts.text(path)?.contains(condition));
                assert!(reopened.snapshot()?.model().sheet_by_name("S3").is_some());
            }
        }
    }
    Ok(())
}

#[test]
fn original_validation_and_extension_nodes_remain_intact_and_block_untracked_sheet_rewrites()
-> Result<()> {
    let rule = format!(
        r#"<table:content-validations><table:content-validation xmlns:of="{OF}" table:name="V1" table:base-cell-address="$Sheet1.$A$1" table:condition="of:is-true-formula([$Sheet1.$A$1]&gt;0)"/></table:content-validations>"#
    );
    let line = r#"<v:sparkline-groups xmlns:v="urn:test"><v:sparkline-group><v:sparklines><v:sparkline v:cell-address="$S2.$A$1" v:data-range="$Sheet1.$A$1:.$A$5"/></v:sparklines></v:sparkline-group></v:sparkline-groups>"#;
    let format = r#"<v:conditional-formats xmlns:v="urn:test"><v:conditional-format v:target-range-address="$Sheet1.$A$1:.$A$2"/></v:conditional-formats>"#;
    for version in VERSIONS {
        for (prefix, extension, cell) in [
            (rule.as_str(), "", r#"table:content-validation-name="V1""#),
            ("", line, ""),
            ("", format, ""),
        ] {
            let parts = sample(version, prefix, extension, cell)?;
            let (package, doc) = Package::open(&parts.encode()?)?;
            let before = doc.snapshot()?;
            let target = before.model().order()[0];
            let edited = doc.edit(before.version(), |tx| {
                edit::set_value(
                    tx,
                    CellAddress {
                        table: target,
                        row: 0,
                        column: 0,
                    },
                    CellValue::Number(3.),
                )
            })?;
            let (saved, _) = Package::open(&package.encode(&edited)?)?;
            let xml = saved.parts.text(CONTENT)?;
            for text in [prefix, extension, cell]
                .into_iter()
                .filter(|text| !text.is_empty())
            {
                assert!(xml.contains(text));
            }
            let renamed = doc.edit(edited.version(), |tx| {
                workbook::rename_sheet(tx, target, "S3")
            })?;
            assert_eq!(package.encode(&renamed), Err(Error::Unrepresentable));
            let restored = doc.undo(renamed.version())?;
            let removed = workbook::removal(&restored, target)?.confirm(&doc)?;
            assert_eq!(package.encode(&removed), Err(Error::Unrepresentable));
        }
    }
    Ok(())
}

#[test]
fn renamed_definitions_keep_their_relative_base_and_old_titles_cannot_be_reused_by_accident()
-> Result<()> {
    let names = r#"<table:named-expressions><table:named-range table:name="Tax" table:base-cell-address="$Sheet1.$C$5" table:cell-range-address="$Sheet1.B2"/></table:named-expressions>"#;
    for version in VERSIONS {
        let parts = sample(version, "", names, "")?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let initial = doc.snapshot()?;
        let first = initial.model().order()[0];
        let stale = doc.edit(initial.version(), |tx| {
            let mut props = tx.model().sheet(first).unwrap().clone();
            props.name = "S3".into();
            tx.set_sheet(first, props)?;
            workbook::add_sheet(tx, "Sheet1")?;
            Ok(())
        })?;
        assert_eq!(package.encode(&stale), Err(Error::Unrepresentable));
        let restored = doc.undo(stale.version())?;
        let updated = doc.edit(restored.version(), |tx| {
            workbook::rename_sheet(tx, first, "O'Brien")
        })?;
        let (saved, reopened) = Package::open(&package.encode(&updated)?)?;
        let xml = parse(saved.parts.text(CONTENT)?)?;
        let value = xml
            .descendants()
            .find(|node| node.has_tag_name((TABLE, "named-range")))
            .unwrap();
        assert_eq!(
            value.attribute((TABLE, "base-cell-address")),
            Some("$'O''Brien'.$C$5")
        );
        let snapshot = reopened.snapshot()?;
        let owner = snapshot.model().order()[1];
        assert_eq!(
            snapshot
                .model()
                .defined_name(Some(owner), "Tax")
                .unwrap()
                .formula,
            "='O''Brien'!B2"
        );
    }
    Ok(())
}

#[test]
fn unknown_local_name_does_not_allow_other_tabs_to_be_removed_or_renamed() -> Result<()> {
    let names = r#"<table:named-expressions><table:named-expression xmlns:x="urn:test" table:name="Tax" table:base-cell-address="$Sheet1.$C$5" table:expression="x:=[$Sheet1.B2]"/></table:named-expressions>"#;
    for version in VERSIONS {
        let parts = sample(version, "", names, "")?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let initial = doc.snapshot()?;
        let first = initial.model().order()[0];
        assert!(matches!(
            doc.edit(initial.version(), |tx| workbook::rename_sheet(
                tx, first, "S3"
            )),
            Err(ModelError::Restricted {
                reason: DiagnosticKind::UnsupportedObject,
                ..
            })
        ));
        assert!(matches!(
            workbook::removal(&initial, first)?.confirm(&doc),
            Err(ModelError::Restricted {
                reason: DiagnosticKind::UnsupportedObject,
                ..
            })
        ));
        assert_eq!(doc.snapshot()?.version(), initial.version());
        let (saved, _) = Package::open(&package.encode(&initial)?)?;
        assert!(saved.parts.text(CONTENT)?.contains(names));
    }
    Ok(())
}

#[test]
fn deleting_the_base_of_a_surviving_relative_reference_never_binds_it_to_the_first_remaining_sheet()
-> Result<()> {
    let names = r#"<table:named-expressions><table:named-expression xmlns:of="urn:oasis:names:tc:opendocument:xmlns:of:1.2" table:name="Tax" table:base-cell-address="$Sheet1.$C$5" table:expression="of:=[.B2]+1"/></table:named-expressions>"#;
    for version in VERSIONS {
        let parts = sample(version, "", names, "")?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let initial = doc.snapshot()?;
        let first = initial.model().order()[0];
        let removed = workbook::removal(&initial, first)?.confirm(&doc)?;
        assert_eq!(package.encode(&removed), Err(Error::Unrepresentable));
        let restored = doc.undo(removed.version())?;
        let (saved, _) = Package::open(&package.encode(&restored)?)?;
        assert!(saved.parts.text(CONTENT)?.contains(names));
    }
    Ok(())
}
