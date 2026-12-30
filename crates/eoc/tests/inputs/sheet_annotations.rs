use super::*;
use eoc::model::{CellAddress, CellRange, CellValue, DiagnosticKind, RuleKind};
use eoc::table::{
    edit::{self, Axis, Resize},
    remap, workbook,
};

const PATH: &str = "xl/worksheets/sheet1.xml";
const X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
const XM: &str = "http://schemas.microsoft.com/office/excel/2006/main";
const PRESERVE: &str = r#"<ext uri="{00000000-0000-0000-0000-000000000001}"><v:x xmlns:v="urn:first" a="1"><v:f>B2</v:f></v:x></ext>"#;
const RULES: &str = r#"<conditionalFormatting sqref="C2:C4 E2:E4"><cfRule type="expression" priority="1" stopIfTrue="1"><formula>B2&gt;0</formula></cfRule><cfRule type="colorScale" priority="2"><colorScale><cfvo type="formula" val="$A$1"/><cfvo type="max"/><color rgb="FF010203"/><color rgb="FFAABBCC"/></colorScale></cfRule></conditionalFormatting><dataValidations count="2" disablePrompts="0"><!--1--><dataValidation type="whole" showInputMessage="1" promptTitle="EOC" sqref="H2:H4"><formula1>$A2</formula1><formula2>$A$4</formula2></dataValidation><dataValidation type="list" allowBlank="1" sqref="J8"><formula1>"1,2"</formula1></dataValidation></dataValidations>"#;
const SPARK: &str = r#"<ext uri="{05C60535-1F16-4fd2-B633-F4F36F0B64E0}"><x14:sparklineGroups><x14:sparklineGroup markers="1"><x14:colorSeries rgb="FF010203"/><x14:sparklines><x14:sparkline><xm:f>Sheet1!$A2:C2</xm:f><xm:sqref>F2</xm:sqref></x14:sparkline></x14:sparklines></x14:sparklineGroup></x14:sparklineGroups></ext>"#;

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}
fn area(
    table: ObjectId,
    first_row: u32,
    first_column: u32,
    row_count: u32,
    column_count: u32,
) -> CellRange {
    CellRange {
        table,
        first_row,
        first_column,
        row_count,
        column_count,
    }
}

fn input(class: Conformance, rules: &str, extensions: &str, second: bool) -> Result<Vec<u8>> {
    let (package, doc) = Package::create(Xlsx(class))?;
    let mut snapshot = doc.snapshot()?;
    if second {
        snapshot = doc.edit(snapshot.version(), |tx| {
            workbook::add_sheet(tx, "S2")?;
            Ok(())
        })?;
    }
    let bytes = package.encode(&snapshot)?;
    let mut xml = part(&bytes, PATH)?;
    let extra = if extensions.is_empty() {
        String::new()
    } else {
        format!(r#"<extLst xmlns:x14="{X14}" xmlns:xm="{XM}">{extensions}</extLst>"#)
    };
    xml = xml.replace("</worksheet>", &format!("{rules}{extra}</worksheet>"));
    with_parts(&bytes, &[(PATH, xml.as_bytes())])
}

fn open(bytes: &[u8]) -> Result<Snapshot> {
    let mut session = Session::default();
    let id = session.open_bytes(bytes)?;
    Ok(session.document(id)?.snapshot()?)
}

#[test]
fn ranges_formulas_and_sparkline_endpoints_reopen_with_their_source_properties() -> Result<()> {
    for class in [Strict, Transitional] {
        let bytes = input(class, RULES, &format!("{SPARK}{PRESERVE}"), false)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let sheet = before.model().order()[0];
        let data = workbook::table(before.model(), sheet)?.annotations();
        assert_eq!(data.rules.len(), 6);
        assert_eq!(data.rules[0].kind, RuleKind::ConditionalFormat);
        assert_eq!(data.rules[0].formulas, ["=B2>0"]);
        assert_eq!(data.rules[1].formulas, ["=D2>0"]);
        assert_eq!(data.rules[4].kind, RuleKind::Validation);
        assert_eq!(data.rules[4].formulas, ["=$A2", "=$A$4"]);
        assert_eq!(data.sparklines[0].absolute, [false, true, false, false]);
        assert_eq!(session.encode(&before, SaveTarget::NewFile)?, bytes);
        let touched = doc.edit(before.version(), |tx| {
            edit::set_value(tx, at(sheet, 0, 0), CellValue::Number(1.))
        })?;
        let saved = session.encode(&touched, SaveTarget::NewFile)?;
        let xml = part(&saved, PATH)?;
        for fragment in [RULES, SPARK, PRESERVE] {
            assert!(xml.contains(fragment));
        }
        let changed = doc.edit(touched.version(), |tx| {
            edit::resize(tx, sheet, Axis::Rows, 2, 1, Resize::Insert)?;
            edit::resize(tx, sheet, Axis::Columns, 1, 1, Resize::Insert)?;
            remap::copy_range(tx, area(sheet, 1, 6, 1, 1), at(sheet, 3, 7))
        })?;
        let output = session.encode(&changed, SaveTarget::NewFile)?;
        let xml = part(&output, PATH)?;
        for fragment in [
            PRESERVE,
            r#"sqref="D2:D5 F2:F5""#,
            r#"stopIfTrue="1""#,
            r#"<!--1-->"#,
            r#"showInputMessage="1" promptTitle="EOC" sqref="I2:I5""#,
            r#"<formula1>$A2</formula1><formula2>$A$5</formula2>"#,
            r#"<x14:colorSeries rgb="FF010203"/>"#,
            r#"<xm:f>Sheet1!$A2:D2</xm:f><xm:sqref>G2</xm:sqref>"#,
            r#"<xm:f>Sheet1!$A4:E4</xm:f><xm:sqref>H4</xm:sqref>"#,
        ] {
            assert!(xml.contains(fragment), "{fragment}");
        }
        let reopened = open(&output)?;
        let key = reopened.model().order()[0];
        let current = workbook::table(reopened.model(), key)?.annotations();
        assert_eq!(current.rules[0].range, area(key, 1, 3, 4, 1));
        assert_eq!(current.rules[0].formulas, ["=C2>0"]);
        assert_eq!(current.rules[1].formulas, ["=E2>0"]);
        assert_eq!(current.rules[2].formulas, ["=$A$1"]);
        assert_eq!(current.rules[4].formulas, ["=$A2", "=$A$5"]);
        assert_eq!(current.sparklines[1].anchor, at(key, 3, 7));
        assert_eq!(current.sparklines[1].source, area(key, 3, 0, 1, 5));
        let undone = doc.undo(changed.version())?;
        assert_eq!(session.encode(&undone, SaveTarget::NewFile)?, saved);
        let redone = doc.redo(undone.version())?;
        let reduced = doc.edit(redone.version(), |tx| {
            edit::resize(tx, sheet, Axis::Rows, 8, 1, Resize::Delete)
        })?;
        let output = session.encode(&reduced, SaveTarget::NewFile)?;
        let xml = part(&output, PATH)?;
        assert!(xml.contains(r#"<dataValidations count="1" disablePrompts="0"><!--1-->"#));
        assert!(!xml.contains(r#"type="list""#));
        let reopened = open(&output)?;
        assert_eq!(
            workbook::table(reopened.model(), reopened.model().order()[0])?
                .annotations()
                .rules
                .len(),
            5
        );
    }
    Ok(())
}

#[test]
fn sparkline_source_on_a_later_sheet_is_rewritten_even_if_only_the_tab_name_changed() -> Result<()>
{
    for class in [Strict, Transitional] {
        let source = SPARK.replace("Sheet1!", "S2!");
        let bytes = input(class, "", &source, true)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let a = before.model().order()[0];
        let b = before.model().order()[1];
        let line = workbook::table(before.model(), a)?.annotations().sparklines[0];
        assert_eq!(line.source, area(b, 1, 0, 1, 3));
        let renamed = doc.edit(before.version(), |tx| {
            workbook::rename_sheet(tx, b, "O'Brien")
        })?;
        assert_eq!(before.model().object(a)?, renamed.model().object(a)?);
        let encoded = session.encode(&renamed, SaveTarget::NewFile)?;
        assert!(part(&encoded, PATH)?.contains("&apos;O&apos;&apos;Brien&apos;!$A2:C2"));
        let reopened = open(&encoded)?;
        let key = reopened.model().sheet_by_name("O'Brien").unwrap();
        let owner = reopened.model().order()[0];
        assert_eq!(
            workbook::table(reopened.model(), owner)?
                .annotations()
                .sparklines[0]
                .source,
            area(key, 1, 0, 1, 3)
        );
        let moved = doc.edit(renamed.version(), |tx| {
            remap::move_range(tx, area(b, 1, 0, 1, 3), at(a, 3, 0))?;
            workbook::move_sheet(tx, b, 0)
        })?;
        let output = session.encode(&moved, SaveTarget::NewFile)?;
        let reopened = open(&output)?;
        let sheet = reopened.model().order()[1];
        let item = workbook::table(reopened.model(), sheet)?
            .annotations()
            .sparklines[0];
        assert_eq!(item.anchor, at(sheet, 1, 5));
        assert_eq!(item.source, area(sheet, 3, 0, 1, 3));
        assert_eq!(item.absolute, [false, true, false, false]);
    }
    Ok(())
}

#[test]
fn copied_sheets_keep_their_own_rule_and_sparkline_bindings_and_preserve_priorities() -> Result<()>
{
    let rules = r#"<conditionalFormatting sqref="C1:C3"><cfRule type="expression" priority="2"><formula>Sheet1!B1&gt;0</formula></cfRule></conditionalFormatting>"#;
    for class in [Strict, Transitional] {
        let bytes = input(class, rules, SPARK, false)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let a = before.model().order()[0];
        let copy = doc.edit(before.version(), |tx| {
            let new = workbook::copy_sheet(tx, a, "S 2")?;
            edit::resize(tx, new, Axis::Rows, 0, 1, Resize::Insert)?;
            workbook::move_sheet(tx, new, 0)
        })?;
        let out = session.encode(&copy, SaveTarget::NewFile)?;
        assert_eq!(part(&out, PATH)?, part(&bytes, PATH)?);
        let xml = part(&out, "xl/worksheets/sheet2.xml")?;
        assert!(xml.contains(r#"priority="2""#));
        assert!(xml.contains(r#"markers="1""#));
        let reopened = open(&out)?;
        let first = reopened.model().order()[0];
        let second = reopened.model().order()[1];
        for (id, offset, formula) in [(first, 1, "='S 2'!B2>0"), (second, 0, "=Sheet1!B1>0")] {
            let value = workbook::table(reopened.model(), id)?.annotations();
            assert_eq!(value.rules[0].range, area(id, offset, 2, 3, 1));
            assert_eq!(value.rules[0].formulas, [formula]);
            assert_eq!(value.sparklines[0].anchor, at(id, 1 + offset, 5));
            assert_eq!(value.sparklines[0].source, area(id, 1 + offset, 0, 1, 3));
        }
    }
    Ok(())
}

#[test]
fn x14_scopes_move_and_copy_with_relative_rebasing_and_empty_collections_are_removed() -> Result<()>
{
    let cf = r#"<ext uri="{78C0D931-6437-407D-A8EE-F0AAD7539E65}"><x14:conditionalFormattings><x14:conditionalFormatting><x14:cfRule type="expression" priority="1" id="{00000000-0000-0000-0000-000000000002}"><xm:f>$A2&gt;0</xm:f></x14:cfRule><xm:sqref>C2:C4</xm:sqref></x14:conditionalFormatting></x14:conditionalFormattings></ext>"#;
    let dv = r#"<ext uri="{CCE6A557-97BC-4B89-ADB6-D9C93CAAB3DF}"><x14:dataValidations count="1"><x14:dataValidation type="custom" allowBlank="1"><x14:formula1><xm:f>A2&gt;0</xm:f></x14:formula1><xm:sqref>D2:D4</xm:sqref></x14:dataValidation></x14:dataValidations></ext>"#;
    for class in [Strict, Transitional] {
        let bytes = input(class, "", &format!("{cf}{dv}{SPARK}{PRESERVE}"), false)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let sheet = start.model().order()[0];
        let copied = doc.edit(start.version(), |tx| {
            remap::copy_range(tx, area(sheet, 1, 2, 3, 2), at(sheet, 6, 2))
        })?;
        let output = session.encode(&copied, SaveTarget::NewFile)?;
        let xml = part(&output, PATH)?;
        assert!(xml.contains("<xm:sqref>C2:C4 C7:C9</xm:sqref>"));
        assert!(xml.contains("<xm:sqref>D2:D4 D7:D9</xm:sqref>"));
        let read = open(&output)?;
        let rules = &workbook::table(read.model(), read.model().order()[0])?
            .annotations()
            .rules;
        assert_eq!(rules[1].formulas, ["=$A7>0"]);
        assert_eq!(rules[3].formulas, ["=A7>0"]);
        let deleted = doc.edit(copied.version(), |tx| {
            edit::resize(tx, sheet, Axis::Rows, 1, 8, Resize::Delete)
        })?;
        let output = session.encode(&deleted, SaveTarget::NewFile)?;
        let xml = part(&output, PATH)?;
        assert!(xml.contains(PRESERVE));
        assert!(!xml.contains("<x14:"));
        let read = open(&output)?;
        assert!(
            workbook::table(read.model(), read.model().order()[0])?
                .annotations()
                .is_empty()
        );
    }
    Ok(())
}

#[test]
fn origins_must_belong_to_the_input_and_unsupported_sparkline_sources_stay_opaque() -> Result<()> {
    for class in [Strict, Transitional] {
        let bytes = input(class, RULES, SPARK, false)?;
        let unrelated = open(&bytes)?;
        let foreign =
            workbook::table(unrelated.model(), unrelated.model().order()[0])?.annotations();
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let a = before.model().order()[0];
        for origin in [foreign.rules[0].origin, None] {
            let changed = doc.edit(doc.snapshot()?.version(), |tx| {
                let mut metadata = workbook::table(tx.model(), a)?.annotations().clone();
                metadata.rules[0].origin = origin;
                edit::set_annotations(tx, a, metadata)
            })?;
            assert_eq!(
                session.encode(&changed, SaveTarget::NewFile),
                Err(Error::Unrepresentable)
            );
            let restored = doc.undo(changed.version())?;
            assert_eq!(session.encode(&restored, SaveTarget::NewFile)?, bytes);
        }
        let unknown = SPARK.replace("Sheet1!$A2:C2", "Sheet1!Tax");
        let original = input(class, "", &unknown, false)?;
        let id = session.open_bytes(&original)?;
        let held = session.document(id)?.snapshot()?;
        assert!(
            held.model()
                .diagnostics()
                .any(|d| d.kind == DiagnosticKind::UnsupportedObject)
        );
        let owner = held.model().order()[0];
        assert!(
            session
                .document(id)?
                .edit(held.version(), |tx| {
                    edit::resize(tx, owner, Axis::Rows, 0, 1, Resize::Insert)
                })
                .is_err()
        );
        assert_eq!(session.encode(&held, SaveTarget::NewFile)?, original);
        let bad = SPARK.replace("Sheet1!$A2:C2", "Sheet1!A2:C4");
        assert!(matches!(
            open(&input(class, "", &bad, false)?),
            Err(Error::InvalidXml)
        ));
    }
    Ok(())
}

#[test]
fn reused_tab_titles_cannot_retarget_an_unchanged_rule() -> Result<()> {
    let rules = r#"<conditionalFormatting sqref="A1"><cfRule type="expression" priority="1"><formula>Sheet1!B2&gt;0</formula></cfRule></conditionalFormatting>"#;
    for class in [Strict, Transitional] {
        let bytes = input(class, rules, "", false)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let sheet = start.model().order()[0];
        let stale = doc.edit(start.version(), |tx| {
            let mut tab = tx.model().sheet(sheet).unwrap().clone();
            tab.name = "O'Brien".into();
            tx.set_sheet(sheet, tab)?;
            workbook::add_sheet(tx, "Sheet1")?;
            Ok(())
        })?;
        assert_eq!(
            session.encode(&stale, SaveTarget::NewFile),
            Err(Error::Unrepresentable)
        );
        let restored = doc.undo(stale.version())?;
        let changed = doc.edit(restored.version(), |tx| {
            workbook::rename_sheet(tx, sheet, "O'Brien")?;
            workbook::add_sheet(tx, "Sheet1")?;
            Ok(())
        })?;
        let reopened = open(&session.encode(&changed, SaveTarget::NewFile)?)?;
        let sheet = reopened.model().sheet_by_name("O'Brien").unwrap();
        assert_eq!(
            workbook::table(reopened.model(), sheet)?
                .annotations()
                .rules[0]
                .formulas,
            ["='O''Brien'!B2>0"]
        );
    }
    Ok(())
}

#[test]
fn cross_sheet_transfer_borrows_only_the_selected_reference_fragments() -> Result<()> {
    let path = "xl/worksheets/sheet2.xml";
    for class in [Strict, Transitional] {
        for copy in [true, false] {
            let src = input(class, RULES, &format!("{SPARK}{PRESERVE}"), true)?;
            let second =
                part(&src, path)?.replace("<worksheet ", r#"<worksheet xmlns:x14="urn:first" "#);
            let src = with_parts(&src, &[(path, second.as_bytes())])?;
            let mut session = Session::default();
            let id = session.open_bytes(&src)?;
            let doc = session.document(id)?;
            let before = doc.snapshot()?;
            let a = before.model().order()[0];
            let b = before.model().order()[1];
            let block = area(a, 1, 0, 3, 8);
            let target = at(b, 5, 0);
            let changed = doc.edit(before.version(), |tx| {
                if copy {
                    remap::copy_range(tx, block, target)
                } else {
                    remap::move_range(tx, block, target)
                }
            })?;
            let bytes = session.encode(&changed, SaveTarget::NewFile)?;
            let source = part(&bytes, PATH)?;
            let output = part(&bytes, path)?;
            assert!(source.contains(PRESERVE));
            assert!(!output.contains(PRESERVE));
            assert!(output.contains(r#"xmlns:x14="urn:first""#));
            assert!(output.contains(r#"stopIfTrue="1""#));
            assert!(output.contains(r#"<x14:colorSeries rgb="FF010203"/>"#));
            assert!(output.contains(r#"promptTitle="EOC""#));
            assert!(!output.contains(r#"type="list""#));
            let reopened = open(&bytes)?;
            let first = reopened.model().order()[0];
            let second = reopened.model().order()[1];
            let original = workbook::table(reopened.model(), first)?.annotations();
            assert_eq!(original.sparklines.len(), usize::from(copy));
            assert_eq!(original.rules.len(), if copy { 6 } else { 1 });
            let result = workbook::table(reopened.model(), second)?.annotations();
            assert_eq!(result.rules.len(), 5);
            assert_eq!(result.rules[0].range, area(second, 5, 2, 3, 1));
            assert_eq!(result.rules[0].formulas, ["=B6>0"]);
            assert_eq!(result.rules[1].formulas, ["=D6>0"]);
            assert_eq!(
                result.rules[2].formulas,
                [if copy { "=$A$1" } else { "='Sheet1'!$A$1" }]
            );
            assert_eq!(
                result.rules[4].formulas,
                ["=$A6", if copy { "=$A$4" } else { "=$A$8" }]
            );
            assert_eq!(result.sparklines[0].source, area(second, 5, 0, 1, 3));
            assert_eq!(result.sparklines[0].anchor, at(second, 5, 5));
        }
    }
    Ok(())
}

#[test]
fn a_foreign_rule_with_the_same_priority_cannot_displace_existing_conditional_formatting()
-> Result<()> {
    let path = "xl/worksheets/sheet2.xml";
    let source = input(Strict, RULES, "", true)?;
    let other = r#"<conditionalFormatting sqref="J1"><cfRule type="expression" priority="1"><formula>B2&gt;0</formula></cfRule></conditionalFormatting>"#;
    let xml = part(&source, path)?.replace("</worksheet>", &format!("{other}</worksheet>"));
    let bytes = with_parts(&source, &[(path, xml.as_bytes())])?;
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    let doc = session.document(id)?;
    let before = doc.snapshot()?;
    let a = before.model().order()[0];
    let b = before.model().order()[1];
    let changed = doc.edit(before.version(), |tx| {
        remap::copy_range(tx, area(a, 1, 2, 3, 3), at(b, 1, 2))
    })?;
    assert_eq!(
        session.encode(&changed, SaveTarget::NewFile),
        Err(Error::Unrepresentable)
    );
    let restored = doc.undo(changed.version())?;
    assert_eq!(session.encode(&restored, SaveTarget::NewFile)?, bytes);
    Ok(())
}
