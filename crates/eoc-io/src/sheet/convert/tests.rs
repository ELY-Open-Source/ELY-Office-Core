use eoc_model::{Capability, Cell, CellAddress, CellValue, Style};

use super::*;
use crate::{FileFormat, Input, OdfVersion, Package, sheet::worksheets};

const ORIGINAL: &str = "初版往返校验文本";
const REVISED: &str = "修订后往返校验文本";
const CLASSES: [Conformance; 2] = [Conformance::Strict, Conformance::Transitional];

fn tab(name: &str, visibility: Visibility) -> Sheet {
    Sheet {
        name: name.to_owned(),
        visibility,
    }
}

fn text(value: &str) -> Cell {
    Cell {
        text: value.to_owned(),
        ..Cell::default()
    }
}

#[test]
fn blank_ods_reopens_as_one_empty_worksheet() -> Result<()> {
    let (_, source) = Package::create(FileFormat::Ods(OdfVersion::V1_3))?;
    let snapshot = source.snapshot()?;
    let model = snapshot.model();
    for class in CLASSES {
        let parts = build(model, class, &[tab("Sheet1", Visibility::Visible)], false)?;
        let (package, document) = Package::open(&parts.encode()?)?;
        assert_eq!(package.input(), Input::Document(FileFormat::Xlsx(class)));
        assert_eq!(package.parts().len(), 5);
        let opened = document.snapshot()?;
        assert_eq!(opened.model().order().len(), 1);
        assert_eq!(
            opened.model().object(opened.model().order()[0])?,
            model.object(model.order()[0])?
        );
    }
    Ok(())
}

#[test]
fn sparse_tables_follow_model_order_with_decoded_names_and_visibility() -> Result<()> {
    let mut model = Model::default();
    model.insert(Object::Table(Table::new(ROWS, COLUMNS)?))?;
    let mut sparse = Table::new(ROWS, COLUMNS)?;
    sparse.set(ROWS - 1, COLUMNS - 1, text(ORIGINAL))?;
    sparse.set(9, 26, Cell::default())?;
    sparse.set(9, 701, text(" \t<&>\"'\r\n_x0041_\0 "))?;
    sparse.set(9, 702, text("=1+1"))?;
    let front = model.insert(Object::Table(sparse))?;
    model.move_to(front, 0)?;
    let mut last = Table::new(ROWS, COLUMNS)?;
    last.set(0, 0, text(REVISED))?;
    model.insert(Object::Table(last))?;
    let tabs = [
        tab("Sheet1", Visibility::Hidden),
        tab("<&\"'_x0041_", Visibility::Visible),
        tab("Sheet3", Visibility::VeryHidden),
    ];
    for class in CLASSES {
        let bytes = build(&model, class, &tabs, false)?.encode()?;
        let (package, document) = Package::open(&bytes)?;
        assert_eq!(package.input(), Input::Document(FileFormat::Xlsx(class)));
        let opened = document.snapshot()?;
        let read = opened.model();
        assert_eq!(read.order().len(), tabs.len());
        for (&before, &after) in model.order().iter().zip(read.order()) {
            assert_eq!(model.object(before)?, read.object(after)?);
        }
        let (book, paths) = worksheets(&opc::Opc::open(&package.parts)?)?;
        let view = book
            .descendants()
            .find(|n| n.has_tag_name("workbookView"))
            .unwrap();
        assert_eq!(view.attribute("activeTab"), Some("1"));
        assert_eq!(view.attribute("firstSheet"), Some("1"));
        let sheets: Vec<_> = book
            .descendants()
            .filter(|n| n.has_tag_name("sheet"))
            .collect();
        assert_eq!(sheets.len(), tabs.len());
        let states = [Some("hidden"), None, Some("veryHidden")];
        let types = xml::parse(package.parts.text(opc::TYPES)?)?;
        for (i, node) in sheets.iter().enumerate() {
            assert_eq!(
                strings::decode(node.attribute("name").unwrap())?,
                tabs[i].name
            );
            assert_eq!(node.attribute("state"), states[i]);
            let entry = opc::declaration(types.root_element(), &paths[i])?;
            assert_eq!(entry.attribute("ContentType"), Some(WORKSHEET));
        }
        let sheet = xml::parse(package.parts.text(&paths[0])?)?;
        let rows = sheet.descendants().filter(|n| n.has_tag_name("row"));
        assert_eq!(rows.count(), 2);
        assert!(!sheet.descendants().any(|n| n.has_tag_name("f")));
        let cells: Vec<_> = sheet
            .descendants()
            .filter(|n| n.has_tag_name("c"))
            .map(|n| n.attribute("r").unwrap())
            .collect();
        assert_eq!(cells, ["AA10", "ZZ10", "AAA10", "XFD1048576"]);
    }
    Ok(())
}

#[test]
fn covered_cells_stay_reserved_when_the_anchor_is_edited_and_saved() -> Result<()> {
    let mut table = Table::new(ROWS, COLUMNS)?;
    for (r, c, row_span, column_span) in
        [(0, 0, 3, 1), (9, 26, 2, 3), (ROWS - 1, COLUMNS - 2, 1, 2)]
    {
        table.set(
            r,
            c,
            Cell {
                row_span,
                column_span,
                ..text(ORIGINAL)
            },
        )?;
    }
    let mut model = Model::default();
    model.insert(Object::Table(table))?;
    for class in CLASSES {
        let bytes = build(&model, class, &[tab("Sheet1", Visibility::Visible)], false)?.encode()?;
        let (package, document) = Package::open(&bytes)?;
        let opened = document.snapshot()?;
        let id = opened.model().order()[0];
        for (row, column, expected) in [
            (9, 26, Capability::Editable),
            (9, 27, Capability::Preserve),
            (10, 26, Capability::Preserve),
            (10, 29, Capability::Editable),
            (ROWS - 1, COLUMNS - 1, Capability::Preserve),
        ] {
            let at = CellAddress {
                table: id,
                row,
                column,
            };
            assert_eq!(opened.model().cell_capability(at)?, expected);
        }
        let Object::Table(sheet) = opened.model().object(id)? else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(sheet.cell(9, 26).unwrap().text, ORIGINAL);
        let edit = |row, column| {
            let at = CellAddress {
                table: id,
                row,
                column,
            };
            document.edit(opened.version(), |tx| {
                eoc_table::edit::set_value(tx, at, CellValue::Text(REVISED.into()))
            })
        };
        for (row, column) in [(9, 27), (10, 26), (ROWS - 1, COLUMNS - 1)] {
            assert!(matches!(
                edit(row, column),
                Err(eoc_model::ModelError::InvalidCell(at)) if (at.table, at.row, at.column) == (id, row, column)
            ));
        }
        let changed = edit(9, 26)?;
        let anchor = eoc_table::workbook::table(changed.model(), id)?
            .cell(9, 26)
            .unwrap();
        assert_eq!(anchor.text, REVISED);
        assert_eq!((anchor.row_span, anchor.column_span), (2, 3));
        let (saved, reloaded) = Package::open(&package.encode(&changed)?)?;
        let snapshot = reloaded.snapshot()?;
        assert_eq!(
            snapshot.model().object(snapshot.model().order()[0])?,
            changed.model().object(id)?
        );
        let sheet = xml::parse(saved.parts.text("xl/worksheets/sheet1.xml")?)?;
        let areas: Vec<_> = sheet
            .descendants()
            .filter(|n| n.has_tag_name("mergeCell"))
            .map(|n| n.attribute("ref").unwrap())
            .collect();
        assert_eq!(areas, ["A1:A3", "AA10:AC11", "XFC1048576:XFD1048576"]);
    }
    Ok(())
}

#[test]
fn smaller_grid_keeps_an_empty_merged_anchor() -> Result<()> {
    let mut table = Table::new(2, 3)?;
    table.set(
        0,
        1,
        Cell {
            row_span: 2,
            column_span: 2,
            ..Cell::default()
        },
    )?;
    let mut model = Model::default();
    model.insert(Object::Table(table))?;
    let tabs = [tab("Sheet1", Visibility::Visible)];
    let parts = build(&model, Conformance::Strict, &tabs, false)?;
    let (package, document) = Package::open(&parts.encode()?)?;
    let snapshot = document.snapshot()?;
    let Object::Table(sheet) = snapshot.model().object(snapshot.model().order()[0])? else {
        return Err(Error::InvalidPackage);
    };
    assert_eq!(sheet.cells().count(), 1);
    assert_eq!(sheet.cell(0, 1).unwrap().text, "");
    let xml = package.parts.text("xl/worksheets/sheet1.xml")?;
    assert!(xml.contains(r#"<mergeCell ref="B1:C2"/>"#));
    Ok(())
}

#[test]
fn invalid_workbooks_and_unrepresentable_content_are_rejected() -> Result<()> {
    let class = Conformance::Strict;
    let visible = |name: &str| tab(name, Visibility::Visible);
    let mut model = Model::default();
    assert_eq!(
        build(&model, class, &[], false).err(),
        Some(Error::Unrepresentable)
    );
    let id = model.insert(Object::Table(Table::new(ROWS, COLUMNS)?))?;
    assert_eq!(
        build(&model, class, &[], false).err(),
        Some(Error::Unrepresentable)
    );
    for name in ["", " ", "1:2", "'1", "1'", "1/2", "[1]", "1\0", "History"] {
        assert_eq!(
            workbook(class, &[visible(name)]),
            Err(Error::Unrepresentable)
        );
    }
    let long = format!("{}\u{1f600}", "1".repeat(30));
    assert_eq!(
        workbook(class, &[visible(&long)]),
        Err(Error::Unrepresentable)
    );
    assert_eq!(
        workbook(class, &[visible("Sheet1"), visible("sheet1")]),
        Err(Error::Unrepresentable)
    );
    assert_eq!(
        workbook(class, &[tab("Sheet1", Visibility::VeryHidden)]),
        Err(Error::Unrepresentable)
    );
    let tabs = [visible("Sheet1")];
    let mut oversized = Table::new(ROWS, COLUMNS)?;
    oversized.set(0, 0, text(&"1".repeat(32_768)))?;
    for object in [
        Object::Table(Table::new(ROWS + 1, COLUMNS)?),
        Object::Table(Table::new(ROWS, COLUMNS + 1)?),
        Object::Table(oversized),
        Object::Paragraph(ORIGINAL.into()),
    ] {
        model.replace(id, object)?;
        assert_eq!(
            build(&model, class, &tabs, false).err(),
            Some(Error::Unrepresentable)
        );
    }
    model.replace(id, Object::Table(Table::new(ROWS, COLUMNS)?))?;
    let style = model.insert_style(Style::default())?;
    model.set_style(id, Some(style))?;
    assert_eq!(
        build(&model, class, &tabs, false).err(),
        Some(Error::Unrepresentable)
    );
    Ok(())
}

#[test]
fn sheet_count_and_expanded_bytes_leave_room_for_package_parts() -> Result<()> {
    let class = Conformance::Transitional;
    let tabs: Vec<_> = (0..usize::from(u16::MAX) - 3)
        .map(|_| tab("Sheet1", Visibility::Visible))
        .collect();
    assert_eq!(workbook(class, &tabs), Err(Error::Limit));
    let table = Table::new(ROWS, COLUMNS)?;
    let mut left = MAX_EXPANDED_BYTES;
    let first = worksheet(&table, class.sheet(), &mut left)?;
    assert_eq!(left, MAX_EXPANDED_BYTES - first.len());
    let mut left = first.len() - 1;
    assert_eq!(
        worksheet(&table, class.sheet(), &mut left),
        Err(Error::Limit)
    );
    Ok(())
}

fn filtered_table(id: ObjectId, table_id: Option<u32>) -> Result<Table> {
    use eoc_model::{
        AnnotationOrigin, AutoFilter, CellRange, Condition, ConditionalRule, ConditionalStyle,
        FilterColumn, FilterCondition, RuleOperator, SheetAnnotations, SheetRule, StructuredColumn,
        StructuredTable, TableTotal, ValidationKind, ValidationRule,
    };
    let mut sheet = Table::new(ROWS, COLUMNS)?;
    for (r, value) in ["Qty", "A", "B", "A"].into_iter().enumerate() {
        sheet.set(r as u32, 0, text(value))?;
    }
    if let Some(key) = table_id {
        sheet.set_structured_tables(vec![StructuredTable {
            id: key,
            name: "Sales".into(),
            rows: 0..4,
            first_column: 0,
            columns: vec![StructuredColumn {
                id: 29,
                name: "Qty".into(),
                calculated: None,
                array: false,
                total: TableTotal::None,
                total_array: false,
            }],
            header: true,
            totals: false,
            filter: true,
            appearance: None,
        }])?;
    }
    sheet.grid_mut().rows.set_hidden(3..4, true)?;
    sheet.set_filters(vec![AutoFilter {
        table_id,
        rows: 0..4,
        columns: 0..1,
        criteria: vec![FilterColumn {
            column: 0,
            condition: FilterCondition::Values {
                items: vec!["A".into()],
                blank: false,
            },
        }],
        excluded: std::iter::once(2..3).collect(),
    }])?;
    let range = CellRange {
        table: id,
        first_row: 1,
        first_column: 1,
        row_count: 3,
        column_count: 1,
    };
    let mut condition = SheetRule::conditional(
        range,
        ConditionalRule {
            priority: 1,
            stop_if_true: true,
            condition: Condition::Expression,
            style: ConditionalStyle {
                fill_rgb: Some([12, 34, 56]),
                ..Default::default()
            },
        },
        vec!["=B2>0".into()],
    );
    condition.origin = Some(AnnotationOrigin {
        sheet: id,
        index: 14,
    });
    let mut validation = SheetRule::validation(
        range,
        ValidationRule {
            kind: ValidationKind::Whole,
            operator: RuleOperator::GreaterThan,
            ..Default::default()
        },
        vec!["=0".into()],
    );
    validation.origin = Some(AnnotationOrigin {
        sheet: id,
        index: 25,
    });
    sheet.set_annotations(SheetAnnotations {
        rules: vec![condition, validation],
        sparklines: vec![],
    })?;
    Ok(sheet)
}

#[test]
fn fresh_opc_shares_a_differential_across_sheets_and_keeps_both_filter_owners() -> Result<()> {
    let mut model = Model::default();
    for key in [Some(7), None] {
        let id = model.insert(Object::Table(Table::new(ROWS, COLUMNS)?))?;
        model.replace(id, Object::Table(filtered_table(id, key)?))?;
    }
    let tabs = [
        tab("Sheet1", Visibility::Visible),
        tab("Sheet2", Visibility::Visible),
    ];
    for class in CLASSES {
        let parts = build(&model, class, &tabs, false)?;
        let book = opc::Opc::open(&parts)?;
        let styles = book.styles()?.unwrap();
        assert_eq!(
            styles
                .descendants()
                .filter(|n| n.has_tag_name((class.sheet(), "dxf")))
                .count(),
            1
        );
        let (_, paths) = worksheets(&book)?;
        for (index, path) in paths.iter().enumerate() {
            let tree = xml::parse(parts.text(path)?)?;
            let contains = |key| {
                tree.descendants()
                    .any(|n| n.has_tag_name((class.sheet(), key)))
            };
            assert_eq!(contains("tableParts"), index == 0);
            assert_eq!(contains("autoFilter"), index == 1);
            let rule = tree
                .descendants()
                .find(|n| n.has_tag_name((class.sheet(), "cfRule")))
                .unwrap();
            assert_eq!(rule.attribute("dxfId"), Some("0"));
        }
        let (_, document) = Package::open(&parts.encode()?)?;
        let snapshot = document.snapshot()?;
        let opened = snapshot.model();
        for (&source, &target) in model.order().iter().zip(opened.order()) {
            let Object::Table(old) = model.object(source)? else {
                unreachable!()
            };
            let Object::Table(new) = opened.object(target)? else {
                unreachable!()
            };
            assert_eq!(new.structured_tables(), old.structured_tables());
            assert_eq!(new.filters(), old.filters());
            assert!(new.grid().unwrap().rows.hidden().eq(std::iter::once(3..4)));
            let rules = &new.annotations().rules;
            assert_eq!(rules.len(), 2);
            for expected in &old.annotations().rules {
                let actual = rules.iter().find(|r| r.kind == expected.kind).unwrap();
                assert_eq!(
                    actual.range,
                    eoc_model::CellRange {
                        table: target,
                        ..expected.range
                    }
                );
                assert_eq!(actual.settings, expected.settings);
                assert_eq!(actual.formulas, expected.formulas);
                assert_eq!(actual.origin.unwrap().sheet, target);
            }
        }
    }
    Ok(())
}

#[test]
fn source_only_rules_and_detached_filters_never_become_plain_hidden_rows() -> Result<()> {
    let mut model = Model::default();
    let id = model.insert(Object::Table(Table::new(ROWS, COLUMNS)?))?;
    let tabs = [tab("Sheet1", Visibility::Visible)];
    let mut orphan = Table::new(ROWS, COLUMNS)?;
    orphan
        .grid_mut()
        .rows
        .set_filtered(std::iter::once(2..3).collect())?;
    let mut detached = filtered_table(id, None)?;
    let mut filters = detached.filters().to_vec();
    filters[0].table_id = Some(7);
    detached.set_filters(filters)?;
    let mut opaque = filtered_table(id, None)?;
    let mut rules = opaque.annotations().clone();
    rules.rules[0].settings = eoc_model::RuleSettings::default();
    opaque.set_annotations(rules)?;
    for sheet in [orphan, detached, opaque] {
        model.replace(id, Object::Table(sheet))?;
        for class in CLASSES {
            assert_eq!(
                build(&model, class, &tabs, false).err(),
                Some(Error::Unrepresentable)
            );
        }
    }
    Ok(())
}
