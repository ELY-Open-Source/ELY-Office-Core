use std::collections::BTreeSet;

use eoc::doc::{Difference, DifferenceSite, compare as compare_text};
use eoc::model::{
    CellAddress, CellRange, Drawing, Object, ObjectId, Shape, SlideId, Snapshot, Table,
};
use eoc::{DocumentApp, EditTarget};
use serde_json::{Value, json};

use crate::args::Args;
use crate::cancel::Cancel;
use crate::error::{Code, Failure, Result};
use crate::input::{Opened, Source, credential};
use crate::inspect::format;
use crate::places::{Places, bytes, cell_name};

const LIMIT: usize = 1000;

/// Counts every difference and keeps the first ones for the report.
struct Found {
    total: usize,
    limit: usize,
    items: Vec<Value>,
}

impl Found {
    fn add(&mut self, kind: &str, before: Value, after: Value) {
        self.total += 1;
        if self.items.len() < self.limit {
            self.items
                .push(json!({ "kind": kind, "before": before, "after": after }));
        }
    }
}

fn site(places: &Places<'_>, site: Option<&DifferenceSite>) -> Value {
    let Some(site) = site else {
        return Value::Null;
    };
    let mut value = match site.target {
        EditTarget::Object(id) => places.object(id),
        EditTarget::Cell(at) => places.cell(at),
    };
    if let Some(range) = &site.bytes {
        value["bytes"] = bytes(range);
    }
    if !site.nested.is_empty() {
        value["nested"] = json!(site.nested);
    }
    value
}

fn text(before: &Snapshot, after: &Snapshot, found: &mut Found) -> Result<()> {
    let (left, right) = (Places::new(before), Places::new(after));
    for Difference {
        kind,
        before,
        after,
    } in compare_text(before, after)?
    {
        found.add(
            &format!("{kind:?}"),
            site(&left, before.as_ref()),
            site(&right, after.as_ref()),
        );
    }
    Ok(())
}

fn sheets(snapshot: &Snapshot) -> Vec<(ObjectId, &str)> {
    let model = snapshot.model();
    let ids = model.order().iter();
    ids.filter_map(|&id| Some((id, model.sheet(id)?.name.as_str())))
        .collect()
}

fn cells(
    (before, old_id): (&Snapshot, ObjectId),
    (after, new_id): (&Snapshot, ObjectId),
    sheet: &str,
    found: &mut Found,
    cancel: &Cancel,
) -> Result<()> {
    let old = eoc::table::workbook::table(before.model(), old_id)?;
    let new = eoc::table::workbook::table(after.model(), new_id)?;
    let keys = |table: &Table| -> BTreeSet<(u32, u32)> {
        table
            .cells()
            .map(|(key, _)| key)
            .chain(table.formatted_cells())
            .collect()
    };
    let all: BTreeSet<_> = keys(old).union(&keys(new)).copied().collect();
    for (index, (row, column)) in all.into_iter().enumerate() {
        if index.is_multiple_of(4096) {
            cancel.check()?;
        }
        let at = json!({ "sheet": sheet, "cell": cell_name(row, column) });
        let span = |table: &Table| {
            table
                .cell(row, column)
                .map_or((1, 1), |cell| (cell.row_span, cell.column_span))
        };
        let cache = |snapshot: &Snapshot, table| {
            let cell = CellAddress { table, row, column };
            snapshot.model().formula_cache(cell).cloned()
        };
        if old.value(row, column) != new.value(row, column) {
            found.add("Value", at.clone(), at);
        } else if old.number_format(row, column) != new.number_format(row, column) {
            found.add("NumberFormat", at.clone(), at);
        } else if span(old) != span(new) {
            found.add("Merge", at.clone(), at);
        } else if cache(before, old_id) != cache(after, new_id) {
            found.add("CachedResult", at.clone(), at);
        }
    }
    Ok(())
}

fn workbook(before: &Snapshot, after: &Snapshot, found: &mut Found, cancel: &Cancel) -> Result<()> {
    let (left, right) = (sheets(before), sheets(after));
    let place = |index: usize, name: &str| json!({ "sheet": name, "position": index + 1 });
    for (index, (old, name)) in left.iter().enumerate() {
        let Some(position) = right.iter().position(|(_, other)| other == name) else {
            found.add("Deletion", place(index, name), Value::Null);
            continue;
        };
        let new = right[position].0;
        let shared = |list: &[(ObjectId, &str)], other: &[(ObjectId, &str)], end: usize| {
            let known = |name: &str| other.iter().any(|(_, n)| *n == name);
            list[..end].iter().filter(|(_, name)| known(name)).count()
        };
        let moved = shared(&left, &right, index) != shared(&right, &left, position);
        let hidden = |snapshot: &Snapshot, id| snapshot.model().sheet(id).map(|s| s.visibility);
        if moved || hidden(before, *old) != hidden(after, new) {
            found.add("Structure", place(index, name), place(position, name));
        }
        cells((before, *old), (after, new), name, found, cancel)?;
    }
    for (index, (_, name)) in right.iter().enumerate() {
        if !left.iter().any(|(_, other)| other == name) {
            found.add("Insertion", Value::Null, place(index, name));
        }
    }
    let names = |snapshot: &Snapshot, list: &[(ObjectId, &str)]| -> BTreeSet<_> {
        let title = |id| {
            list.iter()
                .find(|(key, _)| *key == id)
                .map(|(_, n)| (*n).to_owned())
        };
        let names = snapshot.model().defined_names();
        names
            .map(|n| (n.sheet.and_then(title), n.name.clone(), n.formula.clone()))
            .collect()
    };
    let (old, new) = (names(before, &left), names(after, &right));
    let named = |(sheet, name, _): &(Option<String>, String, String)| json!({ "sheet": sheet, "name": name });
    for gone in old.difference(&new) {
        found.add("Name", named(gone), Value::Null);
    }
    for added in new.difference(&old) {
        found.add("Name", Value::Null, named(added));
    }
    Ok(())
}

/// Object content without identifiers, which never match between two files.
fn same_object(a: &Object, b: &Object) -> bool {
    match (a, b) {
        (Object::Drawing(a), Object::Drawing(b)) => {
            let shape = match (&a.shape, &b.shape) {
                (Shape::Group(a), Shape::Group(b)) => a.len() == b.len(),
                (Shape::Connector { .. }, Shape::Connector { .. }) => true,
                (Shape::StoryBox(a), Shape::StoryBox(b)) => a.same_form(b),
                (a, b) => a == b,
            };
            let frame = |d: &Drawing| (d.left_emu, d.top_emu, d.width_emu, d.height_emu);
            shape && frame(a) == frame(b)
        }
        (Object::Chart(a), Object::Chart(b)) => {
            let labels = |chart: &eoc::model::Chart| {
                (
                    chart.title.clone(),
                    chart.primary.clone(),
                    chart.secondary.clone(),
                    chart.legend,
                )
            };
            let area = |r: CellRange| (r.first_row, r.first_column, r.row_count, r.column_count);
            let series = |chart: &eoc::model::Chart| -> Vec<_> {
                let list = chart.series.iter();
                list.map(|s| {
                    (
                        s.name.clone(),
                        s.kind,
                        s.values.map(area),
                        s.categories.map(area),
                    )
                })
                .collect()
            };
            labels(a) == labels(b) && series(a) == series(b)
        }
        _ => a == b,
    }
}

fn presentation(
    before: &Snapshot,
    after: &Snapshot,
    found: &mut Found,
    cancel: &Cancel,
) -> Result<()> {
    let (left, right) = (before.model(), after.model());
    let (old_places, new_places) = (Places::new(before), Places::new(after));
    let (old_pages, new_pages) = (left.page_objects()?, right.page_objects()?);
    let shared = left.slides().len().min(right.slides().len());
    if left.slide_size() != right.slide_size() {
        found.add("Structure", json!({}), json!({}));
    }
    for index in 0..shared {
        cancel.check()?;
        let (old, new) = (left.slides()[index], right.slides()[index]);
        let at = json!({ "slide": index + 1 });
        if left.slide_notes(old)? != right.slide_notes(new)? {
            found.add("Notes", at.clone(), at.clone());
        }
        if left.slide_hidden(old)? != right.slide_hidden(new)? {
            found.add("Structure", at.clone(), at.clone());
        }
        let effects = |model: &eoc::model::Model, id: SlideId| -> Result<_> {
            let animations = model.slide_animations(id)?.iter();
            let order: Vec<_> = animations
                .map(|a| (format!("{:?}", a.effect), a.delay_ms, a.duration_ms))
                .collect();
            Ok((*model.slide_transition(id)?, order))
        };
        if effects(left, old)? != effects(right, new)? {
            found.add("Playback", at.clone(), at);
        }
        let objects = |pages: &std::collections::BTreeMap<SlideId, Vec<ObjectId>>, id| {
            pages.get(&id).cloned().unwrap_or_default()
        };
        let (a, b) = (objects(&old_pages, old), objects(&new_pages, new));
        for position in 0..a.len().max(b.len()) {
            match (a.get(position), b.get(position)) {
                (Some(&a), Some(&b)) => {
                    if !same_object(left.object(a)?, right.object(b)?) {
                        found.add("Content", old_places.object(a), new_places.object(b));
                    } else if left.drawing_style(a)? != right.drawing_style(b)?
                        || left.text_formats(a)? != right.text_formats(b)?
                    {
                        found.add("Formatting", old_places.object(a), new_places.object(b));
                    }
                }
                (Some(&a), None) => found.add("Deletion", old_places.object(a), Value::Null),
                (None, Some(&b)) => found.add("Insertion", Value::Null, new_places.object(b)),
                (None, None) => {}
            }
        }
    }
    for index in shared..left.slides().len() {
        found.add("Deletion", json!({ "slide": index + 1 }), Value::Null);
    }
    for index in shared..right.slides().len() {
        found.add("Insertion", Value::Null, json!({ "slide": index + 1 }));
    }
    Ok(())
}

pub fn run(args: &Args, cancel: &Cancel) -> Result<(Value, bool)> {
    let limit = args.read("--limit", |v| v.parse().ok())?.unwrap_or(LIMIT);
    let key = credential(args, cancel)?;
    let key = key.as_ref().map(|k| k.as_slice());
    let mut files = Vec::new();
    for input in &args.inputs {
        let source = Source::read(input, args, cancel)?;
        let opened =
            Opened::new(&source, key).map_err(|failure| failure.with("input", files.len()))?;
        files.push((source, opened));
    }
    let [(old_source, old), (new_source, new)] = files.as_slice() else {
        return Err(Failure::argument("InputCount"));
    };
    let app = old.session.input(old.id)?.app();
    if app != new.session.input(new.id)?.app() {
        return Err(Failure::new(Code::Unsupported, "DifferentApplications"));
    }
    let (before, after) = (old.snapshot()?, new.snapshot()?);
    let mut found = Found {
        total: 0,
        limit,
        items: Vec::new(),
    };
    match app {
        DocumentApp::Doc => text(&before, &after, &mut found)?,
        DocumentApp::Table => workbook(&before, &after, &mut found, cancel)?,
        DocumentApp::Show => presentation(&before, &after, &mut found, cancel)?,
    }
    let side = |source: &Source, opened: &Opened| -> Result<Value> {
        Ok(json!({
            "sha256": source.sha256,
            "size": source.bytes.len(),
            "format": format(opened.session.input(opened.id)?),
        }))
    };
    let value = json!({
        "before": side(old_source, old)?,
        "after": side(new_source, new)?,
        "equal": found.total == 0,
        "same_bytes": old_source.sha256 == new_source.sha256,
        "total": found.total,
        "differences": found.items,
    });
    Ok((value, found.total == 0))
}
