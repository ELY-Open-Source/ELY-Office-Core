//! Inserting, changing and removing form controls.
use eoc::model::{BarKind, CellPoint, CheckState, Control, ControlKind, SheetDrawing, Transaction};
use eoc::table::controls::{Press, change, insert, press, remove, shown};
use eoc::table::edit::{Axis, Resize, resize};
use eoc::table::workbook::{SheetImpact, add_sheet, copy_sheet, removal};

use super::controls::{FORMS, controls};
use super::*;

fn corners(row: u32, rows: u32) -> [CellPoint; 2] {
    let at = |row, column, offset| CellPoint {
        row,
        column,
        offset,
    };
    [at(row, 1, [95_250, 19_050]), at(row + rows, 3, [0, 0])]
}

fn bar(kind: BarKind) -> ControlKind {
    ControlKind::Bar {
        kind,
        value: 4,
        min: 1,
        max: 30,
        step: 2,
        page: 8,
    }
}

/// One control of every kind, each with the cell in column H of its first row if it has one.
fn every_kind(tx: &mut Transaction<'_>, id: ObjectId) -> std::result::Result<(), ModelError> {
    for row in 0..4 {
        set_value(tx, at(id, row, 9), CellValue::Text(format!("Entry {row}")))?;
    }
    let list = |multiple, drop| ControlKind::List {
        items: Some(area(id, 0, 9, 4, 1)),
        chosen: vec![2],
        multiple,
        top: 0,
        drop,
    };
    let option = |on| ControlKind::OptionButton { first: false, on };
    for (row, rows, kind, caption, linked) in [
        (
            0,
            1,
            ControlKind::CheckBox(CheckState::Mixed),
            "A & B",
            true,
        ),
        (2, 6, ControlKind::GroupBox, "Size", false),
        (3, 1, option(false), "Small", true),
        (5, 1, option(true), "Large", false),
        (9, 5, list(false, None), "", true),
        (15, 5, list(true, None), "", false),
        (21, 1, list(false, Some(8)), "", true),
        (23, 1, bar(BarKind::Horizontal), "", true),
        (25, 6, bar(BarKind::Vertical), "", true),
        (32, 3, bar(BarKind::Spinner), "", true),
        (36, 2, ControlKind::Button, "Press", false),
        (39, 1, ControlKind::Label, "Text <1>", false),
    ] {
        let link = linked.then(|| at(id, row, 7));
        insert(tx, id, corners(row, rows), kind, caption, link)?;
    }
    Ok(())
}

/// Everything but the numbers that belong to one file.
fn told(state: &Snapshot) -> Vec<(SheetDrawing, Control)> {
    let id = state.model().order()[0];
    let mut all = controls(state);
    for (drawing, control) in &mut all {
        let link = control.link.take();
        assert!(link.is_none_or(|link| link.table == id));
        if let Some(items) = control.items_mut() {
            *items = None;
        }
        drawing.graphic = eoc::model::SheetGraphic::Unsupported;
    }
    all
}

#[test]
fn new_controls_of_every_kind_are_written_and_read_back() -> Result {
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let key = session.create(Xlsx(class))?;
        let doc = session.document(key)?;
        let blank = doc.snapshot()?;
        let id = blank.model().order()[0];
        let made = doc.edit(blank.version(), |tx| every_kind(tx, id))?;
        let names: Vec<_> = controls(&made).into_iter().map(|(d, _)| d.name).collect();
        assert_eq!(
            names[..5],
            [
                "Check Box 1",
                "Group Box 2",
                "Option Button 3",
                "Option Button 4",
                "List Box 5"
            ]
        );
        // The first button of the group box starts it and keeps the linked cell.
        for (index, first, link) in [(2, true, Some(at(id, 3, 7))), (3, false, None)] {
            let control = &controls(&made)[index].1;
            assert!(
                matches!(control.kind, ControlKind::OptionButton { first: f, .. } if f == first)
            );
            assert_eq!(control.link, link);
        }
        // Each linked cell holds the state of its control from the start.
        let value = |row| table(made.model(), id).unwrap().value(row, 7);
        assert_eq!(value(0), CellValue::Error("#N/A".into()));
        for (row, expected) in [(3, 2.), (9, 2.), (21, 2.), (23, 4.), (32, 4.)] {
            assert_eq!(value(row), CellValue::Number(expected), "{row}");
        }
        let bytes = session.encode(&made, SaveTarget::NewFile)?;
        let (_, saved) = open(&bytes)?;
        assert_eq!(told(&saved), told(&made), "{class:?}");
        let other = saved.model().order()[0];
        for ((_, a), (_, b)) in controls(&made).iter().zip(&controls(&saved)) {
            let moved = |cell: CellAddress| at(other, cell.row, cell.column);
            assert_eq!(a.link.map(moved), b.link);
        }

        // They can be clicked at once, and undo takes all of them back.
        let clicked = doc.edit(made.version(), |tx| {
            press(tx, id, 2, Press::Click)?;
            press(tx, id, 7, Press::Steps(1)).map(drop)
        })?;
        let value = |row| table(clicked.model(), id).unwrap().value(row, 7);
        assert_eq!(value(3), CellValue::Number(1.));
        assert_eq!(value(23), CellValue::Number(6.));
        let back = doc.undo(clicked.version())?;
        let back = doc.undo(back.version())?;
        assert_eq!(back.content_id(), blank.content_id());
    }
    Ok(())
}

#[test]
fn a_changed_and_a_removed_control_leave_the_others_alone() -> Result {
    let (session, start) = open(FORMS)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let changed = doc.edit(start.version(), |tx| {
        change(tx, id, 0, |control| control.caption = "Yes & no".into())?;
        change(tx, id, 3, |control| control.link = Some(at(id, 9, 4)))?;
        change(tx, id, 7, |control| {
            if let ControlKind::Bar { max, step, .. } = &mut control.kind {
                (*max, *step) = (400, 25);
            }
        })
    })?;
    // A group has one linked cell, and its first button holds it.
    assert_eq!(controls(&changed)[2].1.link, Some(at(id, 9, 4)));
    let value = table(changed.model(), id)?.value(9, 4);
    assert_eq!(value, CellValue::Number(2.));
    let bytes = session.encode(&changed, SaveTarget::NewFile)?;
    let (_, saved) = open(&bytes)?;
    assert_eq!(told(&saved), told(&changed));
    let props = part(&bytes, "xl/ctrlProps/ctrlProp8.xml");
    assert!(
        props.contains(r#"inc="25""#) && props.contains(r#"max="400""#),
        "{props}"
    );
    for name in ["xl/drawings/drawing1.xml", "xl/drawings/vmlDrawing1.vml"] {
        assert!(part(&bytes, name).contains("Yes &amp; no"), "{name}");
    }

    // The link of a group goes with its first option button, and the other one starts the group.
    let removed = doc.edit(changed.version(), |tx| {
        remove(tx, id, 7)?;
        remove(tx, id, 2)
    })?;
    let left = controls(&removed);
    assert_eq!(left.len(), 9);
    assert_eq!(left[2].1.link, None);
    let kind = shown(&removed, id, 2).unwrap();
    assert!(matches!(
        kind,
        ControlKind::OptionButton { first: true, .. }
    ));
    let bytes = session.encode(&removed, SaveTarget::NewFile)?;
    let all = parts(&bytes);
    for number in 1..=11 {
        let name = format!("xl/ctrlProps/ctrlProp{number}.xml");
        assert_eq!(all.contains_key(&name), !matches!(number, 3 | 8), "{name}");
        assert_eq!(
            part(&bytes, "[Content_Types].xml").contains(&name),
            all.contains_key(&name)
        );
    }
    for name in ["xl/drawings/drawing1.xml", "xl/drawings/vmlDrawing1.vml"] {
        let text = part(&bytes, name);
        assert!(!text.contains("s1027") && !text.contains("s1032"), "{name}");
        assert!(text.contains("s1028"), "{name}");
    }
    let (_, saved) = open(&bytes)?;
    assert_eq!(told(&saved), told(&removed));

    let none = doc.edit(removed.version(), |tx| {
        for _ in 0..9 {
            remove(tx, id, 0)?;
        }
        Ok(())
    })?;
    let bytes = session.encode(&none, SaveTarget::NewFile)?;
    assert!(!part(&bytes, "xl/worksheets/sheet1.xml").contains("control"));
    assert!(!parts(&bytes).keys().any(|name| name.contains("ctrlProp")));
    let (_, saved) = open(&bytes)?;
    assert!(controls(&saved).is_empty());
    Ok(())
}

#[test]
fn a_released_link_disappears_and_a_deleted_cell_leaves_a_broken_one() -> Result {
    let (session, start) = open(FORMS)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let released = doc.edit(start.version(), |tx| {
        change(tx, id, 0, |control| control.link = None)
    })?;
    let cut = doc.edit(released.version(), |tx| {
        resize(tx, id, Axis::Rows, 2, 1, Resize::Delete)
    })?;
    let bytes = session.encode(&cut, SaveTarget::NewFile)?;
    let (check, list) = (
        part(&bytes, "xl/ctrlProps/ctrlProp1.xml"),
        part(&bytes, "xl/ctrlProps/ctrlProp5.xml"),
    );
    assert!(!check.contains("fmlaLink"), "{check}");
    assert!(list.contains(r##"fmlaLink="#REF!""##), "{list}");
    assert_eq!(
        part(&bytes, "xl/drawings/vmlDrawing1.vml")
            .matches("#REF!")
            .count(),
        1
    );
    let (_, saved) = open(&bytes)?;
    let broken: Vec<_> = controls(&saved)
        .iter()
        .map(|(_, c)| c.broken_link)
        .collect();
    assert_eq!(broken.iter().filter(|broken| **broken).count(), 1);
    assert!(broken[4]);
    Ok(())
}

#[test]
fn the_controls_of_a_copied_worksheet_use_its_own_cells() -> Result {
    let (session, start) = open(FORMS)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let mut copy = None;
    let state = doc.edit(start.version(), |tx| {
        copy = Some(copy_sheet(tx, id, "Second")?);
        Ok(())
    })?;
    let copy = copy.unwrap();
    let state = doc.edit(state.version(), |tx| {
        press(tx, copy, 0, Press::Click).map(drop)
    })?;
    let value = |sheet| table(state.model(), sheet).unwrap().value(0, 4);
    assert_eq!(value(id), CellValue::Boolean(true));
    assert_eq!(value(copy), CellValue::Boolean(false));
    let links = |sheet| -> Vec<_> {
        let drawings = table(state.model(), sheet).unwrap().drawings().iter();
        let controls = drawings.filter_map(|drawing| match &drawing.graphic {
            eoc::model::SheetGraphic::Control(control) => Some(control),
            _ => None,
        });
        controls
            .flat_map(|control| {
                let items = control.items().map(|items| items.table);
                [control.link.map(|link| link.table), items]
            })
            .flatten()
            .collect()
    };
    assert_eq!(links(copy).len(), links(id).len());
    assert!(links(copy).iter().all(|table| *table == copy));
    assert!(links(id).iter().all(|table| *table == id));
    Ok(())
}

#[test]
fn a_control_needs_cells_that_exist() -> Result {
    let (session, start) = open(FORMS)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let beyond = at(id, u32::MAX, 0);
    let refused = doc.edit(start.version(), |tx| {
        change(tx, id, 0, |control| control.link = Some(beyond))
    });
    assert_eq!(refused.err(), Some(ModelError::InvalidCell(beyond)));
    let wide = area(id, 0, 0, 2, 2);
    let refused = doc.edit(start.version(), |tx| {
        change(tx, id, 4, |control| {
            if let Some(items) = control.items_mut() {
                *items = Some(wide);
            }
        })
    });
    assert_eq!(refused.err(), Some(ModelError::InvalidRange(wide)));
    let refused = doc.edit(start.version(), |tx| {
        change(tx, id, 0, |control| control.kind = ControlKind::Label)
    });
    assert_eq!(refused.err(), Some(ModelError::InvalidLocation));
    Ok(())
}

#[test]
fn deleting_a_worksheet_breaks_links_and_takes_the_slicers_of_its_tables_along() -> Result {
    let cached = |state: &Snapshot| -> Vec<_> {
        let sheets = state.model().order().iter();
        let all = sheets.flat_map(|id| table(state.model(), *id).unwrap().drawings());
        all.filter_map(|drawing| Some(drawing.graphic.cached()?.0.to_owned()))
            .collect()
    };
    let names = |state: &Snapshot| state.model().defined_names().count();

    let (session, start) = open(FORMS)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let mut other = None;
    let start = doc.edit(start.version(), |tx| {
        let data = add_sheet(tx, "Data")?;
        other = Some(data);
        change(tx, id, 0, |control| control.link = Some(at(data, 0, 0)))?;
        change(tx, id, 4, |control| {
            *control.items_mut().unwrap() = Some(area(data, 1, 0, 3, 1));
        })
    })?;
    let other = other.unwrap();
    let plan = removal(&start, other)?;
    assert_eq!(
        plan.impacts(),
        [0, 4].map(|index| SheetImpact::Drawing { sheet: id, index })
    );
    let all = controls(&plan.confirm(doc)?);
    assert_eq!((all[0].1.link, all[0].1.broken_link), (None, true));
    assert_eq!(all[4].1.items(), None);
    assert!(all[4].1.link.is_some());

    let source = include_bytes!("../../../../tests/fixtures/objects/table_slicer.xlsx");
    for slicer_sheet in [false, true] {
        let (session, start) = open(source)?;
        let doc = session.document(start.version().document)?;
        let id = start.model().order()[0];
        let mut other = None;
        // One slicer lies on another worksheet than its table.
        let start = doc.edit(start.version(), |tx| {
            let new = add_sheet(tx, "Second")?;
            other = Some(new);
            let found = table(tx.model(), id)?.structured_tables()[0].clone();
            let column = found.columns[2].id;
            eoc::table::slicers::insert(tx, new, corners(2, 12), found.id, column).map(drop)
        })?;
        let other = other.unwrap();
        assert_eq!((cached(&start).len(), names(&start)), (3, 3));
        let gone = if slicer_sheet { other } else { id };
        let plan = removal(&start, gone)?;
        let impacts: &[_] = if slicer_sheet {
            &[]
        } else {
            &[SheetImpact::Drawing {
                sheet: other,
                index: 0,
            }]
        };
        assert_eq!(plan.impacts(), impacts);
        let next = plan.confirm(doc)?;
        let left = if slicer_sheet { 2 } else { 0 };
        assert_eq!((cached(&next).len(), names(&next)), (left, left));
    }

    // Excel keeps a slicer whose pivot table is gone. Until EOC can store one, the worksheet stays.
    let source = include_bytes!("../../../../tests/fixtures/objects/pivot_slicer.xlsx");
    let (session, start) = open(source)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let mut other = None;
    let start = doc.edit(start.version(), |tx| {
        let new = add_sheet(tx, "Second")?;
        other = Some(new);
        let drawings = table(tx.model(), id)?.drawings().to_vec();
        let mut next = table(tx.model(), new)?.clone();
        next.set_drawings(drawings).unwrap();
        tx.replace(new, eoc::model::Object::Table(next))
    })?;
    let refused = removal(&start, id)?.confirm(doc);
    assert_eq!(refused.err(), Some(ModelError::SheetInUse(id)));
    Ok(())
}

/// Excel 16.0.20625 removes a slicer on another worksheet with the table that it filters.
#[test]
fn a_file_whose_table_is_deleted_is_saved_without_the_slicer_on_another_worksheet() -> Result {
    let source = include_bytes!("../../../../tests/fixtures/objects/table_slicer.xlsx");
    let (session, start) = open(source)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let start = doc.edit(start.version(), |tx| {
        let new = add_sheet(tx, "Second")?;
        let found = table(tx.model(), id)?.structured_tables()[0].clone();
        let column = found.columns[2].id;
        eoc::table::slicers::insert(tx, new, corners(2, 12), found.id, column).map(drop)
    })?;
    let filed = session.encode(&start, SaveTarget::NewFile)?;

    let (session, start) = open(&filed)?;
    let doc = session.document(start.version().document)?;
    let [first, second] = start.model().order() else {
        panic!("two worksheets")
    };
    let shown = |state: &Snapshot, id| table(state.model(), id).unwrap().drawings().len();
    assert_eq!(shown(&start, *second), 1);
    let next = removal(&start, *first)?.confirm(doc)?;
    let saved = session.encode(&next, SaveTarget::NewFile)?;
    let (_, last) = open(&saved)?;
    let [left] = last.model().order() else {
        panic!("one worksheet")
    };
    assert_eq!(shown(&last, *left), 0);
    let names = zip::ZipArchive::new(std::io::Cursor::new(&saved[..])).unwrap();
    let lost = ["slicers/", "slicerCaches/", "tables/"];
    for name in names.file_names() {
        let name = name.unwrap();
        assert!(!lost.iter().any(|part| name.contains(part)), "{name}");
    }
    Ok(())
}
