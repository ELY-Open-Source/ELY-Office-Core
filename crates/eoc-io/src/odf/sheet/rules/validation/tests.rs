use super::*;
use crate::xml::{escape, parse};
use eoc_model::{
    ConditionalRule, ConditionalStyle, RuleOperator as Op, Snapshot, ValidationKind as Kind,
};

fn sample() -> Result<(Snapshot, CellRange)> {
    let snapshot = eoc_table::workbook::new_workbook()?.snapshot()?;
    let range = CellRange {
        table: snapshot.model().order()[0],
        first_row: 3,
        first_column: 3,
        row_count: 2,
        column_count: 3,
    };
    Ok((snapshot, range))
}

fn titles() -> Titles<'static> {
    Titles::new(["Sheet1"].into_iter())
}

#[test]
fn numeric_text_and_date_predicates_keep_operators_and_base() -> Result<()> {
    let (snapshot, range) = sample()?;
    let model = snapshot.model();
    for kind in [
        Kind::Whole,
        Kind::Decimal,
        Kind::Date,
        Kind::Time,
        Kind::TextLength,
    ] {
        for operator in [
            Op::Between,
            Op::NotBetween,
            Op::GreaterThanOrEqual,
            Op::LessThanOrEqual,
            Op::NotEqual,
            Op::Equal,
            Op::GreaterThan,
            Op::LessThan,
        ] {
            let values = ["=SUM(A1,$B$2)".to_owned(), "=100".to_owned()];
            let validation = ValidationRule {
                kind,
                operator,
                allow_blank: false,
                ..ValidationRule::default()
            };
            let rule =
                SheetRule::validation(range, validation, values[..operator.arguments()].to_vec());
            let xml = write(&rule, model, "1")?;
            let doc = parse(&xml)?;
            let item = doc.root_element();
            assert_eq!(
                item.attribute((TABLE, "base-cell-address")),
                Some("$'Sheet1'.$D$4")
            );
            assert_eq!(read(item, range, &titles())?, rule);
        }
    }
    Ok(())
}

#[test]
fn relative_references_use_the_original_base_for_validation_and_style_maps() -> Result<()> {
    let (_, range) = sample()?;
    let xml = format!(
        r#"<t:content-validation xmlns:t="{TABLE}" xmlns:q="{OF}" t:name="1" t:base-cell-address="Sheet1.B2" t:condition="q:cell-content-is-whole-number() and cell-content-is-between(SUM([.A1];[.$B2]),[.C$2])"/>"#
    );
    let rule = read(parse(&xml)?.root_element(), range, &titles())?;
    assert_eq!(rule.formulas, ["=SUM(C3,$B4)", "=E$2"]);
    let RuleSettings::Validation(settings) = &rule.settings else {
        panic!()
    };
    assert!(
        settings.allow_blank
            && settings.show_dropdown
            && !settings.show_input
            && !settings.show_error
    );
    for (raw, condition, expected) in [
        (
            "is-true-formula([.A$1]>[.$B2])",
            Condition::Expression,
            vec!["=C$1>$B4"],
        ),
        (
            "of:cell-content()!=[.$B2]",
            Condition::CellIs(Op::NotEqual),
            vec!["=$B4"],
        ),
        (
            "of:cell-content-is-not-between(1;SUM([.B2];[.C$3]))",
            Condition::CellIs(Op::NotBetween),
            vec!["=1", "=SUM(D4,E$3)"],
        ),
    ] {
        let style = |value: &str, base: &str| -> Result<String> {
            Ok(format!(
                r#"<s:map xmlns:s="{STYLE}" xmlns:of="{OF}" s:condition="{}" s:base-cell-address="{base}" s:apply-style-name="1"/>"#,
                escape(value)?
            ))
        };
        let input = style(raw, "$Sheet1.$B$2")?;
        let (parsed, values) = test(parse(&input)?.root_element(), range, &titles())?;
        assert_eq!(parsed, condition);
        assert_eq!(values, expected);
        let entry = SheetRule::conditional(
            range,
            ConditionalRule {
                priority: 1,
                stop_if_true: true,
                condition,
                style: ConditionalStyle::default(),
            },
            values,
        );
        let output = style(&expression(&entry)?, "Sheet1.D4")?;
        assert_eq!(
            test(parse(&output)?.root_element(), range, &titles())?,
            (parsed, entry.formulas)
        );
    }
    Ok(())
}

#[test]
fn literal_lists_preserve_quotes_semicolons_and_empty_entries_in_order() -> Result<()> {
    let (snapshot, range) = sample()?;
    let model = snapshot.model();
    let xml = format!(
        r#"<t:content-validation xmlns:t="{TABLE}" xmlns:x="{TEXT}" t:name="1" t:display-list="none" t:condition='cell-content-is-in-list("1;2";"3""4";"";"5")'><t:help-message t:title="EOC" t:display="1"><x:p>1<x:s x:c="2"/>2<x:tab/>3</x:p><x:p>4</x:p></t:help-message><t:error-message t:message-type="information"><x:p>5</x:p></t:error-message></t:content-validation>"#
    );
    let rule = read(parse(&xml)?.root_element(), range, &titles())?;
    assert_eq!(rule.formulas, [r#"="1;2,3""4,,5""#]);
    let RuleSettings::Validation(settings) = &rule.settings else {
        panic!()
    };
    assert_eq!(settings.severity, ValidationSeverity::Information);
    assert!(settings.show_input && !settings.show_error && !settings.show_dropdown);
    assert_eq!(
        settings.input,
        RulePrompt {
            title: "EOC".into(),
            text: "1  2\t3\n4".into()
        }
    );
    let out = write(&rule, model, "1")?;
    assert_eq!(read(parse(&out)?.root_element(), range, &titles())?, rule);
    for (kind, values) in [
        (Kind::Any, vec![]),
        (Kind::List, vec!["=$B$1:$B$4".into()]),
        (Kind::Custom, vec!["=D4>1".into()]),
    ] {
        let item = SheetRule::validation(
            range,
            ValidationRule {
                kind,
                ..ValidationRule::default()
            },
            values,
        );
        let output = write(&item, model, "2")?;
        assert_eq!(
            read(parse(&output)?.root_element(), range, &titles())?,
            item
        );
    }
    Ok(())
}

#[test]
fn undefined_bases_mixed_lists_macros_and_unrecognized_options_stay_opaque() -> Result<()> {
    let (_, range) = sample()?;
    for body in [
        r#"t:condition="x:is-true-formula(1)"/>"#,
        r#"t:condition="of:is-true-formula([.A1])"/>"#,
        r#"t:base-cell-address="Sheet1.XFD1" t:condition="of:is-true-formula([.A1])"/>"#,
        r#"t:condition='cell-content-is-in-list("1";2)'/>"#,
        r#"t:condition='cell-content-is-in-list("1,2")'/>"#,
        r#"t:display-list="sort-ascending"/>"#,
        r#"t:condition="cell-content-is-time() and cell-content-is-between(1,2,3)"/>"#,
        r#"t:condition="cell-content-text-length()==1"/>"#,
        r#"><t:error-macro/></t:content-validation>"#,
        r#"><t:error-message><x:p/></t:error-message></t:content-validation>"#,
    ] {
        let xml = format!(
            r#"<t:content-validation xmlns:t="{TABLE}" xmlns:of="{OF}" xmlns:x="urn:1" t:name="1" {body}"#
        );
        assert!(
            matches!(
                read(parse(&xml)?.root_element(), range, &titles()),
                Err(Error::Unrepresentable)
            ),
            "{body}"
        );
    }
    Ok(())
}
