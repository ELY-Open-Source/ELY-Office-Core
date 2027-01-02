//! Slicers and timelines whose pivot table is gone with its worksheet. The file and all states are those
//! of Excel 16.0.20625 in bench/office/excel_alone.ps1.
use eoc::model::{CellPoint, PivotItem, PivotRest, SheetGraphic, Slicer, SlicerSource, Timeline};
use eoc::table::pivot;
use eoc::table::slicers::{
    Pick, change, connect, connections, insert_for_pivot, items, pick, remove,
};
use eoc::table::timelines::{self, choose, chosen, periods};
use eoc::table::workbook::{SheetImpact, add_sheet, removal};

use super::*;

const ALONE: &[u8] = include_bytes!("../../../../tests/fixtures/objects/pivot_alone.xlsx");
const REPORT: &[u8] = include_bytes!("../../../../tests/fixtures/objects/pivot_slicer.xlsx");
const START: &str = "East[-d] North[sd] South[sd] West[sd]";

fn find<'s>(state: &'s Snapshot, name: &str) -> &'s SheetGraphic {
    let model = state.model();
    let sheets = model.order().iter().map(|id| table(model, *id).unwrap());
    let mut all = sheets.flat_map(|sheet| sheet.drawings());
    &all.find(|drawing| drawing.name == name).unwrap().graphic
}

fn slicer<'s>(state: &'s Snapshot, name: &str) -> &'s Slicer {
    match find(state, name) {
        SheetGraphic::Slicer(slicer) => slicer,
        other => panic!("{other:?}"),
    }
}

fn timeline<'s>(state: &'s Snapshot, name: &str) -> &'s Timeline {
    match find(state, name) {
        SheetGraphic::Timeline(timeline) => timeline,
        other => panic!("{other:?}"),
    }
}

fn states(state: &Snapshot, name: &str) -> String {
    let all = items(state, slicer(state, name)).unwrap();
    let all = all.iter().map(|item| {
        let flag = |on, letter| if on { letter } else { '-' };
        let (chosen, data) = (flag(item.chosen, 's'), flag(item.has_data, 'd'));
        format!("{}[{chosen}{data}]", item.text)
    });
    all.collect::<Vec<_>>().join(" ")
}

fn days(state: &Snapshot, from: (u8, u8), to: (u8, u8)) -> Option<[i32; 2]> {
    let system = state.model().calculation_settings().date_system;
    let day = |(month, day)| system.serial(2024, month, day).unwrap() as i32;
    Some([day(from), day(to)])
}

fn corners(row: u32, column: u32) -> [CellPoint; 2] {
    let at = |row, column| CellPoint {
        row,
        column,
        offset: [0, 0],
    };
    [at(row, column), at(row + 12, column + 3)]
}

#[test]
fn a_slicer_and_a_timeline_of_excel_work_without_a_pivot_table() -> Result {
    let (session, start) = open(ALONE)?;
    let doc = session.document(start.version().document)?;
    let id = *start.model().order().last().unwrap();
    let half = days(&start, (1, 1), (6, 30));
    assert_eq!(states(&start, "R2"), START);
    let time = |state: &Snapshot| chosen(state.model(), timeline(state, "D2")).unwrap();
    assert_eq!(time(&start), half);
    // The quarters of the year that the bounds of the file name.
    assert_eq!(periods(start.model(), timeline(&start, "D2"))?.len(), 4);
    // Nothing is rewritten without a change.
    let same = parts(&session.encode(&start, SaveTarget::NewFile)?);
    let old = parts(ALONE);
    for name in old.keys().filter(|name| name.contains("Cache")) {
        assert!(same[name] == old[name], "{name}");
    }

    let save = |state: &Snapshot, step: &str| -> Result<Vec<u8>> {
        let bytes = session.encode(state, SaveTarget::NewFile)?;
        let (_, saved) = open(&bytes)?;
        assert_eq!(states(&saved, "R2"), states(state, "R2"), "{step}");
        assert_eq!(time(&saved), time(state), "{step}");
        Ok(bytes)
    };
    let place = |state: &Snapshot, text: &str| {
        let all = items(state, slicer(state, "R2")).unwrap();
        all.iter().position(|item| item.text == text).unwrap()
    };
    let off = pick(doc, &start, id, 0, Pick::Toggle(place(&start, "South")))?;
    assert_eq!(states(&off, "R2"), "East[-d] North[sd] South[-d] West[sd]");
    let bytes = save(&off, "item clicked")?;
    assert!(!part(&bytes, "xl/slicerCaches/slicerCache1.xml").contains("pivotTables"));
    let free = pick(doc, &off, id, 0, Pick::Clear)?;
    assert_eq!(states(&free, "R2"), "East[sd] North[sd] South[sd] West[sd]");
    save(&free, "cleared")?;
    let back = doc.undo(doc.undo(free.version())?.version())?;
    assert_eq!(back.content_id(), start.content_id());

    for (step, range) in [("march", days(&start, (3, 1), (3, 31))), ("all days", None)] {
        let now = doc.snapshot()?;
        let next = choose(doc, &now, id, 1, range)?;
        assert_eq!(time(&next), range, "{step}");
        assert_eq!(states(&next, "R2"), START, "{step}");
        let bytes = save(&next, step)?;
        let cache = part(&bytes, "xl/timelineCaches/timelineCache1.xml");
        assert_eq!(cache.contains("<selection"), range.is_some(), "{cache}");
    }
    let now = doc.snapshot()?;
    assert_eq!(choose(doc, &now, id, 1, None)?.version(), now.version());
    let down = doc.edit(now.version(), |tx| {
        change(tx, id, 0, |slicer| slicer.descending = true)
    })?;
    assert_eq!(states(&down, "R2"), "West[sd] South[sd] North[sd] East[-d]");
    save(&down, "sorted down")?;

    // Excel connects such an object to no other pivot table.
    assert_eq!(connections(down.model(), id, 0)?, []);
    let any = at(id, 0, 0);
    let refused = connect(doc, &down, (id, 0), &[any]);
    assert_eq!(refused.err(), Some(ModelError::InvalidLocation));
    let less = remove(doc, &down, id, 0)?;
    let (_, saved) = open(&session.encode(&less, SaveTarget::NewFile)?)?;
    assert_eq!(time(&saved), None);
    assert_eq!(
        table(saved.model(), *saved.model().order().last().unwrap())?
            .drawings()
            .len(),
        1
    );
    Ok(())
}

#[test]
fn an_object_keeps_its_choice_when_the_worksheet_of_its_pivot_table_goes() -> Result {
    let (session, start) = open(REPORT)?;
    let doc = session.document(start.version().document)?;
    let [report, data] = start.model().order()[..] else {
        panic!()
    };
    let anchor = table(start.model(), report)?.pivots()[0].layout.anchor;
    let here = insert_for_pivot(doc, &start, (data, corners(2, 12)), anchor, "Region")?;
    let here = timelines::insert(doc, &here, (data, corners(20, 12)), anchor, "Date")?;
    assert_eq!(states(&here, "Region 1"), START);
    let time = |state: &Snapshot| chosen(state.model(), timeline(state, "Date 1")).unwrap();
    let (half, all) = (
        time(&here),
        periods(here.model(), timeline(&here, "Date 1"))?,
    );
    assert!(half.is_some());

    let plan = removal(&here, report)?;
    let objects = [0, 1].map(|index| SheetImpact::Drawing { sheet: data, index });
    assert_eq!(plan.impacts(), objects);
    let alone = plan.confirm(doc)?;
    assert_eq!(states(&alone, "Region 1"), START);
    assert_eq!(time(&alone), half);
    assert_eq!(periods(alone.model(), timeline(&alone, "Date 1"))?, all);
    let SlicerSource::Pivots(source) = &slicer(&alone, "Region 1").source else {
        panic!()
    };
    let last = |rest: &PivotRest| Some(rest.report.as_ref()?.layout.anchor);
    assert_eq!(source.pivots, []);
    assert_eq!(source.rest.as_deref().and_then(last), Some(anchor));
    // The name of the cache stays reserved, and a click goes on.
    assert!(alone.model().defined_name(None, "Slicer_Region").is_some());
    let only = pick(doc, &alone, data, 0, Pick::Only(1))?;
    assert_eq!(
        states(&only, "Region 1"),
        "East[-d] North[sd] South[-d] West[-d]"
    );
    let back = doc.undo(doc.undo(only.version())?.version())?;
    assert_eq!(back.content_id(), here.content_id());
    Ok(())
}

/// The answers of Excel 16.0.20625 to bench/office/excel_alone_captions.ps1.
#[test]
fn a_renamed_item_gets_its_old_name_back_but_keeps_its_place_without_a_pivot_table() -> Result {
    let (session, start) = open(REPORT)?;
    let doc = session.document(start.version().document)?;
    let [report, data] = start.model().order()[..] else {
        panic!()
    };
    let all_time = choose(doc, &start, report, 1, None)?;
    let all = pick(doc, &all_time, report, 0, Pick::Clear)?;
    let mut layout = table(all.model(), report)?.pivots()[0].layout.clone();
    let text = |text: &str| PivotItem::try_from(CalculatedValue::Text(text.into())).unwrap();
    layout.filters[0].captions = vec![(text("North"), "Zone".into())];
    let anchor = layout.anchor;
    let named = pivot::update(doc, &all, layout).unwrap();
    let here = insert_for_pivot(doc, &named, (data, corners(2, 12)), anchor, "Region")?;
    assert_eq!(
        states(&here, "Region 1"),
        "East[sd] South[sd] West[sd] Zone[sd]"
    );
    let alone = removal(&here, report)?.confirm(doc)?;
    let old = "East[sd] South[sd] West[sd] North[sd]";
    assert_eq!(states(&alone, "Region 1"), old);
    let (_, saved) = open(&session.encode(&alone, SaveTarget::NewFile)?)?;
    assert_eq!(states(&saved, "Region 1"), old);
    let down = doc.edit(alone.version(), |tx| {
        change(tx, data, 0, |slicer| slicer.descending = true)
    })?;
    let sorted = "West[sd] South[sd] North[sd] East[sd]";
    assert_eq!(states(&down, "Region 1"), sorted);
    Ok(())
}

/// Excel lists the pivot cache of such objects only in an extension of the workbook.
#[test]
fn a_file_keeps_the_items_of_objects_whose_worksheet_with_the_report_is_deleted() -> Result {
    const LISTS: [&str; 3] = [
        "<pivotCaches",
        "x14:pivotCaches",
        "timelineCachePivotCaches",
    ];
    let lists = |bytes: &[u8]| {
        let book = part(bytes, "xl/workbook.xml");
        LISTS.map(|list| book.contains(list))
    };
    let pivots = |bytes: &[u8]| -> Vec<String> {
        let names = parts(bytes).into_keys();
        names.filter(|name| name.contains("pivot")).collect()
    };
    for filed in [true, false] {
        let (mut session, mut start) = open(REPORT)?;
        let doc = session.document(start.version().document)?;
        let [report, data] = start.model().order()[..] else {
            panic!()
        };
        let anchor = table(start.model(), report)?.pivots()[0].layout.anchor;
        start = insert_for_pivot(doc, &start, (data, corners(2, 12)), anchor, "Region")?;
        start = timelines::insert(doc, &start, (data, corners(20, 12)), anchor, "Date")?;
        // The file has the objects already, or they come and lose their report in one session.
        if filed {
            (session, start) = open(&session.encode(&start, SaveTarget::NewFile)?)?;
        }
        let doc = session.document(start.version().document)?;
        let [report, data] = start.model().order()[..] else {
            panic!()
        };
        let alone = removal(&start, report)?.confirm(doc)?;
        let time = |state: &Snapshot| chosen(state.model(), timeline(state, "Date 1")).unwrap();
        let bytes = session.encode(&alone, SaveTarget::NewFile)?;
        assert_eq!(lists(&bytes), [false, true, false], "{filed}");
        assert_eq!(pivots(&bytes).len(), 3, "{filed} {:?}", pivots(&bytes));
        let (again, saved) = open(&bytes)?;
        assert_eq!(states(&saved, "Region 1"), START, "{filed}");
        assert_eq!(time(&saved), time(&start), "{filed}");
        // The saved file is edited and saved once more.
        let page = saved.model().order()[0];
        let second = again.document(saved.version().document)?;
        let clicked = pick(second, &saved, page, 0, Pick::Only(1))?;
        let (_, last) = open(&again.encode(&clicked, SaveTarget::NewFile)?)?;
        assert_eq!(states(&last, "Region 1"), states(&clicked, "Region 1"));

        let single = remove(doc, &alone, data, 0)?;
        let bytes = session.encode(&single, SaveTarget::NewFile)?;
        assert_eq!(lists(&bytes), [false, false, true], "{filed}");
        let (_, saved) = open(&bytes)?;
        assert_eq!(time(&saved), time(&start), "{filed}");
        let none = timelines::remove(doc, &single, data, 0)?;
        let bytes = session.encode(&none, SaveTarget::NewFile)?;
        assert_eq!(lists(&bytes), [false; 3], "{filed}");
        assert_eq!(pivots(&bytes), Vec::<String>::new(), "{filed}");
        open(&bytes)?;
        // Undo brings the report back with all its parts.
        let mut back = none;
        for _ in 0..3 {
            back = doc.undo(back.version())?;
        }
        assert_eq!(back.content_id(), start.content_id());
        let (_, saved) = open(&session.encode(&back, SaveTarget::NewFile)?)?;
        assert_eq!(saved.model().order().len(), 2);
    }
    Ok(())
}

/// The report and its source go in either order, or with one worksheet that holds both.
#[test]
fn objects_outlive_their_report_and_its_source() -> Result {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Case {
        ReportFirst,
        SourceFirst,
        Together,
    }
    for case in [Case::ReportFirst, Case::SourceFirst, Case::Together] {
        for filed in [true, false] {
            let step = format!("{case:?} {filed}");
            let (mut session, mut start) = open(REPORT)?;
            let doc = session.document(start.version().document)?;
            let [report, data] = start.model().order()[..] else {
                panic!()
            };
            let mut layout = table(start.model(), report)?.pivots()[0].layout.clone();
            let mut view = None;
            start = doc.edit(start.version(), |tx| {
                view = Some(add_sheet(tx, "View")?);
                Ok(())
            })?;
            let view = view.unwrap();
            if case == Case::Together {
                layout.name = "Beside".into();
                layout.anchor = at(data, 2, 8);
                layout.filters.clear();
                layout.dates.clear();
                start = pivot::create(doc, &start, layout.clone()).unwrap();
            }
            let anchor = layout.anchor;
            start = insert_for_pivot(doc, &start, (view, corners(2, 2)), anchor, "Region")?;
            start = timelines::insert(doc, &start, (view, corners(20, 2)), anchor, "Date")?;
            if filed {
                (session, start) = open(&session.encode(&start, SaveTarget::NewFile)?)?;
            }
            let doc = session.document(start.version().document)?;
            let time = |state: &Snapshot| chosen(state.model(), timeline(state, "Date 1")).unwrap();
            let wanted = (states(&start, "Region 1"), time(&start));
            let order = match case {
                Case::ReportFirst | Case::Together => ["Report", "Sheet1"],
                Case::SourceFirst => ["Sheet1", "Report"],
            };
            let mut state = start.clone();
            for name in order {
                let gone = state.model().sheet_by_name(name).unwrap();
                state = removal(&state, gone)?.confirm(doc)?;
                let (again, saved) = open(&session.encode(&state, SaveTarget::NewFile)?)?;
                for state in [&state, &saved] {
                    let found = (states(state, "Region 1"), time(state));
                    assert_eq!(found, wanted, "{step} without {name}");
                }
                let page = *saved.model().order().last().unwrap();
                let second = again.document(saved.version().document)?;
                let clicked = pick(second, &saved, page, 0, Pick::Only(1))?;
                let (_, last) = open(&again.encode(&clicked, SaveTarget::NewFile)?)?;
                let clicks = [&clicked, &last].map(|state| states(state, "Region 1"));
                assert_eq!(clicks[0], clicks[1], "{step} without {name}");
                assert_ne!(clicks[0], wanted.0, "{step} without {name}");
            }
            assert_eq!(state.model().order().len(), 1, "{step}");
            for _ in order {
                state = doc.undo(state.version())?;
            }
            assert_eq!(state.content_id(), start.content_id(), "{step}");
        }
    }
    Ok(())
}

#[test]
fn a_report_on_a_new_worksheet_can_be_connected_and_go_again() -> Result {
    let (session, start) = open(REPORT)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let mut layout = table(start.model(), id)?.pivots()[0].layout.clone();
    let one = layout.anchor;
    let mut added = None;
    let start = doc.edit(start.version(), |tx| {
        added = Some(add_sheet(tx, "Second")?);
        Ok(())
    })?;
    let second = added.unwrap();
    layout.name = "Two".into();
    layout.anchor = at(second, 2, 0);
    layout.filters.clear();
    layout.dates.clear();
    let two = layout.anchor;
    let both = pivot::create(doc, &start, layout).unwrap();
    let both = connect(doc, &both, (id, 0), &[one, two])?;
    let both = connect(doc, &both, (id, 1), &[one, two])?;
    let names = |state: &Snapshot, index| -> Vec<String> {
        let sheet = state.model().order()[0];
        let all = connections(state.model(), sheet, index).unwrap();
        let all = all.into_iter().filter(|link| link.connected);
        all.map(|link| link.name).collect()
    };
    for (state, expected) in [
        (both.clone(), &["Totals", "Two"][..]),
        (removal(&both, second)?.confirm(doc)?, &["Totals"]),
    ] {
        let (_, saved) = open(&session.encode(&state, SaveTarget::NewFile)?)?;
        for state in [&state, &saved] {
            assert_eq!(states(state, "Region"), START);
            assert_eq!([names(state, 0), names(state, 1)], [expected, expected]);
        }
        assert_eq!(saved.model().order().len(), 1 + expected.len());
    }
    Ok(())
}
