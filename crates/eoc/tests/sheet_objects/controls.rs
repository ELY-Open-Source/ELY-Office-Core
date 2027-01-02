//! Form controls and embedded objects: reading, and following their cells.
use std::io::Write;

use eoc::model::{
    BarKind, Capability, CheckState, Control, ControlKind, DiagnosticKind, DrawingAnchor, Location,
    SheetDrawing, SheetGraphic,
};
use eoc::table::edit::{Axis, Resize, resize};

use super::*;

pub const FORMS: &[u8] = include_bytes!("../../../../tests/fixtures/objects/form_controls.xlsx");
const ACTIVE: &[u8] = include_bytes!("../../../../tests/fixtures/objects/activex.xlsx");
const SHEET: &str = "xl/worksheets/sheet1.xml";

pub fn controls(snapshot: &Snapshot) -> Vec<(SheetDrawing, Control)> {
    let id = snapshot.model().order()[0];
    table(snapshot.model(), id)
        .unwrap()
        .drawings()
        .iter()
        .filter_map(|drawing| match &drawing.graphic {
            SheetGraphic::Control(control) => Some((drawing.clone(), (**control).clone())),
            _ => None,
        })
        .collect()
}

/// First row and column of an anchor, then its last row and column.
fn cells(drawing: &SheetDrawing) -> [u32; 4] {
    let DrawingAnchor::Cells([from, to]) = drawing.anchor else {
        panic!("{drawing:?}")
    };
    [from.row, from.column, to.row, to.column]
}

/// The file with another worksheet part.
pub fn with_sheet(source: &[u8], edit: &dyn Fn(String) -> String) -> Vec<u8> {
    with_part(source, SHEET, edit)
}

/// The file with another text in one of its parts.
pub fn with_part(source: &[u8], changed: &str, edit: &dyn Fn(String) -> String) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in parts(source) {
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file(name.as_str(), options).unwrap();
        let data = if name == changed {
            edit(String::from_utf8(data).unwrap()).into_bytes()
        } else {
            data
        };
        zip.write_all(&data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn the_controls_of_a_worksheet_are_read_with_their_cells_state_and_caption() -> Result {
    let (_, start) = open(FORMS)?;
    let id = start.model().order()[0];
    let all = controls(&start);
    let list = |items, chosen: &[u32], multiple, drop| ControlKind::List {
        items,
        chosen: chosen.to_vec(),
        multiple,
        top: 0,
        drop,
    };
    let bar = |kind, value, min, max, step| ControlKind::Bar {
        kind,
        value,
        min,
        max,
        step,
        page: 10,
    };
    let items = Some(area(id, 0, 7, 5, 1));
    let option = |first, on| ControlKind::OptionButton { first, on };
    let expected = [
        (
            "Check Box 1",
            ControlKind::CheckBox(CheckState::On),
            "Check",
            Some(0),
        ),
        ("Group Box 2", ControlKind::GroupBox, "Group", None),
        (
            "Option Button 3",
            option(true, false),
            "Option Button 3",
            Some(1),
        ),
        (
            "Option Button 4",
            option(false, true),
            "Option Button 4",
            None,
        ),
        ("List Box 5", list(items, &[3], false, None), "", Some(2)),
        ("List Box 6", list(items, &[], true, None), "", None),
        (
            "Drop Down 7",
            list(items, &[2], false, Some(4)),
            "",
            Some(3),
        ),
        (
            "Scroll Bar 8",
            bar(BarKind::Horizontal, 20, 5, 50, 3),
            "",
            Some(4),
        ),
        ("Spinner 9", bar(BarKind::Spinner, 4, 0, 9, 2), "", Some(5)),
        ("Button 10", ControlKind::Button, "Run", None),
        ("Label 11", ControlKind::Label, "Label", None),
    ];
    assert_eq!(all.len(), expected.len());
    for ((drawing, control), (name, kind, caption, row)) in all.iter().zip(expected) {
        assert_eq!(drawing.name, name);
        assert_eq!(control.kind, kind, "{name}");
        assert_eq!(control.caption, caption, "{name}");
        assert_eq!(control.link, row.map(|row| at(id, row, 4)), "{name}");
        // The macro is only named. Excel leaves buttons off the paper.
        let button = name == "Button 10";
        assert_eq!(control.macro_name.as_deref(), button.then_some("DoIt"));
        assert_eq!(drawing.printed, !button, "{name}");
    }

    let (_, active) = open(ACTIVE)?;
    let id = active.model().order()[0];
    let [(drawing, control)] = &controls(&active)[..] else {
        panic!()
    };
    assert_eq!(control.kind, ControlKind::Embedded { items: None });
    assert_eq!(control.link, Some(at(id, 0, 3)));
    assert_eq!(cells(drawing), [1, 1, 3, 3]);
    Ok(())
}

/// An object that moves with its first cell, as Excel inserts them.
fn with_cells(text: String) -> String {
    text.replace("<anchor>", r#"<anchor moveWithCells="1">"#)
}

#[test]
fn controls_and_their_cells_follow_inserted_and_deleted_rows_like_in_excel() -> Result {
    let (session, start) = open(FORMS)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let old = controls(&start);

    // Excel 16.0.20625: every link, range and position moves down by the inserted row.
    let moved = doc.edit(start.version(), |tx| {
        resize(tx, id, Axis::Rows, 0, 1, Resize::Insert)
    })?;
    let bytes = session.encode(&moved, SaveTarget::NewFile)?;
    let (_, saved) = open(&bytes)?;
    let sheet = saved.model().order()[0];
    for ((was, a), (now, b)) in old.iter().zip(&controls(&saved)) {
        let [top, left, bottom, right] = cells(was);
        assert_eq!(
            cells(now),
            [top + 1, left, bottom + 1, right],
            "{}",
            was.name
        );
        let down = a.link.map(|cell| at(sheet, cell.row + 1, cell.column));
        assert_eq!(b.link, down, "{}", was.name);
        let list = a.items().map(|_| area(sheet, 1, 7, 5, 1));
        assert_eq!(b.items(), list, "{}", was.name);
    }
    assert!(part(&bytes, "xl/ctrlProps/ctrlProp1.xml").contains(r#"fmlaLink="$E$2""#));
    assert!(part(&bytes, "xl/ctrlProps/ctrlProp5.xml").contains(r#"fmlaRange="$H$2:$H$6""#));
    // The copies in the drawing and the VML part have to agree with the worksheet.
    let vml = part(&bytes, "xl/drawings/vmlDrawing1.vml");
    assert!(vml.contains("0, 40, 1, 20, 2, 72, 3, 4") && vml.contains("$H$2:$H$6"));
    assert!(!vml.contains("$H$1:$H$5"));
    let drawing = part(&bytes, "xl/drawings/drawing1.xml");
    assert!(drawing.contains("<xdr:row>1</xdr:row><xdr:rowOff>127000</xdr:rowOff>"));

    // Deleting the linked row breaks the link, and the check box stays.
    let cut = doc.edit(moved.version(), |tx| {
        resize(tx, id, Axis::Rows, 1, 1, Resize::Delete)
    })?;
    let bytes = session.encode(&cut, SaveTarget::NewFile)?;
    assert!(part(&bytes, "xl/ctrlProps/ctrlProp1.xml").contains(r##"fmlaLink="#REF!""##));
    let (_, saved) = open(&bytes)?;
    let after = controls(&saved);
    assert_eq!((after.len(), after[0].1.link), (11, None));
    assert_eq!(
        after[4].1.items(),
        Some(area(saved.model().order()[0], 1, 7, 4, 1))
    );

    let mut back = cut;
    while doc.can_undo(back.version())? {
        back = doc.undo(back.version())?;
    }
    assert_eq!(back.content_id(), start.content_id());

    // An embedded control is kept as it is and moves with its cell.
    // The sample does not move with the cells, but its linked cell always does.
    let follows = with_sheet(ACTIVE, &with_cells);
    for (source, place) in [(ACTIVE, [1, 1, 3, 3]), (&follows[..], [1, 3, 3, 5])] {
        let (session, start) = open(source)?;
        let doc = session.document(start.version().document)?;
        let id = start.model().order()[0];
        let moved = doc.edit(start.version(), |tx| {
            resize(tx, id, Axis::Columns, 0, 2, Resize::Insert)
        })?;
        let bytes = session.encode(&moved, SaveTarget::NewFile)?;
        let kept = "xl/activeX/activeX1.xml";
        assert!(parts(&bytes)[kept] == parts(ACTIVE)[kept]);
        let (_, saved) = open(&bytes)?;
        let [(drawing, control)] = &controls(&saved)[..] else {
            panic!()
        };
        assert_eq!(cells(drawing), place);
        assert_eq!(control.link, Some(at(saved.model().order()[0], 0, 5)));
    }
    Ok(())
}

#[test]
fn an_embedded_object_moves_and_one_without_a_known_place_blocks_the_edit_by_name() -> Result {
    let change = |edit: &dyn Fn(String) -> String| with_sheet(ACTIVE, edit);
    // The same place, stated for an embedded document instead of an ActiveX control.
    let document = change(&|text| {
        with_cells(text)
            .replace("controls>", "oleObjects>")
            .replace("controlPr", "objectPr")
            .replace(r#" linkedCell="D1""#, "")
            .replace("<control ", r#"<oleObject progId="Document" "#)
            .replace("</control>", "</oleObject>")
    });
    let (session, start) = open(&document)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let moved = doc.edit(start.version(), |tx| {
        resize(tx, id, Axis::Rows, 0, 1, Resize::Insert)
    })?;
    let (_, saved) = open(&session.encode(&moved, SaveTarget::NewFile)?)?;
    assert_eq!(cells(&controls(&saved)[0].0), [2, 1, 4, 3]);

    // Without the newer markup only the VML part knows the object.
    let old = change(&|text| {
        let start = text.find("<mc:AlternateContent>").unwrap();
        let end = text.rfind("</mc:AlternateContent>").unwrap() + "</mc:AlternateContent>".len();
        format!("{}{}", &text[..start], &text[end..])
    });
    // The place that older versions of Excel store there.
    let old = with_part(&old, "xl/drawings/vmlDrawing1.vml", &|text| {
        let place = "<x:Anchor>1, 0, 1, 0, 3, 0, 3, 0</x:Anchor><x:CF>";
        text.replace("<x:CF>", place)
    });
    let (session, start) = open(&old)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    assert!(matches!(
        controls(&start)[0].1.kind,
        ControlKind::Unknown { .. }
    ));
    let refused = doc.edit(start.version(), |tx| {
        resize(tx, id, Axis::Rows, 0, 1, Resize::Insert)
    });
    assert_eq!(
        refused.err(),
        Some(ModelError::Restricted {
            object: Some(id),
            level: Capability::Preserve,
            reason: DiagnosticKind::UnsupportedObject,
        })
    );
    let typed = doc.edit(start.version(), |tx| {
        set_value(tx, at(id, 2, 2), CellValue::Number(1.))
    })?;
    assert!(session.encode(&typed, SaveTarget::NewFile).is_ok());

    // Both are named when the file opens, and neither locks its cells.
    for bytes in [ACTIVE, &document[..], &old] {
        let (_, state) = open(bytes)?;
        let named = state.model().diagnostics().any(|note| {
            note.kind == DiagnosticKind::UnknownLayoutOption
                && matches!(note.location, Location::Cells(_) | Location::Object(_))
        });
        assert!(named);
    }
    Ok(())
}

#[test]
fn controls_are_a_named_loss_in_ods() -> Result {
    let (session, start) = open(FORMS)?;
    let plan = session.plan_conversion(&start, Ods(V1_4))?;
    assert!(plan.requires_confirmation());
    let (_, ods) = open(&plan.encode_confirmed()?)?;
    let id = ods.model().order()[0];
    assert_eq!(table(ods.model(), id)?.value(2, 4), CellValue::Number(3.));
    Ok(())
}
