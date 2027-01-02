//! Changes to the sheets of workbooks with drawings, controls, slicers and notes, most of them written by Excel.
#[path = "support/workbook.rs"]
mod support;

use eoc::model::{CellAddress, CellValue, Model, ModelError, SheetGraphic, Transaction};
use eoc::table::{
    edit::{Axis, Resize, resize, set_value},
    organize::{Arriving, paste_pictures},
    workbook,
};
use eoc::{SaveTarget, Session};
use support::{open, parts, save, sheet, text};

const OBJECTS: [(&str, &[u8]); 5] = [
    (
        "activex",
        include_bytes!("../../../tests/fixtures/objects/activex.xlsx"),
    ),
    (
        "cell_checkbox",
        include_bytes!("../../../tests/fixtures/objects/cell_checkbox.xlsx"),
    ),
    (
        "form_controls",
        include_bytes!("../../../tests/fixtures/objects/form_controls.xlsx"),
    ),
    (
        "pivot_slicer",
        include_bytes!("../../../tests/fixtures/objects/pivot_slicer.xlsx"),
    ),
    (
        "table_slicer",
        include_bytes!("../../../tests/fixtures/objects/table_slicer.xlsx"),
    ),
];

type Edit = fn(&mut Transaction<'_>) -> Result<(), ModelError>;

fn first(tx: &Transaction<'_>) -> eoc::model::ObjectId {
    tx.model().order()[0]
}

#[test]
fn sheets_with_unknown_markup_are_renamed_added_and_moved_without_losing_a_part() {
    let edits: [(&str, Edit); 3] = [
        ("rename", |tx| {
            let id = first(tx);
            workbook::rename_sheet(tx, id, "New name")
        }),
        ("add", |tx| workbook::add_sheet(tx, "Extra").map(drop)),
        ("move", |tx| {
            let extra = workbook::add_sheet(tx, "Extra")?;
            workbook::move_sheet(tx, extra, 0)
        }),
    ];
    for (name, source) in OBJECTS {
        for (step, edit) in edits {
            let (_, saved) = save(source, edit);
            let (before, after) = (parts(source), parts(&saved));
            for (path, bytes) in &before {
                let changes = path == "[Content_Types].xml"
                    || path.starts_with("xl/workbook.xml")
                    || path.starts_with("xl/_rels/")
                    || path == "xl/calcChain.xml"
                    || step == "rename";
                if changes {
                    assert!(
                        after.contains_key(path) || path == "xl/calcChain.xml",
                        "{name} {step} {path}"
                    );
                } else {
                    assert!(after.get(path) == Some(bytes), "{name} {step} {path}");
                }
            }
            let model = open(&saved);
            assert_eq!(
                model.model().order().len(),
                open(source).model().order().len() + usize::from(step != "rename"),
                "{name} {step}"
            );
        }
    }
}

#[test]
fn a_removed_sheet_takes_its_controls_and_drawings_out_of_the_file() {
    for (name, source) in OBJECTS {
        if name == "pivot_slicer" {
            continue;
        }
        let (_, saved) = save(source, |tx| {
            workbook::add_sheet(tx, "Extra")?;
            let id = first(tx);
            tx.remove(id).map(drop)
        });
        let after = parts(&saved);
        for folder in [
            "xl/drawings/",
            "xl/ctrlProps/",
            "xl/activeX/",
            "xl/slicers/",
            "xl/tables/",
        ] {
            assert!(
                !after.keys().any(|path| path.starts_with(folder)),
                "{name} {folder}"
            );
        }
        assert_eq!(open(&saved).model().order().len(), 1);
    }
}

#[test]
fn rows_and_columns_inserted_before_the_first_cell_are_saved() {
    for (name, source) in OBJECTS {
        for axis in [Axis::Rows, Axis::Columns] {
            let edit = |tx: &mut Transaction<'_>| {
                let id = first(tx);
                resize(tx, id, axis, 0, 1, Resize::Insert)
            };
            let (after, saved) = save(source, edit);
            let (old, new) = (after.model(), open(&saved));
            let cells = |model: &Model| -> Vec<_> {
                let table = workbook::table(model, model.order()[0]).unwrap();
                table
                    .cells()
                    .map(|((row, column), _)| (row, column, table.value(row, column)))
                    .filter(|(_, _, value)| *value != CellValue::Blank)
                    .collect()
            };
            assert_eq!(cells(new.model()), cells(old), "{name} {axis:?}");
        }
    }
}

/// A chart, a picture, a shape and notes on one sheet, and a formula on another that reads it.
const RICH: &[u8] = include_bytes!("../../../tests/fixtures/tabs/rich.xlsx");
const STRICT_NOTES: &[u8] = include_bytes!("../../../tests/fixtures/threads/strict_notes.xlsx");

/// The cells that a chart part names.
fn references(files: &support::Files, path: &str) -> Vec<String> {
    let doc = roxmltree::Document::parse(text(files, path)).unwrap();
    let found: Vec<_> = doc
        .descendants()
        .filter(|n| n.tag_name().name() == "f")
        .map(|n| n.text().unwrap().to_owned())
        .collect();
    assert!(found.len() > 2, "{path}");
    found
}

#[test]
fn a_copied_sheet_has_its_own_charts_and_notes_and_shares_pictures() {
    let (after, saved) = save(RICH, |tx| {
        let id = sheet(tx.model(), "Data");
        workbook::copy_sheet(tx, id, "Copy").map(drop)
    });
    let (before, files) = (parts(RICH), parts(&saved));
    for (path, bytes) in &before {
        if path.starts_with("xl/worksheets/") || path.starts_with("xl/drawings/") {
            assert!(files.get(path) == Some(bytes), "{path}");
        }
    }
    let count = |folder: &str| {
        let of = |parts: &support::Files| {
            parts
                .keys()
                .filter(|path| path.starts_with(folder) && !path.contains("_rels"))
                .count()
        };
        (of(&before), of(&files))
    };
    let (old, new) = count("xl/charts/chart");
    assert!(old > 0);
    assert_eq!(new, 2 * old);
    let (old, new) = count("xl/media/");
    assert!(old > 0);
    assert_eq!(new, old);
    let copied: Vec<_> = files
        .keys()
        .filter(|path| path.starts_with("xl/charts/chart") && !before.contains_key(*path))
        .collect();
    for path in copied {
        for reference in references(&files, path) {
            assert!(
                reference.replace('\'', "").starts_with("Copy!"),
                "{reference}"
            );
        }
    }
    let again = open(&saved);
    let model = again.model();
    let notes = |name| model.cell_comments(sheet(model, name)).count();
    assert!(notes("Data") > 0);
    assert_eq!(notes("Copy"), notes("Data"));
    let drawings = |name| {
        workbook::table(model, sheet(model, name))
            .unwrap()
            .drawings()
            .len()
    };
    assert_eq!(drawings("Copy"), drawings("Data"));
    assert_eq!(after.model().order().len(), model.order().len());
}

#[test]
fn a_copy_is_edited_and_copied_again_without_touching_its_source() {
    let (_, saved) = save(RICH, |tx| {
        let id = sheet(tx.model(), "Data");
        let copy = workbook::copy_sheet(tx, id, "Copy")?;
        let at = eoc::model::CellAddress {
            table: copy,
            row: 1,
            column: 1,
        };
        set_value(tx, at, CellValue::Number(4242.0))?;
        workbook::move_sheet(tx, copy, 0)
    });
    let (_, twice) = save(&saved, |tx| {
        let id = sheet(tx.model(), "Copy");
        workbook::copy_sheet(tx, id, "Third one").map(drop)
    });
    let snapshot = open(&twice);
    let model = snapshot.model();
    let value = |name| {
        workbook::table(model, sheet(model, name))
            .unwrap()
            .value(1, 1)
    };
    assert_eq!(value("Copy"), CellValue::Number(4242.0));
    assert_eq!(value("Third one"), CellValue::Number(4242.0));
    assert_ne!(value("Data"), CellValue::Number(4242.0));
}

#[test]
fn a_renamed_sheet_is_renamed_in_its_charts() {
    let (_, saved) = save(RICH, |tx| {
        let id = sheet(tx.model(), "Data");
        workbook::rename_sheet(tx, id, "New name")
    });
    let files = parts(&saved);
    for path in files
        .keys()
        .filter(|path| path.starts_with("xl/charts/chart"))
    {
        for reference in references(&files, path) {
            assert!(reference.starts_with("'New name'!"), "{reference}");
        }
    }
}

/// A strict sheet has the boxes of its notes in the same drawing as its pictures.
#[test]
fn a_copied_strict_sheet_keeps_its_picture_and_one_box_for_each_note() {
    let drawings = |model: &Model, at: usize| {
        let table = workbook::table(model, model.order()[at]).unwrap();
        table.drawings().to_vec()
    };
    let rich = open(RICH);
    let picture = drawings(rich.model(), 0)
        .into_iter()
        .find(|drawing| drawing.name == "Picture 4")
        .unwrap();
    let SheetGraphic::Shapes { items, .. } = picture.graphic else {
        panic!("{:?}", picture.graphic)
    };
    let mut session = Session::default();
    let id = session.open_bytes(STRICT_NOTES).unwrap();
    let doc = session.document(id).unwrap();
    let base = doc.snapshot().unwrap();
    let corner = CellAddress {
        table: base.model().order()[0],
        row: 1,
        column: 6,
    };
    let arriving = Arriving {
        pictures: &[items[0].0.clone()],
        word: "Picture",
    };
    let pasted = paste_pictures(doc, base.version(), corner, arriving).unwrap();
    let source = session.encode(&pasted, SaveTarget::NewFile).unwrap();
    let before = open(&source);
    assert_eq!(drawings(before.model(), 0).len(), 1);
    let last = before.model().order().len();
    let (_, saved) = save(&source, |tx| {
        let id = first(tx);
        let copy = workbook::copy_sheet(tx, id, "Copy")?;
        let note = tx.model().cell_comments(copy).next().unwrap().1;
        tx.edit_note(note, "Only on the copy".into())
    });
    let state = open(&saved);
    for at in [0, last] {
        assert_eq!(drawings(state.model(), at).len(), 1, "{at}");
    }
    let notes = state.model().comments().count();
    assert!(notes > before.model().comments().count());
    let files = parts(&saved);
    let boxes = |path: &&String| path.starts_with("xl/drawings/drawing");
    let boxes = files.keys().filter(boxes).map(|path| {
        let marks = text(&files, path).matches(r#"Requires="v""#);
        marks.count()
    });
    assert_eq!(boxes.sum::<usize>(), notes);
}
