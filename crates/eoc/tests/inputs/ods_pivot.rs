use super::*;
use eoc::table::{
    edit,
    pivot::{self, Status},
    workbook,
};
use eoc_model::{
    CalculatedValue as Value, CellAddress, CellRange, CellValue, DiagnosticKind, PivotField,
    PivotFunction, PivotGroup, PivotItem, PivotLayout, PivotMeasure, PivotPeriod,
};

const CONTENT: &str = "content.xml";
const VERSIONS: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];

fn cell(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn item(text: &str) -> PivotItem {
    PivotItem::try_from(Value::Text(text.into())).unwrap()
}

fn ids(s: &Snapshot) -> (ObjectId, CellAddress) {
    let data = s.model().sheet_by_name("Sheet1").unwrap();
    let target = s.model().sheet_by_name("Pivot").unwrap();
    (data, cell(target, 0, 0))
}

fn sample(version: OdfVersion) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(Ods(version))?;
    let doc = session.document(id)?;
    let initial = doc.snapshot()?;
    let sheet = initial.model().order()[0];
    let data = doc.edit(initial.version(), |tx| {
        workbook::add_sheet(tx, "Pivot")?;
        for (j, s) in ["K", "Q", "N", "D"].into_iter().enumerate() {
            edit::set_value(tx, cell(sheet, 0, j as u32), CellValue::Text(s.into()))?;
        }
        for (i, (key, q, n, day)) in [
            ("A", 2., 25000., 45292.),
            ("B", 3., 12000., 45323.),
            ("A", 2., 8000., 45352.),
        ]
        .into_iter()
        .enumerate()
        {
            let row = i as u32 + 1;
            edit::set_value(tx, cell(sheet, row, 0), CellValue::Text(key.into()))?;
            for (j, value) in [q, n, day].into_iter().enumerate() {
                edit::set_value(tx, cell(sheet, row, j as u32 + 1), CellValue::Number(value))?;
            }
        }
        Ok(())
    })?;
    let (_, anchor) = ids(&data);
    let mut spec = PivotLayout::new(
        "Pivot",
        CellRange {
            table: sheet,
            first_row: 0,
            first_column: 0,
            row_count: 4,
            column_count: 4,
        },
        anchor,
    );
    spec.rows.push(PivotField::new(0));
    spec.values.push(PivotMeasure {
        field: 2,
        function: PivotFunction::Sum,
        caption: "N".into(),
    });
    let created = pivot::create(doc, &data, spec).unwrap();
    assert_eq!(pivot::status(&created, anchor), Ok(Status::Current));
    session.encode(&created, SaveTarget::NewFile)
}

fn reopen(bytes: &[u8], version: OdfVersion) -> Result<Snapshot> {
    let mut session = Session::default();
    let id = session.open_bytes(bytes)?;
    assert_eq!(session.input(id)?, Input::Document(Ods(version)));
    Ok(session.document(id)?.snapshot()?)
}

#[test]
fn real_templates_keep_cells_and_request_refresh_until_a_confirmed_source_is_read() -> Result<()> {
    const TYPE: &str = "application/vnd.oasis.opendocument.spreadsheet";
    for version in VERSIONS {
        let bytes = sample(version)?;
        let xml = part(&bytes, CONTENT)?;
        assert!(xml.contains("<table:data-pilot-tables"));
        assert!(xml.contains("<table:source-cell-range") && xml.contains("$A$1:.$D$4"));
        assert!(xml.contains(r#"table:function="sum""#));
        assert!(!xml.contains("application-data"));
        let mime = format!("{TYPE}-template");
        let manifest = part(&bytes, "META-INF/manifest.xml")?.replace(TYPE, &mime);
        let application = r#"table:application-data='A&#x9;&amp;B'"#;
        let xml = xml.replacen(
            "table:target-range-address=",
            &format!("{application} table:target-range-address="),
            1,
        );
        let template = with_parts(
            &bytes,
            &[
                ("mimetype", mime.as_bytes()),
                ("META-INF/manifest.xml", manifest.as_bytes()),
                (CONTENT, xml.as_bytes()),
            ],
        )?;
        let mut session = Session::default();
        let id = session.open_bytes(&template)?;
        assert_eq!(session.input(id)?, Input::Template(Ods(version)));
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let (sheet, anchor) = ids(&start);
        let report = pivot::get(&start, anchor).unwrap();
        assert_eq!(report.layout.source.table, sheet);
        assert_eq!(report.cache.fields(), &["K", "Q", "N", "D"]);
        assert_eq!(pivot::status(&start, anchor), Ok(Status::CacheUnavailable));
        assert!(matches!(
            pivot::summarize(&report.layout, &report.cache),
            Err(pivot::Error::CacheUnavailable)
        ));
        assert_eq!(
            workbook::table(start.model(), anchor.table)?.value(1, 1),
            CellValue::Number(33000.)
        );
        let ready = pivot::refresh(doc, &start, anchor).unwrap();
        assert_eq!(pivot::status(&ready, anchor), Ok(Status::Current));
        let at = cell(sheet, 1, 2);
        let edited = doc.edit(ready.version(), |tx| {
            edit::set_value(tx, at, CellValue::Number(37500.))
        })?;
        assert_eq!(
            pivot::status(&edited, anchor),
            Ok(Status::SourceChanged(at))
        );
        let stale = reopen(&session.encode(&edited, SaveTarget::NewFile)?, version)?;
        let (_, other) = ids(&stale);
        assert_eq!(pivot::status(&stale, other), Ok(Status::CacheUnavailable));
        assert_eq!(
            workbook::table(stale.model(), other.table)?.value(1, 1),
            CellValue::Number(33000.)
        );
        let fresh = pivot::refresh(doc, &edited, anchor).unwrap();
        assert_eq!(
            session.encode(&fresh, SaveTarget::Original),
            Err(Error::NeedsNewFile)
        );
        let output = session.encode(&fresh, SaveTarget::NewFile)?;
        assert_eq!(part(&output, "mimetype")?, TYPE);
        assert!(part(&output, CONTENT)?.contains(application));
        let current = reopen(&output, version)?;
        let (_, other) = ids(&current);
        let table = workbook::table(current.model(), other.table)?;
        for (row, total) in [(1, 45500.), (2, 12000.), (3, 57500.)] {
            assert_eq!(table.value(row, 1), CellValue::Number(total));
        }
        let deleted = pivot::delete(doc, &fresh, anchor).unwrap();
        let removed = session.encode(&deleted, SaveTarget::NewFile)?;
        assert!(!part(&removed, CONTENT)?.contains("<table:data-pilot-table "));
        let empty = reopen(&removed, version)?;
        let (source, at) = ids(&empty);
        assert!(
            workbook::table(empty.model(), at.table)?
                .pivots()
                .is_empty()
        );
        assert_eq!(
            workbook::table(empty.model(), at.table)?.value(1, 1),
            CellValue::Blank
        );
        assert_eq!(
            workbook::table(empty.model(), source)?.value(1, 2),
            CellValue::Number(37500.)
        );
        let restored = doc.undo(deleted.version())?;
        let again = reopen(&session.encode(&restored, SaveTarget::NewFile)?, version)?;
        assert_eq!(
            pivot::status(&again, ids(&again).1),
            Ok(Status::CacheUnavailable)
        );
    }
    Ok(())
}

#[test]
fn date_groups_selected_page_hidden_members_and_measure_labels_are_bound_to_live_columns()
-> Result<()> {
    for version in VERSIONS {
        let mut session = Session::default();
        let id = session.open_bytes(&sample(version)?)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let (_, anchor) = ids(&start);
        let ready = pivot::refresh(doc, &start, anchor).unwrap();
        let mut spec = pivot::get(&ready, anchor).unwrap().layout.clone();
        spec.rows[0].include = Some(vec![item("A")]);
        let mut month = PivotField::new(3);
        month.group = Some(PivotGroup::Date {
            period: PivotPeriod::Month,
            excel1904: false,
        });
        spec.columns.push(month);
        let mut q = PivotField::new(1);
        q.include = Some(vec![PivotItem::number(2.)?]);
        spec.pages.push(q);
        spec.values.push(PivotMeasure {
            field: 1,
            function: PivotFunction::CountNumbers,
            caption: "C".into(),
        });
        spec.grand_total_caption = Some("N".into());
        let edited = pivot::update(doc, &ready, spec.clone()).unwrap();
        let bytes = session.encode(&edited, SaveTarget::NewFile)?;
        let xml = part(&bytes, CONTENT)?;
        for fragment in [
            r#"table:grouped-by="months""#,
            r#"table:date-start="auto""#,
            r#"table:date-end="auto""#,
            r#"table:step="1""#,
            r#"table:selected-page="2""#,
            r#"table:display="false""#,
            r#"table:function="countnums""#,
            r#"table:is-data-layout-field="true""#,
        ] {
            assert!(xml.contains(fragment), "{version:?} {fragment}");
        }
        let mut next = Session::default();
        let id = next.open_bytes(&bytes)?;
        let doc = next.document(id)?;
        let state = doc.snapshot()?;
        let (_, at) = ids(&state);
        let layout = &pivot::get(&state, at).unwrap().layout;
        assert_eq!(layout.rows, spec.rows);
        assert_eq!(layout.columns, spec.columns);
        assert_eq!(layout.pages, spec.pages);
        assert_eq!(layout.values, spec.values);
        assert_eq!(layout.grand_total_caption, spec.grand_total_caption);
        let fresh = pivot::refresh(doc, &state, at).unwrap();
        let p = pivot::get(&fresh, at).unwrap();
        let output = pivot::summarize(&p.layout, &p.cache).unwrap();
        assert_eq!(output.records, 2);
        assert_eq!(output.value(0, 0, 0), Some(&Value::Number(25000.)));
        assert_eq!(output.value(0, 1, 0), Some(&Value::Number(8000.)));
        assert_eq!(output.value(0, 2, 0), Some(&Value::Number(33000.)));
        assert_eq!(output.value(0, 2, 1), Some(&Value::Number(2.)));
        assert_eq!(
            workbook::table(fresh.model(), at.table)?.value(3, 5),
            CellValue::Number(33000.)
        );
    }
    Ok(())
}

#[test]
fn numeric_intervals_and_manual_groups_with_subtotals_require_odf_13_or_newer() -> Result<()> {
    for version in VERSIONS {
        let bytes = sample(version)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let state = doc.snapshot()?;
        let (_, at) = ids(&state);
        let first = pivot::refresh(doc, &state, at).unwrap();
        let mut spec = pivot::get(&first, at).unwrap().layout.clone();
        spec.rows[0].group = Some(PivotGroup::Items(vec![(
            "AB".into(),
            vec![item("A"), item("B")],
        )]));
        spec.rows[0].subtotal = true;
        let mut quantity = PivotField::new(1);
        quantity.group = Some(PivotGroup::numbers(1., 5., 2.)?);
        spec.rows.push(quantity);
        spec.row_grand_totals = false;
        let grouped = pivot::update(doc, &first, spec.clone()).unwrap();
        let encoded = session.encode(&grouped, SaveTarget::NewFile);
        if version == OdfVersion::V1_2 {
            assert_eq!(encoded, Err(Error::Unrepresentable));
            let previous = doc.undo(grouped.version())?;
            let saved = reopen(&session.encode(&previous, SaveTarget::NewFile)?, version)?;
            assert!(
                pivot::get(&saved, ids(&saved).1).unwrap().layout.rows[0]
                    .group
                    .is_none()
            );
            continue;
        }
        let encoded = encoded?;
        let xml = part(&encoded, CONTENT)?;
        assert!(xml.contains(r#"table:grand-total="column""#));
        assert!(xml.contains(r#"table:start="1" table:end="5" table:step="2""#));
        assert!(xml.contains(r#"table:data-pilot-subtotal table:function="auto""#));
        assert!(xml.contains(r#"table:data-pilot-group table:name="AB""#));
        let current = reopen(&encoded, version)?;
        let (_, at) = ids(&current);
        let read = pivot::get(&current, at).unwrap();
        assert_eq!(read.layout.rows, spec.rows);
        assert!(!read.layout.row_grand_totals);
        assert!(read.layout.column_grand_totals);
        let data = workbook::table(current.model(), at.table)?;
        assert_eq!(data.value(1, 0), CellValue::Text("AB".into()));
        for (r, total) in [(1, 33000.), (2, 12000.), (3, 45000.), (4, 45000.)] {
            assert_eq!(data.value(r, 2), CellValue::Number(total));
        }
    }
    Ok(())
}

#[test]
fn external_or_unknown_semantics_are_preserved_and_cannot_be_materialized_as_a_local_report()
-> Result<()> {
    let bytes = sample(OdfVersion::V1_4Extended)?;
    let original = part(&bytes, CONTENT)?;
    let first = original.find("<table:source-cell-range").unwrap();
    let last = first + original[first..].find("/>").unwrap() + 2;
    let mut external = original.clone();
    external.replace_range(first..last,r#"<table:source-service table:name="A" table:object-name="B" table:source-name="C" table:user-name="D"/>"#);
    let unknown = original.replace(
        "<table:data-pilot-field ",
        r#"<table:data-pilot-field xmlns:x="urn:eoc:test" x:K="A" "#,
    );
    for xml in [external, unknown] {
        let input = with_parts(&bytes, &[(CONTENT, xml.as_bytes())])?;
        let mut session = Session::default();
        let id = session.open_bytes(&input)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let (_, at) = ids(&start);
        assert!(
            start
                .model()
                .diagnostics()
                .any(|d| d.kind == DiagnosticKind::UnsupportedObject)
        );
        assert!(matches!(
            pivot::get(&start, at),
            Err(pivot::Error::Missing(_))
        ));
        assert!(
            doc.edit(start.version(), |tx| edit::set_value(
                tx,
                at,
                CellValue::Blank
            ))
            .is_err()
        );
        let next = doc.edit(start.version(), |tx| {
            edit::set_value(tx, cell(at.table, 7, 7), CellValue::Number(42.))
        })?;
        let saved = session.encode(&next, SaveTarget::NewFile)?;
        let body = part(&saved, CONTENT)?;
        let unchanged = xml.split_once("<table:data-pilot-tables").unwrap().1;
        assert_eq!(
            body.split_once("<table:data-pilot-tables").unwrap().1,
            unchanged
        );
        let reopened = reopen(&saved, OdfVersion::V1_4Extended)?;
        let (_, other) = ids(&reopened);
        assert_eq!(
            workbook::table(reopened.model(), other.table)?.value(7, 7),
            CellValue::Number(42.)
        );
    }
    Ok(())
}

fn same_report(before: &Snapshot, after: &Snapshot) -> Result<()> {
    let (_, first) = ids(before);
    let (source, second) = ids(after);
    let expected = pivot::get(before, first).unwrap();
    let actual = pivot::get(after, second).unwrap();
    let mut bound = expected.layout.clone();
    bound.anchor = second;
    bound.source.table = source;
    assert_eq!(bound, actual.layout);
    assert_eq!(
        actual.output,
        CellRange {
            table: second.table,
            ..expected.output
        }
    );
    let left = workbook::table(before.model(), first.table)?;
    let right = workbook::table(after.model(), second.table)?;
    for row in 0..actual.output.row_count {
        for col in 0..actual.output.column_count {
            assert_eq!(
                left.value(first.row + row, first.column + col),
                right.value(second.row + row, second.column + col),
                "{row},{col}"
            );
        }
    }
    Ok(())
}

#[test]
fn converting_to_xlsx_requires_an_explicit_refresh_and_preserves_the_confirmed_records()
-> Result<()> {
    for version in VERSIONS {
        let bytes = sample(version)?;
        let mut source = Session::default();
        let id = source.open_bytes(&bytes)?;
        let doc = source.document(id)?;
        let original = doc.snapshot()?;
        let (data, anchor) = ids(&original);
        for class in [Strict, Transitional] {
            let missing = source
                .plan_conversion(&original, Xlsx(class))
                .and_then(|plan| plan.encode_confirmed());
            assert_eq!(missing, Err(Error::Unrepresentable));
        }
        assert_eq!(doc.snapshot()?.version(), original.version());
        let changed = doc.edit(original.version(), |tx| {
            edit::set_value(tx, cell(data, 1, 2), CellValue::Number(37500.))
        })?;
        let ready = pivot::refresh(doc, &changed, anchor).unwrap();
        let mut spec = pivot::get(&ready, anchor).unwrap().layout.clone();
        let mut dates = PivotField::new(3);
        dates.group = Some(PivotGroup::Date {
            period: PivotPeriod::Month,
            excel1904: false,
        });
        spec.columns.push(dates);
        spec.values.push(PivotMeasure {
            field: 1,
            function: PivotFunction::Average,
            caption: "Q".into(),
        });
        let before = pivot::update(doc, &ready, spec).unwrap();
        let cached = &pivot::get(&before, anchor).unwrap().cache;
        assert_eq!(cached.value(0, 2), Some(Value::Number(37500.)));
        for class in [Strict, Transitional] {
            let plan = source.plan_conversion(&before, Xlsx(class))?;
            assert!(
                !plan
                    .differences()
                    .iter()
                    .any(|d| matches!(d.subject, eoc::ConversionSubject::PivotCache(_)))
            );
            let xlsx = plan.encode_confirmed()?;
            let records = part(&xlsx, "xl/pivotCache/pivotCacheRecords1.xml")?;
            assert!(records.contains(r#"<n v="37500"/>"#));
            let mut output = Session::default();
            let copy = output.open_bytes(&xlsx)?;
            assert_eq!(output.input(copy)?, Input::Document(Xlsx(class)));
            let converted = output.document(copy)?.snapshot()?;
            same_report(&before, &converted)?;
            let (_, target) = ids(&converted);
            assert_eq!(pivot::status(&converted, target), Ok(Status::Current));
            assert_eq!(&pivot::get(&converted, target).unwrap().cache, cached);
            let live = pivot::get(&converted, target).unwrap();
            let summary = pivot::summarize(&live.layout, &live.cache).unwrap();
            assert_eq!(summary.value(0, 3, 0), Some(&Value::Number(45500.)));
            assert_eq!(summary.value(0, 3, 1), Some(&Value::Number(2.)));
            assert_eq!(summary.value(2, 3, 0), Some(&Value::Number(57500.)));
        }
        assert_eq!(
            pivot::status(&original, anchor),
            Ok(Status::CacheUnavailable)
        );
        assert_eq!(doc.snapshot()?.version(), before.version());
    }
    Ok(())
}

#[test]
fn converting_to_ods_requires_confirmation_for_the_exact_cache_and_keeps_the_stale_output()
-> Result<()> {
    use eoc::{ConversionDifference, ConversionEffect, ConversionSubject};
    let mut origin = Session::default();
    let id = origin.open_bytes(&sample(OdfVersion::V1_4)?)?;
    let doc = origin.document(id)?;
    let raw = doc.snapshot()?;
    let ready = pivot::refresh(doc, &raw, ids(&raw).1).unwrap();
    for class in [Strict, Transitional] {
        let xlsx = origin
            .plan_conversion(&ready, Xlsx(class))?
            .encode_confirmed()?;
        let mut source = Session::default();
        let id = source.open_bytes(&xlsx)?;
        let doc = source.document(id)?;
        let initial = doc.snapshot()?;
        let (table, anchor) = ids(&initial);
        let changed = cell(table, 1, 2);
        let stale = doc.edit(initial.version(), |tx| {
            edit::set_value(tx, changed, CellValue::Number(37500.))
        })?;
        assert_eq!(
            pivot::status(&stale, anchor),
            Ok(Status::SourceChanged(changed))
        );
        let lost = ConversionDifference {
            subject: ConversionSubject::PivotCache(anchor),
            effect: ConversionEffect::Discard,
        };
        for version in VERSIONS {
            let plan = source.plan_conversion(&stale, Ods(version))?;
            let caches = plan
                .differences()
                .iter()
                .filter(|d| matches!(d.subject, ConversionSubject::PivotCache(_)))
                .collect::<Vec<_>>();
            assert_eq!(caches, [&lost]);
            assert!(plan.requires_confirmation());
            assert_eq!(plan.encode(), Err(Error::ConfirmationRequired));
            let bytes = plan.encode_confirmed()?;
            let xml = part(&bytes, CONTENT)?;
            assert!(xml.contains("<table:data-pilot-table ") && !xml.contains("application-data"));
            let mut target = Session::default();
            let id = target.open_bytes(&bytes)?;
            assert_eq!(target.input(id)?, Input::Document(Ods(version)));
            let copy = target.document(id)?;
            let saved = copy.snapshot()?;
            same_report(&stale, &saved)?;
            let (sheet, at) = ids(&saved);
            assert_eq!(pivot::status(&saved, at), Ok(Status::CacheUnavailable));
            assert_eq!(
                workbook::table(saved.model(), sheet)?.value(1, 2),
                CellValue::Number(37500.)
            );
            assert_eq!(
                workbook::table(saved.model(), at.table)?.value(1, 1),
                CellValue::Number(33000.)
            );
            let refreshed = pivot::refresh(copy, &saved, at).unwrap();
            assert_eq!(pivot::status(&refreshed, at), Ok(Status::Current));
            assert_eq!(
                workbook::table(refreshed.model(), at.table)?.value(1, 1),
                CellValue::Number(45500.)
            );
        }
        assert_eq!(doc.snapshot()?.version(), stale.version());
        assert_eq!(
            pivot::status(&stale, anchor),
            Ok(Status::SourceChanged(changed))
        );
    }
    Ok(())
}

fn recompute(doc: &eoc_model::Document) -> Result<Snapshot> {
    use eoc::table::calculation::{Calculator, Command};
    use eoc::table::eval::Context;
    let context = Context {
        now: 45_888.,
        seed: 7,
        cell_limit: 65_536,
    };
    let report = Calculator::default()
        .calculate(doc, doc.snapshot()?.version(), Command::Full, context)
        .unwrap();
    assert!(report.failures.is_empty());
    Ok(report.snapshot)
}

#[test]
fn recalculated_ods_materialization_keeps_the_formula_cache_and_the_last_explicit_pivot_refresh_independent()
-> Result<()> {
    for version in VERSIONS {
        let mut source = Session::default();
        let id = source.open_bytes(&sample(version)?)?;
        let doc = source.document(id)?;
        let initial = doc.snapshot()?;
        let (sheet, anchor) = ids(&initial);
        let formula = cell(sheet, 1, 2);
        let quantity = cell(sheet, 1, 1);
        let input = doc.edit(initial.version(), |tx| {
            edit::set_value(tx, formula, CellValue::Formula("=B2*12500".into()))
        })?;
        assert!(
            matches!(pivot::refresh(doc,&input,anchor),Err(pivot::Error::Model(ModelError::UnconfirmedCell(at))) if at==formula)
        );
        let computed = recompute(doc)?;
        assert_eq!(
            computed.confirmed_result(formula),
            Some(&Value::Number(25000.))
        );
        assert_eq!(
            pivot::status(&computed, anchor),
            Ok(Status::CacheUnavailable)
        );
        assert_eq!(
            source
                .plan_conversion(&computed, Xlsx(Strict))
                .and_then(|plan| plan.encode_confirmed()),
            Err(Error::Unrepresentable)
        );
        let first = pivot::refresh(doc, &computed, anchor).unwrap();
        let changed = doc.edit(first.version(), |tx| {
            edit::set_value(tx, quantity, CellValue::Number(3.))
        })?;
        assert!(
            matches!(pivot::refresh(doc,&changed,anchor),Err(pivot::Error::Model(ModelError::UnconfirmedCell(at))) if at==formula)
        );
        let stale = recompute(doc)?;
        assert_eq!(
            stale.confirmed_result(formula),
            Some(&Value::Number(37500.))
        );
        assert_eq!(stale.model().formula_cache(formula), None);
        assert!(stale.calculated_cells().any(|(at, _)| at == formula));
        assert_eq!(
            pivot::status(&stale, anchor),
            Ok(Status::SourceChanged(quantity))
        );
        let preserved = source.plan_conversion(&stale, Xlsx(Strict))?;
        let refreshed = pivot::refresh(doc, &stale, anchor).unwrap();
        assert_eq!(
            workbook::table(refreshed.model(), anchor.table)?.value(1, 1),
            CellValue::Number(45500.)
        );
        let fresh = recompute(doc)?;
        assert_eq!(pivot::status(&fresh, anchor), Ok(Status::Current));
        let updated = source.plan_conversion(&fresh, Xlsx(Transitional))?;
        for (plan, expected, price, total) in [
            (preserved, &stale, 25000., 33000.),
            (updated, &fresh, 37500., 45500.),
        ] {
            assert_eq!(plan.snapshot().version(), expected.version());
            let bytes = plan.encode_confirmed()?;
            let mut target = Session::default();
            let key = target.open_bytes(&bytes)?;
            assert_eq!(target.input(key)?, Input::Document(plan.target()));
            let copied = target.document(key)?;
            let saved = copied.snapshot()?;
            same_report(expected, &saved)?;
            let (data, at) = ids(&saved);
            let source_cell = cell(data, 1, 2);
            assert_eq!(
                workbook::table(saved.model(), data)?.formula(1, 2),
                Some("=B2*12500")
            );
            assert_eq!(
                saved.model().formula_cache(source_cell),
                Some(&Value::Number(37500.))
            );
            assert_eq!(saved.confirmed_result(source_cell), None);
            let report = pivot::get(&saved, at).unwrap();
            assert_eq!(report.cache.value(0, 2), Some(Value::Number(price)));
            assert_eq!(
                workbook::table(saved.model(), at.table)?.value(1, 1),
                CellValue::Number(total)
            );
            let checked = recompute(copied)?;
            let status = if expected.version() == fresh.version() {
                Status::Current
            } else {
                Status::SourceChanged(cell(data, 1, 1))
            };
            assert_eq!(pivot::status(&checked, at), Ok(status));
        }
        assert_eq!(doc.snapshot()?.version(), fresh.version());
        assert_eq!(
            pivot::get(&stale, anchor).unwrap().cache.value(0, 2),
            Some(Value::Number(25000.))
        );
    }
    Ok(())
}
