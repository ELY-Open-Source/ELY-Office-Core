use super::*;
use eoc::model::{
    CalculatedValue, CellAddress, CellRange, CellValue, Condition, ConditionalRule,
    ConditionalStyle, Format, RuleLook, RuleOperator, RulePrompt, RuleSettings, SheetRule,
    ValidationKind, ValidationRule, ValidationSeverity,
};
use eoc::table::{edit, eval::Context, rules, workbook};

const FILE: &str = "content.xml";
const MIME: &str = "application/vnd.oasis.opendocument.spreadsheet";
const INDEX: &str = "META-INF/manifest.xml";
const TABLE_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
const STYLE: &str = "urn:oasis:names:tc:opendocument:xmlns:style:1.0";
const FO: &str = "urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0";
const OF: &str = "urn:oasis:names:tc:opendocument:xmlns:of:1.2";
const CONTEXT: Context = Context {
    now: 45888.75,
    seed: 7,
    cell_limit: 64,
};

fn ods() -> impl Iterator<Item = FileFormat> {
    formats().filter(|format| matches!(format, Ods(_)))
}

fn template(bytes: &[u8]) -> Result<Vec<u8>> {
    let mime = format!("{MIME}-template");
    let manifest = part(bytes, INDEX)?.replace(MIME, &mime);
    with_parts(
        bytes,
        &[("mimetype", mime.as_bytes()), (INDEX, manifest.as_bytes())],
    )
}

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn list() -> ValidationRule {
    ValidationRule {
        kind: ValidationKind::List,
        allow_blank: false,
        severity: ValidationSeverity::Warning,
        input: RulePrompt {
            title: "形式".into(),
            text: "EOC\n1 & 2\t3".into(),
        },
        error: RulePrompt {
            title: "形势".into(),
            text: r#"<1>"2""#.into(),
        },
        ..ValidationRule::default()
    }
}

fn style(fill: [u8; 3]) -> ConditionalStyle {
    ConditionalStyle {
        fill: Some(fill.into()),
        font: Format {
            color_rgb: Some([0xaa, 0xbb, 0xcc]),
            bold: Some(true),
            italic: Some(true),
            ..Format::default()
        },
        ..ConditionalStyle::default()
    }
}

fn sample(format: FileFormat) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(format)?;
    let doc = session.document(id)?;
    let snapshot = doc.snapshot()?;
    let sheet = snapshot.model().order()[0];
    let state = doc.edit(snapshot.version(), |tx| {
        let cells = |column, width| CellRange {
            table: sheet,
            first_row: 1,
            first_column: column,
            row_count: 3,
            column_count: width,
        };
        for (row, value) in [(1, 2.), (2, 6.), (3, 10.)] {
            edit::set_value(tx, at(sheet, row, 0), CellValue::Number(value))?;
        }
        rules::insert(
            tx,
            SheetRule::validation(cells(1, 2), list(), vec![r#"="形式,形势,2""#.into()]),
        )?;
        rules::insert(
            tx,
            SheetRule::validation(
                cells(3, 1),
                ValidationRule {
                    kind: ValidationKind::Custom,
                    allow_blank: false,
                    ..ValidationRule::default()
                },
                vec!["=D2>$A2".into()],
            ),
        )?;
        rules::insert(
            tx,
            SheetRule::conditional(
                cells(4, 1),
                ConditionalRule {
                    priority: 1,
                    condition: Condition::Expression,
                    stop_if_true: true,
                    style: style([1, 2, 3]),
                },
                vec!["=$A2>=6".into()],
            ),
        )?;
        Ok(())
    })?;
    verify(&state, false)?;
    session.encode(&state, SaveTarget::NewFile)
}

fn verify(snapshot: &Snapshot, changed: bool) -> Result<()> {
    let sheet = snapshot.model().order()[0];
    let expected = if changed { "3" } else { "2" };
    for row in 1..4 {
        for col in [1, 2] {
            let result = rules::validate(
                snapshot,
                at(sheet, row, col),
                &CellValue::Number(7.),
                &CONTEXT,
            )
            .unwrap();
            assert!(result.show_dropdown && !result.valid);
            assert_eq!(result.input, Some(list().input));
            assert_eq!(result.error, Some(list().error));
            assert_eq!(result.severity, Some(ValidationSeverity::Warning));
            assert_eq!(
                result.items,
                [
                    CalculatedValue::Text("形式".into()),
                    CalculatedValue::Text("形势".into()),
                    CalculatedValue::Text(expected.into())
                ]
            );
        }
        let result = rules::validate(
            snapshot,
            at(sheet, row, 3),
            &CellValue::Number(6.),
            &CONTEXT,
        )
        .unwrap();
        assert_eq!(result.valid, row == 1);
        let expected = if row == 3 || row == 2 && !changed {
            style(if changed { [4, 5, 6] } else { [1, 2, 3] })
        } else {
            ConditionalStyle::default()
        };
        assert_eq!(
            rules::style(snapshot, at(sheet, row, 4), &CONTEXT).unwrap(),
            expected.shown(snapshot.model())
        );
    }
    for (row, column) in [(0, 1), (4, 2), (3, 0)] {
        assert!(
            rules::validate(
                snapshot,
                at(sheet, row, column),
                &CellValue::Number(7.),
                &CONTEXT
            )
            .unwrap()
            .rule
            .is_none()
        );
    }
    Ok(())
}

fn inspect(bytes: &[u8]) -> Result<()> {
    let raw = part(bytes, FILE)?;
    let xml = roxmltree::Document::parse(&raw).unwrap();
    let definitions = xml
        .descendants()
        .filter(|n| n.has_tag_name((TABLE_NS, "content-validation")))
        .collect::<Vec<_>>();
    assert!(definitions.iter().any(|n| {
        n.attribute((TABLE_NS, "condition"))
            .is_some_and(|s| s.contains(r#"cell-content-is-in-list("形式";"形势";"2")"#))
    }));
    assert!(
        definitions
            .iter()
            .any(|n| n.attribute((TABLE_NS, "condition"))
                == Some("of:is-true-formula([.D2]>[.$A2])")
                && n.attribute((TABLE_NS, "base-cell-address")) == Some("$'Sheet1'.$D$2"))
    );
    assert!(xml.descendants().any(|n| n.has_tag_name((STYLE, "map"))
        && n.attribute((STYLE, "condition")) == Some("of:is-true-formula([.$A2]>=6)")));
    Ok(())
}

fn clear(session: &Session, snapshot: &Snapshot) -> Result<Vec<u8>> {
    let doc = session.document(snapshot.version().document)?;
    let sheet = snapshot.model().order()[0];
    let n = workbook::table(snapshot.model(), sheet)?
        .annotations()
        .rules
        .len();
    assert!(n > 0);
    let empty = doc.edit(snapshot.version(), |tx| {
        for index in (0..n).rev() {
            rules::remove(tx, sheet, index)?;
        }
        Ok(())
    })?;
    let bytes = session.encode(&empty, SaveTarget::NewFile)?;
    let (_, reopened) = Package::open(&bytes)?;
    let state = reopened.snapshot()?;
    let id = state.model().order()[0];
    assert!(
        workbook::table(state.model(), id)?
            .annotations()
            .rules
            .is_empty()
    );
    for column in 0..6 {
        let cell = at(id, 2, column);
        let check = rules::validate(&state, cell, &CellValue::Number(7.), &CONTEXT).unwrap();
        assert!(
            check.rule.is_none() && check.valid && check.items.is_empty() && check.input.is_none()
        );
        assert_eq!(
            rules::style(&state, cell, &CONTEXT).unwrap(),
            RuleLook::default()
        );
    }
    let raw = part(&bytes, FILE)?;
    let xml = roxmltree::Document::parse(&raw).unwrap();
    assert!(
        !xml.descendants()
            .any(|node| node.has_attribute((TABLE_NS, "content-validation-name")))
    );
    Ok(bytes)
}

#[test]
fn ods_and_ots_reopen_change_and_clear_dropdown_alerts_and_relative_style_formulas() -> Result<()> {
    for format in ods() {
        let bytes = sample(format)?;
        inspect(&bytes)?;
        for (raw, kind) in [
            (&bytes, Input::Document(format)),
            (&template(&bytes)?, Input::Template(format)),
        ] {
            let mut session = Session::default();
            let id = session.open_bytes(raw)?;
            assert_eq!(session.input(id)?, kind);
            let doc = session.document(id)?;
            let before = doc.snapshot()?;
            verify(&before, false)?;
            if matches!(kind, Input::Template(_)) {
                assert_eq!(
                    session.encode(&before, SaveTarget::Original),
                    Err(Error::NeedsNewFile)
                );
            }
            let sheet = before.model().order()[0];
            let target = at(sheet, 2, 3);
            assert!(matches!(
                rules::enter(doc, &before, target, CellValue::Number(5.), &CONTEXT, true),
                Err(rules::RuleError::InvalidInput(_))
            ));
            assert_eq!(doc.snapshot()?.version(), before.version());
            let accepted =
                rules::enter(doc, &before, target, CellValue::Number(7.), &CONTEXT, false).unwrap();
            let rules = &workbook::table(accepted.model(), sheet)?
                .annotations()
                .rules;
            let updated = doc.edit(accepted.version(), |tx| {
                for (index, old) in rules.iter().enumerate() {
                    let mut next = old.clone();
                    match &mut next.settings {
                        RuleSettings::Validation(v) if v.kind == ValidationKind::List => {
                            next.formulas[0] = r#"="形式,形势,3""#.into();
                        }
                        RuleSettings::Conditional(c) => {
                            c.style = style([4, 5, 6]);
                            next.formulas[0].push_str("+1");
                        }
                        _ => continue,
                    }
                    rules::replace(tx, sheet, index, next)?;
                }
                Ok(())
            })?;
            verify(&updated, true)?;
            let undo = doc.undo(updated.version())?;
            verify(&undo, false)?;
            let redo = doc.redo(undo.version())?;
            let output = session.encode(&redo, SaveTarget::NewFile)?;
            assert_eq!(part(&output, "mimetype")?, MIME);
            session.close(id)?;
            let new_id = session.open_bytes(&output)?;
            assert_eq!(session.input(new_id)?, Input::Document(format));
            let state = session.document(new_id)?.snapshot()?;
            verify(&state, true)?;
            clear(&session, &state)?;
        }
    }
    Ok(())
}

fn repeated(format: FileFormat) -> Result<Vec<u8>> {
    const OFFICE: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
    let (package, document) = Package::create(format)?;
    let bytes = package.encode(&document.snapshot()?)?;
    let styles = format!(
        r#"<office:automatic-styles xmlns:style="{STYLE}" xmlns:of="{OF}"><style:style style:name="C1" style:family="table-cell"><style:map style:condition="of:cell-content-is-between(1,8)" style:apply-style-name="C2" style:base-cell-address="$Sheet1.$A$1"/></style:style></office:automatic-styles>"#
    );
    let validations = format!(
        r#"<table:content-validations xmlns:of="{OF}"><table:content-validation table:name="v1" table:condition="of:is-true-formula([.A1]&gt;0)" table:base-cell-address="Sheet1.A1"><table:error-message table:message-type="stop" table:title="EOC" table:display="true"><text:p>1</text:p></table:error-message></table:content-validation></table:content-validations>"#
    );
    let rows = r#"<table:table-row><table:table-cell/></table:table-row><table:table-row table:number-rows-repeated="3"><table:table-cell/><table:table-cell table:number-columns-repeated="2" table:content-validation-name="v1" table:style-name="C1" office:value-type="float" office:value="4"><text:p>4</text:p></table:table-cell></table:table-row>"#;
    let content = part(&bytes, FILE)?
        .replace("<office:body>", &format!("{styles}<office:body>"))
        .replace(
            "<office:spreadsheet>",
            &format!("<office:spreadsheet>{validations}"),
        )
        .replace(
            "<table:table-row><table:table-cell/></table:table-row>",
            rows,
        );
    let xml = roxmltree::Document::parse(&content).unwrap();
    let version = xml.root_element().attribute((OFFICE, "version")).unwrap();
    let common = format!(
        r##"<office:document-styles xmlns:office="{OFFICE}" xmlns:fo="{FO}" xmlns:style="{STYLE}" office:version="{version}"><office:styles><style:style style:name="C2" style:family="table-cell"><style:table-cell-properties fo:background-color="#010203"/><style:text-properties fo:font-weight="bold" fo:font-style="italic" fo:color="#AABBCC"/></style:style></office:styles></office:document-styles>"##
    );
    let manifest=part(&bytes,INDEX)?.replace("</manifest:manifest>",&format!(r#"<manifest:file-entry xmlns:manifest="{MANIFEST}" manifest:full-path="styles.xml" manifest:media-type="text/xml"/></manifest:manifest>"#));
    with_parts(
        &bytes,
        &[
            (FILE, content.as_bytes()),
            ("styles.xml", common.as_bytes()),
            (INDEX, manifest.as_bytes()),
        ],
    )
}

#[test]
fn interleaved_validation_and_value_condition_survive_splitting_a_repeated_rectangle() -> Result<()>
{
    for format in ods() {
        let bytes = repeated(format)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let initial = doc.snapshot()?;
        let sheet = initial.model().order()[0];
        let rules = &workbook::table(initial.model(), sheet)?.annotations().rules;
        assert_eq!(rules.len(), 2);
        let area = CellRange {
            table: sheet,
            first_row: 1,
            first_column: 1,
            row_count: 3,
            column_count: 2,
        };
        assert!(rules.iter().all(|r| r.range == area));
        assert_eq!(rules[0].formulas, ["=B2>0"]);
        let RuleSettings::Conditional(c) = &rules[1].settings else {
            panic!()
        };
        assert_eq!(c.condition, Condition::CellIs(RuleOperator::Between));
        assert!(c.stop_if_true);
        assert_eq!(session.encode(&initial, SaveTarget::NewFile)?, bytes);
        let changed = rules::enter(
            doc,
            &initial,
            at(sheet, 2, 1),
            CellValue::Number(9.),
            &CONTEXT,
            false,
        )
        .unwrap();
        let output = session.encode(&changed, SaveTarget::NewFile)?;
        let fresh = session.open_bytes(&output)?;
        let state = session.document(fresh)?.snapshot()?;
        let owner = state.model().order()[0];
        for row in 1..=3 {
            for column in 1..=2 {
                let cell = at(owner, row, column);
                let result =
                    rules::validate(&state, cell, &CellValue::Number(0.), &CONTEXT).unwrap();
                assert!(!result.valid);
                assert_eq!(
                    result.error,
                    Some(RulePrompt {
                        title: "EOC".into(),
                        text: "1".into()
                    })
                );
                assert_eq!(result.severity, Some(ValidationSeverity::Stop));
                let expected = if (row, column) == (2, 1) {
                    ConditionalStyle::default()
                } else {
                    style([1, 2, 3])
                };
                assert_eq!(
                    rules::style(&state, cell, &CONTEXT).unwrap(),
                    expected.shown(state.model())
                );
            }
        }
        let clean = clear(&session, &state)?;
        let (_, doc) = Package::open(&clean)?;
        let current = doc.snapshot()?;
        let table = workbook::table(current.model(), current.model().order()[0])?;
        assert_eq!(table.value(2, 1), CellValue::Number(9.));
        assert_eq!(table.value(2, 2), CellValue::Number(4.));
    }
    Ok(())
}

#[test]
fn sorted_dropdown_is_preserved_in_source_order_without_allowing_an_unsafe_rule_edit() -> Result<()>
{
    for format in ods() {
        let bytes = sample(format)?;
        let content = part(&bytes, FILE)?.replacen(
            r#"table:display-list="unsorted""#,
            r#"table:display-list="sort-ascending""#,
            1,
        );
        let bytes = with_parts(&bytes, &[(FILE, content.as_bytes())])?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let sheet = before.model().order()[0];
        let rules = &workbook::table(before.model(), sheet)?.annotations().rules;
        let index = rules
            .iter()
            .position(|rule| rule.settings == RuleSettings::default())
            .unwrap();
        assert_eq!(
            rules::validate(&before, at(sheet, 1, 1), &CellValue::Number(2.), &CONTEXT),
            Err(rules::RuleError::Unsupported)
        );
        assert!(
            doc.edit(before.version(), |tx| rules::remove(tx, sheet, index))
                .is_err()
        );
        assert_eq!(doc.snapshot()?.version(), before.version());
        assert_eq!(
            part(&session.encode(&before, SaveTarget::NewFile)?, FILE)?,
            content
        );
    }
    Ok(())
}

fn check_converted(snapshot: &Snapshot) -> Result<()> {
    verify(snapshot, false)?;
    let sheet = snapshot.model().order()[0];
    let table = workbook::table(snapshot.model(), sheet)?;
    let mut rules = table.annotations().rules.iter().collect::<Vec<_>>();
    rules.sort_by_key(|rule| rule.range.first_column);
    assert_eq!(rules.len(), 3);
    for (rule, (column, width, expected)) in rules.iter().zip([
        (1, 2, r#"="形式,形势,2""#),
        (3, 1, "=D2>$A2"),
        (4, 1, "=$A2>=6"),
    ]) {
        assert_eq!(
            rule.range,
            CellRange {
                table: sheet,
                first_row: 1,
                first_column: column,
                row_count: 3,
                column_count: width
            }
        );
        assert_eq!(rule.formulas, [expected]);
    }
    assert_eq!(rules[0].settings, RuleSettings::Validation(list()));
    assert_eq!(
        rules[1].settings,
        RuleSettings::Validation(ValidationRule {
            kind: ValidationKind::Custom,
            allow_blank: false,
            ..ValidationRule::default()
        })
    );
    assert_eq!(
        rules[2].settings,
        RuleSettings::Conditional(ConditionalRule {
            priority: 1,
            stop_if_true: true,
            condition: Condition::Expression,
            style: style([1, 2, 3]),
        })
    );
    Ok(())
}

#[test]
fn validation_and_style_rules_retain_their_coordinates_through_both_xlsx_classes() -> Result<()> {
    for format in ods() {
        let original = sample(format)?;
        let mut session = Session::default();
        let id = session.open_bytes(&original)?;
        let before = session.document(id)?.snapshot()?;
        check_converted(&before)?;
        for class in [Strict, Transitional] {
            let output = session
                .plan_conversion(&before, Xlsx(class))?
                .encode_confirmed()?;
            let mut target = Session::default();
            let file = target.open_bytes(&output)?;
            assert_eq!(target.input(file)?, Input::Document(Xlsx(class)));
            let converted = target.document(file)?.snapshot()?;
            check_converted(&converted)?;
            let final_bytes = target
                .plan_conversion(&converted, format)?
                .encode_confirmed()?;
            inspect(&final_bytes)?;
            let mut reopened = Session::default();
            let copy = reopened.open_bytes(&final_bytes)?;
            assert_eq!(reopened.input(copy)?, Input::Document(format));
            check_converted(&reopened.document(copy)?.snapshot()?)?;
            assert_eq!(
                target.document(file)?.snapshot()?.version(),
                converted.version()
            );
        }
        assert_eq!(
            session.document(id)?.snapshot()?.version(),
            before.version()
        );
    }
    Ok(())
}

#[test]
fn standard_ods_conversion_rejects_a_live_xlsx_color_scale_even_after_confirmation() -> Result<()> {
    use eoc::model::{ScaleStop, ScaleValue};
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let id = session.create(Xlsx(class))?;
        let doc = session.document(id)?;
        let initial = doc.snapshot()?;
        let sheet = initial.model().order()[0];
        let ready = doc.edit(initial.version(), |tx| {
            for (row, number) in [(1, 0.), (2, 5.), (3, 10.)] {
                edit::set_value(tx, at(sheet, row, 1), CellValue::Number(number))?;
            }
            let condition = Condition::ColorScale(vec![
                ScaleStop {
                    value: ScaleValue::Minimum,
                    color: [0, 0, 0].into(),
                },
                ScaleStop {
                    value: ScaleValue::Maximum,
                    color: [100, 0, 0].into(),
                },
            ]);
            let area = CellRange {
                table: sheet,
                first_row: 1,
                first_column: 1,
                row_count: 3,
                column_count: 1,
            };
            rules::insert(
                tx,
                SheetRule::conditional(
                    area,
                    ConditionalRule {
                        priority: 1,
                        stop_if_true: true,
                        condition,
                        style: ConditionalStyle::default(),
                    },
                    Vec::new(),
                ),
            )?;
            Ok(())
        })?;
        let bytes = session.encode(&ready, SaveTarget::NewFile)?;
        let mut source = Session::default();
        let file = source.open_bytes(&bytes)?;
        let before = source.document(file)?.snapshot()?;
        let middle = at(before.model().order()[0], 2, 1);
        assert_eq!(
            rules::style(&before, middle, &CONTEXT).unwrap().fill_rgb(),
            Some([50, 0, 0])
        );
        for version in [OdfVersion::V1_2, OdfVersion::V1_3, OdfVersion::V1_4] {
            let rejected = source
                .plan_conversion(&before, Ods(version))
                .and_then(|plan| plan.encode_confirmed());
            assert_eq!(rejected, Err(Error::Unrepresentable));
        }
        assert_eq!(
            source.document(file)?.snapshot()?.version(),
            before.version()
        );
        assert_eq!(source.encode(&before, SaveTarget::NewFile)?, bytes);
    }
    Ok(())
}

const EXT: &str = "urn:org:documentfoundation:names:experimental:calc:xmlns:calcext:1.0";
const EXTENDED: FileFormat = Ods(OdfVersion::V1_4Extended);

fn scale_rule(sheet: ObjectId, column: u32) -> SheetRule {
    use eoc::model::{ScaleStop, ScaleValue::*};
    let top = ScaleStop {
        value: Maximum,
        color: [100, 0, 0].into(),
    };
    let bottom = ScaleStop {
        value: Minimum,
        color: [0, 0, 0].into(),
    };
    let middle = |value| ScaleStop {
        value,
        color: [0, 100, 0].into(),
    };
    let (stops, formulas) = match column {
        1 => (vec![bottom, top], vec![]),
        2 => (vec![bottom, middle(Percentile(50)), top], vec![]),
        3 => (
            vec![
                ScaleStop {
                    value: Number("0".into()),
                    ..bottom
                },
                middle(Percent(50)),
                ScaleStop {
                    value: Number("10".into()),
                    ..top
                },
            ],
            vec![],
        ),
        4 => (
            vec![
                ScaleStop {
                    value: Formula,
                    ..bottom
                },
                top,
            ],
            vec!["=$F$2".into()],
        ),
        _ => unreachable!(),
    };
    SheetRule::conditional(
        CellRange {
            table: sheet,
            first_row: 1,
            first_column: column,
            row_count: 3,
            column_count: 1,
        },
        ConditionalRule {
            priority: column,
            stop_if_true: true,
            condition: Condition::ColorScale(stops),
            style: ConditionalStyle::default(),
        },
        formulas,
    )
}

fn extended_sample() -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(EXTENDED)?;
    let doc = session.document(id)?;
    let initial = doc.snapshot()?;
    let sheet = initial.model().order()[0];
    let current = doc.edit(initial.version(), |tx| {
        for column in 1..=4 {
            for (row, number) in [(1, 0.), (2, 2.), (3, 10.)] {
                edit::set_value(tx, at(sheet, row, column), CellValue::Number(number))?;
            }
            rules::insert(tx, scale_rule(sheet, column))?;
        }
        edit::set_value(tx, at(sheet, 1, 5), CellValue::Number(2.))
    })?;
    session.encode(&current, SaveTarget::NewFile)
}

fn scale_colors(snapshot: &Snapshot, changed: bool) -> Result<()> {
    let sheet = snapshot.model().order()[0];
    let expected = [
        if changed { [10, 0, 0] } else { [20, 0, 0] },
        [0, 100, 0],
        [0, 40, 0],
        if changed { [20, 0, 0] } else { [0, 0, 0] },
    ];
    for (column, rgb) in (1..=4).zip(expected) {
        let cell = at(sheet, 2, column);
        assert_eq!(
            rules::style(snapshot, cell, &CONTEXT).unwrap().fill_rgb(),
            Some(rgb)
        );
        let rule = workbook::table(snapshot.model(), sheet)?
            .annotations()
            .rules
            .iter()
            .find(|rule| rule.range.first_column == column)
            .unwrap();
        let original = scale_rule(sheet, column);
        assert_eq!(rule.range, original.range);
        assert_eq!(rule.settings, original.settings);
        assert_eq!(rule.formulas, original.formulas);
    }
    Ok(())
}

#[test]
fn extended_scales_recompute_thresholds_and_survive_both_template_and_workbook_conversion()
-> Result<()> {
    let data = extended_sample()?;
    let xml = part(&data, FILE)?;
    let tree = roxmltree::Document::parse(&xml).unwrap();
    let groups = tree
        .descendants()
        .filter(|n| n.has_tag_name((EXT, "conditional-format")))
        .collect::<Vec<_>>();
    assert_eq!(groups.len(), 4);
    assert_eq!(
        groups[0].attribute((EXT, "target-range-address")),
        Some("'Sheet1'.B2:'Sheet1'.B4")
    );
    let entries = tree
        .descendants()
        .filter(|n| n.has_tag_name((EXT, "color-scale-entry")))
        .map(|n| {
            (
                n.attribute((EXT, "type")).unwrap(),
                n.attribute((EXT, "value")).unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        entries,
        [
            ("minimum", "0"),
            ("maximum", "0"),
            ("minimum", "0"),
            ("percentile", "50"),
            ("maximum", "0"),
            ("number", "0"),
            ("percent", "50"),
            ("number", "10"),
            ("formula", "=[.$F$2]"),
            ("maximum", "0")
        ]
    );
    for (raw, kind) in [
        (&data, Input::Document(EXTENDED)),
        (&template(&data)?, Input::Template(EXTENDED)),
    ] {
        let mut session = Session::default();
        let file = session.open_bytes(raw)?;
        assert_eq!(session.input(file)?, kind);
        let doc = session.document(file)?;
        let initial = doc.snapshot()?;
        scale_colors(&initial, false)?;
        let sheet = initial.model().order()[0];
        let values = doc.edit(initial.version(), |tx| {
            edit::set_value(tx, at(sheet, 3, 1), CellValue::Number(20.))?;
            edit::set_value(tx, at(sheet, 1, 5), CellValue::Number(0.))
        })?;
        scale_colors(&values, true)?;
        let saved = session.encode(&values, SaveTarget::NewFile)?;
        let mut check = Session::default();
        let id = check.open_bytes(&saved)?;
        assert_eq!(check.input(id)?, Input::Document(EXTENDED));
        let state = check.document(id)?.snapshot()?;
        scale_colors(&state, true)?;
        if matches!(kind, Input::Template(_)) {
            continue;
        }
        for class in [Strict, Transitional] {
            let xlsx = check
                .plan_conversion(&state, Xlsx(class))?
                .encode_confirmed()?;
            let mut reopened = Session::default();
            let copy = reopened.open_bytes(&xlsx)?;
            let snapshot = reopened.document(copy)?.snapshot()?;
            scale_colors(&snapshot, true)?;
            let returned = reopened
                .plan_conversion(&snapshot, EXTENDED)?
                .encode_confirmed()?;
            let id = check.open_bytes(&returned)?;
            assert_eq!(check.input(id)?, Input::Document(EXTENDED));
            scale_colors(&check.document(id)?.snapshot()?, true)?;
        }
    }
    Ok(())
}

fn alternate_prefix(bytes: &[u8]) -> Result<String> {
    let xml=part(bytes,FILE)?.replace(r#" xmlns:loext="urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0""#,"")
        .replace("xmlns:calcext=","xmlns:x=").replace("<calcext:","<x:").replace("</calcext:","</x:").replace(" calcext:"," x:");
    assert!(!xml.contains("xmlns:loext="));
    Ok(xml)
}

#[test]
fn editing_one_scale_preserves_an_opaque_condition_and_untouched_thresholds_verbatim() -> Result<()>
{
    let bytes = extended_sample()?;
    let other = r##"<x:conditional-format x:target-range-address="Sheet1.G2:Sheet1.G4"><x:color-scale><x:color-scale-entry x:type="minimum" x:value="0" x:color="#000000"/><x:color-scale-entry x:type="percent" x:value="50.5" x:color="#FFFF00"/><x:color-scale-entry x:type="maximum" x:value="0" x:color="#FFFFFF"/></x:color-scale></x:conditional-format>"##;
    let content = alternate_prefix(&bytes)?.replace(
        "</x:conditional-formats>",
        &format!("<!--1-->{other}</x:conditional-formats>"),
    );
    let tree = roxmltree::Document::parse(&content).unwrap();
    let untouched = tree
        .descendants()
        .find(|n| n.attribute((EXT, "target-range-address")) == Some("'Sheet1'.C2:'Sheet1'.C4"))
        .unwrap();
    let original = &content[untouched.range()];
    let raw = with_parts(&bytes, &[(FILE, content.as_bytes())])?;
    let mut session = Session::default();
    let id = session.open_bytes(&raw)?;
    assert_eq!(session.input(id)?, Input::Document(EXTENDED));
    let doc = session.document(id)?;
    let snapshot = doc.snapshot()?;
    let sheet = snapshot.model().order()[0];
    let opaque = at(sheet, 2, 6);
    assert_eq!(
        rules::style(&snapshot, opaque, &CONTEXT),
        Err(rules::RuleError::Unsupported)
    );
    let mut replace = scale_rule(sheet, 1);
    let RuleSettings::Conditional(settings) = &mut replace.settings else {
        panic!()
    };
    let Condition::ColorScale(stops) = &mut settings.condition else {
        panic!()
    };
    stops[1].color = [0, 0, 100].into();
    let changed = doc.edit(snapshot.version(), |tx| {
        rules::replace(tx, sheet, 0, replace)
    })?;
    let saved = session.encode(&changed, SaveTarget::NewFile)?;
    let edited = part(&saved, FILE)?;
    assert!(edited.contains(other) && edited.contains("<!--1-->") && edited.contains(original));
    let (_, output) = Package::open(&saved)?;
    let next = output.snapshot()?;
    let target = next.model().order()[0];
    assert_eq!(
        rules::style(&next, at(target, 2, 1), &CONTEXT)
            .unwrap()
            .fill_rgb(),
        Some([0, 0, 20])
    );
    assert_eq!(
        rules::style(&next, at(target, 2, 6), &CONTEXT),
        Err(rules::RuleError::Unsupported)
    );
    let restored = doc.undo(changed.version())?;
    assert_eq!(session.encode(&restored, SaveTarget::NewFile)?, raw);
    Ok(())
}

fn unformatted(format: FileFormat) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(format)?;
    let doc = session.document(id)?;
    let blank = doc.snapshot()?;
    let sheet = blank.model().order()[0];
    let values = doc.edit(blank.version(), |tx| {
        for (row, number) in [(1, 0.), (2, 5.), (3, 10.)] {
            edit::set_value(tx, at(sheet, row, 1), CellValue::Number(number))?;
        }
        Ok(())
    })?;
    session.encode(&values, SaveTarget::NewFile)
}

#[test]
fn only_the_styles_part_may_supply_the_14_extended_marker_for_new_scales() -> Result<()> {
    let standard = unformatted(Ods(OdfVersion::V1_4))?;
    let manifest=part(&standard,INDEX)?.replace("</manifest:manifest>",&format!(r#"<manifest:file-entry xmlns:manifest="{MANIFEST}" manifest:full-path="styles.xml" manifest:media-type="text/xml"/></manifest:manifest>"#));
    for marker in [
        EXT,
        "urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0",
    ] {
        let styles = format!(
            r#"<office:document-styles xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:z="{marker}" office:version="1.4"><office:styles/></office:document-styles>"#
        );
        let raw = with_parts(
            &standard,
            &[
                ("styles.xml", styles.as_bytes()),
                (INDEX, manifest.as_bytes()),
            ],
        )?;
        assert!(!part(&raw, FILE)?.contains(marker));
        let mut session = Session::default();
        let id = session.open_bytes(&raw)?;
        assert_eq!(session.input(id)?, Input::Document(EXTENDED));
        let doc = session.document(id)?;
        let initial = doc.snapshot()?;
        let sheet = initial.model().order()[0];
        let changed = doc.edit(initial.version(), |tx| {
            rules::insert(tx, scale_rule(sheet, 1))?;
            Ok(())
        })?;
        let output = session.encode(&changed, SaveTarget::NewFile)?;
        assert_eq!(part(&output, "styles.xml")?, styles);
        let copy = session.open_bytes(&output)?;
        assert_eq!(session.input(copy)?, Input::Document(EXTENDED));
        let saved = session.document(copy)?.snapshot()?;
        let cell = at(saved.model().order()[0], 2, 1);
        assert_eq!(
            rules::style(&saved, cell, &CONTEXT).unwrap().fill_rgb(),
            Some([50, 0, 0])
        );
    }
    Ok(())
}

#[test]
fn scale_removal_keeps_the_extended_profile_and_conflicting_style_maps_do_not_override_it()
-> Result<()> {
    let data = extended_sample()?;
    let xml = alternate_prefix(&data)?;
    let bytes = with_parts(&data, &[(FILE, xml.as_bytes())])?;
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    assert_eq!(session.input(id)?, Input::Document(EXTENDED));
    let doc = session.document(id)?;
    let before = doc.snapshot()?;
    let sheet = before.model().order()[0];
    let overlapping = doc.edit(before.version(), |tx| {
        rules::insert(
            tx,
            SheetRule::conditional(
                scale_rule(sheet, 1).range,
                ConditionalRule {
                    priority: 5,
                    condition: Condition::Expression,
                    stop_if_true: true,
                    style: style([4, 5, 6]),
                },
                vec!["=1>0".into()],
            ),
        )?;
        Ok(())
    })?;
    assert_eq!(
        session.encode(&overlapping, SaveTarget::NewFile),
        Err(Error::Unrepresentable)
    );
    let restored = doc.undo(overlapping.version())?;
    scale_colors(&restored, false)?;
    let empty = clear(&session, &restored)?;
    let xml = part(&empty, FILE)?;
    assert!(!xml.contains("conditional-formats"));
    assert!(xml.contains(EXT));
    let file = session.open_bytes(&empty)?;
    assert_eq!(session.input(file)?, Input::Document(EXTENDED));
    Ok(())
}

#[test]
fn earlier_extensions_are_readable_but_standard_profiles_cannot_create_or_rewrite_scales()
-> Result<()> {
    for version in [OdfVersion::V1_2, OdfVersion::V1_3, OdfVersion::V1_4] {
        let bytes = unformatted(Ods(version))?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let sheet = before.model().order()[0];
        let changed = doc.edit(before.version(), |tx| {
            rules::insert(tx, scale_rule(sheet, 1))?;
            Ok(())
        })?;
        assert_eq!(
            session.encode(&changed, SaveTarget::NewFile),
            Err(Error::Unrepresentable)
        );
        let restored = doc.undo(changed.version())?;
        assert_eq!(session.encode(&restored, SaveTarget::NewFile)?, bytes);
    }
    let bytes = unformatted(Ods(OdfVersion::V1_3))?;
    let data = format!(
        r##"<x:conditional-formats xmlns:x="{EXT}"><x:conditional-format x:target-range-address="Sheet1.B2:Sheet1.B4"><x:color-scale><x:color-scale-entry x:value="0" x:type="minimum" x:color="#000000"/><x:color-scale-entry x:value="0" x:type="maximum" x:color="#640000"/></x:color-scale></x:conditional-format></x:conditional-formats>"##
    );
    let xml = part(&bytes, FILE)?.replace("</table:table>", &format!("{data}</table:table>"));
    let legacy = with_parts(&bytes, &[(FILE, xml.as_bytes())])?;
    let mut session = Session::default();
    let id = session.open_bytes(&legacy)?;
    assert_eq!(session.input(id)?, Input::Document(Ods(OdfVersion::V1_3)));
    let doc = session.document(id)?;
    let initial = doc.snapshot()?;
    let sheet = initial.model().order()[0];
    assert_eq!(
        rules::style(&initial, at(sheet, 2, 1), &CONTEXT)
            .unwrap()
            .fill_rgb(),
        Some([50, 0, 0])
    );
    assert_eq!(session.encode(&initial, SaveTarget::NewFile)?, legacy);
    let deleted = doc.edit(initial.version(), |tx| rules::remove(tx, sheet, 0))?;
    assert_eq!(
        session.encode(&deleted, SaveTarget::NewFile),
        Err(Error::Unrepresentable)
    );
    Ok(())
}

#[test]
fn quoted_sheet_scale_spans_the_last_column_without_materializing_empty_rows() -> Result<()> {
    use eoc::model::{WORKSHEET_COLUMNS, WORKSHEET_ROWS};
    let mut session = Session::default();
    let id = session.create(EXTENDED)?;
    let doc = session.document(id)?;
    let blank = doc.snapshot()?;
    let sheet = blank.model().order()[0];
    let column = WORKSHEET_COLUMNS - 1;
    let area = CellRange {
        table: sheet,
        first_row: 0,
        first_column: column,
        row_count: WORKSHEET_ROWS,
        column_count: 1,
    };
    let changed = doc.edit(blank.version(), |tx| {
        workbook::rename_sheet(tx, sheet, "EOC '2")?;
        for (row, number) in [(0, 0.), (1, 10.), (WORKSHEET_ROWS - 1, 5.)] {
            edit::set_value(tx, at(sheet, row, column), CellValue::Number(number))?;
        }
        let mut rule = scale_rule(sheet, 1);
        rule.range = area;
        rules::insert(tx, rule)?;
        Ok(())
    })?;
    let bytes = session.encode(&changed, SaveTarget::NewFile)?;
    let content = part(&bytes, FILE)?;
    let xml = roxmltree::Document::parse(&content).unwrap();
    let target = xml
        .descendants()
        .find_map(|n| n.attribute((EXT, "target-range-address")));
    assert_eq!(target, Some("'EOC ''2'.XFD1:'EOC ''2'.XFD1048576"));
    assert!(
        xml.descendants()
            .filter(|n| n.has_tag_name((TABLE_NS, "table-row")))
            .count()
            <= 5
    );
    let (_, copy) = Package::open(&bytes)?;
    let snapshot = copy.snapshot()?;
    let key = snapshot.model().sheet_by_name("EOC '2").unwrap();
    let table = workbook::table(snapshot.model(), key)?;
    assert_eq!(
        table.annotations().rules[0].range,
        CellRange { table: key, ..area }
    );
    let bottom = at(key, WORKSHEET_ROWS - 1, column);
    assert_eq!(
        rules::style(&snapshot, bottom, &CONTEXT)
            .unwrap()
            .fill_rgb(),
        Some([50, 0, 0])
    );
    Ok(())
}
