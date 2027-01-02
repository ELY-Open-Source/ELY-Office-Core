//! Slicers over groups of pivot fields. All states, orders and numbers are the answers of Excel
//! 16.0.20625 to bench/office/excel_grouped_slicers.ps1.
use eoc::model::{CellPoint, PivotLayout, SheetGraphic, Slicer, SlicerSource};
use eoc::table::pivot;
use eoc::table::slicers::{Pick, connect, insert_for_pivot, items, pick, remove};
use eoc::table::timelines;

use super::*;

/// North and South are Group1, which is off. Slicers stand on the group and on the regions.
const HAND: &[u8] = include_bytes!("../../../../tests/fixtures/objects/grouped_hand.xlsx");
/// Dates by day, month and year, and a slicer on each of them and on the dates.
const DATES: &[u8] = include_bytes!("../../../../tests/fixtures/objects/grouped_dates.xlsx");
/// Amounts from 0 to 80 in steps of 20 on no axis. 20 to 39 is off.
const NUMBERS: &[u8] = include_bytes!("../../../../tests/fixtures/objects/grouped_numbers.xlsx");
const REGION: u32 = 0;
const DATE: u32 = 2;

fn corners() -> [CellPoint; 2] {
    let at = |row, column| CellPoint {
        row,
        column,
        offset: [0, 0],
    };
    [at(2, 12), at(14, 15)]
}

fn slicers(state: &Snapshot) -> Vec<&Slicer> {
    let id = state.model().order()[0];
    let drawings = table(state.model(), id).unwrap().drawings().iter();
    let found = drawings.filter_map(|drawing| match &drawing.graphic {
        SheetGraphic::Slicer(slicer) => Some(&**slicer),
        _ => None,
    });
    found.collect()
}

fn place(state: &Snapshot, field: &str) -> usize {
    let on = |slicer: &&Slicer| matches!(&slicer.source, SlicerSource::Pivots(source) if source.field == field);
    slicers(state).iter().position(on).unwrap()
}

fn states(state: &Snapshot, field: &str) -> String {
    let all = items(state, slicers(state)[place(state, field)]).unwrap();
    let all = all.iter().map(|item| {
        let flag = |on, letter| if on { letter } else { '-' };
        let (chosen, data) = (flag(item.chosen, 's'), flag(item.has_data, 'd'));
        format!("{}[{chosen}{data}]", item.text)
    });
    all.collect::<Vec<_>>().join(" ")
}

fn layout(state: &Snapshot) -> PivotLayout {
    let sheet = table(state.model(), state.model().order()[0]).unwrap();
    sheet.pivots()[0].layout.clone()
}

/// The report below its heading.
fn lines(state: &Snapshot) -> String {
    let sheet = table(state.model(), state.model().order()[0]).unwrap();
    let area = sheet.pivots()[0].output;
    let rows = area.first_row..area.first_row + area.row_count;
    let column = area.first_column;
    let value = |row, column| sheet.value(row, column);
    let rows = rows.filter_map(|row| match (value(row, column), value(row, column + 1)) {
        (CellValue::Text(label), CellValue::Number(total)) => Some(format!("{label} {total}")),
        _ => None,
    });
    rows.collect::<Vec<_>>().join("|")
}

/// The stored items of every slicer cache, by its name.
fn stored(bytes: &[u8]) -> BTreeMap<String, Vec<[bool; 2]>> {
    let caches = parts(bytes).into_iter();
    let caches = caches.filter(|(name, _)| name.starts_with("xl/slicerCaches/slicerCache"));
    let caches = caches.map(|(_, data)| {
        let text = String::from_utf8(data).unwrap();
        let name = text.split(" name=\"").nth(1).unwrap();
        let name = name.split('"').next().unwrap().to_owned();
        let mut all = Vec::new();
        for item in text.split("<i ").skip(1) {
            let item = item.split('>').next().unwrap();
            all.push([item.contains(r#" s="1""#), item.contains(r#"nd="1""#)]);
        }
        (name, all)
    });
    caches.collect()
}

/// The places of the stored items of one cache.
fn order(bytes: &[u8], cache: &str) -> Vec<u32> {
    let caches = parts(bytes).into_values();
    let texts = caches.filter_map(|data| String::from_utf8(data).ok());
    let own = format!(" name=\"{cache}\"");
    let mut texts =
        texts.filter(|text| text.contains("<slicerCacheDefinition") && text.contains(&own));
    let text = texts.next().unwrap();
    let all = text.split(" x=\"").skip(1);
    all.map(|item| item.split('"').next().unwrap().parse().unwrap())
        .collect()
}

#[test]
fn slicers_on_groups_show_their_items_as_excel_does() -> Result {
    let (_, hand) = open(HAND)?;
    assert_eq!(states(&hand, "Region2"), "Group1[-d] West[sd] East[--]");
    assert_eq!(
        states(&hand, "Region"),
        "West[sd] East[--] North[s-] South[s-]"
    );
    let (_, numbers) = open(NUMBERS)?;
    assert_eq!(
        states(&numbers, "Amount"),
        "0-19[sd] 20-39[-d] 40-59[sd] 60-80[sd] <0[s-] >80[s-]"
    );
    let (_, dates) = open(DATES)?;
    assert_eq!(
        states(&dates, "Months (Date)"),
        "Jan[sd] Feb[sd] Mar[sd] Apr[sd] May[sd] Jun[sd] Jul[sd] Aug[sd] Sep[s-] Oct[s-] \
         Nov[s-] Dec[s-] <1/1/2024[s-] >8/2/2024[s-]"
    );
    assert_eq!(
        states(&dates, "Years (Date)"),
        "2024[sd] <1/1/2024[s-] >8/2/2024[s-]"
    );
    let days = states(&dates, "Days (Date)");
    assert!(
        days.starts_with(
            "1-Apr[sd] 1-Aug[sd] 1-Feb[sd] 1-Jan[sd] 1-Jul[sd] 1-Jun[sd] 1-Mar[sd] 1-May[sd] \
             <1/1/2024[s-] >8/2/2024[s-] 10-Apr[s-] 10-Aug[s-]"
        ),
        "{days}"
    );
    Ok(())
}

#[test]
fn new_slicers_on_groups_are_stored_like_those_of_excel() -> Result {
    for file in [HAND, DATES, NUMBERS] {
        let (session, start) = open(file)?;
        let doc = session.document(start.version().document)?;
        let id = start.model().order()[0];
        let fields: Vec<_> = slicers(&start)
            .iter()
            .map(|slicer| match &slicer.source {
                SlicerSource::Pivots(source) => (source.field.clone(), slicer.cache.clone()),
                other => panic!("{other:?}"),
            })
            .collect();
        let mut state = start.clone();
        for _ in &fields {
            state = remove(doc, &state, id, 0)?;
        }
        assert!(slicers(&state).is_empty());
        let anchor = layout(&start).anchor;
        for (field, cache) in &fields {
            state = insert_for_pivot(doc, &state, (id, corners()), anchor, field)?;
            assert_eq!(&slicers(&state).last().unwrap().cache, cache);
            assert_eq!(&slicers(&state).last().unwrap().caption, field);
        }
        // A field on no axis has lost its choice with its slicer.
        if fields[0].0 == "Amount" {
            state = pick(doc, &state, id, 0, Pick::Toggle(1))?;
        }
        assert_eq!(lines(&state), lines(&start));
        for (field, _) in &fields {
            assert_eq!(states(&state, field), states(&start, field));
        }
        let bytes = session.encode(&state, SaveTarget::NewFile)?;
        assert_eq!(stored(&bytes), stored(file));
        for (_, cache) in &fields {
            assert_eq!(order(&bytes, cache), order(file, cache), "{cache}");
        }
        let (_, saved) = open(&bytes)?;
        assert_eq!(lines(&saved), lines(&start));
        for (field, _) in &fields {
            assert_eq!(states(&saved, field), states(&start, field));
        }
    }
    Ok(())
}

#[test]
fn a_click_on_a_group_takes_its_records_out() -> Result {
    let (session, start) = open(HAND)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    assert_eq!(lines(&start), "West 80|West 80|Ink 80|Grand Total 80");
    let all = "Group1 180|North 110|Cap 70|Ink 30|Pen 10|South 70|Ink 50|Pen 20|West 80|West 80|Ink 80\
               |Grand Total 260";
    let group = place(&start, "Region2");
    // East is off among the regions too.
    let shown = pick(doc, &start, id, group, Pick::Clear)?;
    assert_eq!(lines(&shown), all);
    assert_eq!(states(&shown, "Region2"), "Group1[sd] West[sd] East[s-]");
    let only = pick(doc, &shown, id, group, Pick::Only(0))?;
    assert_eq!(states(&only, "Region2"), "Group1[sd] West[-d] East[--]");
    let bytes = session.encode(&only, SaveTarget::NewFile)?;
    let (_, saved) = open(&bytes)?;
    assert_eq!(lines(&saved), lines(&only));
    assert_eq!(states(&saved, "Region2"), states(&only, "Region2"));

    let (session, start) = open(DATES)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let march = pick(
        doc,
        &start,
        id,
        place(&start, "Months (Date)"),
        Pick::Toggle(2),
    )?;
    assert!(
        lines(&march).ends_with("Grand Total 180"),
        "{}",
        lines(&march)
    );
    assert!(!lines(&march).contains("Mar"));
    let (_, saved) = open(&session.encode(&march, SaveTarget::NewFile)?)?;
    assert_eq!(lines(&saved), lines(&march));
    Ok(())
}

#[test]
fn a_group_off_the_report_keeps_its_slicer_and_a_dissolved_one_loses_it() -> Result {
    let (session, start) = open(HAND)?;
    let doc = session.document(start.version().document)?;
    let mut off = layout(&start);
    off.rows.retain(|field| field.name().is_none());
    let off = pivot::update(doc, &start, off).unwrap();
    assert_eq!(lines(&off), "West 80|Ink 80|Grand Total 80");
    assert_eq!(states(&off, "Region2"), "Group1[-d] West[sd] East[--]");
    let (_, saved) = open(&session.encode(&off, SaveTarget::NewFile)?)?;
    assert_eq!(lines(&saved), lines(&off));
    assert_eq!(states(&saved, "Region2"), states(&off, "Region2"));

    let (session, start) = open(HAND)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let shown = pick(doc, &start, id, place(&start, "Region2"), Pick::Clear)?;
    let anchor = layout(&shown).anchor;
    let apart = pivot::group(doc, &shown, anchor, REGION, Vec::new()).unwrap();
    assert_eq!(
        lines(&apart),
        "North 110|Cap 70|Ink 30|Pen 10|South 70|Ink 50|Pen 20|West 80|Ink 80|Grand Total 260"
    );
    let left: Vec<_> = slicers(&apart).iter().map(|s| &*s.caption).collect();
    assert_eq!(left, ["Region"]);
    let bytes = session.encode(&apart, SaveTarget::NewFile)?;
    assert_eq!(stored(&bytes).keys().collect::<Vec<_>>(), ["Slicer_Region"]);
    let (_, saved) = open(&bytes)?;
    assert_eq!(states(&saved, "Region"), states(&apart, "Region"));
    Ok(())
}

#[test]
fn a_selection_counts_on_an_axis_or_under_an_object_only() -> Result {
    // All three files remember the days from January to June and a hidden East. Only a group of the
    // dates on an axis brings the days back.
    for (file, total) in [(HAND, 80), (DATES, 210), (NUMBERS, 310)] {
        let (session, start) = open(file)?;
        let doc = session.document(start.version().document)?;
        let again = pivot::refresh(doc, &start, layout(&start).anchor).unwrap();
        assert_eq!(lines(&again), lines(&start));
        let total = format!("Grand Total {total}");
        assert!(lines(&again).ends_with(&total), "{}", lines(&again));
    }
    Ok(())
}

#[test]
fn one_slicer_on_a_group_controls_two_reports() -> Result {
    let (session, start) = open(HAND)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let group = place(&start, "Region2");
    let second = start.model().order()[1];
    let mut two = layout(&start);
    two.name = "Second".into();
    two.anchor = at(second, 2, 6);
    two.rows.retain(|field| field.field != REGION);
    two.filters.clear();
    let both = pivot::create(doc, &start, two).unwrap();
    let lines = |state: &Snapshot| {
        let sheet = table(state.model(), second).unwrap();
        let area = sheet.pivots()[0].output;
        let rows = area.first_row..area.first_row + area.row_count;
        let totals = rows.filter_map(|row| match sheet.value(row, area.first_column + 1) {
            CellValue::Number(total) => Some(total),
            _ => None,
        });
        totals.collect::<Vec<_>>()
    };
    assert_eq!(lines(&both), [110., 160., 90., 360.]);
    let anchors = [layout(&both).anchor, at(second, 2, 6)];
    let linked = connect(doc, &both, (id, group), &anchors)?;
    assert_eq!(lines(&linked), [80., 80.]);
    assert_eq!(states(&linked, "Region2"), "East[-d] Group1[-d] West[sd]");
    let (_, saved) = open(&session.encode(&linked, SaveTarget::NewFile)?)?;
    assert_eq!(states(&saved, "Region2"), states(&linked, "Region2"));
    Ok(())
}

#[test]
fn a_timeline_takes_the_dates_and_no_group_of_them() -> Result {
    let (session, start) = open(DATES)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let anchor = layout(&start).anchor;
    let wrong = timelines::insert(doc, &start, (id, corners()), anchor, "Months (Date)");
    assert_eq!(wrong.err(), Some(ModelError::InvalidLocation));
    let dated = timelines::insert(doc, &start, (id, corners()), anchor, "Date")?;
    let system = dated.model().calculation_settings().date_system;
    let day = |month, day| system.serial(2024, month, day).unwrap() as i32;
    let last = table(dated.model(), id).unwrap().drawings().len() - 1;
    let spring = Some([day(3, 1), day(5, 31)]);
    let spring = timelines::choose(doc, &dated, id, last, spring)?;
    assert!(
        lines(&spring).ends_with("Grand Total 120"),
        "{}",
        lines(&spring)
    );
    assert!(
        layout(&spring)
            .dates
            .iter()
            .all(|dates| dates.field == DATE)
    );
    Ok(())
}
