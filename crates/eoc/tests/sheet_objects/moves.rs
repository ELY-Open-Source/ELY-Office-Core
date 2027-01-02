//! Moving objects, and the settings of slicers and timelines.
use eoc::model::{
    CellPoint, ControlKind, DrawingAnchor, DrawingFollow, SheetDrawing, SheetGraphic, Slicer,
    SlicerMarks, Timeline, TimelineLevel, Transaction,
};
use eoc::table::controls::{insert, remove};
use eoc::table::drawings::{self, Settings, place};
use eoc::table::{slicers, timelines};

use super::controls::{FORMS, controls, with_part};
use super::*;

const TABLE: &[u8] = include_bytes!("../../../../tests/fixtures/objects/table_slicer.xlsx");
const PIVOT: &[u8] = include_bytes!("../../../../tests/fixtures/objects/pivot_slicer.xlsx");

fn corners(row: u32, column: u32, rows: u32, columns: u32) -> [CellPoint; 2] {
    let at = |row, column| CellPoint {
        row,
        column,
        offset: [12_700, 12_700],
    };
    [at(row, column), at(row + rows, column + columns)]
}

fn drawings(state: &Snapshot) -> &[SheetDrawing] {
    let id = state.model().order()[0];
    table(state.model(), id).unwrap().drawings()
}

/// The value as text without the object numbers, which every opened document gives anew.
fn unnumbered(value: &impl std::fmt::Debug) -> String {
    let text = format!("{value:?}");
    let mut parts = text.split("ObjectId(");
    let first = parts.next().unwrap_or_default().to_owned();
    parts.fold(first, |all, part| {
        all + part.trim_start_matches(char::is_numeric)
    })
}

/// Box A with the buttons 1 and 2 linked to H1, and box B with 3 and 4 linked to H2.
fn two_groups(
    tx: &mut Transaction<'_>,
    id: ObjectId,
    chosen: [u32; 2],
) -> std::result::Result<(), ModelError> {
    for (group, chosen) in (0..).zip(chosen) {
        let left = 1 + 4 * group;
        let frame = corners(1, left, 10, 3);
        insert(tx, id, frame, ControlKind::GroupBox, "", None)?;
        for button in 1..=2 {
            let kind = ControlKind::OptionButton {
                first: false,
                on: chosen == button,
            };
            let link = (button == 1).then(|| at(id, group, 7));
            insert(tx, id, corners(2 * button, left, 1, 1), kind, "", link)?;
        }
    }
    Ok(())
}

/// Every button with its choice and, in the first one of a group, the row of its linked cell. Then H1 and H2.
fn told(state: &Snapshot) -> String {
    let id = state.model().order()[0];
    let buttons = controls(state).into_iter().filter_map(|(_, control)| {
        let ControlKind::OptionButton { first, on } = control.kind else {
            return None;
        };
        let link = control
            .link
            .map_or(String::new(), |at| format!("H{}", at.row + 1));
        let first = if first { "<" } else { "" };
        Some(format!("{first}{link}{}", if on { "*" } else { "-" }))
    });
    let mut all: Vec<_> = buttons.collect();
    let sheet = table(state.model(), id).unwrap();
    all.extend((0..2).map(|row| match sheet.value(row, 7) {
        CellValue::Number(number) => number.to_string(),
        other => format!("{other:?}"),
    }));
    all.join(" ")
}

#[test]
fn option_buttons_join_the_group_box_at_their_new_place() -> Result {
    let inside_b = DrawingAnchor::Cells(corners(8, 5, 1, 1));
    let inside_a = DrawingAnchor::Cells(corners(8, 1, 1, 1));
    let outside = DrawingAnchor::Cells(corners(30, 1, 10, 3));
    let alone = DrawingAnchor::Cells(corners(50, 1, 1, 1));
    for (chosen, moves, expected) in [
        // The group that a button leaves keeps its link and counts the buttons that are left.
        ([2, 1], &[(1, inside_b)][..], "<H2- <H1* * - 1 2"),
        ([1, 0], &[(1, inside_b)], "<H2* <H1- - - 0 1"),
        ([1, 2], &[(2, inside_b)], "<H1* <H2- - * 1 3"),
        ([2, 2], &[(4, inside_a)], "<H1- * - <H2* 2 1"),
        // Buttons outside of every box are one group.
        ([1, 2], &[(3, outside)], "<H1* - <H2- * 1 2"),
        ([1, 2], &[(3, outside), (0, outside)], "<H1* - - - 1 2"),
        ([1, 2], &[(1, alone), (1, inside_b)], "<H2- <H1- - * 0 3"),
    ] {
        let mut session = Session::default();
        let key = session.create(Xlsx(Transitional))?;
        let doc = session.document(key)?;
        let blank = doc.snapshot()?;
        let id = blank.model().order()[0];
        let start = doc.edit(blank.version(), |tx| two_groups(tx, id, chosen))?;
        let moved = doc.edit(start.version(), |tx| {
            let mut moves = moves.iter();
            moves.try_for_each(|&(index, anchor)| place(tx, id, index, anchor))
        })?;
        // Excel puts a button into the order of its group by its place in the stack of all objects.
        assert_eq!(told(&moved), expected, "{chosen:?} {moves:?}");
        let bytes = session.encode(&moved, SaveTarget::NewFile)?;
        assert_eq!(told(&open(&bytes)?.1), expected, "{chosen:?} {moves:?}");
    }
    Ok(())
}

#[test]
fn a_removed_group_box_releases_its_option_buttons() -> Result {
    let mut session = Session::default();
    let key = session.create(Xlsx(Transitional))?;
    let doc = session.document(key)?;
    let blank = doc.snapshot()?;
    let id = blank.model().order()[0];
    let start = doc.edit(blank.version(), |tx| two_groups(tx, id, [2, 1]))?;
    assert_eq!(told(&start), "<H1- * <H2* - 2 1");
    let one = doc.edit(start.version(), |tx| remove(tx, id, 0))?;
    assert_eq!(told(&one), "<H1- * <H2* - 2 1");
    let none = doc.edit(one.version(), |tx| remove(tx, id, 2))?;
    assert_eq!(told(&none), "<H1- * - - 2 1");
    Ok(())
}

#[test]
fn every_kind_of_object_can_be_moved_and_saved() -> Result {
    for source in [FORMS, TABLE, PIVOT] {
        let (session, mut start) = open(source)?;
        let doc = session.document(start.version().document)?;
        let id = start.model().order()[0];
        for index in 0..drawings(&start).len() {
            let to = DrawingAnchor::Cells(corners(40, 2, 3, 2));
            let moved = doc.edit(start.version(), |tx| place(tx, id, index, to))?;
            let bytes = session.encode(&moved, SaveTarget::NewFile)?;
            let (_, again) = open(&bytes)?;
            assert_eq!(drawings(&again)[index].anchor, to, "{index}");
            let others = |state: &Snapshot| {
                let all = drawings(state).iter().enumerate();
                let all = all.filter(|(at, _)| *at != index);
                all.map(|(_, drawing)| drawing.anchor).collect::<Vec<_>>()
            };
            assert_eq!(others(&again), others(&start));
            let sheet = DrawingAnchor::Sheet {
                at: [0, 0],
                size: [1, 1],
            };
            let refused = doc.edit(moved.version(), |tx| place(tx, id, index, sheet));
            assert_eq!(refused.err(), Some(ModelError::InvalidLocation));
            start = doc.undo(moved.version())?;
        }
    }
    Ok(())
}

#[test]
fn every_kind_of_object_keeps_its_own_settings() -> Result {
    let told = |drawing: &SheetDrawing| Settings {
        alt_text: drawing.alt_text.clone(),
        follow: drawing.follow,
        printed: drawing.printed,
    };
    for source in [FORMS, TABLE, PIVOT] {
        for follow in [
            DrawingFollow::Resize,
            DrawingFollow::Move,
            DrawingFollow::Fixed,
        ] {
            let (session, start) = open(source)?;
            let doc = session.document(start.version().document)?;
            let id = start.model().order()[0];
            let count = drawings(&start).len();
            let expected = Settings {
                alt_text: "Choose \"A\" & <B>".into(),
                follow,
                printed: follow == DrawingFollow::Move,
            };
            let set = |settings: &mut Settings| *settings = expected.clone();
            let next = doc.edit(start.version(), |tx| {
                (0..count).try_for_each(|index| drawings::change(tx, id, index, set))
            })?;
            let (_, again) = open(&session.encode(&next, SaveTarget::NewFile)?)?;
            for (new, old) in drawings(&again).iter().zip(drawings(&start)) {
                assert_eq!(told(new), expected, "{}", new.name);
                assert_eq!(new.anchor, old.anchor);
                assert_eq!(unnumbered(&new.graphic), unnumbered(&old.graphic));
            }
        }
    }
    // New objects take them along.
    let (session, start) = open(TABLE)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let source = &slicer(&start, 0).source;
    let &eoc::model::SlicerSource::Table { table, column } = source else {
        panic!()
    };
    let set = |settings: &mut Settings| {
        settings.alt_text = "New & \"own\"".into();
        (settings.follow, settings.printed) = (DrawingFollow::Move, false);
    };
    let next = doc.edit(start.version(), |tx| {
        let index = slicers::insert(tx, id, corners(20, 1, 8, 2), table, column)?;
        drawings::change(tx, id, index, set)?;
        let index = insert(tx, id, corners(40, 1, 2, 2), ControlKind::Label, "L", None)?;
        drawings::change(tx, id, index, set)
    })?;
    let (_, again) = open(&session.encode(&next, SaveTarget::NewFile)?)?;
    let fresh: Vec<_> = drawings(&again)
        .iter()
        .filter(|drawing| !drawing.alt_text.is_empty())
        .collect();
    assert_eq!(fresh.len(), 2);
    for drawing in fresh {
        let mut expected = told(drawing);
        set(&mut expected);
        assert_eq!(told(drawing), expected);
    }
    Ok(())
}

#[test]
fn objects_with_a_size_of_their_own_keep_their_kind_of_anchor() -> Result {
    let size = [1_500_000, 900_000];
    let at = CellPoint {
        row: 20,
        column: 1,
        offset: [5_000, 6_000],
    };
    let (ext, pos) = (r#"<xdr:ext cx="1" cy="2"/>"#, r#"<xdr:pos x="3" y="4"/>"#);
    for (name, to) in [
        ("oneCellAnchor", DrawingAnchor::Cell { from: at, size }),
        (
            "absoluteAnchor",
            DrawingAnchor::Sheet { at: [70, 80], size },
        ),
    ] {
        let source = with_part(TABLE, "xl/drawings/drawing1.xml", &|text| {
            let start = text.find("<xdr:twoCellAnchor").unwrap();
            let from = text.find("<xdr:from>").unwrap();
            let middle = text.find("<xdr:to>").unwrap();
            let to = text.find("</xdr:to>").unwrap() + 9;
            let end = text.find("</xdr:twoCellAnchor>").unwrap();
            let place = if name == "oneCellAnchor" {
                &text[from..middle]
            } else {
                pos
            };
            let rest = &text[end + 20..];
            let (head, body) = (&text[..start], &text[to..end]);
            format!("{head}<xdr:{name}>{place}{ext}{body}</xdr:{name}>{rest}")
        });
        let (session, start) = open(&source)?;
        let doc = session.document(start.version().document)?;
        let id = start.model().order()[0];
        let moved = doc.edit(start.version(), |tx| place(tx, id, 0, to))?;
        let bytes = session.encode(&moved, SaveTarget::NewFile)?;
        let (_, again) = open(&bytes)?;
        assert_eq!(drawings(&again)[0].anchor, to);
        let other = |state: &Snapshot| unnumbered(&drawings(state)[1]);
        assert_eq!(other(&again), other(&start));
    }
    Ok(())
}

fn slicer(state: &Snapshot, index: usize) -> &Slicer {
    match &drawings(state)[index].graphic {
        SheetGraphic::Slicer(slicer) => slicer,
        other => panic!("{other:?}"),
    }
}

fn timeline(state: &Snapshot, index: usize) -> &Timeline {
    match &drawings(state)[index].graphic {
        SheetGraphic::Timeline(timeline) => timeline,
        other => panic!("{other:?}"),
    }
}

fn restyle(slicer: &mut Slicer) {
    slicer.caption = "New & \"old\"".into();
    (slicer.header, slicer.columns, slicer.row_emu) = (false, 3, 381_000);
    (slicer.first, slicer.descending, slicer.calendar) = (1, true, false);
    slicer.marks = SlicerMarks::None;
    slicer.style = "SlicerStyleDark3".into();
}

#[test]
fn changed_settings_of_slicers_are_saved_and_those_with_one_cache_share_the_order() -> Result {
    for source in [TABLE, PIVOT] {
        let (session, start) = open(source)?;
        let doc = session.document(start.version().document)?;
        let id = start.model().order()[0];
        let before = slicers::items(&start, slicer(&start, 0)).unwrap();
        let next = doc.edit(start.version(), |tx| slicers::change(tx, id, 0, restyle))?;
        let mut expected = slicer(&start, 0).clone();
        restyle(&mut expected);
        let (_, again) = open(&session.encode(&next, SaveTarget::NewFile)?)?;
        for state in [&next, &again] {
            assert_eq!(unnumbered(slicer(state, 0)), unnumbered(&expected));
            let other = |state: &Snapshot| unnumbered(&drawings(state)[1]);
            assert_eq!(other(state), other(&start));
            let items = slicers::items(state, slicer(state, 0)).unwrap();
            let names = items.iter().map(|item| &item.text);
            assert!(names.eq(before.iter().rev().map(|item| &item.text)));
        }
        // Only the order changes, which the cache alone holds.
        let next = doc.edit(next.version(), |tx| {
            slicers::change(tx, id, 0, |slicer| slicer.marks = SlicerMarks::Dimmed)
        })?;
        let (_, again) = open(&session.encode(&next, SaveTarget::NewFile)?)?;
        assert_eq!(slicer(&again, 0).marks, SlicerMarks::Dimmed);
        for edit in [
            |slicer: &mut Slicer| slicer.name = "Other".into(),
            |slicer: &mut Slicer| slicer.cache = "Other".into(),
            |slicer: &mut Slicer| slicer.columns = 0,
            |slicer: &mut Slicer| slicer.style = "My style".into(),
        ] {
            let refused = doc.edit(next.version(), |tx| slicers::change(tx, id, 0, edit));
            assert_eq!(refused.err(), Some(ModelError::InvalidLocation));
        }
    }
    let (session, start) = open(TABLE)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let eoc::model::SlicerSource::Table { table, column } = slicer(&start, 0).source else {
        panic!()
    };
    let next = doc.edit(start.version(), |tx| {
        let index = slicers::insert(tx, id, corners(20, 1, 8, 2), table, column)?;
        slicers::change(tx, id, index, restyle)
    })?;
    let (_, again) = open(&session.encode(&next, SaveTarget::NewFile)?)?;
    for state in [&next, &again] {
        let (old, new) = (slicer(state, 0), slicer(state, 2));
        assert_eq!(old.cache, new.cache);
        let order = |slicer: &Slicer| (slicer.descending, slicer.calendar, slicer.marks);
        assert_eq!(order(old), (true, false, SlicerMarks::None));
        assert_eq!(order(new), order(old));
        assert_eq!((old.columns, new.columns), (1, 3));
    }
    Ok(())
}

#[test]
fn changed_settings_of_a_timeline_are_saved() -> Result {
    let (session, start) = open(PIVOT)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let edit = |timeline: &mut Timeline| {
        timeline.caption = "When <now>".into();
        (timeline.header, timeline.label) = (false, false);
        (timeline.scale, timeline.scrollbar) = (false, false);
        timeline.level = TimelineLevel::Days;
        timeline.style = "TimeSlicerStyleLight4".into();
        timeline.first = timeline.first.map(|day| day + 40);
    };
    let mut next = doc.edit(start.version(), |tx| timelines::change(tx, id, 1, edit))?;
    let mut expected = timeline(&start, 1).clone();
    edit(&mut expected);
    assert_ne!(&expected, timeline(&start, 1));
    for first in [expected.first, None] {
        next = doc.edit(next.version(), |tx| {
            timelines::change(tx, id, 1, |timeline| timeline.first = first)
        })?;
        expected.first = first;
        let (_, again) = open(&session.encode(&next, SaveTarget::NewFile)?)?;
        for state in [&next, &again] {
            assert_eq!(unnumbered(timeline(state, 1)), unnumbered(&expected));
            let other = |state: &Snapshot| unnumbered(&drawings(state)[0]);
            assert_eq!(other(state), other(&start));
        }
    }
    Ok(())
}
