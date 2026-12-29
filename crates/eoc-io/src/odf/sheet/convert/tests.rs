use eoc_model::Style;

use super::*;
use crate::odf::sheet::{COLUMN_REPEAT, ROW_REPEAT, TABLE, cells, positive};
use crate::{Conformance, FileFormat, Input, Package};

const OLD: &str = "初版往返校验文本";
const NEW: &str = "修订后往返校验文本";
const VERSIONS: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];

fn tab(name: &str, visibility: Visibility) -> Sheet {
    Sheet {
        name: name.into(),
        visibility,
    }
}

fn cell(text: &str, row_span: u32, column_span: u32) -> Cell {
    Cell {
        text: text.into(),
        row_span,
        column_span,
        ..Cell::default()
    }
}

#[test]
fn blank_workbook_reopens_as_one_empty_sheet_in_each_profile() -> Result<()> {
    let (_, document) = Package::create(FileFormat::Xlsx(Conformance::Strict))?;
    let source = document.snapshot()?;
    for version in VERSIONS {
        let parts = build(
            source.model(),
            version,
            &[tab("Sheet1", Visibility::Visible)],
        )?;
        assert!(parts.text(CONTENT)?.contains(blank()));
        let (package, document) = Package::open(&parts.encode()?)?;
        assert_eq!(package.input(), Input::Document(FileFormat::Ods(version)));
        let current = document.snapshot()?;
        let model = current.model();
        assert_eq!(model.order().len(), 1);
        assert_eq!(
            model.object(model.order()[0])?,
            source.model().object(source.model().order()[0])?
        );
    }
    Ok(())
}

#[test]
fn sparse_cells_and_hidden_tabs_follow_the_model_order() -> Result<()> {
    let mut model = Model::default();
    model.insert(Object::Table(Table::new(ROWS, COLUMNS)?))?;
    let mut table = Table::new(ROWS, COLUMNS)?;
    table.set(ROWS - 1, COLUMNS - 1, cell(OLD, 1, 1))?;
    table.set(9, 26, Cell::default())?;
    table.set(9, 701, cell("  \t<&>\"'\n\n  ", 1, 1))?;
    table.set(9, 702, cell("=1+1", 1, 1))?;
    let first = model.insert(Object::Table(table))?;
    model.move_to(first, 0)?;
    let mut last = Table::new(ROWS, COLUMNS)?;
    last.set(0, 0, cell(NEW, 1, 1))?;
    model.insert(Object::Table(last))?;
    let tabs = [
        tab("<&\"'\t\n\r", Visibility::Hidden),
        tab("Sheet1", Visibility::Visible),
        tab(NEW, Visibility::Hidden),
    ];
    for version in VERSIONS {
        let parts = build(&model, version, &tabs)?;
        let (package, document) = Package::open(&parts.encode()?)?;
        assert_eq!(package.input(), Input::Document(FileFormat::Ods(version)));
        let snapshot = document.snapshot()?;
        let opened = snapshot.model();
        assert_eq!(opened.order().len(), tabs.len());
        for (&before, &after) in model.order().iter().zip(opened.order()) {
            assert_eq!(model.object(before)?, opened.object(after)?);
        }
        let doc = xml::parse(package.parts.text(CONTENT)?)?;
        let styles: Vec<_> = doc
            .descendants()
            .filter(|n| n.has_tag_name((STYLE, "table-properties")))
            .collect();
        assert_eq!(styles.len(), 1);
        assert_eq!(styles[0].attribute((TABLE, "display")), Some("false"));
        let hidden = styles[0].parent_element().unwrap();
        assert_eq!(hidden.attribute((STYLE, "family")), Some("table"));
        let name = hidden.attribute((STYLE, "name")).unwrap();
        let tables: Vec<_> = doc
            .descendants()
            .filter(|n| n.has_tag_name((TABLE, "table")))
            .collect();
        assert_eq!(tables.len(), tabs.len());
        for (node, tab) in tables.iter().zip(&tabs) {
            assert_eq!(node.attribute((TABLE, "name")), Some(tab.name.as_str()));
            assert_eq!(
                node.attribute((TABLE, "style-name")),
                (tab.visibility == Visibility::Hidden).then_some(name)
            );
        }
        let counts = tables[0]
            .children()
            .filter(|n| n.has_tag_name((TABLE, "table-row")))
            .map(|node| positive(node, ROW_REPEAT))
            .collect::<Result<Vec<_>>>()?;
        assert_eq!(counts, [9, 1, ROWS - 11, 1]);
        assert!(
            !doc.descendants()
                .any(|n| n.has_attribute((TABLE, "formula")))
        );
        let id = opened.order()[0];
        let Object::Table(table) = opened.object(id)? else {
            return Err(Error::InvalidPackage);
        };
        let mut update = table.clone();
        update.set(ROWS - 2, COLUMNS - 2, cell(NEW, 1, 1))?;
        let changed = document.edit(snapshot.version(), |tx| {
            tx.replace(id, Object::Table(update))
        })?;
        let (saved, document) = Package::open(&package.encode(&changed)?)?;
        let final_snapshot = document.snapshot()?;
        let after = final_snapshot.model();
        assert_eq!(after.object(after.order()[0])?, changed.model().object(id)?);
        assert!(
            saved
                .parts
                .text(CONTENT)?
                .contains(r#"table:display="false""#)
        );
    }
    Ok(())
}

#[test]
fn adjacent_merges_change_coverage_around_other_cells() -> Result<()> {
    let mut table = Table::new(7, 9)?;
    let anchors = [
        (1, 1, 5, 2),
        (1, 3, 2, 1),
        (1, 5, 4, 3),
        (3, 3, 3, 2),
        (5, 6, 1, 2),
    ];
    for (r, c, h, w) in anchors {
        table.set(r, c, cell(OLD, h, w))?;
    }
    for (r, c) in [(2, 0), (2, 4), (2, 8), (6, 1)] {
        table.set(r, c, cell(NEW, 1, 1))?;
    }
    let mut model = Model::default();
    model.insert(Object::Table(table))?;
    let parts = build(
        &model,
        OdfVersion::V1_3,
        &[tab("Sheet1", Visibility::Visible)],
    )?;
    let doc = xml::parse(parts.text(CONTENT)?)?;
    let mut spans = Vec::new();
    let mut covered = Vec::new();
    let mut r = 0;
    for row in doc
        .descendants()
        .filter(|n| n.has_tag_name((TABLE, "table-row")))
    {
        let bottom = r + positive(row, ROW_REPEAT)?;
        let mut c = 0;
        for node in cells(row) {
            let right = c + positive(node, COLUMN_REPEAT)?;
            if node.has_tag_name((TABLE, "covered-table-cell")) {
                covered.push((r, bottom, c, right));
            } else {
                let h = positive(node, "number-rows-spanned")?;
                let w = positive(node, "number-columns-spanned")?;
                if h > 1 || w > 1 {
                    spans.push((r, c, h, w));
                }
            }
            c = right;
        }
        r = bottom;
    }
    assert_eq!(spans, anchors);
    assert_eq!(
        covered,
        [
            (1, 2, 2, 3),
            (1, 2, 6, 8),
            (2, 3, 1, 4),
            (2, 3, 5, 8),
            (3, 4, 1, 3),
            (3, 4, 4, 5),
            (3, 4, 5, 8),
            (4, 5, 1, 8),
            (5, 6, 1, 5),
            (5, 6, 7, 8),
        ]
    );
    let (_, document) = Package::open(&parts.encode()?)?;
    let snapshot = document.snapshot()?;
    let after = snapshot.model();
    let Object::Table(reopened) = after.object(after.order()[0])? else {
        return Err(Error::InvalidPackage);
    };
    let Object::Table(original) = model.object(model.order()[0])? else {
        return Err(Error::InvalidPackage);
    };
    assert_eq!(reopened.cells().count(), original.cells().count());
    for ((r, c), value) in original.cells() {
        assert_eq!(reopened.cell(r, c).unwrap().text, value.text);
    }
    Ok(())
}

#[test]
fn empty_full_grid_merge_needs_only_two_rows() -> Result<()> {
    let mut table = Table::new(ROWS, COLUMNS)?;
    table.set(0, 0, cell("", ROWS, COLUMNS))?;
    let mut model = Model::default();
    model.insert(Object::Table(table))?;
    let parts = build(
        &model,
        OdfVersion::V1_4,
        &[tab("Sheet1", Visibility::Visible)],
    )?;
    let content = parts.text(CONTENT)?;
    assert!(content.len() < 2048);
    assert_eq!(content.matches("<table:table-row").count(), 2);
    assert!(content.contains(r#"table:number-rows-spanned="1048576""#));
    assert!(content.contains(r#"table:number-columns-spanned="16384""#));
    assert!(content.contains(r#"table:number-rows-repeated="1048575""#));
    for width in [COLUMNS - 1, COLUMNS] {
        assert!(content.contains(&format!(
            r#"<table:covered-table-cell table:number-columns-repeated="{width}"/>"#
        )));
    }
    let (_, document) = Package::open(&parts.encode()?)?;
    let opened = document.snapshot()?;
    let model = opened.model();
    let Object::Table(table) = model.object(model.order()[0])? else {
        return Err(Error::InvalidPackage);
    };
    assert_eq!(table.cells().count(), 1);
    assert_eq!(table.cell(0, 0).unwrap().text, "");
    Ok(())
}

#[test]
fn reject_inconsistent_tabs_unsupported_objects_and_invalid_text() -> Result<()> {
    let version = OdfVersion::V1_4;
    let mut model = Model::default();
    assert_eq!(
        build(&model, version, &[]).err(),
        Some(Error::Unrepresentable)
    );
    let id = model.insert(Object::Table(Table::new(1, 1)?))?;
    assert_eq!(
        build(&model, version, &[]).err(),
        Some(Error::Unrepresentable)
    );
    for bad in [
        tab("", Visibility::Visible),
        tab("\0", Visibility::Visible),
        tab("Sheet1", Visibility::VeryHidden),
    ] {
        assert_eq!(
            build(&model, version, &[bad]).err(),
            Some(Error::Unrepresentable)
        );
    }
    let tabs = [tab("Sheet1", Visibility::Visible)];
    let mut invalid = Table::new(1, 1)?;
    invalid.set(0, 0, cell("\0", 1, 1))?;
    for object in [
        Object::Table(invalid),
        Object::Table(Table::new(ROWS + 1, 1)?),
        Object::Table(Table::new(1, COLUMNS + 1)?),
        Object::Paragraph(OLD.into()),
    ] {
        model.replace(id, object)?;
        assert_eq!(
            build(&model, version, &tabs).err(),
            Some(Error::Unrepresentable)
        );
    }
    model.replace(id, Object::Table(Table::new(1, 1)?))?;
    model.insert(Object::Table(Table::new(1, 1)?))?;
    let mut tabs = [
        tab("Sheet1", Visibility::Visible),
        tab("Sheet1", Visibility::Hidden),
    ];
    assert_eq!(
        build(&model, version, &tabs).err(),
        Some(Error::Unrepresentable)
    );
    tabs[1].name = NEW.into();
    let style = model.insert_style(Style::default())?;
    model.set_style(id, Some(style))?;
    assert_eq!(
        build(&model, version, &tabs).err(),
        Some(Error::Unrepresentable)
    );
    Ok(())
}

#[test]
fn decoded_budget_counts_text_even_when_spaces_are_compressed() -> Result<()> {
    let mut table = Table::new(ROWS, COLUMNS)?;
    let value = " ".repeat(4096);
    table.set(ROWS - 1, COLUMNS - 1, cell(&value, 1, 1))?;
    let required = size_of::<Cell>() + value.len();
    let mut remaining = required - 1;
    assert_eq!(
        rows(&mut String::new(), &table, &mut remaining),
        Err(Error::Limit)
    );
    let mut remaining = required;
    let mut out = String::new();
    rows(&mut out, &table, &mut remaining)?;
    assert_eq!(remaining, 0);
    assert!(out.contains(r#"<text:s text:c="4096"/>"#));
    Ok(())
}
