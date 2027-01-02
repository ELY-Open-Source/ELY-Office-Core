//! Acceptance flow A32: a nested group with every kind of member travels to another deck.

use eoc::model::{
    AnimationEffect, CellRange, CellValue, Chart, ChartKind, Crop, Drawing, DrawingStyle, Fill,
    ModelError, Object, ObjectId, Picture, Series, Shape, SlideAnimation, SlideId, SlideRect,
    SlideSize, SlideThemeMode, Snapshot, Table,
};
use eoc::show::timeline::{Part, Timeline, Trigger};
use eoc::{
    Conformance::Transitional,
    ConversionSubject, FileError,
    FileFormat::{self, Odp, Pptx},
    OdfVersion::V1_4,
    SaveTarget, Session, SlidePasteTarget,
};

type Result<T = ()> = std::result::Result<T, FileError>;

const UNIT: i64 = 360_000;

fn frame(rect: [i64; 4], shape: Shape) -> Drawing {
    Drawing {
        left_emu: rect[0] * UNIT,
        top_emu: rect[1] * UNIT,
        width_emu: (rect[2] * UNIT) as u64,
        height_emu: (rect[3] * UNIT) as u64,
        shape,
    }
}

fn dot() -> Picture {
    let mut bytes = b"GIF89a\x01\0\x01\0\x80\0\0".to_vec();
    bytes.extend([1, 2, 3, 255, 255, 255]);
    bytes.extend(b",\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;");
    Picture {
        data: eoc::render::picture_data(bytes.into()).unwrap(),
        crop: Crop::new(10_000, 0, 20_000, 0).unwrap(),
        alt_text: "1".into(),
    }
}

/// A turned and mirrored group inside a group, with a picture, a covered box, text and a line.
fn donor(
    session: &mut Session<'_>,
    format: FileFormat,
) -> Result<(Snapshot, SlideId, Vec<ObjectId>)> {
    let id = session.create(format)?;
    let doc = session.document(id)?;
    let blank = doc.snapshot()?;
    let page = blank.model().slides()[0];
    let mut made = Vec::new();
    let done = doc.edit(blank.version(), |tx| {
        tx.set_slide_size(SlideSize {
            width_emu: 12_192_000,
            height_emu: 6_858_000,
        })?;
        let under = tx.insert_on_slide(page, frame([2, 2, 4, 2], Shape::Rectangle))?;
        let text = tx.insert_on_slide(page, frame([3, 2, 4, 2], Shape::TextBox("T1".into())))?;
        let picture = tx.insert_on_slide(page, frame([8, 2, 2, 2], Shape::Picture(dot())))?;
        for (id, angle, flip_x) in [(text, 30, false), (picture, 0, true)] {
            tx.set_drawing_style(
                id,
                DrawingStyle {
                    fill: Some(Fill::Solid([10, 20, 30, 255])),
                    angle: angle * 60_000,
                    flip_x,
                    ..DrawingStyle::default()
                },
            )?;
        }
        let line = {
            let ends = tx.model().select_objects(page, &[under, picture])?;
            let ends = ends.objects().to_vec();
            tx.connect_objects(ends[0], ends[1])?
        };
        let inner = tx
            .model()
            .select_objects(page, &[under, text, picture, line])?;
        let inner = tx.group_objects(&inner)?;
        let selected = tx.model().select_objects(page, &[inner])?;
        tx.rotate_objects(&selected, 45 * 60_000, None)?;
        let other = tx.insert_on_slide(page, frame([14, 8, 3, 2], Shape::Ellipse))?;
        let outer = tx.model().select_objects(page, &[inner, other])?;
        let outer = tx.group_objects(&outer)?;

        let mut table = Table::new(3, 2).map_err(|_| ModelError::InvalidLocation)?;
        for (row, column, value) in [
            (0, 1, CellValue::Text("S".into())),
            (1, 0, CellValue::Text("A".into())),
            (2, 0, CellValue::Text("B".into())),
            (1, 1, CellValue::Number(1.5)),
            (2, 1, CellValue::Number(2.5)),
        ] {
            table
                .set_value(row, column, value)
                .map_err(|_| ModelError::InvalidLocation)?;
        }
        let data = tx.insert(Object::Table(table))?;
        let range = CellRange {
            table: data,
            first_row: 1,
            first_column: 1,
            row_count: 2,
            column_count: 1,
        };
        let mut series = Series::new("S".into(), ChartKind::Column, range);
        series.categories = Some(CellRange {
            first_column: 0,
            ..range
        });
        let chart = tx.insert_slide_structure(
            page,
            SlideRect {
                left_emu: 20 * UNIT,
                top_emu: 2 * UNIT,
                width_emu: 8 * UNIT as u64,
                height_emu: 6 * UNIT as u64,
            },
            Object::Chart(Chart::new("C".into(), vec![series])),
        )?;
        tx.insert_animation(page, 0, SlideAnimation::new(outer, AnimationEffect::FadeIn))?;
        made = vec![outer, chart];
        Ok(())
    })?;
    Ok((done, page, made))
}

/// The page's objects from back to front, with their depth.
fn layers(snapshot: &Snapshot, page: SlideId) -> Result<Vec<(ObjectId, usize)>> {
    let all = snapshot.model().slide_layers(page)?;
    Ok(all.into_iter().map(|l| (l.id, l.depth)).collect())
}

type Corners = [[f64; 2]; 4];

/// The page holds the numbers of a chart as a table without a place, which nobody sees.
fn placed(snapshot: &Snapshot, id: ObjectId) -> Result<bool> {
    let table = matches!(snapshot.model().object(id)?, Object::Table(_));
    Ok(!table || snapshot.model().slide_frame(id)?.is_some())
}

fn corners(snapshot: &Snapshot, id: ObjectId) -> Result<(Corners, Option<Corners>)> {
    // A chart has a frame of its own instead of an outline that can turn.
    if let Some(frame) = snapshot.model().slide_frame(id)? {
        let [left, top] = [frame.left_emu, frame.top_emu].map(|v| v as f64);
        let (right, bottom) = (left + frame.width_emu as f64, top + frame.height_emu as f64);
        let all = [[left, top], [right, top], [right, bottom], [left, bottom]];
        return Ok((all, None));
    }
    let seen = snapshot.model().slide_geometry(id)?;
    let point = |p: [f64; 2]| p;
    Ok((
        seen.corners_emu.map(point),
        seen.text_corners_emu.map(|all| all.map(point)),
    ))
}

fn members(snapshot: &Snapshot, id: ObjectId) -> Result<Option<Vec<ObjectId>>> {
    Ok(match snapshot.model().object(id)? {
        Object::Drawing(Drawing {
            shape: Shape::Group(members),
            ..
        }) => Some(members.clone()),
        _ => None,
    })
}

/// The level frame around all objects in a group, also those in groups inside it.
fn around(snapshot: &Snapshot, mut pending: Vec<ObjectId>) -> Result<Corners> {
    let (mut low, mut high) = ([f64::MAX; 2], [f64::MIN; 2]);
    while let Some(id) = pending.pop() {
        if let Some(nested) = members(snapshot, id)? {
            pending.extend(nested);
            continue;
        }
        for point in corners(snapshot, id)?.0 {
            for axis in 0..2 {
                low[axis] = low[axis].min(point[axis]);
                high[axis] = high[axis].max(point[axis]);
            }
        }
    }
    let ([left, top], [right, bottom]) = (low, high);
    Ok([[left, top], [right, top], [right, bottom], [left, bottom]])
}

fn near(a: &Corners, b: &Corners, limit: f64, what: &str) {
    for (p, q) in a.iter().zip(b) {
        for (x, y) in p.iter().zip(q) {
            assert!((x - y).abs() <= limit, "{what} {x} {y}");
        }
    }
}

fn transfer(source: FileFormat, target: FileFormat) -> Result {
    // A quarter of a point, far below the 0.5 pt limit of PRD 13.3.
    const LIMIT: f64 = 3_175.;
    let what = format!("{source:?} {target:?}");
    let mut session = Session::default();
    let (from, page, picked) = donor(&mut session, source)?;
    let host = session.create(target)?;
    let start = session.document(host)?.snapshot()?;
    let place = start.model().slides()[0];
    let doc = session.document(host)?;
    let start = doc.edit(start.version(), |tx| {
        tx.set_slide_size(SlideSize {
            width_emu: 12_192_000,
            height_emu: 6_858_000,
        })
    })?;
    let selection = from.model().select_objects(page, &picked)?;
    let (pasted, report) = session.paste_slides(
        start.version(),
        &from,
        &SlidePasteTarget::Objects {
            selection,
            slide: place,
        },
        SlideThemeMode::KeepSource,
    )?;

    // Same stacking, same nesting and the same corners for shapes and text.
    let (old, new) = (layers(&from, page)?, layers(&pasted, place)?);
    assert_eq!(old.len(), new.len(), "{what}");
    for ((a, depth), (b, copy)) in old.iter().zip(&new) {
        assert_eq!(depth, copy, "{what}");
        assert_eq!(report.objects.get(a), Some(b), "{what}");
        assert_eq!(placed(&from, *a)?, placed(&pasted, *b)?, "{what}");
        if !placed(&from, *a)? {
            continue;
        }
        let ((shape, text), (shape_copy, text_copy)) = (corners(&from, *a)?, corners(&pasted, *b)?);
        near(&shape, &shape_copy, LIMIT, &what);
        assert_eq!(text.is_some(), text_copy.is_some());
        if let (Some(text), Some(copy)) = (text, text_copy) {
            near(&text, &copy, LIMIT, &what);
        }
    }
    let [outer, chart] = [report.objects[&picked[0]], report.objects[&picked[1]]];
    let effects = pasted.model().slide_animations(place)?;
    assert_eq!((effects.len(), effects[0].target), (1, outer));

    // Ungrouping keeps every corner in place. One undo brings the group and its effect back.
    let selected = pasted.model().select_objects(place, &[outer])?;
    let mut losses = Vec::new();
    let plain = doc.edit(pasted.version(), |tx| {
        losses = tx.split_groups(&selected)?.losses;
        Ok(())
    })?;
    // The effect ends with its group, and the split says so.
    assert!(
        losses.iter().any(|loss| loss.object == Some(outer)),
        "{what}"
    );
    assert!(plain.model().slide_animations(place)?.is_empty());
    assert!(plain.model().object(outer).is_err());
    for (id, _) in new.iter().filter(|(id, _)| *id != outer) {
        if !placed(&pasted, *id)? {
            continue;
        }
        near(
            &corners(&pasted, *id)?.0,
            &corners(&plain, *id)?.0,
            LIMIT,
            &what,
        );
    }
    let undone = doc.undo(plain.version())?;
    assert_eq!(undone.content_id(), pasted.content_id());

    // Saving as ODP names both groups, whose frames it cannot hold, and no other object.
    if matches!(target, Pptx(_)) {
        let plan = session.plan_conversion(&undone, Odp(V1_4))?;
        let named = plan
            .differences()
            .iter()
            .filter_map(|change| match change.subject {
                ConversionSubject::GroupFrame(id) => Some(id),
                _ => None,
            });
        let mut named: Vec<_> = named.collect();
        let mut groups = Vec::new();
        for (id, _) in &new {
            groups.extend(members(&undone, *id)?.map(|_| *id));
        }
        named.sort_unstable();
        groups.sort_unstable();
        assert_eq!((groups.len(), named), (2, groups), "{what}");
    }

    // The reopened copy still edits, triggers and updates its chart.
    let bytes = session.encode(&undone, SaveTarget::NewFile)?;
    let copy = session.open_bytes(&bytes)?;
    let doc = session.document(copy)?;
    let saved = doc.snapshot()?;
    let place = saved.model().slides()[0];
    let again = layers(&saved, place)?;
    assert_eq!(again.len(), new.len(), "{what}");
    for ((a, _), (b, _)) in new.iter().zip(&again) {
        assert_eq!(placed(&pasted, *a)?, placed(&saved, *b)?, "{what}");
        if !placed(&pasted, *a)? {
            continue;
        }
        // A group has no place, size or turn of its own in ODF 1.4 (Part 3, 10.3.15 draw:g).
        if let (Odp(_), Some(members)) = (target, members(&saved, *b)?) {
            near(
                &corners(&saved, *b)?.0,
                &around(&saved, members)?,
                LIMIT,
                &what,
            );
            continue;
        }
        near(
            &corners(&pasted, *a)?.0,
            &corners(&saved, *b)?.0,
            LIMIT,
            &what,
        );
    }
    let effect = &saved.model().slide_animations(place)?[0];
    let mut timeline = Timeline::new(&saved, place).unwrap();
    assert!(timeline.trigger(Trigger::Advance, 0).unwrap());
    let middle = timeline.sample(250).unwrap();
    let pose = &middle.layers[&(effect.target, Part::Object)];
    assert!(pose.opacity > 0.4 && pose.opacity < 0.6, "{what}");
    let (chart_copy, _) = again[new.iter().position(|(id, _)| *id == chart).unwrap()];
    let Object::Chart(value) = saved.model().object(chart_copy)? else {
        panic!("{what}")
    };
    let cells = value.series[0].values.unwrap();
    let changed = doc.edit(saved.version(), |tx| {
        let Object::Table(mut table) = tx.model().object(cells.table)?.clone() else {
            return Err(ModelError::InvalidLocation);
        };
        table
            .set_value(cells.first_row, cells.first_column, CellValue::Number(9.))
            .map_err(|_| ModelError::InvalidLocation)?;
        tx.replace(cells.table, Object::Table(table))
    })?;
    let shown = changed.chart_data(chart_copy)?;
    assert_eq!(shown.series[0].values, [Some(9.), Some(2.5)], "{what}");
    Ok(())
}

#[test]
fn a32_a_nested_group_keeps_its_corners_order_effects_and_chart_in_another_deck() -> Result {
    for (source, target) in [
        (Pptx(Transitional), Pptx(Transitional)),
        (Odp(V1_4), Odp(V1_4)),
        (Pptx(Transitional), Odp(V1_4)),
        (Odp(V1_4), Pptx(Transitional)),
    ] {
        transfer(source, target)?;
    }
    Ok(())
}
