use super::*;
use crate::opc::{self, Opc};
use crate::sheet::{dynamic, read_table, typed};
use crate::{Conformance, DocumentApp, MAX_EXPANDED_BYTES};

const CLASSES: [Conformance; 2] = [Conformance::Strict, Conformance::Transitional];

fn metadata(class: Conformance, arrays: bool) -> Result<Metadata> {
    let mut parts = opc::blank(DocumentApp::Table, class)?;
    if arrays {
        assert_eq!(dynamic::ensure(&mut parts)?, 1);
    }
    Metadata::read(&Opc::open(&parts)?)
}

fn worksheet(class: Conformance, rows: &str) -> String {
    format!(
        r#"<worksheet xmlns="{}"><sheetData>{rows}</sheetData></worksheet>"#,
        class.sheet()
    )
}

fn original(sheet: Node<'_, '_>) -> Result<Table> {
    let mut remaining = MAX_EXPANDED_BYTES;
    let mut table = read_table(
        sheet,
        |i, _| {
            if i == 0 {
                Ok("A".into())
            } else {
                Err(Error::InvalidXml)
            }
        },
        &mut remaining,
        None,
        Default::default(),
    )?;
    typed::merges(sheet, &mut table)?;
    Ok(table)
}

fn load(class: Conformance, rows: &str, metadata: &Metadata) -> Result<Table> {
    let source = worksheet(class, rows);
    let doc = xml::parse(&source)?;
    let sheet = doc.root_element();
    let mut table = original(sheet)?;
    let mut budget = MAX_EXPANDED_BYTES;
    read(sheet, &mut table, metadata, &mut budget)?;
    Ok(table)
}

fn read(
    sheet: Node<'_, '_>,
    table: &mut Table,
    metadata: &Metadata,
    remaining: &mut usize,
) -> Result<()> {
    let mut groups = Reader::new(*remaining);
    groups.rows(sheet, 0, metadata)?;
    groups.finish(table, remaining)?;
    Ok(())
}

#[test]
fn only_explicit_shared_members_follow_the_master_and_retain_their_cached_text() -> Result<()> {
    let rows = r#"<row><c r="B1" t="str"><f t="shared" si="0" ref="B1:D2">A1+$A1+A$1+$A$1+'Sheet 2'!B2+SUM(TabA[K])</f><v>A</v></c>
        <c><f>1+2</f><v>3</v></c><c t="str"><f t="shared" si="0"/><v>B</v></c></row>
        <row><c r="B2"><v>5</v></c><c r="D2"><f t="shared" si="0">0</f><v>7.00</v></c></row>"#;
    for class in CLASSES {
        let table = load(class, rows, &metadata(class, false)?)?;
        assert_eq!(
            table.formula_regions(),
            &[FormulaRegion {
                rows: 0..2,
                columns: 1..4,
                kind: FormulaKind::Shared {
                    index: 0,
                    master: (0, 1),
                    members: BTreeSet::from([(0, 1), (0, 3), (1, 3)]),
                },
            }]
        );
        assert_eq!(
            table.formula(0, 1),
            Some("=A1+$A1+A$1+$A$1+'Sheet 2'!B2+SUM(TabA[K])")
        );
        assert_eq!(
            table.formula(0, 3),
            Some("=C1+$A1+C$1+$A$1+'Sheet 2'!D2+SUM(TabA[K])")
        );
        assert_eq!(
            table.formula(1, 3),
            Some("=C2+$A2+C$1+$A$1+'Sheet 2'!D3+SUM(TabA[K])")
        );
        assert_eq!(table.cell(0, 1).unwrap().text, "A");
        assert_eq!(table.cell(0, 3).unwrap().text, "B");
        assert_eq!(table.cell(1, 3).unwrap().text, "7.00");
        assert_eq!(table.formula(0, 2), Some("=1+2"));
        assert_eq!(table.formula_kind(0, 2), Some(&FormulaKind::Ordinary));
        assert_eq!(table.value(1, 1), CellValue::Number(5.0));
        assert!(table.formula_region(1, 1).is_none());
        assert!(table.cell(1, 2).is_none());
    }
    Ok(())
}

#[test]
fn followers_before_the_master_can_shift_across_the_top_left_edge() -> Result<()> {
    let rows = r#"<row><c><f t="shared" si="9"/></c></row>
        <row><c r="B2"><f t="shared" si="9" ref="A1:B2">A1+$A$1</f></c></row>"#;
    for class in CLASSES {
        let table = load(class, rows, &metadata(class, false)?)?;
        assert_eq!(table.formula(0, 0), Some("=#REF!+$A$1"));
        assert_eq!(table.formula_regions()[0].anchor(), (1, 1));
    }
    Ok(())
}

#[test]
fn arrays_identify_metadata_only_on_the_anchor_and_blank_only_explicit_results() -> Result<()> {
    let rows = r#"<row><c cm="1"><f t="array" aca="true" ref="A1:B2">_xlfn.SEQUENCE(2,2)</f><v>1</v></c>
        <c s="2" t="str"><v xml:space="preserve"> B </v></c>
        <c><f t="array" ref="C1:D1">SUM($A:$A)+B3*2</f><v>2</v></c>
        <c r="E1" cm="1" t="str"><f t="array" ref="E1">_xlfn.SEQUENCE(1)</f><v xml:space="default"/></c>
        <c cm="7"><v>9</v></c></row>
        <row><c t="b"><v>1</v></c><c t="e"><v>#N/A</v></c></row>"#;
    for class in CLASSES {
        let source = worksheet(class, rows);
        let doc = xml::parse(&source)?;
        let sheet = doc.root_element();
        let mut table = original(sheet)?;
        table.set_number_format(0, 1, Some("0.00".into()))?;
        let mut budget = MAX_EXPANDED_BYTES;
        read(sheet, &mut table, &metadata(class, true)?, &mut budget)?;
        assert_eq!(table.formula_regions().len(), 3);
        assert_eq!(table.formula_kind(0, 0), Some(&FormulaKind::Dynamic));
        assert_eq!(table.formula(0, 0), Some("=_xlfn.SEQUENCE(2,2)"));
        assert_eq!(table.cell(0, 0).unwrap().text, "1");
        assert_eq!(table.formula_kind(0, 3), Some(&FormulaKind::Array));
        assert!(table.cell(0, 3).is_none());
        assert_eq!(table.formula_kind(0, 4), Some(&FormulaKind::Dynamic));
        assert_eq!(table.value(0, 5), CellValue::Number(9.0));
        for (r, c) in [(0, 1), (1, 0), (1, 1)] {
            assert_eq!(table.value(r, c), CellValue::Blank);
            assert!(table.cell(r, c).unwrap().text.is_empty());
            assert_eq!(table.formula_kind(r, c), Some(&FormulaKind::Dynamic));
        }
        assert_eq!(table.number_format(0, 1), Some("0.00"));
    }
    Ok(())
}

#[test]
fn full_sheet_array_does_not_allocate_missing_results() -> Result<()> {
    let rows = r#"<row><c><f t="array" ref="A1:XFD1048576">1</f></c></row>
        <row><c r="XFD1048576"><v>1</v></c></row>"#;
    for class in CLASSES {
        let table = load(class, rows, &metadata(class, false)?)?;
        assert_eq!(table.cells().count(), 2);
        assert_eq!(table.value(1_048_575, 16_383), CellValue::Blank);
        assert_eq!(table.formula_kind(500_000, 9000), Some(&FormulaKind::Array));
    }
    Ok(())
}

fn data_table(inputs: &str, templates: &str) -> String {
    format!(
        r#"<row r="2">{templates}</row>
        <row><c r="B3"><f>A1+A2</f><v>1</v></c>
        <c><f t="dataTable" ref="C3:D4" {inputs}/><v>13</v></c><c><v>14</v></c></row>
        <row><c r="B4"><f>A1-A2</f></c><c><v>15</v></c><c><v>16</v></c></row>"#
    )
}

#[test]
fn one_and_two_variable_tables_recover_the_correct_input_slots() -> Result<()> {
    for class in CLASSES {
        let data = metadata(class, false)?;
        for (attrs, templates, expected) in [
            (
                r#"r1="A1" dtr="1""#,
                r#"<c r="C2"><v>5</v></c><c><v>8</v></c>"#,
                "=TABLE(A1,)",
            ),
            (
                r#"r1="$A$2""#,
                r#"<c r="C2"><f t="shared" si="1" ref="C2:D2">A1+A2</f></c><c><f t="shared" si="1"/></c>"#,
                "=TABLE(,$A$2)",
            ),
            (
                r#"r1="A$1" r2="$A2" dt2D="true""#,
                r#"<c r="B2"><f>A1*A2</f></c>"#,
                "=TABLE(A$1,$A2)",
            ),
        ] {
            let table = load(class, &data_table(attrs, templates), &data)?;
            assert_eq!(table.formula(2, 2), Some(expected));
            assert_eq!(table.cell(2, 2).unwrap().text, "13");
            assert!(formula::parse(expected).is_ok());
            for pos in [(2, 3), (3, 2), (3, 3)] {
                assert_eq!(table.value(pos.0, pos.1), CellValue::Blank);
                assert_eq!(
                    table.formula_kind(pos.0, pos.1),
                    Some(&FormulaKind::DataTable)
                );
            }
        }
    }
    Ok(())
}

#[test]
fn unsafe_cache_or_template_preserves_every_original_cell_and_blocks_the_entire_group() -> Result<()>
{
    for class in CLASSES {
        let data = metadata(class, true)?;
        let mut cases = [
            r#"<c t="inlineStr"><is><t>A</t></is></c>"#,
            r#"<c t="s"><v>0</v></c>"#,
            r#"<c cm="1"><v>3</v></c>"#,
            r#"<c vm="1"><v>3</v></c>"#,
            r#"<c><v>3</v><extLst/></c>"#,
            r#"<c><v a="1">3</v></c>"#,
            r#"<c><f>1+2</f><v>3</v></c>"#,
        ]
        .map(|cell| {
            format!(
                r#"<row><c><f t="array" ref="A1:C1">1</f><v>1</v></c><c><v>2</v></c>{cell}</row>"#
            )
        })
        .to_vec();
        cases.extend([
            data_table(r#"r1="A1""#, r#"<c r="C2"><f>1</f></c>"#),
            data_table(r#"del1="1""#, ""),
            data_table(r#"r1="D3" dtr="1""#, ""),
            r#"<row><c vm="1" cm="1"><f t="array" ref="A1:B1">1</f></c><c><v>2</v></c></row>"#.into(),
            r#"<row><c><f t="shared" ref="A1:B1" si="1">1</f></c><c><f t="shared" si="1"/><v>2</v><extLst/></c></row>"#.into(),
        ]);
        for rows in cases {
            let source = worksheet(class, &rows);
            let doc = xml::parse(&source)?;
            let initial = original(doc.root_element())?;
            assert_eq!(load(class, &rows, &data)?, initial, "{rows}");
        }
    }
    Ok(())
}

#[test]
fn malformed_groups_fail_before_publishing_any_expanded_formulas_or_blank_cells() -> Result<()> {
    for class in CLASSES {
        let data = metadata(class, false)?;
        for rows in [
            r#"<row><c><f t="shared" si="1"/></c></row>"#,
            r#"<row><c><f t="shared" ref="A1">1</f></c></row>"#,
            r#"<row><c><f t="shared" ref="A1" si="1">1</f></c><c><f t="shared" si="1"/></c></row>"#,
            r#"<row><c><f t="shared" ref="A1" si="1">1</f></c><c><f t="shared" ref="B1" si="1">2</f></c></row>"#,
            r#"<row><c><f t="array" ref="B1">1</f></c></row>"#,
            r#"<row><c cm="1"><f t="array" ref="A1">1</f></c></row>"#,
            r#"<row><c><f t="array" ref="A1:C2">1</f></c><c><f t="array" ref="B1:D1">2</f></c></row>"#,
            r#"<row><c><f t="array" ref="A1:B1">1</f></c><c><v>2</v></c></row>
             <row><c r="B2"><f t="dataTable" ref="B2:C2" r1="D1" dt2D="1"/></c></row>"#,
        ] {
            let source = worksheet(class, rows);
            let doc = xml::parse(&source)?;
            let sheet = doc.root_element();
            let mut table = original(sheet)?;
            let initial = table.clone();
            let mut budget = MAX_EXPANDED_BYTES;
            assert_eq!(
                read(sheet, &mut table, &data, &mut budget),
                Err(Error::InvalidXml),
                "{rows}"
            );
            assert_eq!(table, initial);
            assert_eq!(budget, MAX_EXPANDED_BYTES);
        }
    }
    Ok(())
}

#[test]
fn shared_expansion_charges_each_shifted_source_and_rolls_back_on_exhaustion() -> Result<()> {
    for class in CLASSES {
        let rows = r#"<row><c><f t="shared" ref="A1:C1" si="1">A2</f></c>
            <c><f t="shared" si="1"/><v>2</v></c><c><f t="shared" si="1"/><v>3</v></c></row>"#;
        let source = worksheet(class, rows);
        let doc = xml::parse(&source)?;
        let sheet = doc.root_element();
        let mut table = original(sheet)?;
        let initial = table.clone();
        let limit = size_of::<FormulaRegion>() + 3 * size_of::<Position>() + "=B2".len();
        let mut budget = limit;
        let data = metadata(class, false)?;
        assert_eq!(
            read(sheet, &mut table, &data, &mut budget),
            Err(Error::Limit)
        );
        assert_eq!(table, initial);
        assert_eq!(budget, limit);
        budget += "=C2".len();
        read(sheet, &mut table, &data, &mut budget)?;
        assert_eq!(budget, 0);
        assert_eq!(table.formula(0, 2), Some("=C2"));
    }
    Ok(())
}
