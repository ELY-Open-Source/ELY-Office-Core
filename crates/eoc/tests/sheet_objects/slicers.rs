//! Table slicers: their items, clicks, files and picture. The expected states are Excel's own.
use eoc::model::{
    CellPoint, Crop, Drawing, DrawingAnchor, DrawingFollow, DrawingStyle, FilterCondition, Object,
    Picture, PictureData, Shape, SheetDrawing, SheetGraphic, Slicer, Transaction,
};
use eoc::table::edit::{Axis, Resize, resize};
use eoc::table::slicers::{Pick, SlicerItem, insert, items, pick, remove};
use eoc::table::structured::{create, rename_column};

use super::controls::{with_part, with_sheet};
use super::*;

const SALES: &[u8] = include_bytes!("../../../../tests/fixtures/objects/table_slicer.xlsx");
const ITEMS: &[u8] = include_bytes!("../../../../tests/fixtures/objects/slicer_items.xlsx");
const TABLE: &str = "xl/tables/table1.xml";

/// Shown text, then s for a chosen item and d for one with data, as bench/office/excel_objects.ps1
/// notes them. The last line of a state lists the hidden rows.
const START: [&str; 5] = [
    "5[sd] 10[sd] a[sd] b[sd] c[sd] d[sd] e[sd] f[sd] o[sd] z[sd]",
    "-3[sd] 2.00[sd] 2.5[sd] 10.00[sd] 2[sd] A b[sd] x10[sd] x2[sd] TRUE[sd] #N/A[sd] (blank)[sd]",
    "2024[sd] 2024-08-01 12:00[sd] 2024-08-01[sd] 2024-07-01[sd] 2024-06-01[sd] 2024-05-01[sd] \
     2024-04-01[sd] 2024-03-01[sd] 2024-02-01[sd] 2024-01-01[sd] $1,200.50[sd] (blank)[sd]",
    "7[sd] Jan[sd] Feb[sd] Mar[sd] may[sd] Dec[sd] apple[sd] zoo[sd] (blank)[sd]",
    "",
];
const NUMBER_OFF: [&str; 5] = [
    "5[sd] 10[sd] a[sd] b[sd] c[sd] d[sd] e[sd] f[sd] o[sd] z[sd]",
    "-3[sd] 2.00[-d] 2.5[sd] 10.00[sd] 2[sd] A b[sd] x10[sd] x2[sd] TRUE[sd] #N/A[sd] (blank)[sd]",
    "2024[sd] 2024-08-01 12:00[sd] 2024-08-01[sd] 2024-07-01[sd] 2024-06-01[sd] 2024-05-01[sd] \
     2024-04-01[sd] 2024-03-01[sd] 2024-01-01[sd] $1,200.50[sd] (blank)[sd] 2024-02-01[s-]",
    "7[sd] Jan[sd] Feb[sd] Mar[sd] may[sd] Dec[sd] apple[sd] zoo[sd] (blank)[sd]",
    "3",
];
const TRUE_AND_BLANK_OFF: [&str; 5] = [
    "10[sd] a[sd] b[sd] c[sd] f[sd] o[sd] z[sd] 5[s-] d[s-] e[s-]",
    "-3[sd] 2.00[sd] 2.5[sd] 10.00[sd] 2[sd] A b[sd] x10[sd] x2[sd] TRUE[-d] #N/A[sd] (blank)[-d]",
    "2024-08-01 12:00[sd] 2024-08-01[sd] 2024-07-01[sd] 2024-06-01[sd] 2024-03-01[sd] \
     2024-02-01[sd] 2024-01-01[sd] (blank)[sd] 2024[s-] 2024-05-01[s-] 2024-04-01[s-] $1,200.50[s-]",
    "7[sd] Jan[sd] Feb[sd] Mar[sd] may[sd] apple[sd] zoo[sd] Dec[s-] (blank)[s-]",
    "6,7,13,14",
];
const TWO_COLUMNS: [&str; 5] = [
    "a[sd] b[-d] c[sd] d[sd] e[sd] f[sd] o[sd] z[sd] 5[s-] 10[s-]",
    "-3[sd] 2.00[s-] 2.5[s-] 10.00[s-] 2[s-] A b[sd] x10[sd] x2[sd] TRUE[sd] #N/A[sd] (blank)[sd]",
    "2024-08-01 12:00[sd] 2024-08-01[sd] 2024-06-01[sd] 2024-05-01[sd] 2024-04-01[sd] \
     2024-03-01[sd] 2024-01-01[sd] 2024[s-] 2024-07-01[s-] 2024-02-01[s-] $1,200.50[s-] (blank)[s-]",
    "7[sd] Jan[-d] Feb[sd] may[sd] Dec[sd] apple[sd] zoo[sd] (blank)[sd] Mar[s-]",
    "2,3,9,12,13,14",
];
const FOUR_DAYS: [&str; 5] = [
    "5[sd] 10[sd] a[sd] b[sd] o[sd] c[s-] d[s-] e[s-] f[s-] z[s-]",
    "-3[sd] 2.00[s-] 2.5[s-] 10.00[sd] 2[s-] A b[s-] x10[sd] x2[s-] TRUE[sd] #N/A[s-] (blank)[s-]",
    "2024[sd] 2024-08-01 12:00[sd] 2024-08-01[-d] 2024-07-01[-d] 2024-06-01[-d] 2024-05-01[-d] \
     2024-04-01[-d] 2024-03-01[-d] 2024-02-01[-d] 2024-01-01[sd] $1,200.50[sd] (blank)[-d]",
    "Jan[sd] Feb[sd] Mar[sd] may[sd] 7[s-] Dec[s-] apple[s-] zoo[s-] (blank)[s-]",
    "3,5,6,7,8,9,11,12",
];

fn slicer(state: &Snapshot, index: usize) -> &Slicer {
    let id = state.model().order()[0];
    match &table(state.model(), id).unwrap().drawings()[index].graphic {
        SheetGraphic::Slicer(slicer) => slicer,
        other => panic!("{other:?}"),
    }
}

fn listed(state: &Snapshot, index: usize) -> Vec<SlicerItem> {
    items(state, slicer(state, index)).unwrap()
}

fn states(state: &Snapshot) -> Vec<String> {
    let id = state.model().order()[0];
    let sheet = table(state.model(), id).unwrap();
    let mut all: Vec<_> = (0..4)
        .map(|index| {
            let flag = |on, letter| if on { letter } else { '-' };
            let all = listed(state, index);
            let all = all.iter().map(|item| {
                let (chosen, data) = (flag(item.chosen, 's'), flag(item.has_data, 'd'));
                format!("{}[{chosen}{data}]", item.text)
            });
            all.collect::<Vec<_>>().join(" ")
        })
        .collect();
    let hidden = (0..sheet.rows()).filter(|&row| sheet.is_filtered_out(row));
    let hidden: Vec<_> = hidden.map(|row| (row + 1).to_string()).collect();
    all.push(hidden.join(","));
    all
}

/// The slicer and the item of each click.
type Clicks<'a> = &'a [(usize, &'a str)];

#[test]
fn the_items_of_a_slicer_are_those_that_excel_shows_in_every_state() -> Result {
    let (session, start) = open(ITEMS)?;
    let start = calculated(&session, &start);
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    // Excel stored the file with four days chosen.
    assert_eq!(states(&start), FOUR_DAYS);
    let start = calculated(&session, &pick(doc, &start, id, 2, Pick::Clear)?);
    assert_eq!(states(&start), START);
    let choose = |state: &Snapshot, index: usize, pick_as: fn(usize) -> Pick, text: &str| {
        let place = listed(state, index)
            .iter()
            .position(|item| item.text == text);
        calculated(
            &session,
            &pick(doc, state, id, index, pick_as(place.unwrap())).unwrap(),
        )
    };
    let cases: [(Clicks, [&str; 5]); 3] = [
        (&[(1, "2.00")], NUMBER_OFF),
        (&[(1, "TRUE"), (1, "(blank)")], TRUE_AND_BLANK_OFF),
        (&[(0, "b"), (3, "Jan")], TWO_COLUMNS),
    ];
    for (off, expected) in cases {
        let mut state = doc.snapshot()?;
        for &(index, text) in off {
            state = choose(&state, index, Pick::Toggle, text);
        }
        assert_eq!(states(&state), expected, "{off:?}");
        let (_, saved) = open(&session.encode(&state, SaveTarget::NewFile)?)?;
        assert_eq!(states(&saved), expected, "{off:?} after saving");
        for &(index, _) in off {
            state = calculated(&session, &pick(doc, &state, id, index, Pick::Clear)?);
        }
        assert_eq!(states(&state), START);
    }
    // Dates are stored as spans. A day with a second, later item counts to the second.
    let mut state = doc.snapshot()?;
    state = choose(&state, 2, Pick::Only, "2024-01-01");
    for text in ["2024-08-01 12:00", "2024", "$1,200.50"] {
        state = choose(&state, 2, Pick::Toggle, text);
    }
    assert_eq!(states(&state), FOUR_DAYS);
    let bytes = session.encode(&state, SaveTarget::NewFile)?;
    let source = part(&bytes, TABLE);
    for expected in [
        r#"<filter val="2024"/>"#,
        r#"year="2024" month="1" day="1" dateTimeGrouping="day""#,
        r#"day="1" hour="12" minute="0" second="0" dateTimeGrouping="second""#,
    ] {
        assert!(source.contains(expected), "{source}");
    }
    let (_, saved) = open(&bytes)?;
    assert_eq!(states(&saved), FOUR_DAYS);
    Ok(())
}

#[test]
fn clicking_an_item_filters_the_table_in_one_step_that_can_be_undone() -> Result {
    let (session, start) = open(SALES)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let chosen = |state: &Snapshot, index| -> Vec<String> {
        let all = listed(state, index).into_iter();
        all.filter(|item| item.chosen)
            .map(|item| item.text)
            .collect()
    };
    let total = |state: &Snapshot| {
        let report = Calculator::default()
            .calculate(doc, state.version(), Command::Edit, CONTEXT)
            .unwrap();
        let value = report.snapshot.confirmed_result(at(id, 0, 5)).cloned();
        (report.snapshot, value)
    };
    // Excel stored the file with South off.
    assert_eq!(chosen(&start, 0), ["East", "North", "West"]);
    let only = pick(doc, &start, id, 0, Pick::Only(1))?;
    assert_eq!(chosen(&only, 0), ["North"]);
    let (only, value) = total(&only);
    assert_eq!(value, Some(CalculatedValue::Number(110.)));
    // A second slicer of the same table narrows the rows further.
    let ink = listed(&only, 1).iter().position(|item| item.text == "Ink");
    let both = pick(doc, &only, id, 1, Pick::Only(ink.unwrap()))?;
    let (both, value) = total(&both);
    assert_eq!(value, Some(CalculatedValue::Number(30.)));
    // Without a chosen item and with all of them the rule is gone.
    let north = |state: &Snapshot| {
        listed(state, 0)
            .iter()
            .position(|item| item.chosen)
            .unwrap()
    };
    let none = pick(doc, &both, id, 0, Pick::Toggle(north(&both)))?;
    assert_eq!(chosen(&none, 0).len(), 4);
    let sheet = table(none.model(), id)?;
    assert_eq!(sheet.filters()[0].criteria.len(), 1);
    let back = doc.undo(none.version())?;
    assert_eq!(back.content_id(), both.content_id());
    let through = pick(doc, &back, id, 0, Pick::Through(2, 0))?;
    assert_eq!(chosen(&through, 0).len(), 3);
    let beyond = pick(doc, &through, id, 0, Pick::Only(4));
    assert_eq!(beyond.err(), Some(ModelError::InvalidLocation));
    assert_eq!(doc.snapshot()?.content_id(), through.content_id());

    // The parts of both slicers stay byte for byte, and only the table, its rows and the
    // corners of the slicers change, which keep their place above the rows that are hidden now.
    let bytes = session.encode(&through, SaveTarget::NewFile)?;
    let (old, new) = (parts(SALES), parts(&bytes));
    for (name, data) in &old {
        if name.contains("licer") {
            assert!(new[name] == *data, "{name}");
        }
    }
    let (_, saved) = open(&bytes)?;
    for index in [0, 1] {
        assert_eq!(listed(&saved, index), listed(&through, index));
    }
    Ok(())
}

#[test]
fn a_slicer_follows_its_column_and_goes_with_it() -> Result {
    let (session, start) = open(SALES)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let renamed = doc.edit(start.version(), |tx| {
        rename_column(tx, id, 1, 1, "Area")?;
        rename_column(tx, id, 1, 2, "Article")
    })?;
    // Excel renames the caption only while it repeats the name of the column.
    assert_eq!(slicer(&renamed, 0).caption, "Area");
    assert_eq!(slicer(&renamed, 1).caption, "Goods");
    let bytes = session.encode(&renamed, SaveTarget::NewFile)?;
    for (number, name) in [(1, "Area"), (2, "Article")] {
        let cache = part(&bytes, &format!("xl/slicerCaches/slicerCache{number}.xml"));
        assert!(
            cache.contains(&format!(r#"sourceName="{name}""#)),
            "{cache}"
        );
    }
    let (_, saved) = open(&bytes)?;
    assert_eq!(slicer(&saved, 0).caption, "Area");

    // Columns in front of the table move it. The slicers keep their place on the sheet.
    let place = |state: &Snapshot| table(state.model(), id).unwrap().drawings()[0].anchor;
    let moved = doc.edit(renamed.version(), |tx| {
        resize(tx, id, Axis::Columns, 0, 1, Resize::Insert)
    })?;
    assert_eq!(listed(&moved, 0), listed(&renamed, 0));
    assert!(matches!(place(&moved), DrawingAnchor::Cells([from, _]) if from.column == 7));
    session.encode(&moved, SaveTarget::NewFile)?;

    // Excel removes a slicer with its column. Its cache and its name go too, and the filter with them.
    let cut = doc.edit(moved.version(), |tx| {
        resize(tx, id, Axis::Columns, 1, 1, Resize::Delete)
    })?;
    assert_eq!(
        left(&cut),
        (vec!["Product".into()], vec!["Slicer_Product".into()])
    );
    assert!(!(0..10).any(|row| table(cut.model(), id).unwrap().is_filtered_out(row)));
    let (_, saved) = open(&session.encode(&cut, SaveTarget::NewFile)?)?;
    assert_eq!(left(&saved), left(&cut));
    let back = doc.undo(cut.version())?;
    assert_eq!(back.content_id(), moved.content_id());
    Ok(())
}

/// The names of the slicers on the first worksheet and the defined names of the workbook.
fn left(state: &Snapshot) -> (Vec<String>, Vec<String>) {
    let model = state.model();
    let sheet = table(model, model.order()[0]).unwrap();
    let slicers = sheet.drawings().iter();
    (
        slicers.map(|drawing| drawing.name.clone()).collect(),
        model
            .defined_names()
            .map(|name| name.name.clone())
            .collect(),
    )
}

#[test]
fn removed_slicers_leave_the_filter_and_no_parts_behind() -> Result {
    let (session, start) = open(SALES)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let hidden = |state: &Snapshot| -> Vec<u32> {
        let sheet = table(state.model(), id).unwrap();
        (0..10).filter(|&row| sheet.is_filtered_out(row)).collect()
    };
    // The parts that Excel 16.0.20625 removes in the same two steps.
    let one = remove(doc, &start, id, 0)?;
    let none = remove(doc, &one, id, 0)?;
    let old = parts(SALES);
    let gone = |bytes: &[u8]| -> Vec<String> {
        let new = parts(bytes);
        let lost = old.keys().filter(|name| !new.contains_key(*name));
        lost.filter(|name| name.contains("licer"))
            .cloned()
            .collect()
    };
    for (state, parts, names) in [
        (
            &one,
            &["xl/slicerCaches/slicerCache1.xml"][..],
            &["Slicer_Product"][..],
        ),
        (
            &none,
            &[
                "xl/slicerCaches/slicerCache1.xml",
                "xl/slicerCaches/slicerCache2.xml",
                "xl/slicers/slicer1.xml",
            ],
            &[],
        ),
    ] {
        assert_eq!(hidden(state), [2, 5]);
        assert_eq!(left(state).1, names);
        let bytes = session.encode(state, SaveTarget::NewFile)?;
        assert_eq!(gone(&bytes), parts);
        for name in [
            "[Content_Types].xml",
            "xl/workbook.xml",
            "xl/worksheets/sheet1.xml",
        ] {
            let count = part(&bytes, name).matches("slicer").count();
            assert_eq!(count == 0, names.is_empty(), "{name}");
        }
        let (_, saved) = open(&bytes)?;
        assert_eq!(left(&saved), left(state));
    }
    assert_eq!(
        remove(doc, &none, id, 0).err(),
        Some(ModelError::InvalidLocation)
    );
    let back = doc.undo(none.version())?;
    let back = doc.undo(back.version())?;
    assert_eq!(back.content_id(), start.content_id());
    Ok(())
}

#[test]
fn a_new_slicer_may_take_the_name_of_a_removed_one() -> Result {
    let (session, start) = open(SALES)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let caches = |bytes: &[u8]| -> Vec<String> {
        let all = parts(bytes).into_iter();
        all.filter(|(name, _)| name.starts_with("xl/slicerCaches/slicerCache"))
            .map(|(_, text)| String::from_utf8(text).unwrap())
            .collect()
    };
    // The same slicer again, now above the other one.
    let gone = remove(doc, &start, id, 0)?;
    let again = doc.edit(gone.version(), |tx| {
        insert(tx, id, place(20, 7), 1, 1).map(drop)
    })?;
    assert_eq!(left(&again).0, ["Product", "Region"]);
    let bytes = session.encode(&again, SaveTarget::NewFile)?;
    assert_eq!(caches(&bytes).len(), 2);
    let (_, saved) = open(&bytes)?;
    assert_eq!(left(&saved), left(&again));
    for index in 0..2 {
        assert_eq!(slicer(&saved, index), slicer(&again, index));
        assert_eq!(listed(&saved, index), listed(&again, index));
    }

    // The name and the cache of the old slicer, but another column.
    let back = doc.undo(again.version())?;
    let none = remove(doc, &back, id, 0)?;
    let other = doc.edit(none.version(), |tx| {
        rename_column(tx, id, 1, 1, "Area")?;
        rename_column(tx, id, 1, 2, "Region")?;
        insert(tx, id, place(20, 7), 1, 2).map(drop)
    })?;
    assert_eq!(slicer(&other, 0).cache, slicer(&start, 0).cache);
    let bytes = session.encode(&other, SaveTarget::NewFile)?;
    let [cache] = &caches(&bytes)[..] else {
        panic!("{:?}", caches(&bytes))
    };
    assert!(cache.contains(r#"column="2""#), "{cache}");
    let (_, saved) = open(&bytes)?;
    assert_eq!(left(&saved), left(&other));
    assert_eq!(slicer(&saved, 0), slicer(&other, 0));
    assert_eq!(listed(&saved, 0), listed(&other, 0));
    Ok(())
}

fn place(row: u32, column: u32) -> [CellPoint; 2] {
    let at = |row, column| CellPoint {
        row,
        column,
        offset: [95_250, 0],
    };
    [at(row, column), at(row + 12, column + 2)]
}

#[test]
fn a_new_slicer_filters_at_once_and_is_stored_with_all_its_parts() -> Result {
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let key = session.create(Xlsx(class))?;
        let doc = session.document(key)?;
        let blank = doc.snapshot()?;
        let id = blank.model().order()[0];
        let made = doc.edit(blank.version(), |tx| {
            let rows = [["Order date", "Size"], ["a", "S"], ["b", "M"], ["a", "L"]];
            for (row, cells) in rows.iter().enumerate() {
                for (column, text) in cells.iter().enumerate() {
                    let cell = at(id, row as u32, column as u32);
                    set_value(tx, cell, CellValue::Text((*text).into()))?;
                }
            }
            create(tx, area(id, 0, 0, 4, 2), "Orders")?;
            let t = table(tx.model(), id)?.structured_tables()[0].clone();
            let [first, second] = [t.columns[0].id, t.columns[1].id];
            assert_eq!(insert(tx, id, place(1, 4), t.id, first)?, 0);
            assert_eq!(insert(tx, id, place(1, 7), t.id, second)?, 1);
            // A second slicer of one column shares the cache of the first.
            assert_eq!(insert(tx, id, place(15, 4), t.id, first)?, 2);
            Ok(())
        })?;
        let names = || {
            (
                vec![
                    "Order date".to_owned(),
                    "Size".into(),
                    "Order date 1".into(),
                ],
                vec!["Slicer_Order_date".to_owned(), "Slicer_Size".into()],
            )
        };
        assert_eq!(left(&made), names());
        let only = pick(doc, &made, id, 0, Pick::Only(0))?;
        assert!(table(only.model(), id)?.is_filtered_out(2));
        assert_eq!(listed(&only, 0), listed(&only, 2));

        let bytes = session.encode(&only, SaveTarget::NewFile)?;
        let caches = parts(&bytes);
        let caches = caches.keys().filter(|name| name.contains("slicerCaches/"));
        assert_eq!(caches.count(), 2, "{class:?}");
        let (other, saved) = open(&bytes)?;
        assert_eq!(left(&saved), names());
        for index in 0..3 {
            assert_eq!(listed(&saved, index), listed(&only, index));
            let (a, b) = (slicer(&only, index), slicer(&saved, index));
            assert_eq!(
                (&a.cache, &a.source, a.row_emu),
                (&b.cache, &b.source, b.row_emu)
            );
        }
        // The cache stays until its last slicer goes.
        let doc = other.document(saved.version().document)?;
        let id = saved.model().order()[0];
        let one = remove(doc, &saved, id, 0)?;
        assert_eq!(left(&one).1, names().1);
        let none = remove(doc, &remove(doc, &one, id, 1)?, id, 0)?;
        assert_eq!(left(&none), (Vec::new(), Vec::new()));
        let bytes = other.encode(&none, SaveTarget::NewFile)?;
        assert!(!parts(&bytes).keys().any(|name| name.contains("licer")));
        open(&bytes)?;
    }
    Ok(())
}

#[test]
fn a_new_slicer_joins_those_that_excel_stored() -> Result {
    let (session, start) = open(SALES)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let added = doc.edit(start.version(), |tx| {
        insert(tx, id, place(20, 7), 1, 3)?;
        insert(tx, id, place(20, 10), 1, 1).map(drop)
    })?;
    let bytes = session.encode(&added, SaveTarget::NewFile)?;
    let (_, saved) = open(&bytes)?;
    assert_eq!(left(&saved), left(&added));
    assert_eq!(left(&added).0, ["Region", "Product", "Date", "Region 1"]);
    assert_eq!(slicer(&saved, 3).cache, "Slicer_Region");
    let old = parts(SALES);
    for name in ["xl/slicers/slicer1.xml", "xl/slicerCaches/slicerCache1.xml"] {
        assert!(parts(&bytes)[name] == old[name], "{name}");
    }
    let missing = doc.edit(added.version(), |tx| {
        insert(tx, id, place(20, 7), 1, 9).map(drop)
    });
    assert_eq!(missing.err(), Some(ModelError::InvalidLocation));
    Ok(())
}

#[test]
fn a_protected_worksheet_keeps_its_filter() -> Result {
    for flags in [r#"sheet="1""#, r#"sheet="1" objects="1" scenarios="1""#] {
        let bytes = with_sheet(SALES, &|text| {
            let lock = format!("</sheetData><sheetProtection {flags}/>");
            text.replace("</sheetData>", &lock)
        });
        let (session, start) = open(&bytes)?;
        let doc = session.document(start.version().document)?;
        let id = start.model().order()[0];
        let refused = pick(doc, &start, id, 0, Pick::Only(0));
        assert!(
            matches!(refused, Err(ModelError::Restricted { .. })),
            "{flags}"
        );
        assert_eq!(doc.snapshot()?.content_id(), start.content_id());
    }
    Ok(())
}

#[test]
fn a_rule_that_eoc_cannot_read_is_replaced_by_a_click_on_its_own_slicer_only() -> Result {
    // The ten largest amounts, which only Excel evaluates, on the column of the first slicer.
    let bytes = with_part(SALES, TABLE, &|text| {
        let start = text.find("<filters>").unwrap();
        let end = text.find("</filters>").unwrap() + "</filters>".len();
        let top = r#"<top10 val="2" filterVal="2"/>"#;
        format!("{}{top}{}", &text[..start], &text[end..])
    });
    let (session, start) = open(&bytes)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    assert!(listed(&start, 0).iter().all(|item| !item.chosen));
    assert_eq!(
        pick(doc, &start, id, 1, Pick::Only(0)).err(),
        Some(ModelError::ReadOnly)
    );
    let clicked = pick(doc, &start, id, 0, Pick::Toggle(1))?;
    let sheet = table(clicked.model(), id)?;
    let expected = FilterCondition::Values {
        items: vec!["North".into()],
        blank: false,
    };
    assert_eq!(sheet.filters()[0].criteria[0].condition, expected);
    assert!(session.encode(&clicked, SaveTarget::NewFile).is_ok());
    Ok(())
}

#[test]
fn a_filter_that_excel_stored_can_be_changed_and_saved() -> Result {
    use eoc::model::FilterColumn;
    use eoc::table::organize::{apply_filter, clear_filter};
    // Excel marks its filters with ids for shared editing, which a new filter leaves out.
    let uid = r#"xmlns:xr="http://schemas.microsoft.com/office/spreadsheetml/2014/revision" xr:uid="{88B13897-C3AC-47FA-8116-B9623915ED09}""#;
    let plain = with_sheet(ITEMS, &|text| {
        let filter = format!(
            r#"</sheetData><autoFilter ref="G1:G3" {uid}><filterColumn colId="0"><filters><filter val="x"/></filters></filterColumn></autoFilter>"#
        );
        text.replace("</sheetData>", &filter)
    });
    let (session, start) = open(&plain)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let blanks = FilterColumn {
        column: 0,
        condition: FilterCondition::Values {
            items: Vec::new(),
            blank: true,
        },
    };
    let changed = apply_filter(doc, &start, area(id, 0, 6, 3, 1), vec![blanks.clone()])?;
    let (_, saved) = open(&session.encode(&changed, SaveTarget::NewFile)?)?;
    let sheet = table(saved.model(), saved.model().order()[0])?;
    let own = sheet
        .filters()
        .iter()
        .find(|filter| filter.table_id.is_none());
    assert_eq!(own.unwrap().criteria, [blanks]);
    let cleared = clear_filter(doc, &changed, id, None)?;
    assert!(session.encode(&cleared, SaveTarget::NewFile).is_ok());
    Ok(())
}

#[test]
fn a_pasted_picture_keeps_its_place_below_a_new_slicer() -> Result {
    const GIF: &[u8] =
        b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\0\0,\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0;";
    let (session, start) = open(SALES)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let paste = |tx: &mut Transaction<'_>, name: &str| {
        let size = [400_000, 300_000];
        let picture = Picture {
            data: PictureData::new(GIF.into(), 1, 1)?,
            crop: Crop::default(),
            alt_text: String::new(),
        };
        let mut next = table(tx.model(), id)?.clone();
        let mut drawings = next.drawings().to_vec();
        drawings.push(SheetDrawing {
            name: name.into(),
            alt_text: String::new(),
            anchor: DrawingAnchor::Cell {
                from: place(21, 7)[0],
                size,
            },
            follow: DrawingFollow::default(),
            graphic: SheetGraphic::Shapes {
                extent: size,
                items: vec![(
                    Drawing {
                        left_emu: 0,
                        top_emu: 0,
                        width_emu: size[0],
                        height_emu: size[1],
                        shape: Shape::Picture(picture),
                    },
                    DrawingStyle::default(),
                )],
            },
            theme: None,
            references: Vec::new(),
            untracked: false,
            partial: false,
            visible: true,
            printed: true,
        });
        next.set_drawings(drawings).unwrap();
        tx.replace(id, Object::Table(next))
    };
    let added = doc.edit(start.version(), |tx| {
        paste(tx, "Below 1")?;
        paste(tx, "Below 2")?;
        insert(tx, id, place(20, 7), 1, 3)?;
        paste(tx, "Above")
    })?;
    let names = |state: &Snapshot| -> Vec<String> {
        let drawings = table(state.model(), id_of(state)).unwrap().drawings();
        drawings.iter().map(|d| d.name.clone()).collect()
    };
    let expected = ["Region", "Product", "Below 1", "Below 2", "Date", "Above"];
    assert_eq!(names(&added), expected);
    let (_, saved) = open(&session.encode(&added, SaveTarget::NewFile)?)?;
    assert_eq!(names(&saved), expected);

    // A picture alone also goes above objects that Excel stored, and a removed slicer goes first.
    let fewer = remove(doc, &added, id, 0)?;
    let (_, saved) = open(&session.encode(&fewer, SaveTarget::NewFile)?)?;
    assert_eq!(names(&saved), expected[1..]);
    Ok(())
}

fn id_of(state: &Snapshot) -> ObjectId {
    state.model().order()[0]
}
