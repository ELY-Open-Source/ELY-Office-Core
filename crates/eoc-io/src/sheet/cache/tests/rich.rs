use super::*;
use eoc_model::{FormulaKind, Object};

const RELS: &str = "xl/_rels/workbook.xml.rels";
const TYPES: &str = "[Content_Types].xml";
const RICH: &str = "http://schemas.microsoft.com/office/spreadsheetml/2017/richdata";
const DYNAMIC: &str = "http://schemas.microsoft.com/office/spreadsheetml/2017/dynamicarray";
const LINK: &str = "http://schemas.microsoft.com/office/2017/06/relationships";

// The layout Excel 16 writes: two errors and one picture behind three #VALUE! cells.
fn rich(class: Conformance, cells: &str) -> Result<Parts> {
    let mut parts = workbook(class, cells, "")?;
    let ns = class.sheet();
    let record = |index: u32| {
        format!(
            r#"<bk><extLst><ext uri="{{3e2802c4-a4d2-4d8b-9148-e3be6c30e623}}"><r:rvb i="{index}"/></ext></extLst></bk>"#
        )
    };
    parts.add(
        "xl/metadata.xml",
        format!(
            concat!(
                r#"<metadata xmlns="{ns}" xmlns:r="{rich}" xmlns:d="{dynamic}"><metadataTypes count="2">"#,
                r#"<metadataType name="XLDAPR" minSupportedVersion="120000" cellMeta="1"/>"#,
                r#"<metadataType name="XLRICHVALUE" minSupportedVersion="120000"/></metadataTypes>"#,
                r#"<futureMetadata name="XLDAPR" count="1"><bk><extLst>"#,
                r#"<ext uri="{{bdbb8cdc-fa1e-496e-a857-3c3f30c029c3}}">"#,
                r#"<d:dynamicArrayProperties fDynamic="1" fCollapsed="0"/></ext></extLst></bk></futureMetadata>"#,
                r#"<futureMetadata name="XLRICHVALUE" count="3">{spill}{picture}{calc}</futureMetadata>"#,
                r#"<cellMetadata count="1"><bk><rc t="1" v="0"/></bk></cellMetadata><valueMetadata count="3">"#,
                r#"<bk><rc t="2" v="0"/></bk><bk><rc t="2" v="1"/></bk><bk><rc t="2" v="2"/></bk>"#,
                r#"</valueMetadata></metadata>"#
            ),
            ns = ns,
            rich = RICH,
            dynamic = DYNAMIC,
            spill = record(0),
            picture = record(1),
            calc = record(2),
        ),
    )?;
    parts.add(
        "xl/richData/rdrichvaluestructure.xml",
        format!(
            concat!(
                r#"<rvStructures xmlns="{}" count="2"><s t="_error"><k n="colOffset" t="i"/>"#,
                r#"<k n="errorType" t="i"/></s><s t="_localImage"><k n="errorType" t="i"/></s></rvStructures>"#
            ),
            RICH
        ),
    )?;
    parts.add(
        "xl/richData/rdrichvalue.xml",
        format!(
            concat!(
                r#"<rvData xmlns="{}" count="3"><rv s="0"><v>1</v><v>8</v></rv>"#,
                r#"<rv s="1"><v>8</v></rv><rv s="0"><v>0</v><v>13</v></rv></rvData>"#
            ),
            RICH
        ),
    )?;
    let links = format!(
        concat!(
            r#"<Relationship Id="m1" Type="{rel}/sheetMetadata" Target="metadata.xml"/>"#,
            r#"<Relationship Id="m2" Type="{link}/rdRichValue" Target="richData/rdrichvalue.xml"/>"#,
            r#"<Relationship Id="m3" Type="{link}/rdRichValueStructure" Target="richData/rdrichvaluestructure.xml"/>"#,
            "</Relationships>"
        ),
        rel = class.rel(),
        link = LINK
    );
    let rels = parts.text(RELS)?.replace("</Relationships>", &links);
    parts.set(RELS, rels)?;
    let types = parts.text(TYPES)?.replace(
        "</Types>",
        concat!(
            r#"<Override PartName="/xl/metadata.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheetMetadata+xml"/>"#,
            r#"<Override PartName="/xl/richData/rdrichvalue.xml" ContentType="application/vnd.ms-excel.rdrichvalue+xml"/>"#,
            r#"<Override PartName="/xl/richData/rdrichvaluestructure.xml" ContentType="application/vnd.ms-excel.rdrichvaluestructure+xml"/>"#,
            "</Types>"
        ),
    );
    parts.set(TYPES, types)?;
    Ok(parts)
}

#[test]
fn volatile_arrays_and_newer_errors_load_with_their_results_and_stay_editable() -> Result<()> {
    let cells = concat!(
        r#"<c t="e" cm="1" vm="1"><f t="array" aca="1" ref="A1" ca="1">_xlfn.SEQUENCE(9)</f><v>#VALUE!</v></c>"#,
        r#"<c cm="1"><f t="array" aca="1" ref="B1:C1" ca="1">_xlfn.RANDARRAY(1,2)*0</f><v>0</v></c>"#,
        r#"<c><f ca="1"/><v>0</v></c>"#,
        r#"<c t="e" vm="2"><f>1+1</f><v>#VALUE!</v></c>"#,
        r#"<c t="e" vm="3"><f>A1</f><v>#VALUE!</v></c>"#,
    );
    for class in CLASSES {
        let parts = rich(class, cells)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let snapshot = doc.snapshot()?;
        let model = snapshot.model();
        let table = model.order()[0];
        let at = |column| CellAddress {
            table,
            row: 0,
            column,
        };
        let error = |code: &str| CalculatedValue::Error(code.into());
        for (column, expected) in [
            (0, Some(error("#SPILL!"))),
            (1, Some(Number(0.0))),
            (3, None),
            (4, Some(error("#CALC!"))),
        ] {
            assert_eq!(
                model.formula_cache(at(column)),
                expected.as_ref(),
                "{column}"
            );
        }
        let Object::Table(grid) = model.object(table)? else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(grid.formula_kind(0, 0), Some(&FormulaKind::Dynamic));
        assert_eq!(grid.formula_kind(0, 2), Some(&FormulaKind::Dynamic));
        let issues = model.diagnostics().map(|d| d.kind).collect::<Vec<_>>();
        assert_eq!(issues, [DiagnosticKind::UnsupportedObject]);

        assert_eq!(package.encode(&snapshot)?, parts.encode()?);
        let changed = publish(&doc, [(4, Number(7.0))], None)?;
        let saved = Package::open(&package.encode(&changed)?)?.0;
        let text = saved.parts.text(SHEET)?;
        assert!(!text.contains(r#"<f ca="1"/>"#), "{text}");
        assert!(text.contains(r#"<c><v>0</v></c>"#), "{text}");
        assert!(
            text.contains(r#"<c t="n" ><f>A1</f><v>7</v></c>"#),
            "{text}"
        );
        assert!(text.contains(r#"cm="1" vm="1""#) && text.contains(r#"vm="2""#));
    }
    Ok(())
}
