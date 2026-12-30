use super::*;
use eoc::model::{
    AutoFilter, CellAddress, CellRange, CellValue, FilterColumn, FilterCondition, FilterCriterion,
    FilterOperator,
};
use eoc::table::{
    edit,
    organize::{apply_filter, clear_filter, reapply_filters},
    workbook,
};

const FILE: &str = "content.xml";
const NS: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
const MIME: &str = "application/vnd.oasis.opendocument.spreadsheet";
const MANIFEST_FILE: &str = "META-INF/manifest.xml";

fn ods() -> impl Iterator<Item = FileFormat> {
    formats().filter(|f| matches!(f, Ods(_)))
}

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

pub(super) fn area(table: ObjectId) -> CellRange {
    CellRange {
        table,
        first_row: 1,
        first_column: 1,
        row_count: 7,
        column_count: 2,
    }
}

pub(super) fn criteria() -> Vec<FilterColumn> {
    vec![
        FilterColumn {
            column: 0,
            condition: FilterCondition::Values {
                items: vec!["A".into(), "A&B".into()],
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
                    value: "8".into(),
                }),
                and: true,
            },
        },
    ]
}

pub(super) fn sample(format: FileFormat) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(format)?;
    let doc = session.document(id)?;
    let initial = doc.snapshot()?;
    let sheet = initial.model().order()[0];
    let values = doc.edit(initial.version(), |tx| {
        edit::set_value(tx, at(sheet, 1, 1), CellValue::Text("Key".into()))?;
        edit::set_value(tx, at(sheet, 1, 2), CellValue::Text("N".into()))?;
        for (r, key, value) in [
            (2, "A", 1.),
            (3, "B", 4.),
            (4, "A&B", 3.),
            (5, "", 2.),
            (6, "A", 10.),
            (7, "C", 5.),
        ] {
            if !key.is_empty() {
                edit::set_value(tx, at(sheet, r, 1), CellValue::Text(key.into()))?;
            }
            edit::set_value(tx, at(sheet, r, 2), CellValue::Number(value))?;
        }
        edit::configure(tx, sheet, |g| {
            g.rows.set_hidden(4..5, true)?;
            g.rows.set_hidden(9..10, true)
        })
    })?;
    let filtered = apply_filter(doc, &values, area(sheet), criteria())?;
    session.encode(&filtered, SaveTarget::NewFile)
}

fn template(bytes: &[u8]) -> Result<Vec<u8>> {
    let mime = format!("{MIME}-template");
    let manifest = part(bytes, MANIFEST_FILE)?.replace(MIME, &mime);
    with_parts(
        bytes,
        &[
            ("mimetype", mime.as_bytes()),
            (MANIFEST_FILE, manifest.as_bytes()),
        ],
    )
}

fn check(snapshot: &Snapshot, expected: &[std::ops::Range<u32>]) -> Result<()> {
    let table = workbook::table(snapshot.model(), snapshot.model().order()[0])?;
    let f = AutoFilter {
        table_id: None,
        rows: 1..8,
        columns: 1..3,
        criteria: criteria(),
        excluded: expected.to_vec(),
    };
    assert_eq!(table.filters(), &[f]);
    let rows = &table.grid().unwrap().rows;
    assert!(rows.filtered().eq(expected.iter().cloned()));
    assert!(rows.hidden().eq([4..5, 9..10]));
    Ok(())
}

pub(super) fn inspect(bytes: &[u8]) -> Result<()> {
    let source = part(bytes, FILE)?;
    let doc = roxmltree::Document::parse(&source).unwrap();
    let range = doc
        .descendants()
        .find(|n| n.has_tag_name((NS, "database-range")))
        .unwrap();
    assert_eq!(
        range.attribute((NS, "display-filter-buttons")),
        Some("true")
    );
    assert_eq!(
        range.attribute((NS, "target-range-address")),
        Some("$'Sheet1'.B2:.C8")
    );
    assert!(
        range
            .descendants()
            .any(|n| n.has_tag_name((NS, "filter-and")))
    );
    assert!(
        range
            .descendants()
            .any(|n| n.has_tag_name((NS, "filter-or")))
    );
    assert_eq!(
        range
            .descendants()
            .filter(|n| n.has_tag_name((NS, "filter-set-item")))
            .map(|n| n.attribute((NS, "value")).unwrap())
            .collect::<Vec<_>>(),
        ["A", "A&B"]
    );
    for (column, op, kind) in [
        ("0", "empty", "text"),
        ("1", ">=", "number"),
        ("1", "<", "number"),
    ] {
        assert!(
            range
                .descendants()
                .any(|n| n.has_tag_name((NS, "filter-condition"))
                    && n.attribute((NS, "field-number")) == Some(column)
                    && n.attribute((NS, "operator")) == Some(op)
                    && n.attribute((NS, "data-type")) == Some(kind))
        );
    }
    let mut pos = 0;
    let mut visible = Vec::new();
    for row in doc
        .descendants()
        .filter(|n| n.has_tag_name((NS, "table-row")))
    {
        let count = row
            .attribute((NS, "number-rows-repeated"))
            .unwrap_or("1")
            .parse::<u32>()
            .unwrap();
        if let Some(state) = row.attribute((NS, "visibility")) {
            assert!(count <= 10);
            visible.extend((pos..pos + count).map(|i| (i, state)));
        }
        pos += count;
    }
    assert_eq!(
        visible,
        [
            (2, "filter"),
            (3, "filter"),
            (4, "collapse"),
            (6, "filter"),
            (7, "filter"),
            (9, "collapse")
        ]
    );
    Ok(())
}

#[test]
fn ods_and_ots_keep_manual_hiding_through_reapply_undo_and_clear() -> Result<()> {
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
            let source = doc.snapshot()?;
            check(&source, &[2..4, 6..8])?;
            if matches!(kind, Input::Template(_)) {
                assert_eq!(
                    session.encode(&source, SaveTarget::Original),
                    Err(Error::NeedsNewFile)
                );
            }
            let sheet = source.model().order()[0];
            let changed = doc.edit(source.version(), |tx| {
                edit::set_value(tx, at(sheet, 2, 2), CellValue::Number(3.))
            })?;
            let applied = reapply_filters(doc, &changed, sheet)?;
            check(&applied, &[3..4, 6..8])?;
            let undo = doc.undo(applied.version())?;
            check(&undo, &[2..4, 6..8])?;
            let redo = doc.redo(undo.version())?;
            let saved = session.encode(&redo, SaveTarget::NewFile)?;
            assert_eq!(part(&saved, "mimetype")?, MIME);
            session.close(id)?;
            let id = session.open_bytes(&saved)?;
            assert_eq!(session.input(id)?, Input::Document(format));
            let doc = session.document(id)?;
            let reopened = doc.snapshot()?;
            check(&reopened, &[3..4, 6..8])?;
            let sheet = reopened.model().order()[0];
            let clear = clear_filter(doc, &reopened, sheet, None)?;
            let clean = session.encode(&clear, SaveTarget::NewFile)?;
            let (_, reopened) = Package::open(&clean)?;
            let state = reopened.snapshot()?;
            let sheet = workbook::table(state.model(), state.model().order()[0])?;
            assert!(sheet.filters().is_empty());
            let rows = &sheet.grid().unwrap().rows;
            assert!(rows.hidden().eq([4..5, 9..10]));
            assert!(rows.filtered().next().is_none());
            let xml = part(&clean, FILE)?;
            assert!(!xml.contains("visibility=\"filter\"") && !xml.contains("filter-condition"));
        }
    }
    Ok(())
}

fn database(xml: &str) -> &str {
    let tree = roxmltree::Document::parse(xml).unwrap();
    let node = tree
        .descendants()
        .find(|n| n.has_tag_name((NS, "database-range")))
        .unwrap();
    &xml[node.range()]
}

#[test]
fn clearing_one_filter_keeps_named_database_metadata_and_external_query_sources_verbatim()
-> Result<()> {
    let raw = sample(Ods(OdfVersion::V1_4Extended))?;
    let source = part(&raw, FILE)?;
    let other = r#"<table:database-range table:name="Source" table:target-range-address="$'Sheet1'.J1:.L4"><table:database-source-query table:database-name="DB" table:query-name="Q"/></table:database-range>"#;
    let source=source.replace("table:display-filter-buttons=\"true\"",
        r#"table:display-filter-buttons="true" table:name="Sales" xmlns:v="urn:eoc" v:key="17""#)
        .replace("</table:database-ranges>",&format!("{other}</table:database-ranges>"));
    let bytes = with_parts(&raw, &[(FILE, source.as_bytes())])?;
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    let doc = session.document(id)?;
    let before = doc.snapshot()?;
    check(&before, &[2..4, 6..8])?;
    let sheet = before.model().order()[0];
    let unrelated = doc.edit(before.version(), |tx| {
        edit::set_value(tx, at(sheet, 11, 12), CellValue::Number(9.))
    })?;
    let same = part(&session.encode(&unrelated, SaveTarget::NewFile)?, FILE)?;
    assert_eq!(database(&same), database(&source));
    assert!(same.contains(other));
    let renamed = doc.edit(unrelated.version(), |tx| {
        workbook::rename_sheet(tx, sheet, "EOC '2")
    })?;
    assert_eq!(
        session.encode(&renamed, SaveTarget::NewFile),
        Err(Error::Unrepresentable)
    );
    let restored = doc.undo(renamed.version())?;
    let cleared = clear_filter(doc, &restored, sheet, None)?;
    let saved = session.encode(&cleared, SaveTarget::NewFile)?;
    let text = part(&saved, FILE)?;
    assert!(text.contains(other));
    let retained = database(&text);
    assert!(retained.contains(r#"table:name="Sales""#));
    assert!(retained.contains(r#"v:key="17""#));
    assert!(!retained.contains("filter-condition"));
    let (_, copy) = Package::open(&saved)?;
    let state = copy.snapshot()?;
    assert!(
        workbook::table(state.model(), state.model().order()[0])?
            .filters()
            .is_empty()
    );
    Ok(())
}

#[test]
fn ambiguous_ranges_unmapped_conditions_and_orphan_visibility_restrict_only_affected_edits()
-> Result<()> {
    let bytes = sample(Ods(OdfVersion::V1_3))?;
    let source = part(&bytes, FILE)?;
    let original = database(&source);
    let duplicate = original.replacen(
        "<table:database-range ",
        r#"<table:database-range table:name="Second" "#,
        1,
    );
    for text in [
        source.replace(original, &format!("{original}{duplicate}")),
        source.replacen(
            r#"table:operator="&gt;=""#,
            r#"table:operator="top values""#,
            1,
        ),
        source.replace(original, ""),
    ] {
        assert_ne!(text, source);
        let raw = with_parts(&bytes, &[(FILE, text.as_bytes())])?;
        let mut session = Session::default();
        let id = session.open_bytes(&raw)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let sheet = workbook::table(before.model(), id)?;
        assert!(sheet.filters().is_empty());
        assert!(sheet.is_filtered_out(2));
        assert!(apply_filter(doc, &before, area(id), criteria()).is_err());
        assert_eq!(doc.snapshot()?.version(), before.version());
        let other = doc.edit(before.version(), |tx| {
            edit::set_value(tx, at(id, 12, 0), CellValue::Number(7.))
        })?;
        let saved = session.encode(&other, SaveTarget::NewFile)?;
        let edited = part(&saved, FILE)?;
        let part_of = |src: &str| {
            let tree = roxmltree::Document::parse(src).unwrap();
            let node = tree
                .descendants()
                .find(|n| n.has_tag_name((NS, "database-ranges")))
                .unwrap();
            src[node.range()].to_owned()
        };
        assert_eq!(part_of(&edited), part_of(&text));
        let (_, opened) = Package::open(&saved)?;
        let latest = opened.snapshot()?;
        assert!(workbook::table(latest.model(), latest.model().order()[0])?.is_filtered_out(2));
    }
    Ok(())
}

#[test]
fn sheet_protection_and_unrepresentable_visibility_or_patterns_prevent_unsafe_changes() -> Result<()>
{
    let bytes = sample(Ods(OdfVersion::V1_4))?;
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    let doc = session.document(id)?;
    let initial = doc.snapshot()?;
    let sheet = initial.model().order()[0];
    let overlapping = doc.edit(initial.version(), |tx| {
        edit::configure(tx, sheet, |g| g.rows.set_hidden(2..3, true))
    })?;
    assert_eq!(
        session.encode(&overlapping, SaveTarget::NewFile),
        Err(Error::Unrepresentable)
    );
    let restored = doc.undo(overlapping.version())?;
    let unsupported = FilterColumn {
        column: 0,
        condition: FilterCondition::Custom {
            first: FilterCriterion {
                operator: FilterOperator::Equal,
                value: "A?B".into(),
            },
            second: None,
            and: false,
        },
    };
    let changed = apply_filter(doc, &restored, area(sheet), vec![unsupported])?;
    assert_eq!(
        session.encode(&changed, SaveTarget::NewFile),
        Err(Error::Unrepresentable)
    );
    let restored = doc.undo(changed.version())?;
    let locked = doc.edit(restored.version(), |tx| {
        workbook::protect_sheet(tx, sheet, true)
    })?;
    let protected = session.encode(&locked, SaveTarget::NewFile)?;
    let (_, copy) = Package::open(&protected)?;
    let before = copy.snapshot()?;
    let sheet = before.model().order()[0];
    assert!(clear_filter(&copy, &before, sheet, None).is_err());
    assert_eq!(copy.snapshot()?.version(), before.version());
    check(&before, &[2..4, 6..8])
}

#[test]
fn renamed_and_reordered_database_ranges_follow_their_original_sheet() -> Result<()> {
    for format in ods() {
        let bytes = sample(format)?;
        let xml = part(&bytes, FILE)?.replace(
            "table:display-filter-buttons=\"true\"",
            r#"table:name="Sales" table:display-filter-buttons="true""#,
        );
        let bytes = with_parts(&bytes, &[(FILE, xml.as_bytes())])?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let first = before.model().order()[0];
        let edited = doc.edit(before.version(), |tx| {
            let second = workbook::add_sheet(tx, "Sheet2")?;
            workbook::move_sheet(tx, second, 0)?;
            workbook::rename_sheet(tx, first, "EOC '2")
        })?;
        let saved = session.encode(&edited, SaveTarget::NewFile)?;
        let xml = part(&saved, FILE)?;
        let tree = roxmltree::Document::parse(&xml).unwrap();
        let ranges = tree
            .descendants()
            .filter(|n| n.has_tag_name((NS, "database-range")))
            .collect::<Vec<_>>();
        assert_eq!(ranges.len(), 1);
        assert_eq!(ranges[0].attribute((NS, "name")), Some("Sales"));
        assert_eq!(
            ranges[0].attribute((NS, "target-range-address")),
            Some("$'EOC ''2'.B2:.C8")
        );
        let (_, book) = Package::open(&saved)?;
        let opened = book.snapshot()?;
        let source = workbook::table(before.model(), first)?;
        for state in [&edited, &opened] {
            let model = state.model();
            assert_eq!(model.order().len(), 2);
            let other = model.order()[0];
            let owner = model.order()[1];
            assert_eq!(model.sheet_by_name("EOC '2"), Some(owner));
            assert_eq!(model.sheet_by_name("Sheet2"), Some(other));
            assert!(workbook::table(model, other)?.filters().is_empty());
            let sheet = workbook::table(model, owner)?;
            assert_eq!(sheet.filters(), source.filters());
            assert!(sheet.grid().unwrap().rows.hidden().eq([4..5, 9..10]));
        }
        let undo = doc.undo(edited.version())?;
        check(&undo, &[2..4, 6..8])?;
        assert_eq!(session.encode(&undo, SaveTarget::NewFile)?, bytes);
    }
    Ok(())
}

#[test]
fn set_items_override_legacy_attributes_and_literal_wildcards_survive_new_conditions() -> Result<()>
{
    let raw = sample(Ods(OdfVersion::V1_4))?;
    let xml = part(&raw, FILE)?;
    let changed = xml.replacen(
        r#"table:data-type="text" table:value="A""#,
        r#"table:data-type="background-color" table:value="17""#,
        1,
    );
    assert_ne!(xml, changed);
    let bytes = with_parts(&raw, &[(FILE, changed.as_bytes())])?;
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    let doc = session.document(id)?;
    let original = doc.snapshot()?;
    check(&original, &[2..4, 6..8])?;
    let sheet = original.model().order()[0];
    let equals = |value: &str| FilterCriterion {
        operator: FilterOperator::Equal,
        value: value.into(),
    };
    let rules = vec![FilterColumn {
        column: 0,
        condition: FilterCondition::Custom {
            first: equals("A~*B"),
            second: Some(equals("*&*")),
            and: false,
        },
    }];
    let applied = apply_filter(doc, &original, area(sheet), rules.clone())?;
    let saved = session.encode(&applied, SaveTarget::NewFile)?;
    let source = part(&saved, FILE)?;
    let xml = roxmltree::Document::parse(&source).unwrap();
    let terms = xml
        .descendants()
        .filter(|n| n.has_tag_name((NS, "filter-condition")))
        .map(|n| {
            (
                n.attribute((NS, "operator")).unwrap(),
                n.attribute((NS, "value")).unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(terms, [("=", "A*B"), ("contains", "&")]);
    let (_, book) = Package::open(&saved)?;
    let copy = book.snapshot()?;
    let table = workbook::table(copy.model(), copy.model().order()[0])?;
    assert_eq!(table.filters().len(), 1);
    assert_eq!(table.filters()[0].criteria, rules);
    assert_eq!(table.filters()[0].excluded, [2..4, 5..8]);
    assert!(table.grid().unwrap().rows.hidden().eq([4..5, 9..10]));
    Ok(())
}
