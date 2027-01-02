use super::*;
use eoc::ClipNotes;
use eoc::model::{
    CalculatedValue, Condition, ConditionKind, ConditionalRule, ConditionalStyle, Format,
    RuleOperator, RulePrompt, RuleSettings, ScaleStop, ScaleValue, SheetRule, ValidationKind,
    ValidationRule, ValidationSeverity,
};
use eoc::model::{CellAddress, CellRange, CellValue, Clip, ClipContent, DiagnosticKind, RuleKind};
use eoc::table::organize::{Arriving, CopiedCells, PasteLimits, paste_cells};
use eoc::table::{
    edit::{self, Axis, Resize},
    eval::Context,
    remap, rules, workbook,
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
        let line = &workbook::table(before.model(), a)?.annotations().sparklines[0];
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
        let item = &workbook::table(reopened.model(), sheet)?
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
fn disabled_input_prompts_do_not_disable_dropdowns_or_change_their_native_flag_conventions()
-> Result<()> {
    let standard = r#"<dataValidations count="1" disablePrompts="1"><dataValidation type="list" showDropDown="1" showInputMessage="1" prompt="形式" sqref="B1"><formula1>$A$1:$A$2</formula1></dataValidation></dataValidations>"#;
    let extended = r#"<ext uri="{CCE6A557-97BC-4B89-ADB6-D9C93CAAB3DF}"><x14:dataValidations count="1"><x14:dataValidation type="list" showDropDown="1" showInputMessage="1" prompt="形势"><x14:formula1><xm:f>$A$1:$A$2</xm:f></x14:formula1><xm:sqref>C1</xm:sqref></x14:dataValidation></x14:dataValidations></ext>"#;
    for class in [Strict, Transitional] {
        let bytes = input(class, standard, &format!("{extended}{PRESERVE}"), false)?;
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let state = doc.snapshot()?;
        let sheet = state.model().order()[0];
        let values = doc.edit(state.version(), |tx| {
            edit::set_value(tx, at(sheet, 0, 0), CellValue::Number(1.))?;
            edit::set_value(tx, at(sheet, 1, 0), CellValue::Number(2.))
        })?;
        for col in [1, 2] {
            let result =
                rules::validate(&values, at(sheet, 0, col), &CellValue::Number(2.), &CONTEXT)
                    .unwrap();
            assert!(result.valid && result.input.is_none());
            assert_eq!(result.show_dropdown, col == 2);
            assert_eq!(
                result.items,
                [CalculatedValue::Number(1.), CalculatedValue::Number(2.)]
            );
        }
        let change = doc.edit(values.version(), |tx| {
            let mut rule = workbook::table(tx.model(), sheet)?.annotations().rules[1].clone();
            let RuleSettings::Validation(v) = &mut rule.settings else {
                unreachable!()
            };
            v.show_dropdown = false;
            rules::replace(tx, sheet, 1, rule)
        })?;
        let saved = session.encode(&change, SaveTarget::NewFile)?;
        let xml = part(&saved, PATH)?;
        assert!(xml.contains(standard) && xml.contains(PRESERVE));
        assert!(xml.contains(&extended.replace(r#"showDropDown="1""#, r#"showDropDown="0""#)));
        let reopened = open(&saved)?;
        let current = rules::validate(
            &reopened,
            at(reopened.model().order()[0], 0, 2),
            &CellValue::Number(1.),
            &CONTEXT,
        )
        .unwrap();
        assert!(current.valid && current.input.is_none() && !current.show_dropdown);
    }
    Ok(())
}

#[test]
fn existing_opaque_differentials_retain_their_indices_when_a_new_rule_needs_a_style() -> Result<()>
{
    for class in [Strict, Transitional] {
        let encoded = created(class)?;
        let (path, original) = styles(&encoded)?;
        let opaque = original.replace(r#"<bgColor rgb="FF010203"/>"#, r#"<bgColor theme="none"/>"#);
        assert_ne!(original, opaque);
        let bytes = with_parts(&encoded, &[(&path, opaque.as_bytes())])?;
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let before = doc.snapshot()?;
        let key = before.model().order()[0];
        let annotations = workbook::table(before.model(), key)?.annotations();
        assert_eq!(
            annotations.rules[0].settings,
            RuleSettings::Preserved {
                kind: ConditionKind::CellIs,
                priority: Some(1),
                shown: None,
            }
        );
        assert_eq!(
            annotations.rules[1].settings,
            RuleSettings::Preserved {
                kind: ConditionKind::Expression,
                priority: Some(2),
                shown: None,
            }
        );
        let edited = doc.edit(before.version(), |tx| {
            rules::insert(
                tx,
                SheetRule::conditional(
                    area(key, 0, 4, 1, 1),
                    ConditionalRule {
                        priority: 4,
                        condition: Condition::Expression,
                        style: style(),
                        stop_if_true: false,
                    },
                    vec!["=$B1>0".into()],
                ),
            )?;
            Ok(())
        })?;
        let out = session.encode(&edited, SaveTarget::NewFile)?;
        let worksheet = part(&out, PATH)?;
        assert_eq!(worksheet.matches(r#"dxfId="0""#).count(), 2);
        assert_eq!(worksheet.matches(r#"dxfId="1""#).count(), 1);
        let xml = part(&out, &path)?;
        assert!(
            xml.find(r#"<bgColor theme="none"/>"#).unwrap()
                < xml.find(r#"<bgColor rgb="FF010203"/>"#).unwrap()
        );
        let saved = open(&out)?;
        let owner = saved.model().order()[0];
        let result = rules::style(&saved, at(owner, 0, 4), &CONTEXT).unwrap();
        assert_eq!(result, style().shown(saved.model()));
        assert_eq!(
            workbook::table(saved.model(), owner)?.annotations().rules[0].settings,
            RuleSettings::Preserved {
                kind: ConditionKind::CellIs,
                priority: Some(1),
                shown: None,
            }
        );
    }
    Ok(())
}

#[test]
fn moving_one_rule_out_of_a_shared_range_keeps_the_other_rule_and_its_extensions() -> Result<()> {
    let stationary = r#"<cfRule type="cellIs" priority="7" operator="greaterThan"><formula>1</formula></cfRule>"#;
    let source = format!(
        r#"<conditionalFormatting xmlns:q="urn:first" sqref="C2:C4"><!--2--><cfRule type="expression" priority="4" stopIfTrue="1" q:mark="2"><formula><!--3-->B2&gt;0</formula></cfRule>{stationary}</conditionalFormatting>"#
    );
    for class in [Strict, Transitional] {
        let bytes = input(class, &source, PRESERVE, false)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let key = before.model().order()[0];
        let moved = doc.edit(before.version(), |tx| {
            rules::relocate(tx, key, 0, area(key, 4, 5, 3, 1))
        })?;
        let saved = session.encode(&moved, SaveTarget::NewFile)?;
        let xml = part(&saved, PATH)?;
        for value in [
            stationary,
            PRESERVE,
            "<!--2-->",
            "<!--3-->",
            r#"q:mark="2""#,
            r#"sqref="C2:C4""#,
            r#"sqref="F5:F7""#,
            r#"priority="4" stopIfTrue="1""#,
            "<formula><!--3-->E5&gt;0</formula>",
        ] {
            assert_eq!(xml.matches(value).count(), 1, "{value}");
        }
        assert_eq!(xml.matches("<conditionalFormatting ").count(), 2);
        let reopened = open(&saved)?;
        let owner = reopened.model().order()[0];
        let applied = &workbook::table(reopened.model(), owner)?
            .annotations()
            .rules;
        assert_eq!(applied.len(), 2);
        for rule in applied {
            let RuleSettings::Conditional(option) = &rule.settings else {
                unreachable!()
            };
            match option.priority {
                4 => {
                    assert!(option.stop_if_true);
                    assert_eq!(rule.range, area(owner, 4, 5, 3, 1));
                    assert_eq!(rule.formulas, ["=E5>0"]);
                }
                7 => {
                    assert_eq!(rule.range, area(owner, 1, 2, 3, 1));
                    assert_eq!(rule.formulas, ["=1"]);
                }
                _ => unreachable!(),
            }
        }
        let undo = doc.undo(moved.version())?;
        assert_eq!(session.encode(&undo, SaveTarget::NewFile)?, bytes);
    }
    Ok(())
}

#[test]
fn changing_one_area_requires_distinct_priority_and_must_not_duplicate_extension_identifiers()
-> Result<()> {
    for class in [Strict, Transitional] {
        for identifier in ["", r#" q:uid="2""#] {
            let source = format!(
                r#"<conditionalFormatting xmlns:q="urn:first" sqref="B2:B4 D2:D4"><cfRule type="expression" priority="6"{identifier}><formula>A2&gt;0</formula></cfRule></conditionalFormatting>"#
            );
            let bytes = input(class, &source, PRESERVE, false)?;
            let mut session = Session::default();
            let id = session.open_bytes(&bytes)?;
            let doc = session.document(id)?;
            let before = doc.snapshot()?;
            let key = before.model().order()[0];
            let mut second = workbook::table(before.model(), key)?.annotations().rules[1].clone();
            let RuleSettings::Conditional(options) = &mut second.settings else {
                unreachable!()
            };
            options.style = style();
            assert!(
                doc.edit(before.version(), |tx| rules::replace(
                    tx,
                    key,
                    1,
                    second.clone()
                ))
                .is_err()
            );
            assert_eq!(doc.snapshot()?.version(), before.version());
            let RuleSettings::Conditional(options) = &mut second.settings else {
                unreachable!()
            };
            options.priority = 8;
            let updated = doc.edit(before.version(), |tx| rules::replace(tx, key, 1, second))?;
            let saved = session.encode(&updated, SaveTarget::NewFile);
            if !identifier.is_empty() {
                assert_eq!(saved, Err(Error::Unrepresentable));
                let restored = doc.undo(updated.version())?;
                assert_eq!(session.encode(&restored, SaveTarget::NewFile)?, bytes);
                continue;
            }
            let bytes = saved?;
            let xml = part(&bytes, PATH)?;
            for value in [
                PRESERVE,
                r#"sqref="B2:B4""#,
                r#"sqref="D2:D4""#,
                r#"priority="6""#,
                r#"priority="8""#,
                "<formula>A2&gt;0</formula>",
                "<formula>C2&gt;0</formula>",
            ] {
                assert_eq!(xml.matches(value).count(), 1, "{value}");
            }
            let reopened = open(&bytes)?;
            let owner = reopened.model().order()[0];
            let rules = &workbook::table(reopened.model(), owner)?
                .annotations()
                .rules;
            assert_eq!(rules.len(), 2);
            for (i, priority) in [(0, 6), (1, 8)] {
                let RuleSettings::Conditional(options) = &rules[i].settings else {
                    unreachable!()
                };
                assert_eq!(options.priority, priority);
                assert_eq!(
                    options.style,
                    if i == 0 {
                        ConditionalStyle::default()
                    } else {
                        style()
                    }
                );
            }
        }
    }
    Ok(())
}

#[test]
fn copies_of_new_conditional_rules_have_places_and_thresholds_of_their_own() -> Result<()> {
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let file = session.create(Xlsx(class))?;
        let doc = session.document(file)?;
        let empty = doc.snapshot()?;
        let sheet = empty.model().order()[0];
        let current = doc.edit(empty.version(), |tx| {
            for (row, number) in [(0, 0.), (1, 5.), (2, 10.)] {
                edit::set_value(tx, at(sheet, row, 2), CellValue::Number(number))?;
            }
            let region = area(sheet, 0, 2, 3, 1);
            rules::insert(
                tx,
                SheetRule::conditional(
                    region,
                    ConditionalRule {
                        priority: 1,
                        stop_if_true: false,
                        condition: Condition::Expression,
                        style: ConditionalStyle {
                            font: Format {
                                italic: Some(true),
                                ..Default::default()
                            },
                            ..Default::default()
                        },
                    },
                    vec!["=B1>0".into()],
                ),
            )?;
            rules::insert(
                tx,
                SheetRule::conditional(
                    region,
                    ConditionalRule {
                        priority: 2,
                        stop_if_true: false,
                        condition: Condition::ColorScale(vec![
                            ScaleStop {
                                value: ScaleValue::Minimum,
                                color: [0, 0, 0].into(),
                            },
                            ScaleStop {
                                value: ScaleValue::Maximum,
                                color: [100, 0, 0].into(),
                            },
                        ]),
                        style: ConditionalStyle::default(),
                    },
                    vec![],
                ),
            )?;
            remap::copy_range(tx, area(sheet, 1, 2, 2, 1), at(sheet, 3, 5))?;
            edit::set_value(tx, at(sheet, 3, 4), CellValue::Number(1.))?;
            edit::set_value(tx, at(sheet, 3, 5), CellValue::Number(20.))
        })?;
        let encoded = session.encode(&current, SaveTarget::NewFile)?;
        let xml = part(&encoded, PATH)?;
        for cells in [r#"sqref="C1:C3""#, r#"sqref="F4:F5""#] {
            assert_eq!(xml.matches(cells).count(), 2);
        }
        assert_eq!(xml.matches("<cfRule ").count(), 4);
        let after = open(&encoded)?;
        for snapshot in [&current, &after] {
            let key = snapshot.model().order()[0];
            let source = rules::style(snapshot, at(key, 1, 2), &CONTEXT).unwrap();
            assert_eq!(source.fill_rgb(), Some([50, 0, 0]));
            assert_eq!(source.font.italic, None);
            let target = rules::style(snapshot, at(key, 3, 5), &CONTEXT).unwrap();
            assert_eq!(target.fill_rgb(), Some([100, 0, 0]));
            assert_eq!(target.font.italic, Some(true));
            assert_eq!(
                placed(snapshot, 0)?,
                [
                    (1, "3,5 2x1", "=E4>0"),
                    (2, "3,5 2x1", ""),
                    (3, "0,2 3x1", "=B1>0"),
                    (4, "0,2 3x1", ""),
                ]
                .map(|(place, cells, formula)| (
                    place,
                    cells.to_owned(),
                    formula.to_owned()
                ))
            );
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
        assert!(xml.contains("<xm:sqref>C2:C4</xm:sqref>"));
        assert!(xml.contains("<xm:sqref>D2:D4 D7:D9</xm:sqref>"));
        let read = open(&output)?;
        assert_eq!(
            placed(&read, 0)?,
            [
                (1, "6,2 3x1".to_owned(), "=$A7>0".to_owned()),
                (2, "1,2 3x1".to_owned(), "=$A2>0".to_owned()),
            ]
        );
        let rules = &workbook::table(read.model(), read.model().order()[0])?
            .annotations()
            .rules;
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

/// The extension list of a sheet holds one half of each bar, far from the other half.
#[test]
fn data_bars_and_icons_on_the_same_cells_follow_rows_columns_and_moves() -> Result<()> {
    let id = |n: u32| format!("{{0A0B0C0D-0000-4000-8000-00000000000{n}}}");
    let bar = |n: u32, rgb: &str| {
        format!(
            r#"<cfRule type="dataBar" priority="{n}"><dataBar><cfvo type="min"/><cfvo type="max"/><color rgb="FF{rgb}"/></dataBar><extLst><ext xmlns:x14="{X14}" uri="{{B025F937-C7B1-47D3-B67F-A62EFF666E3E}}"><x14:id>{}</x14:id></ext></extLst></cfRule>"#,
            id(n)
        )
    };
    let more = |n: u32, rgb: &str| {
        format!(
            r#"<x14:conditionalFormatting><x14:cfRule type="dataBar" id="{}"><x14:dataBar minLength="0" maxLength="100"><x14:cfvo type="autoMin"/><x14:cfvo type="autoMax"/><x14:negativeFillColor rgb="FF{rgb}"/><x14:axisColor rgb="FF000000"/></x14:dataBar></x14:cfRule><xm:sqref>B2:B6</xm:sqref></x14:conditionalFormatting>"#,
            id(n)
        )
    };
    let icons = r#"<cfRule type="iconSet" priority="2"><iconSet iconSet="3Arrows"><cfvo type="percent" val="0"/><cfvo type="percent" val="33"/><cfvo type="percent" val="67"/></iconSet></cfRule>"#;
    let rules = format!(
        r#"<conditionalFormatting sqref="B2:B6">{}{icons}{}</conditionalFormatting>"#,
        bar(3, "638EC6"),
        bar(1, "00B050")
    );
    let extensions = format!(
        r#"<ext uri="{{78C0D931-6437-407d-A8EE-F0AAD7539E65}}"><x14:conditionalFormattings>{}{}</x14:conditionalFormattings></ext>"#,
        more(1, "C00000"),
        more(3, "FF0000")
    );
    type Change =
        fn(&mut eoc::model::Transaction<'_>, ObjectId) -> std::result::Result<(), ModelError>;
    let changes: [(Change, &str); 5] = [
        (
            |tx, sheet| edit::resize(tx, sheet, Axis::Rows, 0, 2, Resize::Insert),
            "B4:B8",
        ),
        (
            |tx, sheet| edit::resize(tx, sheet, Axis::Rows, 2, 1, Resize::Insert),
            "B2:B7",
        ),
        (
            |tx, sheet| edit::resize(tx, sheet, Axis::Rows, 2, 1, Resize::Delete),
            "B2:B5",
        ),
        (
            |tx, sheet| edit::resize(tx, sheet, Axis::Columns, 0, 1, Resize::Insert),
            "C2:C6",
        ),
        (
            |tx, sheet| remap::move_range(tx, area(sheet, 1, 1, 5, 1), at(sheet, 9, 4)).map(drop),
            "E10:E14",
        ),
    ];
    for class in [Strict, Transitional] {
        let bytes = input(class, &rules, &extensions, false)?;
        // By priority, each with the color of its negative bars, which only the extension says.
        let bars = |state: &Snapshot| -> Result<Vec<(u32, String)>> {
            let table = workbook::table(state.model(), state.model().order()[0])?;
            let rules = table.annotations().rules.iter();
            let rules = rules.filter(|rule| !rule.settings.is_extension());
            let mut all: Vec<_> = rules
                .map(|rule| {
                    (
                        rule.settings.priority().unwrap(),
                        format!("{:?}", rule.settings),
                    )
                })
                .collect();
            all.sort();
            Ok(all)
        };
        for (change, range) in changes {
            let mut session = Session::default();
            let id = session.open_bytes(&bytes)?;
            let doc = session.document(id)?;
            let before = doc.snapshot()?;
            let sheet = before.model().order()[0];
            let known = bars(&before)?;
            assert_eq!(known.len(), 3);
            assert!(
                known[0].1.contains("negative: Some(Rgb([192, 0, 0]))"),
                "{known:?}"
            );
            let next = doc.edit(before.version(), |tx| change(tx, sheet))?;
            let saved = session.encode(&next, SaveTarget::NewFile)?;
            let xml = part(&saved, PATH)?;
            assert_eq!(
                xml.matches(&format!(r#"sqref="{range}""#)).count(),
                1,
                "{xml}"
            );
            assert_eq!(
                xml.matches(&format!("<xm:sqref>{range}<")).count(),
                2,
                "{xml}"
            );
            assert_eq!(bars(&open(&saved)?)?, known);
        }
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
            assert_eq!(result.rules[2].formulas, ["=$A$1"]);
            assert_eq!(result.rules[4].formulas, ["=$A6", "=$A$4"]);
            assert_eq!(result.sparklines[0].source, area(second, 5, 0, 1, 3));
            assert_eq!(result.sparklines[0].anchor, at(second, 5, 5));
        }
    }
    Ok(())
}

#[test]
fn rules_copied_to_a_sheet_come_before_its_own_as_in_excel() -> Result<()> {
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
    let found = placed(&open(&session.encode(&changed, SaveTarget::NewFile)?)?, 1)?;
    assert_eq!(
        found,
        [
            (1, "1,2 3x1".into(), "=B2>0".into()),
            (1, "1,4 3x1".into(), "=D2>0".into()),
            (2, "1,2 3x1".into(), "=$A$1".into()),
            (2, "1,4 3x1".into(), "=$A$1".into()),
            (3, "0,9 1x1".into(), "=B2>0".into()),
        ]
    );
    let restored = doc.undo(changed.version())?;
    assert_eq!(session.encode(&restored, SaveTarget::NewFile)?, bytes);
    Ok(())
}

/// The conditional formats of a sheet: their place, their cells and their first formula.
fn placed(state: &Snapshot, sheet: usize) -> Result<Vec<(u32, String, String)>> {
    let table = workbook::table(state.model(), state.model().order()[sheet])?;
    let rules = table.annotations().rules.iter();
    let rules = rules.filter(|rule| rule.kind == RuleKind::ConditionalFormat);
    let mut found: Vec<_> = rules
        .map(|rule| {
            let at = rule.range;
            (
                rule.settings.priority().unwrap(),
                format!(
                    "{},{} {}x{}",
                    at.first_row, at.first_column, at.row_count, at.column_count
                ),
                rule.formulas.first().cloned().unwrap_or_default(),
            )
        })
        .collect();
    found.sort();
    Ok(found)
}

#[test]
fn copied_and_filled_rules_reopen_beside_one_that_is_only_preserved() -> Result<()> {
    let source = r#"<conditionalFormatting sqref="B2:B6"><cfRule type="novel" priority="1" rank="2"/><cfRule type="expression" priority="2"><formula>B2&gt;$B$1</formula></cfRule></conditionalFormatting><conditionalFormatting sqref="D2:D6"><cfRule type="cellIs" priority="5" operator="equal"><formula>1</formula></cfRule></conditionalFormatting>"#;
    let wanted = |rows: &[(u32, &str, &str)]| -> Vec<(u32, String, String)> {
        let rows = rows.iter();
        rows.map(|&(place, cells, formula)| (place, cells.into(), formula.into()))
            .collect()
    };
    for class in [Strict, Transitional] {
        let bytes = input(class, source, PRESERVE, true)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let [a, b] = *before.model().order() else {
            unreachable!()
        };
        let changed = doc.edit(before.version(), |tx| {
            remap::copy_range(tx, area(a, 1, 1, 3, 1), at(a, 1, 5))?;
            edit::fill(tx, area(a, 5, 3, 1, 1), area(a, 5, 3, 4, 1), 4)
        })?;
        let first = wanted(&[
            (1, "1,5 3x1", "=F2>$B$1"),
            (2, "1,1 5x1", ""),
            (2, "1,5 3x1", ""),
            (3, "1,1 5x1", "=B2>$B$1"),
            (5, "1,3 8x1", "=1"),
        ]);
        let saved = session.encode(&changed, SaveTarget::NewFile)?;
        let xml = part(&saved, PATH)?;
        assert_eq!(xml.matches(r#"rank="2""#).count(), 1);
        assert!(xml.contains(PRESERVE));
        assert_eq!(placed(&open(&saved)?, 0)?, first);

        // All of it on another sheet, and more of it a second time.
        let both = doc.edit(changed.version(), |tx| {
            remap::copy_range(tx, area(a, 0, 0, 9, 8), at(b, 0, 0))?;
            remap::copy_range(tx, area(a, 1, 1, 2, 1), at(b, 20, 1))
        })?;
        let saved = open(&session.encode(&both, SaveTarget::NewFile)?)?;
        assert_eq!(placed(&saved, 0)?, first);
        assert_eq!(
            placed(&saved, 1)?,
            wanted(&[
                (1, "20,1 2x1", "=B21>$B$1"),
                (2, "1,5 3x1", "=F2>$B$1"),
                (3, "1,1 5x1", ""),
                (3, "1,5 3x1", ""),
                (3, "20,1 2x1", ""),
                (4, "1,1 5x1", "=B2>$B$1"),
                (5, "1,3 8x1", "=1"),
            ])
        );
        let moved = doc.edit(both.version(), |tx| {
            remap::move_range(tx, area(a, 1, 1, 5, 1), at(a, 1, 8))
        })?;
        let saved = open(&session.encode(&moved, SaveTarget::NewFile)?)?;
        assert_eq!(
            placed(&saved, 0)?,
            wanted(&[
                (1, "1,5 3x1", "=F2>$B$1"),
                (2, "1,5 3x1", ""),
                (2, "1,8 5x1", ""),
                (3, "1,8 5x1", "=I2>$B$1"),
                (5, "1,3 8x1", "=1"),
            ])
        );

        // A rule that is only preserved cannot leave its workbook, and the clip says so.
        let range = area(a, 0, 0, 9, 8);
        let clip = Clip::new(changed.clone(), ClipContent::Cells(range))?;
        let data = session.pack_clip(&clip, ClipNotes::default())?;
        let held = Session::unpack_clip(&data)?;
        assert_eq!(held.notes.lost_rules, 1);
        for (clip, left_out) in [(&clip, 1), (&held.clip, 0)] {
            let other = workbook::new_workbook()?;
            let start = other.snapshot()?;
            let sheet = start.model().order()[0];
            let ClipContent::Cells(range) = *clip.content() else {
                unreachable!()
            };
            let copied = CopiedCells {
                source: clip.source(),
                range,
                address: None,
                above: Arriving::default(),
            };
            let limits = PasteLimits {
                cells: 1000,
                excel: false,
            };
            let place = area(sheet, 2, 0, 1, 1);
            let pasted = paste_cells(&other, start.version(), copied, place, limits)?;
            assert_eq!(pasted.left_out, left_out);
            assert_eq!(
                placed(&pasted.snapshot, 0)?,
                wanted(&[
                    (1, "3,5 3x1", "=F4>$B$1"),
                    (2, "3,1 5x1", "=B4>$B$1"),
                    (3, "3,3 8x1", "=1"),
                ])
            );
        }
    }
    Ok(())
}

const CONTEXT: Context = Context {
    now: 45888.75,
    seed: 7,
    cell_limit: 64,
};

fn styles(bytes: &[u8]) -> Result<(String, String)> {
    let mut zip = ZipArchive::new(Cursor::new(bytes))?;
    for index in 0..zip.len() {
        let mut item = zip.by_index(index)?;
        if item.name()?.starts_with("xl/") && item.name()?.ends_with(".xml") {
            let mut xml = String::new();
            item.read_to_string(&mut xml)?;
            if xml.contains("<styleSheet ") {
                return Ok((item.name()?.into_owned(), xml));
            }
        }
    }
    panic!()
}

fn style() -> ConditionalStyle {
    ConditionalStyle {
        fill: Some([1, 2, 3].into()),
        font: Format {
            bold: Some(true),
            italic: Some(false),
            color_rgb: Some([0xaa, 0xbb, 0xcc]),
            ..Default::default()
        },
        ..ConditionalStyle::default()
    }
}

fn validation_rule() -> ValidationRule {
    ValidationRule {
        kind: ValidationKind::List,
        input: RulePrompt {
            title: "形式".into(),
            text: "EOC\n1 & 2\t_x0031_".into(),
        },
        error: RulePrompt {
            title: "形势".into(),
            text: r#"<1>"2""#.into(),
        },
        severity: ValidationSeverity::Warning,
        ..Default::default()
    }
}

fn created(class: Conformance) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let file = session.create(Xlsx(class))?;
    let doc = session.document(file)?;
    let blank = doc.snapshot()?;
    let sheet = blank.model().order()[0];
    let current = doc.edit(blank.version(), |tx| {
        let cells = |column| area(sheet, 0, column, 3, 1);
        rules::insert(
            tx,
            SheetRule::validation(
                cells(0),
                validation_rule(),
                vec![r#"="形式,形势,2""#.into()],
            ),
        )?;
        for (index, condition, formula) in [
            (1, Condition::CellIs(RuleOperator::GreaterThan), "=0"),
            (2, Condition::Expression, "=$B1>0"),
        ] {
            let settings = ConditionalRule {
                priority: index,
                stop_if_true: true,
                style: style(),
                condition,
            };
            rules::insert(
                tx,
                SheetRule::conditional(cells(index), settings, vec![formula.into()]),
            )?;
        }
        let stops = vec![
            ScaleStop {
                value: ScaleValue::Minimum,
                color: [0, 0, 0].into(),
            },
            ScaleStop {
                value: ScaleValue::Formula,
                color: [100, 0, 0].into(),
            },
            ScaleStop {
                value: ScaleValue::Maximum,
                color: [100, 100, 100].into(),
            },
        ];
        rules::insert(
            tx,
            SheetRule::conditional(
                cells(3),
                ConditionalRule {
                    priority: 3,
                    stop_if_true: false,
                    condition: Condition::ColorScale(stops),
                    style: ConditionalStyle::default(),
                },
                vec!["=$B$1*2".into()],
            ),
        )?;
        for (row, number) in [(0, 0.), (1, 3.), (2, 10.)] {
            edit::set_value(tx, at(sheet, row, 3), CellValue::Number(number))?;
        }
        edit::set_value(tx, at(sheet, 0, 1), CellValue::Number(3.))?;
        edit::set_number_format(tx, at(sheet, 0, 1), Some("0.000".into()))
    })?;
    session.encode(&current, SaveTarget::NewFile)
}

#[test]
fn new_validation_and_conditional_formats_reopen_with_reused_differentials_and_live_scale()
-> Result<()> {
    for class in [Strict, Transitional] {
        let bytes = created(class)?;
        let sheet = part(&bytes, PATH)?;
        assert_eq!(sheet.matches(r#"dxfId="0""#).count(), 2);
        assert!(sheet.contains(r#"showDropDown="0""#));
        assert!(sheet.contains(r#"errorStyle="warning""#));
        assert!(sheet.contains(r#"<cfvo type="formula" val="$B$1*2"/>"#));
        assert!(
            sheet.find("<conditionalFormatting").unwrap() < sheet.find("<dataValidations").unwrap()
        );
        let (style_path, original) = styles(&bytes)?;
        assert!(original.contains(r#"count="1"><dxf "#));
        assert!(original.contains(r#"<bgColor rgb="FF010203"/>"#));
        assert!(original.contains(r#"<color rgb="FFAABBCC"/>"#));
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let key = before.model().order()[0];
        let table = workbook::table(before.model(), key)?;
        let raw = &table.annotations().rules;
        assert_eq!(raw.len(), 4);
        assert_eq!(raw[3].settings, RuleSettings::Validation(validation_rule()));
        assert_eq!(table.number_format(0, 1), Some("0.000"));
        let check =
            rules::validate(&before, at(key, 1, 0), &CellValue::Number(3.), &CONTEXT).unwrap();
        assert!(check.show_dropdown && !check.valid);
        assert_eq!(
            check.items,
            [
                CalculatedValue::Text("形式".into()),
                CalculatedValue::Text("形势".into()),
                CalculatedValue::Text("2".into())
            ]
        );
        assert_eq!(check.input, Some(validation_rule().input));
        assert_eq!(check.error, Some(validation_rule().error));
        assert_eq!(check.severity, Some(ValidationSeverity::Warning));
        for column in [1, 2] {
            assert_eq!(
                rules::style(&before, at(key, 0, column), &CONTEXT).unwrap(),
                style().shown(before.model())
            );
        }
        assert_eq!(
            rules::style(&before, at(key, 1, 3), &CONTEXT)
                .unwrap()
                .fill_rgb(),
            Some([50, 0, 0])
        );
        assert_eq!(session.encode(&before, SaveTarget::NewFile)?, bytes);
        let edit = doc.edit(before.version(), |tx| {
            let mut rule = raw[0].clone();
            let RuleSettings::Conditional(settings) = &mut rule.settings else {
                unreachable!()
            };
            settings.style.fill = Some([4, 5, 6].into());
            settings.condition = Condition::CellIs(RuleOperator::Between);
            rule.formulas = vec!["=1".into(), "=10".into()];
            rules::replace(tx, key, 0, rule)?;
            let mut scale = raw[2].clone();
            let RuleSettings::Conditional(settings) = &mut scale.settings else {
                unreachable!()
            };
            let Condition::ColorScale(points) = &mut settings.condition else {
                unreachable!()
            };
            points[1].value = ScaleValue::Percentile(50);
            scale.formulas.clear();
            rules::replace(tx, key, 2, scale)?;
            rules::remove(tx, key, 3)
        })?;
        let changed = session.encode(&edit, SaveTarget::NewFile)?;
        let xml = part(&changed, PATH)?;
        assert!(xml.contains(r#"dxfId="1""#));
        assert!(xml.contains(r#"dxfId="0""#));
        assert!(xml.contains(r#"<cfvo type="percentile" val="50"/>"#));
        assert!(!xml.contains("dataValidation"));
        let actual = part(&changed, &style_path)?;
        assert!(actual.contains(r#"count="2"><dxf "#));
        assert!(actual.contains(r#"<bgColor rgb="FF040506"/>"#));
        let reopened = open(&changed)?;
        let owner = reopened.model().order()[0];
        assert_eq!(
            rules::style(&reopened, at(owner, 0, 1), &CONTEXT)
                .unwrap()
                .fill_rgb(),
            Some([4, 5, 6])
        );
        assert_eq!(
            rules::style(&reopened, at(owner, 0, 2), &CONTEXT).unwrap(),
            style().shown(reopened.model())
        );
        assert_eq!(
            rules::style(&reopened, at(owner, 1, 3), &CONTEXT)
                .unwrap()
                .fill_rgb(),
            Some([100, 0, 0])
        );
        assert_eq!(
            workbook::table(reopened.model(), owner)?.number_format(0, 1),
            Some("0.000")
        );
        let restored = doc.undo(edit.version())?;
        assert_eq!(session.encode(&restored, SaveTarget::NewFile)?, bytes);
        let repeated = doc.redo(restored.version())?;
        assert_eq!(
            part(&session.encode(&repeated, SaveTarget::NewFile)?, PATH)?,
            xml
        );
    }
    Ok(())
}

#[test]
fn source_messages_relocate_without_rebuilding_sibling_rules_or_unknown_attributes() -> Result<()> {
    let source = r#"<dataValidations count="1" disablePrompts="0"><!--1--><dataValidation type="list" showDropDown="1" imeMode="on" promptTitle="EOC" prompt="1&#10;2" showInputMessage="1" sqref="B2:B4"><formula1>$A2:$A4</formula1></dataValidation></dataValidations>"#;
    let other = r#"<conditionalFormatting sqref="D1"><cfRule type="novel" priority="1" rank="2"/></conditionalFormatting>"#;
    for class in [Strict, Transitional] {
        let bytes = input(class, &format!("{other}{source}"), PRESERVE, false)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let owner = before.model().order()[0];
        let rows = &workbook::table(before.model(), owner)?.annotations().rules;
        assert_eq!(
            rows[0].settings,
            RuleSettings::Preserved {
                kind: ConditionKind::Unknown,
                priority: Some(1),
                shown: None,
            }
        );
        assert_eq!(
            rules::style(&before, at(owner, 0, 3), &CONTEXT),
            Err(rules::RuleError::Unsupported)
        );
        assert!(
            doc.edit(before.version(), |tx| rules::remove(tx, owner, 0))
                .is_err()
        );
        let RuleSettings::Validation(options) = &rows[1].settings else {
            unreachable!()
        };
        assert!(!options.show_dropdown && options.show_input);
        assert_eq!(options.input.text, "1\n2");
        let updated = doc.edit(before.version(), |tx| {
            let mut rule = rows[1].clone();
            rule.settings = RuleSettings::Validation(validation_rule());
            rules::replace(tx, owner, 1, rule)?;
            rules::relocate(tx, owner, 1, area(owner, 2, 2, 3, 1))?;
            rules::insert(
                tx,
                SheetRule::validation(
                    area(owner, 0, 4, 1, 1),
                    ValidationRule {
                        kind: ValidationKind::Custom,
                        ..Default::default()
                    },
                    vec!["=E1>0".into()],
                ),
            )?;
            Ok(())
        })?;
        let out = session.encode(&updated, SaveTarget::NewFile)?;
        let xml = part(&out, PATH)?;
        for text in [
            other,
            PRESERVE,
            r#"imeMode="on""#,
            r#"sqref="C3:C5""#,
            r#"<dataValidations count="2" disablePrompts="0"><!--1-->"#,
            "<formula1>$A3:$A5</formula1>",
        ] {
            assert!(xml.contains(text), "{text}");
        }
        let saved = open(&out)?;
        let table = saved.model().order()[0];
        let current = &workbook::table(saved.model(), table)?.annotations().rules;
        assert_eq!(
            current[1].settings,
            RuleSettings::Validation(validation_rule())
        );
        assert_eq!(current[1].range, area(table, 2, 2, 3, 1));
        assert_eq!(current[2].formulas, ["=E1>0"]);
    }
    Ok(())
}

#[test]
fn unsupported_style_edits_and_arity_changes_around_unowned_xml_are_rejected() -> Result<()> {
    let original = r#"<conditionalFormatting sqref="B1:B3"><cfRule type="cellIs" priority="1" operator="greaterThan"><!--1--><formula>0</formula></cfRule></conditionalFormatting>"#;
    for class in [Strict, Transitional] {
        let bytes = input(class, original, PRESERVE, false)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let sheet = start.model().order()[0];
        for arity in [true, false] {
            let old = doc.snapshot()?;
            let state = doc.edit(old.version(), |tx| {
                let mut rule = workbook::table(tx.model(), sheet)?.annotations().rules[0].clone();
                let RuleSettings::Conditional(cf) = &mut rule.settings else {
                    unreachable!()
                };
                if arity {
                    cf.condition = Condition::CellIs(RuleOperator::Between);
                    rule.formulas.push("=1".into());
                } else {
                    cf.style.font.language = Some("en-US".into());
                }
                rules::replace(tx, sheet, 0, rule)
            })?;
            assert_eq!(
                session.encode(&state, SaveTarget::NewFile),
                Err(Error::Unrepresentable)
            );
            let undo = doc.undo(state.version())?;
            assert_eq!(session.encode(&undo, SaveTarget::NewFile)?, bytes);
        }
    }
    Ok(())
}
