use super::*;
use eoc::model::{
    AutoFilter, CellAddress, CellRange, CellValue, FilterColumn, FilterCondition, FilterCriterion,
    FilterOperator,
};
use eoc::table::{
    edit,
    organize::{apply_filter, clear_filter, reapply_filters},
    structured, workbook,
};

const PATH: &str = "xl/worksheets/sheet1.xml";
const EXTRA: &str = r#"<!--2--><extLst><ext uri="{00000000-0000-0000-0000-000000000001}"><v:x xmlns:v="urn:first" a="1"/></ext></extLst>"#;

fn cell(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn region(table: ObjectId) -> CellRange {
    CellRange {
        table,
        first_row: 1,
        first_column: 1,
        row_count: 7,
        column_count: 2,
    }
}

fn tests() -> Vec<FilterColumn> {
    vec![
        FilterColumn {
            column: 0,
            condition: FilterCondition::Values {
                items: vec!["形式".into()],
                blank: true,
            },
        },
        FilterColumn {
            column: 1,
            condition: FilterCondition::Custom {
                first: FilterCriterion {
                    operator: FilterOperator::GreaterOrEqual,
                    value: "2".into(),
                },
                second: Some(FilterCriterion {
                    operator: FilterOperator::Less,
                    value: "5".into(),
                }),
                and: true,
            },
        },
    ]
}

fn definition(bytes: &[u8]) -> Result<(String, String)> {
    let mut zip = ZipArchive::new(Cursor::new(bytes))?;
    for i in 0..zip.len() {
        let mut item = zip.by_index(i)?;
        if item.name()?.starts_with("xl/") && item.name()?.ends_with(".xml") {
            let mut xml = String::new();
            item.read_to_string(&mut xml)?;
            if xml.contains("<table ") && xml.contains("displayName=") {
                return Ok((item.name()?.into_owned(), xml));
            }
        }
    }
    panic!()
}

fn source(class: Conformance, as_table: bool) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(Xlsx(class))?;
    let doc = session.document(id)?;
    let empty = doc.snapshot()?;
    let sheet = empty.model().order()[0];
    let state = doc.edit(empty.version(), |tx| {
        edit::set_value(tx, cell(sheet, 1, 1), CellValue::Text("EOC".into()))?;
        edit::set_value(tx, cell(sheet, 1, 2), CellValue::Text("形式".into()))?;
        for (r, key, value) in [
            (2, "形式", 1.),
            (3, "形式", 2.),
            (4, "形势", 3.),
            (5, "形式", 4.),
            (6, "", 4.),
            (7, "形式", 5.),
        ] {
            if !key.is_empty() {
                edit::set_value(tx, cell(sheet, r, 1), CellValue::Text(key.into()))?;
            }
            edit::set_value(tx, cell(sheet, r, 2), CellValue::Number(value))?;
        }
        edit::configure(tx, sheet, |grid| {
            grid.rows.set_hidden(3..4, true)?;
            grid.rows.set_hidden(10..11, true)
        })?;
        if as_table {
            structured::create(tx, region(sheet), "Tax")?;
        }
        Ok(())
    })?;
    let bytes = session.encode(&state, SaveTarget::NewFile)?;
    let worksheet = part(&bytes, PATH)?.replace("</worksheet>", &format!("{EXTRA}</worksheet>"));
    if as_table {
        let (path, xml) = definition(&bytes)?;
        let annotated = xml.replace("</table>", "<!--3--></table>");
        return with_parts(
            &bytes,
            &[(PATH, worksheet.as_bytes()), (&path, annotated.as_bytes())],
        );
    }
    with_parts(&bytes, &[(PATH, worksheet.as_bytes())])
}

fn hidden(xml: &str) -> Vec<u32> {
    let tree = roxmltree::Document::parse(xml).unwrap();
    tree.descendants()
        .filter(|n| n.has_tag_name("row") && matches!(n.attribute("hidden"), Some("1" | "true")))
        .map(|n| n.attribute("r").unwrap().parse::<u32>().unwrap())
        .collect()
}

fn check(snapshot: &Snapshot, filter: Option<&AutoFilter>) -> Result<()> {
    let key = snapshot.model().order()[0];
    let sheet = workbook::table(snapshot.model(), key)?;
    assert_eq!(
        sheet.filters(),
        filter.map_or(&[][..], std::slice::from_ref)
    );
    let tracks = &sheet.grid().unwrap().rows;
    assert_eq!(tracks.hidden().collect::<Vec<_>>(), [3..4, 10..11]);
    for row in 0..12 {
        let expected = filter.is_some_and(|f| f.excluded.iter().any(|r| r.contains(&row)));
        assert_eq!(sheet.is_filtered_out(row), expected);
        assert_eq!(tracks.is_hidden(row), expected || matches!(row, 3 | 10));
    }
    Ok(())
}

fn verify(xml: &str) {
    for value in [
        r#"ref="B2:C8""#,
        r#"colId="0""#,
        r#"colId="1""#,
        r#"blank="1""#,
        r#"val="形式""#,
        r#"and="1""#,
        r#"operator="greaterThanOrEqual""#,
        r#"operator="lessThan""#,
    ] {
        assert!(xml.contains(value), "{value}");
    }
}

fn other_profile(session: &Session, state: &Snapshot, class: Conformance) -> Result<Vec<u8>> {
    let target = match class {
        Strict => Transitional,
        Transitional => Strict,
    };
    session
        .plan_conversion(state, Xlsx(target))?
        .encode_confirmed()
}

fn reject_visibility(session: &Session, state: &Snapshot, class: Conformance) -> Result<()> {
    assert_eq!(
        session.encode(state, SaveTarget::NewFile),
        Err(Error::Unrepresentable)
    );
    assert_eq!(
        other_profile(session, state, class),
        Err(Error::Unrepresentable)
    );
    let current = session.document(state.version().document)?.snapshot()?;
    assert_eq!(current.version(), state.version());
    let id = state.model().order()[0];
    assert_eq!(
        workbook::table(current.model(), id)?,
        workbook::table(state.model(), id)?
    );
    Ok(())
}

fn roundtrip(class: Conformance, as_table: bool) -> Result<()> {
    let original = source(class, as_table)?;
    let mut session = Session::default();
    let id = session.open_bytes(&original)?;
    let doc = session.document(id)?;
    let start = doc.snapshot()?;
    let sheet = start.model().order()[0];
    let table = workbook::table(start.model(), sheet)?;
    let owner = as_table.then(|| table.structured_tables()[0].id);
    check(&start, None)?;
    let mut filter = AutoFilter {
        table_id: owner,
        rows: 1..8,
        columns: 1..3,
        criteria: tests(),
        excluded: vec![2..3, 4..5, 7..8],
    };
    let applied = apply_filter(doc, &start, region(sheet), tests())?;
    check(&applied, Some(&filter))?;
    let encoded = session.encode(&applied, SaveTarget::NewFile)?;
    let worksheet = part(&encoded, PATH)?;
    assert!(worksheet.contains(EXTRA));
    assert!(worksheet.contains(r#"filterMode="1""#));
    assert_eq!(hidden(&worksheet), [3, 4, 5, 8, 11]);
    if as_table {
        assert!(!worksheet.contains("<autoFilter"));
        let (_, xml) = definition(&encoded)?;
        assert!(xml.contains("<!--3-->"));
        verify(&xml);
    } else {
        assert!(worksheet.find("<autoFilter").unwrap() > worksheet.find("</sheetData>").unwrap());
        verify(&worksheet);
    }
    let restored = doc.undo(applied.version())?;
    assert_eq!(session.encode(&restored, SaveTarget::NewFile)?, original);
    let again = doc.redo(restored.version())?;
    check(&again, Some(&filter))?;
    let id = session.open_bytes(&encoded)?;
    let doc = session.document(id)?;
    let saved = doc.snapshot()?;
    let sheet = saved.model().order()[0];
    check(&saved, Some(&filter))?;
    assert_eq!(session.encode(&saved, SaveTarget::NewFile)?, encoded);
    let changed = doc.edit(saved.version(), |tx| {
        edit::set_value(tx, cell(sheet, 2, 2), CellValue::Number(3.))
    })?;
    reject_visibility(&session, &changed, class)?;
    check(&changed, Some(&filter))?;
    assert!(reapply_filters(doc, &saved, sheet).is_err());
    assert_eq!(doc.snapshot()?.version(), changed.version());
    let updated = reapply_filters(doc, &changed, sheet)?;
    filter.excluded.remove(0);
    check(&updated, Some(&filter))?;
    let bytes = session.encode(&updated, SaveTarget::NewFile)?;
    assert_eq!(hidden(&part(&bytes, PATH)?), [4, 5, 8, 11]);
    let id = session.open_bytes(&bytes)?;
    let doc = session.document(id)?;
    let reopened = doc.snapshot()?;
    check(&reopened, Some(&filter))?;
    let sheet = reopened.model().order()[0];
    let cleared = clear_filter(doc, &reopened, sheet, owner)?;
    check(&cleared, None)?;
    let bytes = session.encode(&cleared, SaveTarget::NewFile)?;
    let xml = part(&bytes, PATH)?;
    assert!(xml.contains(EXTRA));
    assert_eq!(hidden(&xml), [4, 11]);
    assert!(!xml.contains(r#"filterMode="1""#));
    assert!(!xml.contains("<autoFilter"));
    if as_table {
        let (_, xml) = definition(&bytes)?;
        assert!(xml.contains("<!--3-->"));
        assert!(xml.contains("<autoFilter"));
        assert!(!xml.contains("<filterColumn"));
    }
    let id = session.open_bytes(&bytes)?;
    let saved = session.document(id)?.snapshot()?;
    check(&saved, None)?;
    let table = workbook::table(saved.model(), saved.model().order()[0])?;
    assert_eq!(table.value(2, 2), CellValue::Number(3.));
    assert_eq!(table.structured_tables().len(), usize::from(as_table));
    Ok(())
}

#[test]
fn worksheet_filter_keeps_manual_hidden_rows_when_reapplied_and_cleared() -> Result<()> {
    for class in [Strict, Transitional] {
        roundtrip(class, false)?;
    }
    Ok(())
}

#[test]
fn structured_filter_lives_in_its_own_part_and_clear_keeps_the_table_header() -> Result<()> {
    for class in [Strict, Transitional] {
        roundtrip(class, true)?;
    }
    Ok(())
}

#[test]
fn manual_rows_cannot_be_reclassified_or_lost_to_an_overlapping_filter() -> Result<()> {
    for class in [Strict, Transitional] {
        for as_table in [false, true] {
            let mut session = Session::default();
            let file = session.open_bytes(&source(class, as_table)?)?;
            let doc = session.document(file)?;
            let start = doc.snapshot()?;
            let applied = apply_filter(doc, &start, region(start.model().order()[0]), tests())?;
            let bytes = session.encode(&applied, SaveTarget::NewFile)?;
            let file = session.open_bytes(&bytes)?;
            let doc = session.document(file)?;
            let saved = doc.snapshot()?;
            let sheet = saved.model().order()[0];
            let filter = &workbook::table(saved.model(), sheet)?.filters()[0];
            assert_eq!(filter.table_id.is_some(), as_table);
            assert_eq!(filter.excluded, [2..3, 4..5, 7..8]);
            check(&saved, Some(filter))?;

            let changed = doc.edit(saved.version(), |tx| {
                edit::set_value(tx, cell(sheet, 3, 2), CellValue::Number(1.))
            })?;
            check(&changed, Some(filter))?;
            reject_visibility(&session, &changed, class)?;
            let both = reapply_filters(doc, &changed, sheet)?;
            let mut overlapping = filter.clone();
            overlapping.excluded = vec![2..5, 7..8];
            check(&both, Some(&overlapping))?;
            reject_visibility(&session, &both, class)?;
            let undo = doc.undo(both.version())?;
            check(&undo, Some(filter))?;
            let restored = doc.undo(undo.version())?;
            assert_eq!(session.encode(&restored, SaveTarget::NewFile)?, bytes);

            let manual = doc.edit(restored.version(), |tx| {
                edit::configure(tx, sheet, |grid| grid.rows.set_hidden(2..3, true))
            })?;
            let table = workbook::table(manual.model(), sheet)?;
            assert!(table.grid().unwrap().rows.hidden().eq([2..4, 10..11]));
            assert!(table.is_filtered_out(2));
            reject_visibility(&session, &manual, class)?;
            let restored = doc.undo(manual.version())?;
            assert_eq!(session.encode(&restored, SaveTarget::NewFile)?, bytes);

            let compatible = doc.edit(restored.version(), |tx| {
                edit::set_value(tx, cell(sheet, 2, 2), CellValue::Number(0.))?;
                edit::set_value(tx, cell(sheet, 3, 2), CellValue::Number(4.))
            })?;
            for output in [
                session.encode(&compatible, SaveTarget::NewFile)?,
                other_profile(&session, &compatible, class)?,
            ] {
                assert_eq!(hidden(&part(&output, PATH)?), [3, 4, 5, 8, 11]);
                let (_, reopened) = Package::open(&output)?;
                let current = reopened.snapshot()?;
                check(&current, Some(filter))?;
                let table = workbook::table(current.model(), current.model().order()[0])?;
                assert_eq!(table.value(2, 2), CellValue::Number(0.));
                assert_eq!(table.value(3, 2), CellValue::Number(4.));
            }
            assert_eq!(doc.snapshot()?.version(), compatible.version());
        }
    }
    Ok(())
}

#[test]
fn filtered_rows_without_an_owner_cannot_be_written_as_manual_hides() -> Result<()> {
    for class in [Strict, Transitional] {
        let original = source(class, false)?;
        let mut session = Session::default();
        let file = session.open_bytes(&original)?;
        let doc = session.document(file)?;
        let start = doc.snapshot()?;
        let sheet = start.model().order()[0];
        let orphan = doc.edit(start.version(), |tx| {
            edit::configure(tx, sheet, |grid| grid.rows.set_filtered(vec![2..3, 4..5]))
        })?;
        let table = workbook::table(orphan.model(), sheet)?;
        assert!(table.filters().is_empty() && table.is_filtered_out(2) && table.is_filtered_out(4));
        reject_visibility(&session, &orphan, class)?;
        let restored = doc.undo(orphan.version())?;
        assert_eq!(session.encode(&restored, SaveTarget::NewFile)?, original);
    }
    Ok(())
}

#[test]
fn worksheet_and_table_filters_share_physical_rows_but_keep_separate_exclusions() -> Result<()> {
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let file = session.open_bytes(&source(class, true)?)?;
        let doc = session.document(file)?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        let side = CellRange {
            first_column: 4,
            column_count: 1,
            ..region(id)
        };
        let data = doc.edit(start.version(), |tx| {
            edit::set_value(tx, cell(id, 1, 4), CellValue::Text("EOC".into()))?;
            for row in 2..8 {
                let value = if row == 5 { 0. } else { 4. };
                edit::set_value(tx, cell(id, row, 4), CellValue::Number(value))?;
            }
            Ok(())
        })?;
        let left = apply_filter(doc, &data, region(id), tests())?;
        let right = FilterColumn {
            column: 0,
            condition: FilterCondition::Values {
                items: vec!["4".into()],
                blank: false,
            },
        };
        let active = apply_filter(doc, &left, side, vec![right])?;
        let table = workbook::table(active.model(), id)?;
        let filters = table.filters();
        assert_eq!(filters.len(), 2);
        assert!(filters[0].table_id.is_none() && filters[1].table_id.is_some());
        assert_eq!(filters[0].excluded.len(), 1);
        assert_eq!(filters[0].excluded[0], 5..6);
        assert_eq!(filters[1].excluded, [2..3, 4..5, 7..8]);
        let bytes = session.encode(&active, SaveTarget::NewFile)?;
        assert_eq!(hidden(&part(&bytes, PATH)?), [3, 4, 5, 6, 8, 11]);
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let reopened = doc.snapshot()?;
        let id = reopened.model().order()[0];
        assert_eq!(workbook::table(reopened.model(), id)?.filters(), filters);
        let changed = doc.edit(reopened.version(), |tx| {
            edit::set_value(tx, cell(id, 5, 2), CellValue::Number(0.))
        })?;
        let compatible = session.encode(&changed, SaveTarget::NewFile)?;
        let (_, copy) = Package::open(&compatible)?;
        let copy = copy.snapshot()?;
        let table = workbook::table(copy.model(), copy.model().order()[0])?;
        assert_eq!(table.filters(), filters);
        assert_eq!(table.value(5, 2), CellValue::Number(0.));
        let both = reapply_filters(doc, &changed, id)?;
        let table = workbook::table(both.model(), id)?;
        assert_eq!(table.filters()[1].excluded, [2..3, 4..6, 7..8]);
        reject_visibility(&session, &both, class)?;
        let undo = doc.undo(both.version())?;
        let restored = session.encode(&undo, SaveTarget::NewFile)?;
        assert_eq!(part(&restored, PATH)?, part(&compatible, PATH)?);
        assert_eq!(definition(&restored)?, definition(&compatible)?);
    }
    Ok(())
}

#[test]
fn a_structured_filter_must_belong_to_the_exact_enabled_table_range() -> Result<()> {
    for class in [Strict, Transitional] {
        let original = source(class, true)?;
        let mut session = Session::default();
        let file = session.open_bytes(&original)?;
        let doc = session.document(file)?;
        let mut start = doc.snapshot()?;
        let sheet = start.model().order()[0];
        let owner = workbook::table(start.model(), sheet)?.structured_tables()[0].id;
        for (id, rows, columns, enabled) in [
            (owner + 1, 1..8, 1..3, true),
            (owner, 1..7, 1..3, true),
            (owner, 1..8, 1..4, true),
            (owner, 1..8, 1..3, false),
        ] {
            let invalid = doc.edit(start.version(), |tx| {
                let mut table = workbook::table(tx.model(), sheet)?.clone();
                let mut tables = table.structured_tables().to_vec();
                tables[0].filter = enabled;
                table
                    .set_structured_tables(tables)
                    .map_err(|_| ModelError::InvalidLocation)?;
                let filter = AutoFilter {
                    table_id: Some(id),
                    rows,
                    columns,
                    criteria: tests(),
                    excluded: Vec::new(),
                };
                table
                    .set_filters(vec![filter])
                    .map_err(|_| ModelError::InvalidLocation)?;
                tx.replace(sheet, Object::Table(table))
            })?;
            reject_visibility(&session, &invalid, class)?;
            start = doc.undo(invalid.version())?;
            assert_eq!(session.encode(&start, SaveTarget::NewFile)?, original);
        }
    }
    Ok(())
}

#[test]
fn unknown_filter_criteria_survive_other_edits_and_cannot_be_reapplied_as_basic_conditions()
-> Result<()> {
    let unknown = r#"<autoFilter ref="B2:C8"><filterColumn colId="1"><top10 top="1" val="2"/></filterColumn></autoFilter>"#;
    for class in [Strict, Transitional] {
        for as_table in [false, true] {
            let original = source(class, as_table)?;
            let (path, xml) = if as_table {
                let (path, mut xml) = definition(&original)?;
                let range = roxmltree::Document::parse(&xml)
                    .unwrap()
                    .descendants()
                    .find(|n| n.has_tag_name("autoFilter"))
                    .unwrap()
                    .range();
                xml.replace_range(range, unknown);
                (path, xml)
            } else {
                (
                    PATH.to_owned(),
                    part(&original, PATH)?.replace(EXTRA, &format!("{unknown}{EXTRA}")),
                )
            };
            let bytes = with_parts(&original, &[(&path, xml.as_bytes())])?;
            let mut session = Session::default();
            let id = session.open_bytes(&bytes)?;
            let doc = session.document(id)?;
            let saved = doc.snapshot()?;
            let owner = saved.model().order()[0];
            let table = workbook::table(saved.model(), owner)?;
            let filter = &table.filters()[0];
            assert_eq!(filter.table_id.is_some(), as_table);
            assert_eq!(
                table.filters()[0].criteria[0].condition,
                FilterCondition::Preserved
            );
            assert_eq!(filter.excluded.len(), 1);
            assert_eq!(filter.excluded[0], 3..4);
            assert!(reapply_filters(doc, &saved, owner).is_err());
            assert_eq!(doc.snapshot()?.version(), saved.version());
            let other = doc.edit(saved.version(), |tx| {
                edit::set_value(tx, cell(owner, 0, 6), CellValue::Number(2.))
            })?;
            let encoded = session.encode(&other, SaveTarget::NewFile)?;
            assert!(part(&encoded, PATH)?.contains(EXTRA));
            assert!(part(&encoded, &path)?.contains(unknown));
            let (_, reopened) = Package::open(&encoded)?;
            let state = reopened.snapshot()?;
            let restored = workbook::table(state.model(), state.model().order()[0])?;
            assert_eq!(restored.filters(), table.filters());
            assert_eq!(restored.grid(), table.grid());
            assert_eq!(
                clear_filter(doc, &other, owner, filter.table_id).err(),
                Some(ModelError::ReadOnly)
            );
            assert_eq!(doc.snapshot()?.version(), other.version());
        }
    }
    Ok(())
}

const BOOK: &str = "xl/workbook.xml";
const FILTER_NAME: &str = "_xlnm._FilterDatabase";
const OTHER_NAMES: &str = r#"<!--4--><definedName name="_xlnm._FilterDatabase" hidden="1">Sheet1!$A$1</definedName><definedName name="Tax" localSheetId="0" hidden="1" comment="EOC">Sheet1!$A$1</definedName>"#;

fn named(class: Conformance, hidden: &str, body: &str) -> Result<Vec<u8>> {
    let package = source(class, false)?;
    let sheet = part(&package, PATH)?.replace(EXTRA, r#"<autoFilter ref="B2:C8"/>"#);
    let names = format!(
        r#"<definedNames><definedName name="{FILTER_NAME}" localSheetId="0" hidden="{hidden}" comment="EOC">{body}</definedName>{OTHER_NAMES}</definedNames>"#
    );
    let book = part(&package, BOOK)?.replace("</sheets>", &format!("</sheets>{names}"));
    with_parts(
        &package,
        &[(BOOK, book.as_bytes()), (PATH, sheet.as_bytes())],
    )
}

fn binding(snapshot: &Snapshot, id: ObjectId, formula: &str, range: CellRange) -> Result<()> {
    let model = snapshot.model();
    assert_eq!(
        eoc::table::organize::filter_database(model, id)?,
        Some(range)
    );
    assert!(model.defined_name_hidden(Some(id), FILTER_NAME));
    assert_eq!(
        model.defined_name(Some(id), FILTER_NAME).unwrap().formula,
        formula
    );
    Ok(())
}

#[test]
fn local_hidden_database_follows_a_changed_range_and_clears_without_touching_other_names()
-> Result<()> {
    for class in [Strict, Transitional] {
        let bytes = named(class, "true", "'Sheet1'!$B$2:$C$8")?;
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        binding(&start, id, "='Sheet1'!$B$2:$C$8", region(id))?;
        let smaller = CellRange {
            row_count: 5,
            ..region(id)
        };
        let changed = apply_filter(doc, &start, smaller, tests())?;
        binding(&changed, id, "='Sheet1'!$B$2:$C$6", smaller)?;
        let saved = session.encode(&changed, SaveTarget::NewFile)?;
        let book = part(&saved, BOOK)?;
        assert!(book.contains(OTHER_NAMES));
        assert!(book.contains(r#"localSheetId="0" hidden="true" comment="EOC""#));
        assert!(part(&saved, PATH)?.contains(r#"ref="B2:C6""#));
        let undo = doc.undo(changed.version())?;
        assert_eq!(session.encode(&undo, SaveTarget::NewFile)?, bytes);
        let redo = doc.redo(undo.version())?;
        binding(&redo, id, "='Sheet1'!$B$2:$C$6", smaller)?;
        let file = session.open_bytes(&saved)?;
        let doc = session.document(file)?;
        let before = doc.snapshot()?;
        let key = before.model().order()[0];
        binding(
            &before,
            key,
            "='Sheet1'!$B$2:$C$6",
            CellRange {
                table: key,
                ..smaller
            },
        )?;
        let cleared = clear_filter(doc, &before, key, None)?;
        assert!(
            cleared
                .model()
                .defined_name(Some(key), FILTER_NAME)
                .is_none()
        );
        assert!(!cleared.model().defined_name_hidden(Some(key), FILTER_NAME));
        let output = session.encode(&cleared, SaveTarget::NewFile)?;
        assert!(part(&output, BOOK)?.contains(OTHER_NAMES));
        assert_eq!(part(&output, BOOK)?.matches(FILTER_NAME).count(), 1);
        let file = session.open_bytes(&output)?;
        let reopened = session.document(file)?.snapshot()?;
        let model = reopened.model();
        let key = model.order()[0];
        assert!(model.defined_name(Some(key), FILTER_NAME).is_none());
        assert!(model.defined_name_hidden(None, FILTER_NAME));
        assert!(model.defined_name_hidden(Some(key), "tax"));
        assert!(workbook::table(model, key)?.filters().is_empty());
    }
    Ok(())
}

#[test]
fn copies_and_sheet_order_keep_local_hidden_names_scoped_and_project_structural_changes()
-> Result<()> {
    for class in [Strict, Transitional] {
        let bytes = named(class, "1", "'Sheet1'!$B$2:$C$8")?;
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let start = doc.snapshot()?;
        let original = start.model().order()[0];
        let copied = doc.edit(start.version(), |tx| {
            let second = workbook::copy_sheet(tx, original, "S2")?;
            workbook::rename_sheet(tx, second, "EOC '2")?;
            workbook::move_sheet(tx, second, 0)?;
            edit::resize(tx, second, edit::Axis::Columns, 1, 1, edit::Resize::Insert)
        })?;
        let saved = session.encode(&copied, SaveTarget::NewFile)?;
        let file = session.open_bytes(&saved)?;
        let doc = session.document(file)?;
        let before = doc.snapshot()?;
        for snapshot in [&copied, &before] {
            let model = snapshot.model();
            let second = model.order()[0];
            let first = model.order()[1];
            binding(
                snapshot,
                second,
                "='EOC ''2'!$C$2:$D$8",
                CellRange {
                    first_column: 2,
                    ..region(second)
                },
            )?;
            binding(snapshot, first, "='Sheet1'!$B$2:$C$8", region(first))?;
            assert!(model.defined_name_hidden(Some(second), "Tax"));
            assert!(model.defined_name_hidden(Some(first), "Tax"));
        }
        let second = before.model().order()[0];
        let removed = doc.edit(before.version(), |tx| {
            edit::resize(tx, second, edit::Axis::Rows, 1, 1, edit::Resize::Delete)
        })?;
        assert!(
            removed
                .model()
                .defined_name(Some(second), FILTER_NAME)
                .is_none()
        );
        let after = session.encode(&removed, SaveTarget::NewFile)?;
        let file = session.open_bytes(&after)?;
        let reopened = session.document(file)?.snapshot()?;
        let model = reopened.model();
        assert!(
            model
                .defined_name(Some(model.order()[0]), FILTER_NAME)
                .is_none()
        );
        assert!(
            workbook::table(model, model.order()[0])?
                .filters()
                .is_empty()
        );
        binding(
            &reopened,
            model.order()[1],
            "='Sheet1'!$B$2:$C$8",
            region(model.order()[1]),
        )?;
    }
    Ok(())
}

#[test]
fn compacting_a_filter_updates_its_name_and_invalid_low_level_replacements_are_rejected()
-> Result<()> {
    for class in [Strict, Transitional] {
        let bytes = named(class, "1", "Sheet1!$B$2:$C$8")?;
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        let (compacted, removed) =
            eoc::table::organize::remove_duplicates(doc, &start, region(id), &[1], true, 64)?;
        assert_eq!(removed, 3);
        binding(
            &compacted,
            id,
            "=Sheet1!$B$2:$C$5",
            CellRange {
                row_count: 4,
                ..region(id)
            },
        )?;
        let saved = session.encode(&compacted, SaveTarget::NewFile)?;
        assert!(part(&saved, BOOK)?.contains("Sheet1!$B$2:$C$5"));
        assert!(part(&saved, PATH)?.contains(r#"ref="B2:C5""#));
        let stale = doc.edit(compacted.version(), |tx| {
            let mut sheet = workbook::table(tx.model(), id)?.clone();
            sheet
                .set_filters(vec![])
                .map_err(|_| ModelError::InvalidLocation)?;
            tx.replace(id, Object::Table(sheet))
        })?;
        assert_eq!(
            session.encode(&stale, SaveTarget::NewFile),
            Err(Error::Unrepresentable)
        );
        let file = session.open_bytes(&saved)?;
        let reopened = session.document(file)?.snapshot()?;
        let owner = reopened.model().order()[0];
        binding(
            &reopened,
            owner,
            "=Sheet1!$B$2:$C$5",
            CellRange {
                row_count: 4,
                ..region(owner)
            },
        )?;
    }
    Ok(())
}

#[test]
fn visible_lookalikes_unrelated_names_and_unrecognized_hidden_bindings_are_not_inferred()
-> Result<()> {
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let visible = named(class, "0", "Sheet1!$D$2:$E$8")?;
        let file = session.open_bytes(&visible)?;
        let doc = session.document(file)?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        assert!(!start.model().defined_name_hidden(Some(id), FILTER_NAME));
        let cleared = clear_filter(doc, &start, id, None)?;
        let saved = session.encode(&cleared, SaveTarget::NewFile)?;
        assert_eq!(part(&visible, BOOK)?, part(&saved, BOOK)?);
        let unknown = named(class, "1", "Sheet1!$D$2:$E$8")?;
        let file = session.open_bytes(&unknown)?;
        let doc = session.document(file)?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        assert_eq!(
            clear_filter(doc, &start, id, None).err(),
            Some(ModelError::ReadOnly)
        );
        assert_eq!(doc.snapshot()?.version(), start.version());
        assert_eq!(session.encode(&start, SaveTarget::NewFile)?, unknown);
        let plain = source(class, false)?;
        let file = session.open_bytes(&plain)?;
        let doc = session.document(file)?;
        let start = doc.snapshot()?;
        let filter = apply_filter(doc, &start, region(start.model().order()[0]), tests())?;
        let saved = session.encode(&filter, SaveTarget::NewFile)?;
        assert!(!part(&saved, BOOK)?.contains(FILTER_NAME));
    }
    Ok(())
}
