//! One slicer or timeline over several pivot tables. All numbers and states are the answers of Excel
//! 16.0.20625 to bench/office/excel_connections.ps1.
use eoc::model::{
    CalculatedValue, CellPoint, PivotField, PivotGroup, PivotItem, PivotLayout, PivotTexts,
    SheetGraphic, SlicerSource,
};
use eoc::table::pivot;
use eoc::table::slicers::{Pick, connect, connections, insert_for_pivot, items, pick, remove};
use eoc::table::timelines;

use super::*;

const REPORT: &[u8] = include_bytes!("../../../../tests/fixtures/objects/pivot_slicer.xlsx");
/// The regions after Excel has opened the file, and both reports before and after a connection.
const START: &str = "East[-d] North[sd] South[sd] West[sd]";
const TOTALS: &str = "Ink 80|Pen 30|Grand Total 110";
const ALL: &str = "Cap 110|Ink 160|Pen 90|Grand Total 360";
const LINKED: &str = "Cap 70|Ink 160|Pen 30|Grand Total 260";

/// The column of the third report.
const THREE: u32 = 20;

struct Book {
    session: Session<'static>,
    start: Snapshot,
    /// The worksheets with the reports `Totals` and `Two`, and the anchors of both. `Two` stands beside
    /// the records.
    sheets: [ObjectId; 2],
    anchors: [CellAddress; 2],
}

/// The workbook with a second report on the same records and a third one on fewer records.
fn book(change: impl FnOnce(&mut PivotLayout)) -> Result<Book> {
    let (session, start) = open(REPORT)?;
    let doc = session.document(start.version().document)?;
    let first = start.model().order()[0];
    let old = table(start.model(), first)?.pivots()[0].layout.clone();
    let second = start.model().order()[1];
    let layout = |column, name: &str| {
        let mut layout = old.clone();
        layout.name = name.into();
        layout.anchor = at(second, 2, column);
        layout.filters.clear();
        layout.dates.clear();
        layout
    };
    let mut two = layout(6, "Two");
    change(&mut two);
    let mut three = layout(THREE, "Three");
    three.source.row_count -= 1;
    let anchors = [old.anchor, two.anchor];
    let start = pivot::create(doc, &start, two).unwrap();
    let start = pivot::create(doc, &start, three).unwrap();
    Ok(Book {
        session,
        start,
        sheets: [first, second],
        anchors,
    })
}

/// A report below its heading.
fn lines(state: &Snapshot, sheet: usize) -> String {
    let sheet = table(state.model(), state.model().order()[sheet]).unwrap();
    let area = sheet.pivots()[0].output;
    let rows = area.first_row..area.first_row + area.row_count;
    let column = area.first_column;
    let rows =
        rows.filter_map(
            |row| match (sheet.value(row, column), sheet.value(row, column + 1)) {
                (CellValue::Text(label), CellValue::Number(total)) => {
                    Some(format!("{label} {total}"))
                }
                _ => None,
            },
        );
    rows.collect::<Vec<_>>().join("|")
}

fn both(state: &Snapshot) -> [String; 2] {
    [lines(state, 0), lines(state, 1)]
}

fn states(state: &Snapshot, name: &str) -> String {
    let model = state.model();
    let sheets = model.order().iter().map(|id| table(model, *id).unwrap());
    let mut drawings = sheets.flat_map(|sheet| sheet.drawings());
    let slicer = drawings.find_map(|drawing| match &drawing.graphic {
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
}

fn linked(state: &Snapshot, index: usize) -> Vec<String> {
    let all = connections(state.model(), state.model().order()[0], index).unwrap();
    let all = all.into_iter().filter(|link| link.connected);
    all.map(|link| link.name).collect()
}

fn corners(row: u32) -> [CellPoint; 2] {
    let at = |row, column| CellPoint {
        row,
        column,
        offset: [0, 0],
    };
    [at(row, 8), at(row + 12, 11)]
}

/// Saves a state and compares what a new session reads.
fn kept(book: &Book, state: &Snapshot, step: &str) -> Result<Vec<u8>> {
    let bytes = book.session.encode(state, SaveTarget::NewFile)?;
    let (_, saved) = open(&bytes)?;
    assert_eq!(both(&saved), both(state), "{step}");
    assert_eq!(states(&saved, "Region"), states(state, "Region"), "{step}");
    for index in 0..2 {
        assert_eq!(linked(&saved, index), linked(state, index), "{step}");
    }
    Ok(bytes)
}

#[test]
fn a_connected_pivot_table_takes_the_choice_over_and_a_released_one_loses_it() -> Result {
    let book = book(|_| {})?;
    let doc = book.session.document(book.start.version().document)?;
    let (start, [id, _], [one, two]) = (&book.start, book.sheets, book.anchors);
    assert_eq!(both(start), [TOTALS, ALL]);
    let offered = connections(start.model(), id, 0)?;
    let offered: Vec<_> = offered.iter().map(|l| (&*l.name, l.connected)).collect();
    assert_eq!(offered, [("Totals", true), ("Two", false)]);

    let links =
        |state: &Snapshot, index, pivots: &[CellAddress]| connect(doc, state, (id, index), pivots);
    let region = links(start, 0, &[one, two])?;
    assert_eq!(both(&region), [TOTALS, LINKED]);
    assert_eq!(states(&region, "Region"), START);
    assert_eq!(linked(&region, 0), ["Totals", "Two"]);
    let bytes = kept(&book, &region, "plain")?;
    let cache = part(&bytes, "xl/slicerCaches/slicerCache1.xml");
    assert_eq!(cache.matches("<pivotTable ").count(), 2, "{cache}");
    assert!(cache.contains("xr10:uid"), "{cache}");

    let time = links(&region, 1, &[one, two])?;
    assert_eq!(both(&time), [TOTALS, TOTALS]);
    let bytes = kept(&book, &time, "both")?;
    let cache = part(&bytes, "xl/timelineCaches/timelineCache1.xml");
    assert_eq!(cache.matches("<pivotTable ").count(), 2, "{cache}");
    // A click changes both reports in one step.
    let clicked = pick(doc, &time, id, 0, Pick::Toggle(2))?;
    let less = "Ink 30|Pen 10|Grand Total 40";
    assert_eq!(both(&clicked), [less, less]);
    kept(&book, &clicked, "clicked")?;
    assert_eq!(doc.undo(clicked.version())?.content_id(), time.content_id());
    assert_eq!(
        doc.undo(doc.snapshot()?.version())?.content_id(),
        region.content_id()
    );

    let now = doc.snapshot()?;
    let released = links(&now, 0, &[one])?;
    assert_eq!(both(&released), [TOTALS, ALL]);
    assert_eq!(
        states(&released, "Region"),
        "East[-d] North[sd] South[sd] West[s-]"
    );
    kept(&book, &released, "released")?;
    let now = doc.undo(released.version())?;
    let moved = links(&now, 0, &[two])?;
    assert_eq!(
        both(&moved),
        ["Cap 40|Ink 80|Pen 90|Grand Total 210", LINKED]
    );
    assert_eq!(states(&moved, "Region"), START);
    kept(&book, &moved, "first released")?;
    let now = doc.undo(moved.version())?;
    let gone = remove(doc, &now, id, 0)?;
    assert_eq!(both(&gone), ["Cap 40|Ink 80|Pen 90|Grand Total 210", ALL]);
    let now = doc.undo(gone.version())?;

    // A slicer without any pivot table cannot be made, and the same list again is no step.
    assert_eq!(links(&now, 0, &[]).err(), Some(ModelError::InvalidLocation));
    assert_eq!(links(&now, 0, &[two, one])?.version(), now.version());
    // The third report has other records.
    let three = at(book.sheets[1], 2, THREE);
    let other = links(&now, 0, &[one, two, three]);
    assert_eq!(other.err(), Some(ModelError::InvalidLocation));
    assert_eq!(doc.snapshot()?.content_id(), now.content_id());

    // A new slicer for the second report joins the one that controls it.
    let place = (book.sheets[1], corners(2));
    let joined = insert_for_pivot(doc, &now, place, two, "Region")?;
    let sheet = table(joined.model(), book.sheets[1])?;
    let SheetGraphic::Slicer(slicer) = &sheet.drawings()[0].graphic else {
        panic!()
    };
    assert_eq!(slicer.cache, "Slicer_Region");
    assert!(matches!(&slicer.source, SlicerSource::Pivots(source) if source.pivots.len() == 2));
    kept(&book, &joined, "second slicer")?;
    Ok(())
}

#[test]
fn a_connection_replaces_the_own_filter_and_works_for_a_field_on_the_rows() -> Result {
    let text = |text: &str| PivotItem::try_from(CalculatedValue::Text(text.into())).unwrap();
    let filtered = book(|layout| {
        let mut field = PivotField::new(0);
        field.include = Some(vec![text("East")]);
        layout.pages.push(field);
    })?;
    let doc = filtered
        .session
        .document(filtered.start.version().document)?;
    let linked = connect(
        doc,
        &filtered.start,
        (filtered.sheets[0], 0),
        &filtered.anchors,
    )?;
    assert_eq!(both(&linked), [TOTALS, LINKED]);
    kept(&filtered, &linked, "own filter")?;

    let nested = book(|layout| layout.rows.push(PivotField::new(0)))?;
    let doc = nested.session.document(nested.start.version().document)?;
    let id = nested.sheets[0];
    let linked = connect(doc, &nested.start, (id, 0), &nested.anchors)?;
    let rows = "Cap 70|North 70|Ink 160|North 30|South 50|West 80|Pen 30|North 10|South 20|Grand Total 260";
    assert_eq!(both(&linked), [TOTALS, rows]);
    kept(&nested, &linked, "field on rows")?;
    // The choice stays with a field that the report shows.
    let released = connect(doc, &linked, (id, 0), &nested.anchors[..1])?;
    assert_eq!(both(&released), [TOTALS, rows]);
    kept(&nested, &released, "field on rows, released")?;

    // Hiding an item in one report hides it in all connected ones.
    let now = doc.undo(released.version())?;
    let mut layout = table(now.model(), nested.sheets[1])?.pivots()[0]
        .layout
        .clone();
    layout.rows[1].include = Some(vec![text("North"), text("West")]);
    let hidden = pivot::update(doc, &now, layout).unwrap();
    let rows = "Cap 70|North 70|Ink 110|North 30|West 80|Pen 10|North 10|Grand Total 190";
    assert_eq!(both(&hidden), ["Ink 30|Pen 10|Grand Total 40", rows]);
    assert_eq!(
        states(&hidden, "Region"),
        "East[-d] North[sd] South[-d] West[sd]"
    );
    kept(&nested, &hidden, "labels")?;
    assert_eq!(doc.undo(hidden.version())?.content_id(), now.content_id());
    Ok(())
}

#[test]
fn a_renamed_report_stays_connected_and_keeps_its_source_while_others_are() -> Result {
    let book = book(|_| {})?;
    let doc = book.session.document(book.start.version().document)?;
    let ([id, second], [one, two]) = (book.sheets, book.anchors);
    let linked_both = connect(doc, &book.start, (id, 0), &[one, two])?;
    let layout = |state: &Snapshot, sheet| {
        let sheet = table(state.model(), sheet).unwrap();
        sheet.pivots()[0].layout.clone()
    };
    let mut other = layout(&linked_both, second);
    other.name = "Other".into();
    let renamed = pivot::update(doc, &linked_both, other).unwrap();
    assert_eq!(linked(&renamed, 0), ["Totals", "Other"]);
    kept(&book, &renamed, "renamed")?;
    let clicked = pick(doc, &renamed, id, 0, Pick::Clear)?;
    assert_eq!(
        both(&clicked),
        ["Cap 40|Ink 80|Pen 90|Grand Total 210", ALL]
    );
    let now = doc.undo(clicked.version())?;

    // Excel wants the other connections released first.
    let shorter = |state: &Snapshot, sheet| {
        let mut layout = layout(state, sheet);
        layout.source.row_count -= 2;
        layout
    };
    assert!(pivot::update(doc, &now, shorter(&now, second)).is_err());
    assert_eq!(doc.snapshot()?.content_id(), now.content_id());
    let single = connect(doc, &now, (id, 0), &[one])?;
    let single = connect(doc, &single, (id, 1), &[one])?;
    let changed = pivot::update(doc, &single, shorter(&single, second)).unwrap();
    assert_eq!(lines(&changed, 1), "Cap 40|Ink 80|Pen 90|Grand Total 210");
    // A slicer of this report alone goes on with the regions that are left.
    let changed = pivot::update(doc, &changed, shorter(&changed, id)).unwrap();
    assert_eq!(states(&changed, "Region"), "East[-d] North[sd] South[sd]");
    assert_eq!(lines(&changed, 0), TOTALS);
    Ok(())
}

/// The answers of Excel 16.0.20625 to bench/office/excel_alone_captions.ps1.
#[test]
fn the_first_connected_report_that_renames_an_item_decides() -> Result {
    let text = |text: &str| PivotItem::try_from(CalculatedValue::Text(text.into())).unwrap();
    let named = |pairs: &[(&str, &str)]| -> Vec<_> {
        let pairs = pairs.iter();
        pairs
            .map(|(item, name)| (text(item), (*name).to_owned()))
            .collect()
    };
    let book = book(|layout| {
        let mut region = PivotField::new(0);
        region.captions = named(&[("North", "Alpha"), ("South", "Beta")]);
        layout.rows.insert(0, region);
    })?;
    let doc = book.session.document(book.start.version().document)?;
    let ([id, _], anchors) = (book.sheets, book.anchors);
    let all_time = timelines::choose(doc, &book.start, id, 1, None)?;
    let all = pick(doc, &all_time, id, 0, Pick::Clear)?;
    let mut first = table(all.model(), id)?.pivots()[0].layout.clone();
    first.filters[0].captions = named(&[("North", "Zone")]);
    let all = pivot::update(doc, &all, first).unwrap();
    assert_eq!(
        states(&all, "Region"),
        "East[sd] South[sd] West[sd] Zone[sd]"
    );
    let both = connect(doc, &all, (id, 0), &anchors)?;
    assert_eq!(
        states(&both, "Region"),
        "Beta[sd] East[sd] West[sd] Zone[sd]"
    );
    let (_, saved) = open(&book.session.encode(&both, SaveTarget::NewFile)?)?;
    assert_eq!(states(&saved, "Region"), states(&both, "Region"));
    Ok(())
}

/// The answers of Excel 16.0.20625 to bench/office/excel_alone_captions.ps1.
#[test]
fn a_slicer_keeps_the_places_of_its_items_until_a_refresh_when_one_report_goes() -> Result {
    let text = |text: &str| PivotItem::try_from(CalculatedValue::Text(text.into())).unwrap();
    let book = book(|layout| {
        let mut region = PivotField::new(0);
        region.captions = vec![(text("South"), "Beta".into())];
        layout.rows.insert(0, region);
    })?;
    let doc = book.session.document(book.start.version().document)?;
    let ([id, second], [one, two]) = (book.sheets, book.anchors);
    let all_time = timelines::choose(doc, &book.start, id, 1, None)?;
    let all = pick(doc, &all_time, id, 0, Pick::Clear)?;
    let mut first = table(all.model(), id)?.pivots()[0].layout.clone();
    first.filters[0].captions = vec![(text("North"), "Zone".into())];
    let all = pivot::update(doc, &all, first).unwrap();
    let own = insert_for_pivot(doc, &all, (second, corners(30)), one, "Region")?;
    let both = connect(doc, &own, (second, 0), &[one, two])?;
    assert_eq!(
        states(&both, "Region 1"),
        "Beta[sd] East[sd] West[sd] Zone[sd]"
    );
    let gone = eoc::table::workbook::removal(&both, id)?.confirm(doc)?;
    let kept = "Beta[sd] East[sd] West[sd] North[sd]";
    assert_eq!(states(&gone, "Region 1"), kept);
    let (again, saved) = open(&book.session.encode(&gone, SaveTarget::NewFile)?)?;
    assert_eq!(states(&saved, "Region 1"), kept);
    let sorted = "Beta[sd] East[sd] North[sd] West[sd]";
    let fresh = pivot::refresh(doc, &gone, two).unwrap();
    assert_eq!(states(&fresh, "Region 1"), sorted);
    let doc = again.document(saved.version().document)?;
    let anchor = at(saved.model().order()[0], two.row, two.column);
    let fresh = pivot::refresh(doc, &saved, anchor).unwrap();
    assert_eq!(states(&fresh, "Region 1"), sorted);
    // A second refresh has nothing to do.
    let same = pivot::refresh(doc, &fresh, anchor).unwrap();
    assert_eq!(same.version(), fresh.version());
    Ok(())
}

#[test]
fn a_hidden_group_of_one_report_is_no_choice_for_the_others() -> Result {
    let text = |text: &str| PivotItem::try_from(CalculatedValue::Text(text.into())).unwrap();
    let book = book(|_| {})?;
    let doc = book.session.document(book.start.version().document)?;
    let ([id, second], anchors) = (book.sheets, book.anchors);
    let linked = connect(doc, &book.start, (id, 0), &anchors)?;
    let linked = pick(doc, &linked, id, 0, Pick::Clear)?;
    let layout = |state: &Snapshot| {
        let sheet = table(state.model(), second).unwrap();
        sheet.pivots()[0].layout.clone()
    };
    let mut grouped = layout(&linked);
    let mut field = PivotField::new(0);
    let members = vec![text("North"), text("South")];
    field.group = Some(PivotGroup::Items(vec![("Group1".into(), members)]));
    field.texts = Some(PivotTexts {
        name: Some("Region2".into()),
        ..PivotTexts::default()
    });
    grouped.rows.push(field);
    let grouped = pivot::update(doc, &linked, grouped).unwrap();
    let first = lines(&grouped, 0);
    let mut hidden = layout(&grouped);
    // The labels of the items that are in no group read like their values.
    hidden.rows[1].include = Some(vec![text("East"), text("West")]);
    let hidden = pivot::update(doc, &grouped, hidden).unwrap();
    assert_ne!(lines(&hidden, 1), lines(&grouped, 1));
    assert_eq!(lines(&hidden, 0), first);
    Ok(())
}

#[test]
fn other_slicers_look_again_when_a_connection_changes() -> Result {
    let book = book(|_| {})?;
    let doc = book.session.document(book.start.version().document)?;
    let ([id, second], [one, two]) = (book.sheets, book.anchors);
    let all = "Cap[sd] Ink[sd] Pen[sd]";
    let product = insert_for_pivot(doc, &book.start, (second, corners(2)), two, "Product")?;
    let time = connect(doc, &product, (id, 1), &[one, two])?;
    assert_eq!(
        both(&time),
        [TOTALS, "Cap 40|Ink 80|Pen 90|Grand Total 210"]
    );
    assert_eq!(states(&time, "Product"), all);
    let region = connect(doc, &time, (id, 0), &[one, two])?;
    assert_eq!(states(&region, "Product"), "Ink[sd] Pen[sd] Cap[s-]");
    let less = "East[-d] North[sd] South[sd] West[s-]";
    assert_eq!(states(&region, "Region"), less);
    kept(&book, &region, "product")?;
    let released = connect(doc, &region, (id, 0), &[one])?;
    assert_eq!(states(&released, "Product"), all);
    assert_eq!(states(&released, "Region"), less);
    let back = doc.undo(released.version())?;
    let released = connect(doc, &back, (id, 1), &[one])?;
    assert_eq!(both(&released), [TOTALS, LINKED]);
    assert_eq!(states(&released, "Product"), all);
    assert_eq!(states(&released, "Region"), START);
    let gone = timelines::remove(doc, &released, id, 1)?;
    assert_eq!(both(&gone), [LINKED, LINKED]);
    Ok(())
}
