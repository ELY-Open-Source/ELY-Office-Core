//! Slicers and timelines over pivot tables. Numbers and texts come from Excel 16.0.20625.
use eoc::model::{
    CalculatedValue, CellPoint, PivotItem, SheetGraphic, Slicer, SlicerSource, Timeline,
    TimelineLevel,
};
use eoc::table::grid::Spot;
use eoc::table::slicers::{Pick, insert_for_pivot, items, pick, remove};
use eoc::table::timelines::{self, caption, choose, chosen, periods};

use super::*;

/// Sales by product. Region and Date are on no axis: East is off, and January to June are chosen.
const REPORT: &[u8] = include_bytes!("../../../../tests/fixtures/objects/pivot_slicer.xlsx");
const ZOOM: f64 = 2.;
const SLICER: &str = "xl/slicerCaches/slicerCache1.xml";
const TIMELINE: &str = "xl/timelineCaches/timelineCache1.xml";

fn objects(state: &Snapshot) -> (&Slicer, &Timeline) {
    let id = state.model().order()[0];
    match table(state.model(), id).unwrap().drawings() {
        [a, b] => match (&a.graphic, &b.graphic) {
            (SheetGraphic::Slicer(slicer), SheetGraphic::Timeline(timeline)) => (slicer, timeline),
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
}

/// The report below its heading, as `label total`.
fn report(state: &Snapshot) -> Vec<String> {
    let id = state.model().order()[0];
    let sheet = table(state.model(), id).unwrap();
    (3..8)
        .filter_map(|row| match (sheet.value(row, 0), sheet.value(row, 1)) {
            (CellValue::Text(label), CellValue::Number(total)) => Some(format!("{label} {total}")),
            _ => None,
        })
        .collect()
}

fn regions(state: &Snapshot) -> String {
    let all = items(state, objects(state).0).unwrap();
    let all = all.iter().map(|item| {
        let flag = |on, letter| if on { letter } else { '-' };
        let (chosen, data) = (flag(item.chosen, 's'), flag(item.has_data, 'd'));
        format!("{}[{chosen}{data}]", item.text)
    });
    all.collect::<Vec<_>>().join(" ")
}

fn day(state: &Snapshot, year: i32, month: u8, day: u8) -> i32 {
    let system = state.model().calculation_settings().date_system;
    system.serial(year, month, day).unwrap() as i32
}

#[test]
fn a_slicer_and_a_timeline_filter_their_pivot_table() -> Result {
    let (session, start) = open(REPORT)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    assert_eq!(report(&start), ["Ink 80", "Pen 30", "Grand Total 110"]);
    // No sale in the West lies in the first half of the year, but Excel dims no item for a timeline.
    assert_eq!(regions(&start), "East[-d] North[sd] South[sd] West[sd]");
    let half = Some([day(&start, 2024, 1, 1), day(&start, 2024, 6, 30)]);
    assert_eq!(chosen(start.model(), objects(&start).1).unwrap(), half);

    let all_time = choose(doc, &start, id, 1, None)?;
    assert_eq!(
        report(&all_time),
        ["Cap 70", "Ink 160", "Pen 30", "Grand Total 260"]
    );
    assert_eq!(regions(&all_time), "East[-d] North[sd] South[sd] West[sd]");
    let north = pick(doc, &all_time, id, 0, Pick::Only(1))?;
    assert_eq!(
        report(&north),
        ["Cap 70", "Ink 30", "Pen 10", "Grand Total 110"]
    );
    let march = [day(&start, 2024, 3, 1), day(&start, 2024, 3, 31)];
    let one = choose(doc, &north, id, 1, Some(march))?;
    assert_eq!(report(&one), ["Ink 30", "Grand Total 30"]);

    // The choice is stored with the pivot table and with both objects, which Excel reads on refresh.
    let bytes = session.encode(&one, SaveTarget::NewFile)?;
    let slicer = part(&bytes, SLICER);
    assert_eq!(slicer.matches(r#"s="1""#).count(), 1, "{slicer}");
    let timeline = part(&bytes, TIMELINE);
    assert!(
        timeline.contains(r#"startDate="2024-03-01T00:00:00" endDate="2024-03-31T00:00:00""#),
        "{timeline}"
    );
    let (_, saved) = open(&bytes)?;
    assert_eq!(report(&saved), report(&one));
    assert_eq!(regions(&saved), regions(&one));
    assert_eq!(
        chosen(saved.model(), objects(&saved).1).unwrap(),
        Some(march)
    );

    // Without a choice no selection is left behind.
    let free = choose(doc, &one, id, 1, None)?;
    let free = pick(doc, &free, id, 0, Pick::Clear)?;
    assert_eq!(report(&free).last().unwrap(), "Grand Total 360");
    let bytes = session.encode(&free, SaveTarget::NewFile)?;
    assert!(!part(&bytes, TIMELINE).contains("<selection"));
    assert!(part(&bytes, TIMELINE).contains(r#"filterType="unknown""#));
    assert_eq!(part(&bytes, SLICER).matches(r#"s="1""#).count(), 4);
    let (_, saved) = open(&bytes)?;
    assert_eq!(chosen(saved.model(), objects(&saved).1).unwrap(), None);

    let mut back = free;
    for _ in 0..5 {
        back = doc.undo(back.version())?;
    }
    assert_eq!(back.content_id(), start.content_id());
    Ok(())
}

#[test]
fn a_removed_slicer_or_timeline_gives_its_records_back() -> Result {
    let (session, start) = open(REPORT)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let names = |state: &Snapshot| -> Vec<_> {
        let all = state.model().defined_names();
        all.map(|name| name.name.clone()).collect()
    };
    // As Excel shows the report after the same two deletions.
    let untimed = timelines::remove(doc, &start, id, 1)?;
    assert_eq!(
        report(&untimed),
        ["Cap 70", "Ink 160", "Pen 30", "Grand Total 260"]
    );
    assert_eq!(names(&untimed), ["Slicer_Region"]);
    let none = remove(doc, &untimed, id, 0)?;
    assert_eq!(
        report(&none),
        ["Cap 110", "Ink 160", "Pen 90", "Grand Total 360"]
    );
    assert!(names(&none).is_empty());
    for (state, kinds) in [(&untimed, &["imeline"][..]), (&none, &["imeline", "licer"])] {
        let bytes = session.encode(state, SaveTarget::NewFile)?;
        for (name, data) in parts(&bytes) {
            let text = String::from_utf8_lossy(&data);
            for kind in kinds {
                assert!(!name.contains(kind), "{name}");
                let linked = name.ends_with(".rels") || name.ends_with("Types].xml");
                assert!(!linked || !text.contains(kind), "{name}: {text}");
            }
        }
        let (_, saved) = open(&bytes)?;
        assert_eq!(report(&saved), report(state));
        assert_eq!(names(&saved), names(state));
    }
    // Each removal is one step.
    let back = doc.undo(doc.undo(none.version())?.version())?;
    assert_eq!(back.content_id(), start.content_id());
    Ok(())
}

fn corners(row: u32, rows: u32) -> [CellPoint; 2] {
    let at = |row, column| CellPoint {
        row,
        column,
        offset: [0, 0],
    };
    [at(row, 8), at(row + rows, 12)]
}

#[test]
fn new_slicers_and_timelines_filter_at_once_and_are_stored_with_their_parts() -> Result {
    let (session, start) = open(REPORT)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let anchor = table(start.model(), id)?.pivots()[0].layout.anchor;
    let bare = timelines::remove(doc, &start, id, 1)?;
    let bare = remove(doc, &bare, id, 0)?;
    let all = ["Cap 110", "Ink 160", "Pen 90", "Grand Total 360"];
    assert_eq!(report(&bare), all);
    // The order of the objects is the one that the helpers of this file expect.
    let made = insert_for_pivot(doc, &bare, (id, corners(1, 12)), anchor, "region")?;
    let made = timelines::insert(doc, &made, (id, corners(14, 8)), anchor, "Date")?;
    assert_eq!(report(&made), all);
    let (slicer, timeline) = objects(&made);
    assert_eq!((&*slicer.name, &*slicer.cache), ("Region", "Slicer_Region"));
    let names = (&*timeline.name, &*timeline.cache);
    assert_eq!(names, ("Date", "NativeTimeline_Date"));
    assert_eq!(timeline.level, TimelineLevel::Months);
    assert_eq!(regions(&made), "East[sd] North[sd] South[sd] West[sd]");

    let march = [day(&made, 2024, 3, 1), day(&made, 2024, 3, 31)];
    let north = pick(doc, &made, id, 0, Pick::Only(1))?;
    let one = choose(doc, &north, id, 1, Some(march))?;
    assert_eq!(report(&one), ["Ink 30", "Grand Total 30"]);
    for state in [&made, &one] {
        let bytes = session.encode(state, SaveTarget::NewFile)?;
        let (_, saved) = open(&bytes)?;
        assert_eq!(report(&saved), report(state));
        assert_eq!(regions(&saved), regions(state));
        let (slicer, timeline) = objects(&saved);
        assert_eq!(
            (&slicer.caption, &timeline.caption),
            (&"Region".into(), &"Date".into())
        );
        let time = |state: &Snapshot| chosen(state.model(), objects(state).1).unwrap();
        assert_eq!(time(&saved), time(state));
        let stored = part(&bytes, TIMELINE);
        assert!(
            stored.contains(
                r#"<bounds startDate="2024-01-01T00:00:00" endDate="2025-01-01T00:00:00""#
            ),
            "{stored}"
        );
    }
    let back = doc.undo(one.version())?;
    assert_eq!(report(&back), report(&north));

    // A second slicer of a field shows the same choice, also on another worksheet.
    let other = start.model().order()[1];
    let twice = insert_for_pivot(doc, &back, (other, corners(1, 12)), anchor, "Region")?;
    let SheetGraphic::Slicer(second) = &table(twice.model(), other)?.drawings()[0].graphic else {
        panic!()
    };
    assert_eq!(
        (&*second.name, &*second.cache),
        ("Region 1", "Slicer_Region")
    );
    let states = |slicer: &Slicer| -> Vec<bool> {
        let all = items(&twice, slicer).unwrap();
        all.iter().map(|item| item.chosen).collect()
    };
    assert_eq!(states(second), states(objects(&twice).0));
    // While one of both is left, the choice stays.
    let single = remove(doc, &twice, id, 0)?;
    assert_eq!(report(&single), report(&twice));
    let (_, saved) = open(&session.encode(&single, SaveTarget::NewFile)?)?;
    assert_eq!(report(&saved), report(&twice));

    let wrong = insert_for_pivot(doc, &single, (id, corners(1, 12)), anchor, "Missing");
    assert_eq!(wrong.err(), Some(ModelError::InvalidLocation));
    let wrong = timelines::insert(doc, &single, (id, corners(1, 8)), anchor, "Region");
    assert_eq!(wrong.err(), Some(ModelError::InvalidLocation));
    Ok(())
}

/// Regions and products as Excel 16.0.20625 lists them after each step, from bench/office/excel_dims.ps1.
/// Excel keeps which items have no data until an action makes it look again.
#[test]
fn slicers_look_again_for_items_without_data_only_when_excel_does() -> Result {
    let (session, start) = open(REPORT)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let anchor = table(start.model(), id)?.pivots()[0].layout.anchor;
    let shown = |state: &Snapshot, name: &str| -> String {
        let sheet = table(state.model(), state.model().order()[0]).unwrap();
        let slicer = sheet.drawings().iter().find_map(|d| match &d.graphic {
            SheetGraphic::Slicer(slicer) if slicer.name == name => Some(slicer),
            _ => None,
        });
        let all = items(state, slicer.unwrap()).unwrap();
        let all = all.iter().map(|item| {
            let flag = |on, letter| if on { letter } else { '-' };
            let (chosen, data) = (flag(item.chosen, 's'), flag(item.has_data, 'd'));
            format!("{}[{chosen}{data}]", item.text)
        });
        all.collect::<Vec<_>>().join(" ")
    };
    let place = |state: &Snapshot, slicer: usize, text: &str| {
        let sheet = table(state.model(), id).unwrap();
        let SheetGraphic::Slicer(slicer) = &sheet.drawings()[slicer].graphic else {
            panic!()
        };
        let all = items(state, slicer).unwrap();
        all.iter().position(|item| item.text == text).unwrap()
    };
    let refresh = |state: &Snapshot| eoc::table::pivot::refresh(doc, state, anchor).unwrap();
    let days = |from: (u8, u8), to: (u8, u8)| {
        Some([
            day(&start, 2024, from.0, from.1),
            day(&start, 2024, to.0, to.1),
        ])
    };
    let march = days((3, 1), (3, 31));
    let stale = "East[-d] North[sd] South[sd] West[sd]";
    let old = "Ink[sd] Pen[sd] Cap[s-]";
    let (only_north, only_ink) = (
        "North[sd] East[s-] South[s-] West[s-]",
        "Ink[sd] Cap[s-] Pen[s-]",
    );

    let product = insert_for_pivot(doc, &start, (id, corners(20, 12)), anchor, "Product")?;
    let mut state = product;
    let check = |state: &Snapshot, step: &str, region: &str, product: &str| {
        assert_eq!(shown(state, "Region"), region, "{step}");
        assert_eq!(shown(state, "Product"), product, "{step}");
    };
    check(&state, "inserted", stale, old);
    for (step, range) in [("March", march), ("all days", None), ("March again", march)] {
        state = choose(doc, &state, id, 1, range)?;
        check(&state, step, stale, old);
    }
    let in_march = state.clone();
    state = pick(doc, &state, id, 0, Pick::Toggle(place(&state, 0, "South")))?;
    let south_off = "East[-d] North[sd] South[-d] West[sd]";
    check(&state, "South off", south_off, only_ink);
    state = pick(doc, &state, id, 0, Pick::Clear)?;
    let all = "East[sd] North[sd] South[sd] West[sd]";
    check(&state, "all regions", all, only_ink);
    // The report itself does not change.
    let before = report(&state);
    state = refresh(&state);
    assert_eq!(report(&state), before);
    check(&state, "refreshed", only_north, only_ink);
    let bytes = session.encode(&state, SaveTarget::NewFile)?;
    let (_, saved) = open(&bytes)?;
    check(&saved, "reopened", only_north, only_ink);
    state = choose(doc, &state, id, 1, None)?;
    check(&state, "all days", only_north, only_ink);
    state = choose(doc, &state, id, 1, days((7, 1), (8, 31)))?;
    check(&state, "summer", only_north, only_ink);
    state = refresh(&state);
    check(
        &state,
        "summer refreshed",
        "North[sd] West[sd] East[s-] South[s-]",
        "Cap[sd] Ink[sd] Pen[s-]",
    );
    for _ in 0..6 {
        state = doc.undo(state.version())?;
    }
    check(&state, "undone", stale, old);
    assert_eq!(state.content_id(), in_march.content_id());

    // Other actions, each from the same state.
    let branch =
        |edit: &dyn Fn(&Snapshot) -> Result<Snapshot>, step: &str, region: &str, product| {
            let now = doc.snapshot()?;
            let next = edit(&now).unwrap();
            assert_eq!(shown(&next, "Region"), region, "{step}");
            if let Some(product) = product {
                assert_eq!(shown(&next, "Product"), product, "{step}");
            }
            doc.undo(next.version()).map(drop)
        };
    let none = "East[--] North[s-] South[s-] West[s-]";
    let labels = |state: &Snapshot| {
        let mut layout = table(state.model(), id).unwrap().pivots()[0].layout.clone();
        let text = |text: &str| PivotItem::try_from(CalculatedValue::Text(text.into())).unwrap();
        layout.rows[0].include = Some(vec![text("Pen"), text("Cap")]);
        Ok(eoc::table::pivot::update(doc, state, layout).unwrap())
    };
    branch(
        &labels,
        "label filter",
        none,
        Some("Ink[-d] Cap[s-] Pen[s-]"),
    )?;
    let turned = |state: &Snapshot| {
        Ok(doc.edit(state.version(), |tx| {
            eoc::table::slicers::change(tx, id, 0, |slicer| slicer.descending = true)
        })?)
    };
    let down = "North[sd] West[s-] South[s-] East[--]";
    branch(&turned, "sorted down", down, Some(old))?;
    let named = |state: &Snapshot| {
        Ok(doc.edit(state.version(), |tx| {
            eoc::table::slicers::change(tx, id, 0, |slicer| slicer.caption = "X".into())
        })?)
    };
    branch(&named, "caption", stale, Some(old))?;
    let untimed = |state: &Snapshot| Ok(timelines::remove(doc, state, id, 1)?);
    branch(&untimed, "timeline removed", stale, Some(old))?;
    let ink_off = |state: &Snapshot| {
        let ink = Pick::Toggle(place(state, 2, "Ink"));
        Ok(pick(doc, state, id, 2, ink)?)
    };
    branch(&ink_off, "Ink off", none, Some("Ink[-d] Pen[sd] Cap[s-]"))?;
    let single = |state: &Snapshot| Ok(remove(doc, state, id, 2)?);
    let north = "North[sd] East[--] South[s-] West[s-]";
    branch(&single, "product removed", north, None)?;
    Ok(())
}

/// Excel 16.0.20625 stores the items in the order that it shows, those without data last.
#[test]
fn the_items_of_a_pivot_slicer_are_stored_in_their_shown_order() -> Result {
    let (session, start) = open(REPORT)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let anchor = table(start.model(), id)?.pivots()[0].layout.anchor;
    let stored = |state: &Snapshot, number: u32| -> Result<Vec<String>> {
        let bytes = session.encode(state, SaveTarget::NewFile)?;
        let cache = part(&bytes, &format!("xl/slicerCaches/slicerCache{number}.xml"));
        let items = cache.split("<i ").skip(1).map(|item| {
            let at = item.find("x=\"").unwrap() + 3;
            let place = item[at..].split('"').next().unwrap();
            let empty = if item.contains(r#"nd="1""#) { "-" } else { "" };
            format!("{place}{empty}")
        });
        Ok(items.collect())
    };
    // North, South, East and West are the records 0 to 3, and Pen, Ink and Cap 0 to 2.
    let free = choose(doc, &start, id, 1, None)?;
    assert_eq!(stored(&free, 1)?, ["2", "0", "1", "3"]);
    let turned = doc.edit(free.version(), |tx| {
        eoc::table::slicers::change(tx, id, 0, |slicer| slicer.descending = true)
    })?;
    assert_eq!(stored(&turned, 1)?, ["3", "1", "0", "2"]);
    let more = insert_for_pivot(doc, &turned, (id, corners(20, 12)), anchor, "Product")?;
    assert_eq!(stored(&more, 2)?, ["2", "1", "0"]);
    // Only the West buys no pen.
    let pens = pick(doc, &more, id, 2, Pick::Only(2))?;
    assert_eq!(stored(&pens, 1)?, ["1", "0", "2", "3-"]);
    Ok(())
}

/// Three styles of a workbook that Excel 16.0.20625 made in bench/office/excel_slicer_styles.ps1. The
/// colors are those of its screen picture.
#[test]
fn a_slicer_in_a_style_of_the_workbook_has_the_colors_of_excel() -> Result {
    let bytes = include_bytes!("../../../../tests/fixtures/objects/slicer_styles.xlsx");
    let (session, start) = open(bytes)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let drawing = &table(start.model(), id)?.drawings()[0];
    assert!(!drawing.partial);
    let eoc::model::DrawingAnchor::Cells([from, _]) = drawing.anchor else {
        panic!()
    };
    let full = *start.model().slicer_look("Mine full").unwrap();
    assert_eq!(full.whole.fill, Some([[0xff, 0xf2, 0xcc]; 2]));
    assert_eq!(full.whole.line, Some(([0, 0x80, 0], 19_050)));
    assert_eq!(full.header.line.map(|(color, _)| color), Some([255, 0, 0]));
    let bold = [full.header, full.items[0], full.items[2]].map(|face| face.bold);
    assert_eq!(bold, [Some(false), Some(true), Some(false)]);
    assert_eq!(full.header.italic, Some(true));
    let bare = start.model().slicer_look("Mine bare").unwrap();
    assert_eq!((bare.whole, bare.items[2]), Default::default());
    let copy = start.model().slicer_look("Mine copy").unwrap();
    assert_eq!(copy.header.bold, Some(true));

    let mut fonts = Fonts::default();
    let face = include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf");
    fonts.add_embedded(face.as_slice().into()).unwrap();
    let whole = DeviceRect {
        x: 0,
        y: 0,
        width: 2_000,
        height: 1_000,
    };
    let mut state = start;
    // Paper, header, chosen item and other item, by points from the corner. East is off.
    for (style, colors) in [
        ("Mine full", [0xff_f2cc, 0x00_4080, 0xff_c000, 0xdc_e6f1]),
        ("Mine bare", [0xff_ffff, 0xff_ffff, 0x00_b050, 0xff_ffff]),
        ("Mine copy", [0xff_ffff, 0xff_ffff, 0xe9_7132, 0xc0_c0c0]),
    ] {
        state = doc.edit(state.version(), |tx| {
            eoc::table::slicers::change(tx, id, 0, |slicer| slicer.style = style.into())
        })?;
        let view = GridView::new(whole.width, whole.height, ZOOM, 1.).unwrap();
        let grid = view.layout(&state, id).unwrap();
        let tile = grid
            .paint(&mut fonts, &super::style(), whole, 1 << 24)
            .unwrap();
        let corner = grid
            .visible()
            .iter()
            .find(|cell| cell.address == at(id, from.row, from.column))
            .unwrap();
        let [dx, dy] = from.offset.map(|v| v as f64 / 9_525. * ZOOM);
        let pixel = |x: f64, y: f64| {
            let x = f64::from(corner.clip.x) + dx + x * ZOOM * 96. / 72.;
            let y = f64::from(corner.clip.y) + dy + y * ZOOM * 96. / 72.;
            let place = y as usize * tile.stride() + x as usize * 4;
            let [red, green, blue] = [0, 1, 2].map(|i| u32::from(tile.pixels()[place + i]));
            red << 16 | green << 8 | blue
        };
        let found = [
            pixel(70., 130.),
            pixel(70., 4.),
            pixel(90., 53.),
            pixel(90., 33.),
        ];
        assert_eq!(
            found.map(|v| format!("{v:06x}")),
            colors.map(|v| format!("{v:06x}")),
            "{style}"
        );
        let bytes = session.encode(&state, SaveTarget::NewFile)?;
        let (_, saved) = open(&bytes)?;
        let drawing = &table(saved.model(), saved.model().order()[0])?.drawings()[0];
        let SheetGraphic::Slicer(slicer) = &drawing.graphic else {
            panic!()
        };
        assert_eq!((&*slicer.style, drawing.partial), (style, false));
        assert_eq!(
            saved.model().slicer_look(style),
            state.model().slicer_look(style)
        );
    }
    let unknown = doc.edit(state.version(), |tx| {
        eoc::table::slicers::change(tx, id, 0, |slicer| slicer.style = "Nobody".into())
    });
    assert_eq!(unknown.err(), Some(ModelError::InvalidLocation));
    Ok(())
}

/// The same object with its pivot tables on a given worksheet, as every opened file has its own ids.
fn placeless(graphic: &SheetGraphic, id: ObjectId) -> SheetGraphic {
    let mut graphic = graphic.clone();
    let pivots = match &mut graphic {
        SheetGraphic::Slicer(slicer) => match &mut slicer.source {
            SlicerSource::Pivots(source) => &mut source.pivots,
            SlicerSource::Table { .. } => return graphic,
        },
        SheetGraphic::Timeline(timeline) => &mut timeline.source.pivots,
        _ => return graphic,
    };
    for (sheet, _) in pivots {
        *sheet = id;
    }
    graphic
}

#[test]
fn objects_over_a_report_can_be_removed_and_inserted_in_any_order() -> Result {
    let (session, start) = open(REPORT)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let anchor = table(start.model(), id)?.pivots()[0].layout.anchor;
    let names = |state: &Snapshot| -> Vec<String> {
        let sheet = table(state.model(), state.model().order()[0]).unwrap();
        sheet.drawings().iter().map(|d| d.name.clone()).collect()
    };
    let gone = remove(doc, &start, id, 0)?;
    let turned = insert_for_pivot(doc, &gone, (id, corners(20, 12)), anchor, "Region")?;
    let more = timelines::insert(doc, &turned, (id, corners(20, 8)), anchor, "Date")?;
    for (state, expected) in [
        (&turned, &["Date", "Region"][..]),
        (&more, &["Date", "Region", "Date 1"]),
    ] {
        assert_eq!(names(state), expected);
        let bytes = session.encode(state, SaveTarget::NewFile)?;
        let (_, saved) = open(&bytes)?;
        assert_eq!(names(&saved), expected);
        assert_eq!(report(&saved), report(state));
        let sheets = [state, &saved].map(|s| table(s.model(), s.model().order()[0]).unwrap());
        for (a, b) in sheets[0].drawings().iter().zip(sheets[1].drawings()) {
            assert_eq!(placeless(&a.graphic, id), placeless(&b.graphic, id));
            assert_eq!(a.anchor, b.anchor);
        }
        for folder in ["xl/slicerCaches/slicer", "xl/timelineCaches/timeline"] {
            let parts = parts(&bytes);
            assert_eq!(parts.keys().filter(|n| n.starts_with(folder)).count(), 1);
        }
    }
    Ok(())
}

#[test]
fn an_untouched_report_keeps_the_parts_of_its_objects() -> Result {
    let (session, start) = open(REPORT)?;
    let doc = session.document(start.version().document)?;
    let data = start.model().order()[1];
    let typed = doc.edit(start.version(), |tx| {
        set_value(tx, at(data, 20, 0), CellValue::Number(1.))
    })?;
    let bytes = session.encode(&typed, SaveTarget::NewFile)?;
    let (old, new) = (parts(REPORT), parts(&bytes));
    for (name, data) in &old {
        if ["licer", "imeline", "pivot"]
            .iter()
            .any(|kind| name.contains(kind))
        {
            assert!(new[name] == *data, "{name}");
        }
    }
    Ok(())
}

#[test]
fn the_periods_and_the_caption_of_a_timeline_are_those_of_excel() -> Result {
    let (_, start) = open(REPORT)?;
    let (_, timeline) = objects(&start);
    let system = start.model().calculation_settings().date_system;
    let serial =
        |(year, month, day): (i32, u8, u8)| system.serial(year, month, day).unwrap() as i32;
    for (first, last, expected) in [
        ((2024, 1, 1), (2024, 12, 31), "2024"),
        ((2024, 4, 1), (2024, 9, 30), "Q2 - Q3 2024"),
        ((2023, 10, 1), (2024, 3, 31), "Q4 2023 - Q1 2024"),
        ((2024, 2, 1), (2024, 2, 29), "Feb 2024"),
        ((2023, 11, 1), (2024, 2, 29), "Nov 2023 - Feb 2024"),
        ((2024, 2, 1), (2024, 5, 31), "Feb - May 2024"),
        ((2023, 5, 1), (2024, 6, 30), "May 2023 - Jun 2024"),
        ((2024, 1, 9), (2024, 1, 9), "Jan 9, 2024"),
        ((2024, 1, 9), (2024, 2, 3), "Jan 9 - Feb 3, 2024"),
        ((2023, 12, 30), (2024, 1, 2), "Dec 30, 2023 - Jan 2, 2024"),
    ] {
        let days = Some([serial(first), serial(last)]);
        assert_eq!(caption(system, days).unwrap(), expected);
    }
    assert_eq!(caption(system, None).unwrap(), "All Periods");

    let shown = |level| {
        let timeline = Timeline {
            level,
            ..timeline.clone()
        };
        periods(start.model(), &timeline).unwrap()
    };
    let months = shown(TimelineLevel::Months);
    assert_eq!(months.len(), 12);
    assert_eq!(
        (&*months[1].label, months[1].first, months[1].last),
        ("FEB", serial((2024, 2, 1)), serial((2024, 2, 29)))
    );
    assert_eq!(months[0].heading.as_deref(), Some("2024"));
    assert_eq!(months[1].heading, None);
    let quarters: Vec<_> = shown(TimelineLevel::Quarters)
        .into_iter()
        .map(|period| period.label)
        .collect();
    assert_eq!(quarters, ["Q1", "Q2", "Q3", "Q4"]);
    assert_eq!(shown(TimelineLevel::Years)[0].label, "2024");
    let days = shown(TimelineLevel::Days);
    assert_eq!(days.len(), 366);
    assert_eq!(days[31].heading.as_deref(), Some("FEB 2024"));
    Ok(())
}

#[test]
fn a_timeline_is_drawn_and_hit_at_its_periods() -> Result {
    let (session, start) = open(REPORT)?;
    let id = start.model().order()[0];
    let view = GridView::new(2_000, 1_200, ZOOM, 1.).unwrap();
    let grid = view.layout(&start, id).unwrap();
    let mut fonts = Fonts::default();
    let face = include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf");
    fonts.add_embedded(face.as_slice().into()).unwrap();
    let whole = DeviceRect {
        x: 0,
        y: 0,
        width: 2_000,
        height: 1_200,
    };
    let tile = grid
        .paint(&mut fonts, &super::style(), whole, 1 << 24)
        .unwrap();
    assert!(tile.undrawn().is_empty(), "{:?}", tile.undrawn());
    let eoc::model::DrawingAnchor::Cells([from, _]) =
        table(start.model(), id)?.drawings()[1].anchor
    else {
        panic!()
    };
    let corner = grid
        .visible()
        .iter()
        .find(|cell| cell.address == at(id, from.row, from.column))
        .unwrap();
    let [dx, dy] = from.offset.map(|v| v as f64 / 9_525. * ZOOM);
    let point = |x: f64, y: f64| DevicePoint {
        x: f64::from(corner.clip.x) + dx + x * ZOOM * 96. / 72.,
        y: f64::from(corner.clip.y) + dy + y * ZOOM * 96. / 72.,
    };
    let pixel = |x, y| {
        let DevicePoint { x, y } = point(x, y);
        let place = y as usize * tile.stride() + x as usize * 4;
        [0, 1, 2].map(|i| tile.pixels()[place + i])
    };
    // The file is scrolled to the 6th of May. June is chosen, and July starts 67.2 pt further on.
    assert_eq!(pixel(85., 75.), [0xd9; 3]);
    let [top, bottom] = [71., 81.].map(|y| pixel(50., y));
    assert!(
        top[0] > bottom[0] && bottom[2] > bottom[0],
        "{top:x?} {bottom:x?}"
    );
    let hit = |x, y| grid.object_at(point(x, y)).unwrap();
    let month = |month: u8, last: u8| [day(&start, 2024, month, 1), day(&start, 2024, month, last)];
    assert_eq!(hit(50., 75.), Some((1, Spot::Timeline(Some(month(6, 30))))));
    assert_eq!(hit(85., 75.), Some((1, Spot::Timeline(Some(month(7, 31))))));
    assert_eq!(hit(50., 20.), Some((1, Spot::Timeline(None))));
    // Everything below a Chinese caption stands 8.6 pt lower, below a Korean one 6.2 pt.
    let doc = session.document(start.version().document)?;
    for (caption, down) in [
        ("\u{65e5}\u{671f}", 8.6),
        ("\u{b0a0}\u{c9dc}", 6.2),
        ("Date", 0.),
    ] {
        let state = doc.edit(doc.snapshot()?.version(), |tx| {
            timelines::change(tx, id, 1, |timeline| timeline.caption = caption.into())
        })?;
        let grid = view.layout(&state, id).unwrap();
        let bars = |y: f64| {
            let found = grid.object_at(point(50., y)).unwrap();
            matches!(found, Some((1, Spot::Timeline(Some(_)))))
        };
        let edges = [69.7, 81.8].map(|edge| edge + down);
        assert!(!bars(edges[0] - 0.7) && bars(edges[0] + 0.7), "{caption}");
        assert!(bars(edges[1] - 0.7) && !bars(edges[1] + 0.7), "{caption}");
    }
    let hit = &hit;
    let clear =
        |y| (200..330).filter(move |x| hit(f64::from(*x), y) == Some((1, Spot::TimelineClear)));
    assert_eq!((clear(10.).count(), clear(25.).count()), (21, 0));
    Ok(())
}

/// Excel 16.0.20625 did the same with the same file. Each object goes with its field at the refresh.
#[test]
fn a_slicer_or_timeline_goes_with_the_source_column_of_its_field() -> Result {
    let report = include_bytes!("../../../../tests/fixtures/objects/pivot_slicer.xlsx");
    // Without its only row field or value the report cannot be refreshed.
    for (column, left) in [(0, Some("Date")), (1, None), (2, Some("Region")), (3, None)] {
        let (session, start) = open(report)?;
        let doc = session.document(start.version().document)?;
        let [sheet, data] = start.model().order()[..] else {
            panic!()
        };
        let names = |state: &Snapshot| -> Vec<String> {
            let sheets = state.model().order().iter();
            let drawings = sheets.flat_map(|id| table(state.model(), *id).unwrap().drawings());
            let names = drawings.filter_map(|drawing| match &drawing.graphic {
                eoc::model::SheetGraphic::Slicer(slicer) => match &slicer.source {
                    eoc::model::SlicerSource::Pivots(source) => Some(source.field.clone()),
                    eoc::model::SlicerSource::Table { .. } => None,
                },
                eoc::model::SheetGraphic::Timeline(timeline) => Some(timeline.source.field.clone()),
                _ => None,
            });
            names.collect()
        };
        let narrow = doc.edit(start.version(), |tx| {
            use eoc::table::edit::{Axis, Resize, resize};
            resize(tx, data, Axis::Columns, column, 1, Resize::Delete)
        })?;
        assert_eq!(names(&narrow), ["Region", "Date"], "{column}");
        let anchor = table(narrow.model(), sheet)?.pivots()[0].layout.anchor;
        let fresh = eoc::table::pivot::refresh(doc, &narrow, anchor);
        let Some(left) = left else {
            assert!(
                matches!(fresh, Err(eoc::table::pivot::Error::HeaderChanged(_))),
                "{column}"
            );
            let (_, saved) = open(&session.encode(&narrow, SaveTarget::NewFile)?)?;
            assert_eq!(names(&saved), ["Region", "Date"], "{column}");
            continue;
        };
        let fresh = fresh.unwrap();
        let (_, saved) = open(&session.encode(&fresh, SaveTarget::NewFile)?)?;
        for state in [&fresh, &saved] {
            assert_eq!(names(state), [left], "{column}");
            let sheet = table(state.model(), state.model().order()[0])?;
            assert_eq!(sheet.pivots()[0].output.row_count, 5, "{column}");
        }
        let back = doc.undo(doc.undo(fresh.version())?.version())?;
        assert_eq!(back.content_id(), start.content_id());
    }
    Ok(())
}

/// The colors, places and lines are those of Excel 16.0.20625, see
/// bench/office/excel_timeline_styles.ps1.
#[test]
fn timelines_are_drawn_in_the_styles_of_the_workbook() -> Result {
    let bytes = include_bytes!("../../../../tests/fixtures/objects/timeline_styles.xlsx");
    let (session, start) = open(bytes)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let drawing = &table(start.model(), id)?.drawings()[1];
    assert!(!drawing.partial);
    let eoc::model::DrawingAnchor::Cells([from, _]) = drawing.anchor else {
        panic!()
    };
    let full = start.model().timeline_look("Time full").unwrap();
    assert_eq!(full.whole.line, Some(([0, 0x80, 0], 19_050)));
    assert_eq!(full.between.fill, Some([[0xfa, 0xd2, 0x3c]; 2]));
    assert_eq!(
        [full.selection, full.level, full.headings, full.periods].map(|face| face.bold),
        [Some(true), Some(false), Some(true), Some(false)]
    );
    let empty = start.model().timeline_look("Time empty");
    assert_eq!(empty, Some(&Default::default()));

    let mut fonts = Fonts::default();
    let face = include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf");
    fonts.add_embedded(face.as_slice().into()).unwrap();
    let whole = DeviceRect {
        x: 0,
        y: 0,
        width: 2_000,
        height: 1_400,
    };
    // The cells behind a timeline show through where its style has no fill.
    const CELLS: [u8; 3] = [0x11, 0x22, 0x33];
    let mut state = doc.edit(start.version(), |tx| {
        update_look(tx, area(id, 0, 0, 60, 30), |look| {
            look.fill = Some(eoc::model::CellFill::Solid(CELLS));
        })
    })?;
    // The ground, the header, its line, January, February, the gap behind it, and the frame.
    let cells = 0x11_2233;
    for (style, colors) in [
        (
            "Time full",
            [
                0xff_f2cc, 0x00_4080, 0x00_4080, 0xfa_b43c, 0xfa_963c, 0xfa_d23c, 0xff_f2cc,
            ],
        ),
        (
            "Time bare",
            [cells, cells, cells, cells, 0x00_b050, cells, cells],
        ),
        ("Time lines", [cells; 7]),
        (
            "Time whole",
            [
                0xdc_f0ff, 0xdc_f0ff, 0xc8_00c8, 0xdc_f0ff, 0xdc_f0ff, 0xdc_f0ff, 0xc8_00c8,
            ],
        ),
        (
            "Time head",
            [cells, cells, cells, cells, 0xff_c800, 0xff_c800, cells],
        ),
    ] {
        state = doc.edit(state.version(), |tx| {
            timelines::change(tx, id, 1, |timeline| {
                timeline.style = style.into();
                timeline.first = None;
            })
        })?;
        let view = GridView::new(whole.width, whole.height, ZOOM, 1.).unwrap();
        let grid = view.layout(&state, id).unwrap();
        let tile = grid
            .paint(&mut fonts, &super::style(), whole, 1 << 25)
            .unwrap();
        let corner = grid
            .visible()
            .iter()
            .find(|cell| cell.address == at(id, from.row, from.column))
            .unwrap();
        let [dx, dy] = from.offset.map(|v| v as f64 / 9_525. * ZOOM);
        let place = |x: f64, y: f64| {
            let x = f64::from(corner.clip.x) + dx + x * ZOOM * 96. / 72.;
            let y = f64::from(corner.clip.y) + dy + y * ZOOM * 96. / 72.;
            [x, y]
        };
        let pixel = |[x, y]: [f64; 2]| {
            let [x, y] = place(x, y);
            let place = y as usize * tile.stride() + x as usize * 4;
            let [red, green, blue] = [0, 1, 2].map(|i| u32::from(tile.pixels()[place + i]));
            red << 16 | green << 8 | blue
        };
        let found = [
            [150., 122.],
            [100., 4.],
            [100., 18.15],
            [20., 76.],
            [60., 76.],
            [77.05, 76.],
            [150., 0.375],
        ];
        let format = |colors: [u32; 7]| colors.map(|v| format!("{v:06x}"));
        assert_eq!(format(found.map(pixel)), format(colors), "{style}");
        // Bold names of months need more room, which moves the bars under a click.
        let [x, y] = place(190.9, 76.);
        let point = DevicePoint { x, y };
        let Some((1, Spot::Timeline(Some([first, _])))) = grid.object_at(point).unwrap() else {
            panic!("{style}")
        };
        let bold = matches!(style, "Time lines" | "Time whole");
        let month = if bold { 5 } else { 6 };
        assert_eq!(first, day(&state, 2024, month, 1), "{style}");
        let (_, saved) = open(&session.encode(&state, SaveTarget::NewFile)?)?;
        let drawing = &table(saved.model(), saved.model().order()[0])?.drawings()[1];
        let SheetGraphic::Timeline(timeline) = &drawing.graphic else {
            panic!()
        };
        assert_eq!((&*timeline.style, drawing.partial), (style, false));
        assert_eq!(
            saved.model().timeline_look(style),
            state.model().timeline_look(style)
        );
    }
    let unknown = doc.edit(state.version(), |tx| {
        timelines::change(tx, id, 1, |timeline| timeline.style = "Nobody".into())
    });
    assert_eq!(unknown.err(), Some(ModelError::InvalidLocation));
    Ok(())
}

/// The colors are those of the copies that Excel 16.0.20625 makes of its styles, see
/// bench/office/excel_slicer_hover.ps1.
#[test]
fn the_slicer_item_under_the_pointer_is_shown_lit() -> Result {
    let bytes = include_bytes!("../../../../tests/fixtures/objects/slicer_hover.xlsx");
    let (session, start) = open(bytes)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let look = start.model().slicer_look("Whole font").unwrap();
    // Items take the font of the whole slicer, except where they say that they are not bold.
    let fonts = look.items.map(|item| {
        let item = item.within(&look.whole);
        (item.text, item.bold, item.italic)
    });
    let red = Some([200, 0, 0]);
    let lean = (red, Some(true), Some(true));
    assert_eq!(fonts, [lean, lean, (red, Some(false), Some(false)), lean]);
    let yellow = [[0xf8, 0xe1, 0x62], [0xfc, 0xf7, 0xe0]];
    let copy = start.model().slicer_look("Copy SlicerStyleDark2").unwrap();
    assert!(copy.hovered.iter().all(|face| face.fill == Some(yellow)));

    let drawing = &table(start.model(), id)?.drawings()[0];
    let eoc::model::DrawingAnchor::Cells([from, _]) = drawing.anchor else {
        panic!()
    };
    let mut fonts = Fonts::default();
    let face = include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf");
    fonts.add_embedded(face.as_slice().into()).unwrap();
    let whole = DeviceRect {
        x: 0,
        y: 0,
        width: 2_000,
        height: 1_000,
    };
    let mut state = start;
    for style in ["SlicerStyleLight1", "Copy SlicerStyleDark2", "Whole font"] {
        state = doc.edit(state.version(), |tx| {
            eoc::table::slicers::change(tx, id, 0, |slicer| slicer.style = style.into())
        })?;
        let mut view = GridView::new(whole.width, whole.height, ZOOM, 1.).unwrap();
        let grid = view.layout(&state, id).unwrap();
        let corner = grid
            .visible()
            .iter()
            .find(|cell| cell.address == at(id, from.row, from.column))
            .unwrap();
        let [dx, dy] = from.offset.map(|v| v as f64 / 9_525. * ZOOM);
        let clip = corner.clip;
        let place = |x: f64, y: f64| DevicePoint {
            x: f64::from(clip.x) + dx + x * ZOOM * 96. / 72.,
            y: f64::from(clip.y) + dy + y * ZOOM * 96. / 72.,
        };
        // The top and the bottom of the first item, and the middle of the second one.
        let mut colors = |pointer| {
            view.pointer = pointer;
            let grid = view.layout(&state, id).unwrap();
            let tile = grid
                .paint(&mut fonts, &super::style(), whole, 1 << 24)
                .unwrap();
            [(90., 25.5), (90., 40.5), (90., 53.)].map(|(x, y)| {
                let at = place(x, y);
                let place = at.y as usize * tile.stride() + at.x as usize * 4;
                [0, 1, 2].map(|i| tile.pixels()[place + i])
            })
        };
        let plain = colors(None);
        let first = colors(Some(place(90., 33.)));
        let second = colors(Some(place(90., 53.)));
        assert_eq!(first[2], plain[2], "{style}");
        assert_eq!(second[..2], plain[..2], "{style}");
        // Beside the items nothing changes.
        assert_eq!(colors(Some(place(90., 4.))), plain, "{style}");
        if style == "Whole font" {
            // This style has no look for the pointer.
            assert_eq!((first, second), (plain, plain));
            continue;
        }
        let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 16);
        assert!(
            near(first[0], yellow[0]) && near(first[1], yellow[1]),
            "{style} {first:x?}"
        );
        assert!(
            !near(plain[0], yellow[0]) && second[2] != plain[2],
            "{style} {plain:x?}"
        );
    }
    Ok(())
}
