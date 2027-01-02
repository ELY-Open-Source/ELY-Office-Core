//! What a protected worksheet allows. Excel lets a slicer filter when the worksheet with its table or
//! pivot table allows it. The lock of the slicer and the worksheet it lies on do not matter.
use eoc::model::{FilterCondition, SheetGraphic, SheetPermissions, SheetProtection};
use eoc::table::drawings::place;
use eoc::table::slicers::{Pick, change, insert, items, pick};
use eoc::table::timelines::choose;
use eoc::table::workbook::{add_sheet, protect_sheet};

use super::controls::with_sheet;
use super::*;

const TABLE: &[u8] = include_bytes!("../../../../tests/fixtures/objects/table_slicer.xlsx");
const PIVOT: &[u8] = include_bytes!("../../../../tests/fixtures/objects/pivot_slicer.xlsx");

/// The sample with this protection on its first worksheet, which also holds the report or table.
fn locked(source: &[u8], flags: &str) -> Vec<u8> {
    with_sheet(source, &|text| {
        let lock = format!("</sheetData><sheetProtection {flags}/>");
        text.replace("</sheetData>", &lock)
    })
}

#[test]
fn a_table_slicer_filters_when_the_protection_allows_filters() -> Result {
    for (flags, allowed) in [
        (r#"sheet="1""#, false),
        (r#"sheet="1" objects="1" scenarios="1""#, false),
        (r#"sheet="1" autoFilter="0""#, true),
        (
            r#"sheet="1" objects="1" scenarios="1" autoFilter="0""#,
            true,
        ),
        (
            r#"sheet="1" objects="1" autoFilter="1" pivotTables="0""#,
            false,
        ),
    ] {
        let (session, start) = open(&locked(TABLE, flags))?;
        let doc = session.document(start.version().document)?;
        let id = start.model().order()[0];
        let picked = pick(doc, &start, id, 0, Pick::Only(0));
        if !allowed {
            let refused = matches!(picked, Err(ModelError::Restricted { .. }));
            assert!(refused, "{flags}");
            assert_eq!(doc.snapshot()?.content_id(), start.content_id());
            continue;
        }
        let picked = picked?;
        let bytes = session.encode(&picked, SaveTarget::NewFile)?;
        let stored = part(&bytes, "xl/worksheets/sheet1.xml");
        assert!(
            stored.contains(&format!("<sheetProtection {flags}/>")),
            "{flags}"
        );
        let (_, saved) = open(&bytes)?;
        for state in [&picked, &saved] {
            let id = state.model().order()[0];
            let sheet = table(state.model(), id)?;
            let rules = &sheet.filters()[0].criteria;
            let chosen = rules.iter().find(|rule| rule.column == 0).unwrap();
            assert!(
                matches!(&chosen.condition, FilterCondition::Values { items, .. } if items == &["East"])
            );
            // Everything else stays locked.
            assert!(!state.model().sheet_permissions(id).sort);
        }
        let typed = doc.edit(picked.version(), |tx| {
            set_value(tx, at(id, 1, 0), CellValue::Number(1.))
        });
        assert!(
            matches!(typed, Err(ModelError::Restricted { .. })),
            "{flags}"
        );
    }
    Ok(())
}

#[test]
fn a_pivot_slicer_and_a_timeline_work_when_the_protection_allows_pivot_tables() -> Result {
    for (flags, allowed) in [
        (r#"sheet="1""#, false),
        (
            r#"sheet="1" objects="1" scenarios="1" autoFilter="0""#,
            false,
        ),
        (r#"sheet="1" pivotTables="0""#, true),
        (
            r#"sheet="1" objects="1" scenarios="1" pivotTables="0""#,
            true,
        ),
    ] {
        let (session, start) = open(&locked(PIVOT, flags))?;
        let doc = session.document(start.version().document)?;
        let id = start.model().order()[0];
        if !allowed {
            let picked = pick(doc, &start, id, 0, Pick::Only(1));
            let chosen = choose(doc, &start, id, 1, None);
            for refused in [picked, chosen] {
                assert!(
                    matches!(refused, Err(ModelError::Restricted { .. })),
                    "{flags}"
                );
            }
            assert_eq!(doc.snapshot()?.content_id(), start.content_id());
            continue;
        }
        let all = choose(doc, &start, id, 1, None)?;
        let north = pick(doc, &all, id, 0, Pick::Only(1))?;
        let bytes = session.encode(&north, SaveTarget::NewFile)?;
        let stored = part(&bytes, "xl/worksheets/sheet1.xml");
        assert!(
            stored.contains(&format!("<sheetProtection {flags}/>")),
            "{flags}"
        );
        let (_, saved) = open(&bytes)?;
        let id = saved.model().order()[0];
        let drawings = table(saved.model(), id)?.drawings();
        let SheetGraphic::Slicer(slicer) = &drawings[0].graphic else {
            panic!()
        };
        let chosen = items(&saved, slicer)?
            .into_iter()
            .filter(|item| item.chosen);
        let chosen: Vec<_> = chosen.map(|item| item.text).collect();
        assert_eq!(chosen, ["North"], "{flags}");
    }
    Ok(())
}

#[test]
fn the_worksheet_of_the_data_decides_and_not_that_of_the_slicer() -> Result {
    let (session, start) = open(TABLE)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let mut other = None;
    let start = doc.edit(start.version(), |tx| {
        let new = add_sheet(tx, "View")?;
        other = Some(new);
        let corner = |row, column| eoc::model::CellPoint {
            row,
            column,
            offset: [0, 0],
        };
        insert(tx, new, [corner(1, 1), corner(12, 3)], 1, 1).map(drop)
    })?;
    let view = other.unwrap();
    let locked = doc.edit(start.version(), |tx| protect_sheet(tx, view, true))?;
    let picked = pick(doc, &locked, view, 0, Pick::Only(0))?;
    let back = doc.undo(doc.undo(picked.version())?.version())?;
    let locked = doc.edit(back.version(), |tx| protect_sheet(tx, id, true))?;
    let refused = pick(doc, &locked, view, 0, Pick::Only(0));
    assert!(matches!(refused, Err(ModelError::Restricted { .. })));
    Ok(())
}

#[test]
fn objects_move_only_while_the_protection_leaves_them_free() -> Result {
    for (flags, allowed) in [
        (r#"sheet="1""#, true),
        (r#"sheet="1" autoFilter="0""#, true),
        (r#"sheet="1" objects="1""#, false),
        (r#"sheet="1" objects="1" autoFilter="0""#, false),
    ] {
        let (session, start) = open(&locked(TABLE, flags))?;
        let doc = session.document(start.version().document)?;
        let id = start.model().order()[0];
        let eoc::model::DrawingAnchor::Cells([from, mut to]) =
            table(start.model(), id)?.drawings()[0].anchor
        else {
            panic!()
        };
        to.row += 1;
        let anchor = eoc::model::DrawingAnchor::Cells([from, to]);
        let edited = doc.edit(start.version(), |tx| {
            place(tx, id, 0, anchor)?;
            change(tx, id, 0, |slicer| slicer.columns = 2)
        });
        if !allowed {
            let refused = matches!(edited, Err(ModelError::Restricted { .. }));
            assert!(refused, "{flags}");
            continue;
        }
        let bytes = session.encode(&edited?, SaveTarget::NewFile)?;
        let (_, saved) = open(&bytes)?;
        let id = saved.model().order()[0];
        assert_eq!(table(saved.model(), id)?.drawings()[0].anchor, anchor);
        let sheet = saved.model().sheet(id).unwrap();
        assert_ne!(sheet.protection, SheetProtection::None);
    }
    Ok(())
}

#[test]
fn every_permission_of_a_file_is_known() -> Result {
    let all = [
        "formatCells",
        "formatColumns",
        "formatRows",
        "insertColumns",
        "insertRows",
        "insertHyperlinks",
        "deleteColumns",
        "deleteRows",
        "sort",
        "autoFilter",
        "pivotTables",
    ];
    let read = |flags: &str| -> Result<SheetPermissions> {
        let (_, state) = open(&locked(TABLE, flags))?;
        Ok(state.model().sheet_permissions(state.model().order()[0]))
    };
    let told = |p: SheetPermissions| {
        [
            p.format_cells,
            p.format_columns,
            p.format_rows,
            p.insert_columns,
            p.insert_rows,
            p.insert_links,
            p.delete_columns,
            p.delete_rows,
            p.sort,
            p.filter,
            p.pivots,
        ]
    };
    for (at, name) in all.iter().enumerate() {
        let permissions = read(&format!(
            r#"sheet="1" objects="1" scenarios="1" {name}="0""#
        ))?;
        let mut expected = [false; 11];
        expected[at] = true;
        assert_eq!(told(permissions), expected, "{name}");
        assert!(!permissions.objects && !permissions.scenarios);
    }
    let plain = read(r#"sheet="1""#)?;
    assert!(plain.objects && plain.scenarios);
    assert_eq!(told(plain), [false; 11]);
    Ok(())
}
