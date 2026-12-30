use super::*;
use eoc::model::{
    AutoFilter, CalculatedValue, CellAddress, CellValue, Document, FilterColumn, FilterCondition,
    StructuredTable,
};
use eoc::table::{
    calculation::{Calculator, Command},
    edit,
    eval::Context,
    organize::{FILTER_DATABASE, apply_filter, clear_filter, filter_database, reapply_filters},
    workbook,
};

const BOOK: &str = "xl/workbook.xml";
const WORKSHEET: &str = "xl/worksheets/sheet1.xml";
const DEFINITION: &str = "xl/tables/table1.xml";

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn convert(session: &Session, snapshot: &Snapshot, target: FileFormat) -> Result<Vec<u8>> {
    session
        .plan_conversion(snapshot, target)?
        .encode_confirmed()
}

fn opened(bytes: &[u8], format: FileFormat) -> Result<Snapshot> {
    let (package, doc) = Package::open(bytes)?;
    assert_eq!(package.input(), Input::Document(format));
    Ok(doc.snapshot()?)
}

fn filtered(format: FileFormat) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.open_bytes(&ods_filters::sample(format)?)?;
    let doc = session.document(id)?;
    let input = doc.snapshot()?;
    let sheet = input.model().order()[0];
    let state = doc.edit(input.version(), |tx| {
        edit::set_value(tx, at(sheet, 0, 0), CellValue::Text("001".into()))?;
        edit::set_value(tx, at(sheet, 2, 3), CellValue::Number(42.))?;
        edit::set_value(tx, at(sheet, 8, 1), CellValue::Text("B".into()))?;
        edit::set_value(tx, at(sheet, 8, 2), CellValue::Number(17.))
    })?;
    let bytes = session.encode(&state, SaveTarget::NewFile)?;
    ods_filters::inspect(&bytes)?;
    Ok(bytes)
}

fn check_rows(snapshot: &Snapshot, first: f64, excluded: &[std::ops::Range<u32>]) -> Result<()> {
    let id = snapshot.model().order()[0];
    let table = workbook::table(snapshot.model(), id)?;
    if excluded.is_empty() {
        assert!(table.filters().is_empty());
    } else {
        let expected = AutoFilter {
            table_id: None,
            rows: 1..8,
            columns: 1..3,
            criteria: ods_filters::criteria(),
            excluded: excluded.to_vec(),
        };
        assert_eq!(table.filters(), &[expected]);
    }
    let rows = &table.grid().unwrap().rows;
    assert!(rows.hidden().eq([4..5, 9..10]));
    assert!(rows.filtered().eq(excluded.iter().cloned()));
    for row in 0..11 {
        let automatic = excluded.iter().any(|range| range.contains(&row));
        assert_eq!(table.is_filtered_out(row), automatic);
        assert_eq!(rows.is_hidden(row), automatic || matches!(row, 4 | 9));
    }
    assert_eq!(table.value(0, 0), CellValue::Text("001".into()));
    assert_eq!(table.value(1, 1), CellValue::Text("Key".into()));
    assert_eq!(table.value(1, 2), CellValue::Text("N".into()));
    assert_eq!(table.value(2, 3), CellValue::Number(42.));
    for (row, key, n) in [
        (2, "A", first),
        (3, "B", 4.),
        (4, "A&B", 3.),
        (5, "", 2.),
        (6, "A", 10.),
        (7, "C", 5.),
        (8, "B", 17.),
    ] {
        let key = if key.is_empty() {
            CellValue::Blank
        } else {
            CellValue::Text(key.into())
        };
        assert_eq!(table.value(row, 1), key);
        assert_eq!(table.value(row, 2), CellValue::Number(n));
    }
    Ok(())
}

fn check_xml(bytes: &[u8], active: bool) -> Result<()> {
    let xml = part(bytes, WORKSHEET)?;
    let tree = roxmltree::Document::parse(&xml).map_err(|_| Error::InvalidXml)?;
    let hidden = tree
        .descendants()
        .filter(|n| n.has_tag_name("row") && matches!(n.attribute("hidden"), Some("1" | "true")))
        .map(|n| n.attribute("r").unwrap())
        .collect::<Vec<_>>();
    let filter = tree.descendants().find(|n| n.has_tag_name("autoFilter"));
    if active {
        assert_eq!(hidden, ["3", "4", "5", "7", "8", "10"]);
        let filter = filter.unwrap();
        assert_eq!(filter.attribute("ref"), Some("B2:C8"));
        assert!(
            filter
                .descendants()
                .filter(|n| n.has_tag_name("filterColumn"))
                .map(|n| n.attribute("colId").unwrap())
                .eq(["0", "1"])
        );
        assert!(
            filter
                .descendants()
                .filter(|n| n.has_tag_name("filter"))
                .map(|n| n.attribute("val").unwrap())
                .eq(["A", "A&B"])
        );
        assert!(
            filter
                .descendants()
                .any(|n| n.has_tag_name("filters") && n.attribute("blank") == Some("1"))
        );
        assert!(
            filter
                .descendants()
                .filter(|n| n.has_tag_name("customFilter"))
                .map(|n| (
                    n.attribute("operator").unwrap(),
                    n.attribute("val").unwrap()
                ))
                .eq([("greaterThanOrEqual", "2"), ("lessThan", "8")])
        );
    } else {
        assert_eq!(hidden, ["5", "10"]);
        assert!(filter.is_none());
        assert!(!xml.contains(r#"filterMode="1""#));
    }
    Ok(())
}

#[test]
fn ods_through_both_xlsx_profiles_keeps_filter_conditions_and_manual_rows_separate() -> Result<()> {
    for format in formats().filter(|f| matches!(f, Ods(_))) {
        let bytes = filtered(format)?;
        let mut source = Session::default();
        let id = source.open_bytes(&bytes)?;
        let original = source.document(id)?.snapshot()?;
        check_rows(&original, 1., &[2..4, 6..8])?;
        for class in [Strict, Transitional] {
            let xlsx = convert(&source, &original, Xlsx(class))?;
            check_xml(&xlsx, true)?;
            let mut middle = Session::default();
            let key = middle.open_bytes(&xlsx)?;
            assert_eq!(middle.input(key)?, Input::Document(Xlsx(class)));
            let inside = middle.document(key)?.snapshot()?;
            check_rows(&inside, 1., &[2..4, 6..8])?;
            let ods = convert(&middle, &inside, format)?;
            ods_filters::inspect(&ods)?;
            let mut target = Session::default();
            let key = target.open_bytes(&ods)?;
            assert_eq!(target.input(key)?, Input::Document(format));
            let doc = target.document(key)?;
            let returned = doc.snapshot()?;
            check_rows(&returned, 1., &[2..4, 6..8])?;
            let sheet = returned.model().order()[0];
            let changed = doc.edit(returned.version(), |tx| {
                edit::set_value(tx, at(sheet, 2, 2), CellValue::Number(3.))
            })?;
            let applied = reapply_filters(doc, &changed, sheet)?;
            check_rows(&applied, 3., &[3..4, 6..8])?;
            let cleared = clear_filter(doc, &applied, sheet, None)?;
            check_rows(&cleared, 3., &[])?;
            let saved = target.encode(&cleared, SaveTarget::NewFile)?;
            check_rows(&opened(&saved, format)?, 3., &[])?;
            let xml = part(&saved, "content.xml")?;
            assert!(!xml.contains("filter-condition") && !xml.contains(r#"visibility="filter""#));
            let clean = convert(&target, &cleared, Xlsx(class))?;
            check_xml(&clean, false)?;
            check_rows(&opened(&clean, Xlsx(class))?, 3., &[])?;
            let restored = doc.undo(cleared.version())?;
            check_rows(&restored, 3., &[3..4, 6..8])?;
            check_rows(
                &opened(&convert(&target, &restored, Xlsx(class))?, Xlsx(class))?,
                3.,
                &[3..4, 6..8],
            )?;
        }
        assert_eq!(
            source.document(id)?.snapshot()?.version(),
            original.version()
        );
        check_rows(&original, 1., &[2..4, 6..8])?;
    }
    Ok(())
}

fn native_names(bytes: &[u8], entries: &str) -> Result<Vec<u8>> {
    let xml = part(bytes, BOOK)?;
    assert!(!xml.contains("<definedNames"));
    let block = format!("</sheets><definedNames>{entries}</definedNames>");
    let named = xml.replacen("</sheets>", &block, 1);
    assert_ne!(named, xml);
    with_parts(bytes, &[(BOOK, named.as_bytes())])
}

fn filtered_xlsx(class: Conformance) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.open_bytes(&filtered(Ods(OdfVersion::V1_4))?)?;
    convert(&session, &session.document(id)?.snapshot()?, Xlsx(class))
}

#[test]
fn the_local_hidden_database_maps_to_one_database_range_and_a_visible_name_survives() -> Result<()>
{
    for class in [Strict, Transitional] {
        let bytes = filtered_xlsx(class)?;
        let binding = format!(
            r#"<definedName name="{FILTER_DATABASE}" localSheetId="0" hidden="1">'Sheet1'!$B$2:$C$8</definedName><definedName name="Tax">7</definedName>"#
        );
        let bytes = native_names(&bytes, &binding)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let snapshot = session.document(id)?.snapshot()?;
        let sheet = snapshot.model().order()[0];
        assert!(
            snapshot
                .model()
                .defined_name_hidden(Some(sheet), FILTER_DATABASE)
        );
        assert_eq!(
            filter_database(snapshot.model(), sheet)?,
            Some(ods_filters::area(sheet))
        );
        for format in formats().filter(|f| matches!(f, Ods(_))) {
            let converted = convert(&session, &snapshot, format)?;
            ods_filters::inspect(&converted)?;
            let xml = part(&converted, "content.xml")?;
            assert!(!xml.contains(FILTER_DATABASE));
            let tree = roxmltree::Document::parse(&xml).unwrap();
            assert_eq!(
                tree.descendants()
                    .filter(|n| n.has_tag_name("database-range"))
                    .count(),
                1
            );
            let out = opened(&converted, format)?;
            check_rows(&out, 1., &[2..4, 6..8])?;
            let model = out.model();
            assert_eq!(model.defined_names().count(), 1);
            assert_eq!(model.defined_name(None, "Tax").unwrap().formula, "=7");
            assert!(!model.defined_name_hidden(None, "Tax"));
            assert!(
                model
                    .defined_name(Some(model.order()[0]), FILTER_DATABASE)
                    .is_none()
            );
            assert!(model.defined_name(None, FILTER_DATABASE).is_none());
            assert_eq!(filter_database(model, model.order()[0])?, None);
        }
        assert_eq!(session.encode(&snapshot, SaveTarget::NewFile)?, bytes);
    }
    Ok(())
}

#[test]
fn unresolved_or_unrelated_hidden_names_cannot_be_exported_as_visible_names() -> Result<()> {
    for class in [Strict, Transitional] {
        let bytes = filtered_xlsx(class)?;
        let local = |reference: &str| {
            format!(
                r#"<definedName name="{FILTER_DATABASE}" localSheetId="0" hidden="true">{reference}</definedName>"#
            )
        };
        let correct = local("Sheet1!$B$2:$C$8");
        for binding in [
            local("Sheet1!$B$2:$C$7"),
            local("Sheet1!B2:C8"),
            local("$B$2:$C$8"),
            format!(
                r#"<definedName name="{FILTER_DATABASE}" hidden="1">Sheet1!$B$2:$C$8</definedName>"#
            ),
            format!(
                r#"{correct}<definedName name="Tax" localSheetId="0" hidden="1">Sheet1!$B$2:$C$8</definedName>"#
            ),
        ] {
            let input = native_names(&bytes, &binding)?;
            let mut session = Session::default();
            let id = session.open_bytes(&input)?;
            let before = session.document(id)?.snapshot()?;
            check_rows(&before, 1., &[2..4, 6..8])?;
            for format in formats().filter(|f| matches!(f, Ods(_))) {
                assert_eq!(
                    convert(&session, &before, format),
                    Err(Error::Unrepresentable),
                    "{binding}"
                );
            }
            assert_eq!(
                session.document(id)?.snapshot()?.version(),
                before.version()
            );
            assert_eq!(session.encode(&before, SaveTarget::NewFile)?, input);
        }
    }
    Ok(())
}

fn calculate(doc: &Document, base: &Snapshot) -> Snapshot {
    let context = Context {
        now: 45_123.75,
        seed: 31,
        cell_limit: 512,
    };
    let result = Calculator::default()
        .calculate(doc, base.version(), Command::Full, context)
        .unwrap();
    assert!(result.failures.is_empty() && result.cycles.is_empty());
    result.snapshot
}

fn only_three() -> FilterColumn {
    FilterColumn {
        column: 0,
        condition: FilterCondition::Values {
            items: vec!["3".into()],
            blank: false,
        },
    }
}

fn sales(snapshot: &Snapshot, definition: &StructuredTable, filtered: bool) -> Result<()> {
    let model = snapshot.model();
    let (sheet, actual) = model.structured_table("Sales").unwrap();
    assert_eq!(actual, definition);
    let table = workbook::table(model, sheet)?;
    if filtered {
        let filter = AutoFilter {
            table_id: Some(definition.id),
            rows: 1..4,
            columns: 1..4,
            criteria: vec![only_three()],
            excluded: std::iter::once(2..3).collect(),
        };
        assert_eq!(table.filters(), &[filter]);
    } else {
        assert!(table.filters().is_empty());
    }
    assert_eq!(table.is_filtered_out(2), filtered);
    for row in [1, 3, 4] {
        assert!(!table.is_filtered_out(row));
    }
    assert_eq!(table.value(1, 1), CellValue::Text("Qty".into()));
    assert_eq!(table.value(1, 2), CellValue::Text("Price".into()));
    assert_eq!(table.value(1, 3), CellValue::Text("Amount".into()));
    assert_eq!(table.value(4, 1), CellValue::Text("Qty".into()));
    assert_eq!(table.formula(4, 2), Some("=AVERAGE([Price])"));
    assert_eq!(table.formula(4, 3), Some("=SUBTOTAL(109,[Amount])"));
    assert_eq!(table.formula(0, 7), Some("=SUM(Sales[Amount])"));
    let sum = if filtered { 21. } else { 31. };
    for (r, c, v) in [
        (2, 3, 10.),
        (3, 3, 21.),
        (4, 2, 6.),
        (4, 3, sum),
        (0, 7, 31.),
    ] {
        assert_eq!(
            model.formula_cache(at(sheet, r, c)),
            Some(&CalculatedValue::Number(v)),
            "{r},{c}"
        );
    }
    Ok(())
}

#[test]
fn strict_and_transitional_keep_the_active_filter_on_the_table_and_recalculate_the_subtotal()
-> Result<()> {
    for (source, target) in [(Strict, Transitional), (Transitional, Strict)] {
        let (package, table) = structured::sample(source)?;
        let mut session = Session::default();
        let id = session.open_bytes(&package)?;
        let doc = session.document(id)?;
        let initial = doc.snapshot()?;
        sales(&initial, &table, false)?;
        let sheet = initial.model().order()[0];
        let applied = apply_filter(doc, &initial, table.filter_range(sheet), vec![only_three()])?;
        let current = calculate(doc, &applied);
        assert_eq!(
            current.confirmed_result(at(sheet, 4, 3)),
            Some(&CalculatedValue::Number(21.))
        );
        let converted = convert(&session, &current, Xlsx(target))?;
        structured::check_package(&converted, target, &table)?;
        let worksheet = part(&converted, WORKSHEET)?;
        assert!(!worksheet.contains("<autoFilter"));
        assert!(worksheet.contains(r#"filterMode="1""#));
        let body = part(&converted, DEFINITION)?;
        let xml = roxmltree::Document::parse(&body).unwrap();
        let criteria = xml
            .descendants()
            .find(|n| n.has_tag_name("filterColumn"))
            .unwrap();
        assert_eq!(criteria.attribute("colId"), Some("0"));
        assert!(
            criteria
                .descendants()
                .any(|n| n.has_tag_name("filter") && n.attribute("val") == Some("3"))
        );
        let mut copy = Session::default();
        let key = copy.open_bytes(&converted)?;
        assert_eq!(copy.input(key)?, Input::Document(Xlsx(target)));
        let document = copy.document(key)?;
        let before = document.snapshot()?;
        sales(&before, &table, true)?;
        let id = before.model().order()[0];
        let cleared = clear_filter(document, &before, id, Some(table.id))?;
        let visible = calculate(document, &cleared);
        assert_eq!(
            visible.confirmed_result(at(id, 4, 3)),
            Some(&CalculatedValue::Number(31.))
        );
        let returned = convert(&copy, &visible, Xlsx(source))?;
        structured::check_package(&returned, source, &table)?;
        assert!(!part(&returned, DEFINITION)?.contains("<filterColumn"));
        sales(&opened(&returned, Xlsx(source))?, &table, false)?;
        assert_eq!(doc.snapshot()?.version(), current.version());
    }
    Ok(())
}

#[test]
fn a_structured_table_is_never_silently_flattened_to_an_ods_database_range() -> Result<()> {
    for class in [Strict, Transitional] {
        let (package, table) = structured::sample(class)?;
        let mut session = Session::default();
        let id = session.open_bytes(&package)?;
        let doc = session.document(id)?;
        let initial = doc.snapshot()?;
        let sheet = initial.model().order()[0];
        let active = apply_filter(doc, &initial, table.filter_range(sheet), vec![only_three()])?;
        for state in [&initial, &active] {
            for format in formats().filter(|f| matches!(f, Ods(_))) {
                assert_eq!(
                    convert(&session, state, format),
                    Err(Error::Unrepresentable)
                );
            }
        }
        assert_eq!(doc.snapshot()?.version(), active.version());
        assert_eq!(session.encode(&initial, SaveTarget::NewFile)?, package);
    }
    Ok(())
}
