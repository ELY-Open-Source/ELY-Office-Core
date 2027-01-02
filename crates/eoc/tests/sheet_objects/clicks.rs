//! Clicks on form controls and what a linked cell makes them show.
use eoc::model::{CheckState, ControlKind, DiagnosticKind};
use eoc::table::controls::{Press, press, shown};

use super::controls::{FORMS, controls, with_sheet};
use super::*;

#[test]
fn pressing_a_control_changes_its_cell_in_one_step_and_survives_saving() -> Result {
    let (session, start) = open(FORMS)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let value = |state: &Snapshot, row| table(state.model(), id).unwrap().value(row, 4);
    // Control, action, linked row and the value that Excel writes there.
    let steps = [
        (0, Press::Click, 0, CellValue::Boolean(false)),
        (2, Press::Click, 1, CellValue::Number(1.)),
        (4, Press::Entry(5), 2, CellValue::Number(5.)),
        (6, Press::Entry(4), 3, CellValue::Number(4.)),
        (7, Press::Steps(-1), 4, CellValue::Number(17.)),
        (7, Press::Pages(9), 4, CellValue::Number(50.)),
        (7, Press::Value(-3), 4, CellValue::Number(5.)),
        (8, Press::Steps(-1), 5, CellValue::Number(6.)),
        (8, Press::Steps(-9), 5, CellValue::Number(9.)),
    ];
    let mut state = start.clone();
    for (index, action, row, expected) in steps {
        let before = state.content_id();
        let next = doc.edit(state.version(), |tx| press(tx, id, index, action).map(drop))?;
        assert_eq!(value(&next, row), expected, "{index} {action:?}");
        let undone = doc.undo(next.version())?;
        assert_eq!(undone.content_id(), before);
        state = doc.redo(undone.version())?;
    }
    // Choosing one option button releases the other one of its group box.
    let on = |state: &Snapshot, index| {
        let kind = shown(state, state.model().order()[0], index).unwrap();
        matches!(kind, ControlKind::OptionButton { on: true, .. })
    };
    assert!(on(&state, 2) && !on(&state, 3));
    for entry in [3, 1, 4, 3] {
        state = doc.edit(state.version(), |tx| {
            press(tx, id, 5, Press::Entry(entry)).map(drop)
        })?;
    }
    for (index, action) in [
        (1, Press::Click),
        (4, Press::Entry(6)),
        (8, Press::Pages(1)),
    ] {
        let refused = doc.edit(state.version(), |tx| press(tx, id, index, action).map(drop));
        assert_eq!(refused.err(), Some(ModelError::InvalidLocation), "{index}");
    }
    // A button names its macro and changes nothing.
    let content = state.content_id();
    let mut named = None;
    let same = doc.edit(state.version(), |tx| {
        named = press(tx, id, 9, Press::Click)?;
        Ok(())
    })?;
    assert_eq!(
        (named.as_deref(), same.content_id()),
        (Some("DoIt"), content)
    );

    let bytes = session.encode(&same, SaveTarget::NewFile)?;
    for (number, expected) in [
        (3, r#"checked="Checked""#),
        (5, r#"sel="5""#),
        (6, r#"multiSel="4, 1""#),
        (7, r#"sel="4""#),
        (8, r#"val="5""#),
        (9, r#"val="9""#),
    ] {
        let props = part(&bytes, &format!("xl/ctrlProps/ctrlProp{number}.xml"));
        assert!(props.contains(expected), "{props}");
    }
    for number in [1, 4] {
        let props = part(&bytes, &format!("xl/ctrlProps/ctrlProp{number}.xml"));
        assert!(!props.contains("checked"), "{props}");
    }
    let (_, saved) = open(&bytes)?;
    let states = |state: &Snapshot| {
        let all = controls(state);
        all.into_iter()
            .map(|(_, control)| match control.kind {
                ControlKind::List { chosen, .. } => format!("{chosen:?}"),
                ControlKind::Bar { value, .. } => value.to_string(),
                other => format!("{other:?}"),
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(states(&saved), states(&same));
    Ok(())
}

#[test]
fn a_control_shows_what_its_linked_cell_says() -> Result {
    let (session, start) = open(FORMS)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let kind = |row, value: CellValue, index| {
        let state = doc.snapshot().unwrap();
        let state = doc
            .edit(state.version(), |tx| set_value(tx, at(id, row, 4), value))
            .unwrap();
        shown(&state, id, index).unwrap()
    };
    let text = |value: &str| CellValue::Text(value.into());
    let number = CellValue::Number;
    // Every pair was read from Excel 16.0.20625 after the cell had been changed.
    for (value, expected) in [
        (number(1.), CheckState::On),
        (number(0.), CheckState::Off),
        (text("x"), CheckState::Off),
        (CellValue::Blank, CheckState::Off),
        (CellValue::Error("#N/A".into()), CheckState::Mixed),
    ] {
        assert_eq!(
            kind(0, value.clone(), 0),
            ControlKind::CheckBox(expected),
            "{value:?}"
        );
    }
    for (value, first, second) in [
        (number(0.), false, false),
        (number(1.), true, false),
        (number(2.), false, true),
        (number(3.), false, false),
        (CellValue::Boolean(true), true, false),
        (CellValue::Blank, false, false),
    ] {
        for (index, expected) in [(2, first), (3, second)] {
            let ControlKind::OptionButton { on, .. } = kind(1, value.clone(), index) else {
                panic!()
            };
            assert_eq!(on, expected, "{value:?} {index}");
        }
    }
    for (value, expected) in [(0., vec![]), (5., vec![5]), (6., vec![5]), (-1., vec![])] {
        let ControlKind::List { chosen, .. } = kind(2, number(value), 4) else {
            panic!()
        };
        assert_eq!(chosen, expected, "{value}");
    }
    for (cell, expected) in [(-4., 5), (7., 7), (99., 50)] {
        let ControlKind::Bar { value, .. } = kind(4, number(cell), 7) else {
            panic!()
        };
        assert_eq!(value, expected, "{cell}");
    }
    Ok(())
}

#[test]
fn on_a_protected_worksheet_the_lock_of_the_linked_cell_decides() -> Result {
    // Excel 16.0.20625 gives the same answers with and without protected objects.
    for flags in [r#"sheet="1""#, r#"sheet="1" objects="1" scenarios="1""#] {
        let bytes = with_sheet(FORMS, &|text| {
            let open =
                r#"<protectedRanges><protectedRange name="Free" sqref="E1:E2"/></protectedRanges>"#;
            text.replace(
                "</sheetData>",
                &format!("</sheetData><sheetProtection {flags}/>{open}"),
            )
        });
        let (session, start) = open(&bytes)?;
        let doc = session.document(start.version().document)?;
        let id = start.model().order()[0];
        let value = |state: &Snapshot, row| table(state.model(), id).unwrap().value(row, 4);
        let mut state = start.clone();
        for (index, action) in [
            (0, Press::Click),
            (2, Press::Click),
            // A list with several choices has no linked cell.
            (5, Press::Entry(2)),
        ] {
            state = doc.edit(state.version(), |tx| press(tx, id, index, action).map(drop))?;
        }
        assert_eq!(value(&state, 0), CellValue::Boolean(false), "{flags}");
        assert_eq!(value(&state, 1), CellValue::Number(1.), "{flags}");
        for (index, action) in [(4, Press::Entry(5)), (7, Press::Steps(1))] {
            let refused = doc.edit(state.version(), |tx| press(tx, id, index, action).map(drop));
            assert!(
                matches!(
                    refused,
                    Err(ModelError::Restricted {
                        reason: DiagnosticKind::ProtectedRegion,
                        ..
                    })
                ),
                "{flags} {index}"
            );
            assert_eq!(doc.snapshot()?.content_id(), state.content_id());
        }
        let (_, saved) = open(&session.encode(&state, SaveTarget::NewFile)?)?;
        let id = saved.model().order()[0];
        let kept = table(saved.model(), id)?.value(0, 4);
        assert_eq!(kept, CellValue::Boolean(false), "{flags}");
    }
    Ok(())
}
