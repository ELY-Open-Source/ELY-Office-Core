use super::*;
use eoc::model::{Cell, RuleKind, RuleSettings, SheetRule, ValidationKind, ValidationRule};

const BOOK: &[u8] = include_bytes!("../../../../tests/fixtures/analysis.xlsx");
const TARGETS: [FileFormat; 2] = [Xlsx(Transitional), Ods(V1_4)];

fn kinds(items: &[SheetDependency]) -> Vec<&SheetDependencyKind> {
    items.iter().map(|d| &d.kind).collect()
}

#[test]
fn formulas_links_charts_and_drawings_of_a_foreign_workbook_are_cut_or_listed() {
    let mut session = Session::default();
    let id = session.open_bytes(BOOK).unwrap();
    let snap = session.document(id).unwrap().snapshot().unwrap();
    let [data, summary, pivot]: [ObjectId; 3] = snap.model().order().try_into().unwrap();
    for target in TARGETS {
        let plan = session
            .plan_sheet_range(
                &snap,
                &[range(summary, 0..2, 0..2)],
                target,
                Default::default(),
            )
            .unwrap();
        let found = kinds(plan.dependencies());
        assert!(found.contains(&&SheetDependencyKind::Input(range(data, 1..4, 3..4))));
        assert!(found.contains(&&SheetDependencyKind::ExternalWorkbook("1".into())));
        assert!(plan.omitted().contains(&SheetOmission::Sheet(data)));
        assert!(plan.omitted().contains(&SheetOmission::Sheet(pivot)));
        assert!(
            plan.omitted()
                .iter()
                .any(|o| matches!(o, SheetOmission::Drawing { sheet, .. } if *sheet == summary))
        );
        assert_eq!(plan.encode(), Err(FileError::Unrepresentable));
        let bytes = plan.encode_flattened().unwrap();
        scan::absent(
            &bytes,
            &[
                "rates", "Rates", "Data!", "\"Data\"", "SUM", "12500", "25000", "分组", "chart",
                "Pivot",
            ],
        );
        let copy = reopen(&bytes, target);
        let table = sheet(&copy, copy.model().order()[0]);
        assert_eq!(table.value(0, 1), CellValue::Number(45_000.));
        assert_eq!(table.value(1, 1), CellValue::Number(7.));

        let wide = session
            .plan_sheet_range(
                &snap,
                &[range(summary, 0..1, 0..2)],
                target,
                Default::default(),
            )
            .unwrap()
            .widen()
            .unwrap();
        assert_eq!(wide.dependencies(), []);
        let bytes = wide.encode().unwrap();
        scan::absent(&bytes, &["rates", "Rates", "分组", "数量", "Pivot"]);
        let copy = reopen(&bytes, target);
        assert_eq!(copy.model().order().len(), 2);
        let table = sheet(&copy, copy.model().order()[1]);
        assert_eq!(
            table.formula(0, 1).unwrap().replace('\'', ""),
            "=SUM(Data!D2:D4)"
        );

        let chart = session
            .plan_sheet_range(
                &snap,
                &[range(summary, 0..5, 0..2)],
                target,
                Default::default(),
            )
            .unwrap();
        assert!(
            kinds(chart.dependencies())
                .iter()
                .any(|k| matches!(k, SheetDependencyKind::Chart { .. }))
        );
    }
}

#[test]
fn a_pivot_report_keeps_its_records_only_with_the_source_range() {
    let mut session = Session::default();
    let id = session.open_bytes(BOOK).unwrap();
    let snap = session.document(id).unwrap().snapshot().unwrap();
    let [data, _, pivot]: [ObjectId; 3] = snap.model().order().try_into().unwrap();
    let source = range(data, 0..4, 0..4);
    let plan = session
        .plan_sheet_range(
            &snap,
            &[range(pivot, 0..3, 0..2)],
            Xlsx(Transitional),
            Default::default(),
        )
        .unwrap();
    assert_eq!(
        kinds(plan.dependencies()),
        [&SheetDependencyKind::PivotCache(source)]
    );
    assert_eq!(plan.encode(), Err(FileError::Unrepresentable));
    let flat = plan.encode_flattened().unwrap();
    scan::absent(
        &flat,
        &[
            "12500",
            "25000",
            "pivotCache",
            "单价（分）",
            "Data!",
            "\"Data\"",
        ],
    );
    let copy = reopen(&flat, Xlsx(Transitional));
    let table = sheet(&copy, copy.model().order()[0]);
    assert_eq!(table.value(1, 1), CellValue::Number(33_000.));
    assert!(table.pivots().is_empty());
    let wide = plan.widen().unwrap();
    assert_eq!(wide.dependencies(), []);
    assert_eq!(
        kinds(wide.accepted()),
        [&SheetDependencyKind::PivotCache(source)]
    );
    let live = wide.encode().unwrap();
    scan::absent(&live, &["rates", "Summary", "chart"]);
    let copy = reopen(&live, Xlsx(Transitional));
    assert_eq!(sheet(&copy, copy.model().order()[1]).pivots().len(), 1);
}

#[test]
fn merges_masks_names_and_rules_that_reach_outside_are_handled_one_by_one() {
    const MASKED: &str = "746184099";
    for format in TARGETS {
        let mut session = Session::default();
        let id = session.create(format).unwrap();
        let doc = session.document(id).unwrap();
        let start = doc.snapshot().unwrap();
        let first = start.model().order()[0];
        let title = start.model().sheet(first).unwrap().name.clone();
        let mut table = sheet(&start, first).clone();
        table
            .set_typed(
                0,
                0,
                Cell {
                    text: KEPT.into(),
                    column_span: 2,
                    ..Cell::default()
                },
                CellValue::Text(KEPT.into()),
            )
            .unwrap();
        table
            .set_value(1, 0, CellValue::Number(746_184_099.))
            .unwrap();
        // An ODS file cannot store this number format.
        let masked = matches!(format, Xlsx(_));
        if masked {
            table.set_number_format(1, 0, Some(";;;".into())).unwrap();
        }
        table
            .set_value(0, 5, CellValue::Text(OUTSIDE.into()))
            .unwrap();
        let mut annotations = table.annotations().clone();
        annotations.rules.push(SheetRule {
            origin: None,
            kind: RuleKind::Validation,
            range: range(first, 2..3, 0..1),
            formulas: vec!["=$F$1:$F$2".into()],
            settings: RuleSettings::Validation(ValidationRule {
                kind: ValidationKind::List,
                ..ValidationRule::default()
            }),
        });
        table.set_annotations(annotations).unwrap();
        let snap = doc
            .edit(start.version(), |tx| {
                tx.replace(first, Object::Table(table))?;
                tx.set_defined_name(DefinedName {
                    sheet: None,
                    name: NAME.into(),
                    formula: format!("={title}!$F$1"),
                })
            })
            .unwrap();
        let plan = session
            .plan_sheet_range(
                &snap,
                &[range(first, 0..3, 0..1)],
                format,
                Default::default(),
            )
            .unwrap();
        let found = kinds(plan.dependencies());
        assert!(found.contains(&&SheetDependencyKind::MergedCells));
        assert_eq!(found.contains(&&SheetDependencyKind::MaskedValue), masked);
        assert!(found.contains(&&SheetDependencyKind::Input(range(first, 0..2, 5..6))));
        assert!(found.contains(&&SheetDependencyKind::Rule(RuleKind::Validation)));
        assert_eq!(plan.encode(), Err(FileError::Unrepresentable));
        let flat = plan.encode_flattened().unwrap();
        scan::absent(&flat, &[OUTSIDE, NAME, "$F$1", ".F$1"]);
        assert_eq!(scan::find(&flat, MASKED).is_none(), masked);
        let copy = reopen(&flat, format);
        let table = sheet(&copy, copy.model().order()[0]);
        assert_eq!(table.value(0, 0), CellValue::Text(KEPT.into()));
        assert_eq!(table.merged_cells().count(), 0);
        assert!(table.annotations().rules.is_empty());
        let wide = plan.widen().unwrap();
        assert_eq!(wide.dependencies(), []);
        let live = wide.encode().unwrap();
        assert!(scan::find(&live, OUTSIDE).is_some());
        assert!(scan::find(&live, NAME).is_none());
        let copy = reopen(&live, format);
        let table = sheet(&copy, copy.model().order()[0]);
        assert_eq!(table.merged_cells().count(), 1);
        assert_eq!(table.annotations().rules.len(), 1);
    }
}

#[test]
fn array_results_and_hidden_inputs_need_their_whole_region() {
    use eoc::table::edit;
    for format in TARGETS {
        let mut session = Session::default();
        let id = session.create(format).unwrap();
        let doc = session.document(id).unwrap();
        let start = doc.snapshot().unwrap();
        let first = start.model().order()[0];
        let mut table = sheet(&start, first).clone();
        for (row, value) in [(0, 746_184.), (1, 746_185.), (2, 746_186.)] {
            table.set_value(row, 5, CellValue::Number(value)).unwrap();
        }
        table
            .set_value(4, 5, CellValue::Formula("=SUM(F1:F3)".into()))
            .unwrap();
        table.grid_mut().rows.set_hidden(1..2, true).unwrap();
        let edited = doc
            .edit(start.version(), |tx| {
                tx.replace(first, Object::Table(table))?;
                edit::set_array_formula(tx, range(first, 7..9, 0..1), "=F1:F2*2")
            })
            .unwrap();
        let snap = Calculator::default()
            .calculate(doc, edited.version(), Command::Save, CONTEXT)
            .unwrap()
            .snapshot;
        let plan = |area| {
            session
                .plan_sheet_range(&snap, &[area], format, Default::default())
                .unwrap()
        };
        let part = plan(range(first, 7..8, 0..1));
        assert!(kinds(part.dependencies()).contains(&&SheetDependencyKind::FormulaRegion));
        assert_eq!(part.encode(), Err(FileError::Unrepresentable));
        let flat = part.encode_flattened().unwrap();
        scan::absent(&flat, &["F1", "746184", "746185", "1492370"]);
        let copy = reopen(&flat, format);
        let table = sheet(&copy, copy.model().order()[0]);
        assert_eq!(table.value(7, 0), CellValue::Number(1_492_368.));
        let wide = part.widen().unwrap();
        assert_eq!(wide.dependencies(), []);
        assert!(wide.options().hidden);
        let copy = reopen(&wide.encode().unwrap(), format);
        let table = sheet(&copy, copy.model().order()[0]);
        assert_eq!(table.formula_regions().len(), 1);

        // The sum is selected together with its inputs, but one of them is a hidden row.
        let sum = plan(range(first, 0..5, 5..6));
        assert_eq!(
            kinds(sum.dependencies()),
            [&SheetDependencyKind::Input(range(first, 0..3, 5..6))]
        );
        let flat = sum.encode_flattened().unwrap();
        scan::absent(&flat, &["746185"]);
        let copy = reopen(&flat, format);
        let table = sheet(&copy, copy.model().order()[0]);
        assert_eq!(table.value(4, 5), CellValue::Number(2_238_555.));
    }
}
