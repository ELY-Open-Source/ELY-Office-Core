use std::sync::Arc;

use super::Result;
use crate::{Drawing, Entry, Model, ModelError, Object, ObjectId, Segment, Shape, VectorPath};

type Point = [f64; 2];

fn segment([a, b]: [Point; 2]) -> Result<Drawing> {
    let round = |v: f64| {
        let v = v.round();
        (v.abs() <= (1u64 << 52) as f64)
            .then_some(v as i64)
            .ok_or(ModelError::InvalidLocation)
    };
    let [x1, y1, x2, y2] = [round(a[0])?, round(a[1])?, round(b[0])?, round(b[1])?];
    if (x1, y1) == (x2, y2) {
        return Err(ModelError::InvalidLocation);
    }
    let (left_emu, top_emu) = (x1.min(x2), y1.min(y2));
    Ok(Drawing {
        left_emu,
        top_emu,
        width_emu: x1.abs_diff(x2).max(1),
        height_emu: y1.abs_diff(y2).max(1),
        shape: Shape::Path(VectorPath {
            segments: vec![
                Segment::Move([x1 - left_emu, y1 - top_emu]),
                Segment::Line([x2 - left_emu, y2 - top_emu]),
            ],
            even_odd: false,
        }),
    })
}

fn local(model: &Model, id: ObjectId) -> Result<[Point; 2]> {
    let points = model.connector_points(id)?;
    let mut group = None;
    for owner in model.dependents(id)? {
        if matches!(model.object(owner)?, Object::Drawing(d) if matches!(d.shape, Shape::Group(_)))
        {
            group = Some(owner);
        }
    }
    let Some(group) = group else {
        return Ok(points);
    };
    let outer = model.slide_geometry(group)?;
    let space = model.group_space(group)?;
    let mut result = points;
    for point in &mut result {
        let [x, y] = outer.local_fraction(*point)?;
        *point = [
            space.left_emu as f64 + x * space.width_emu as f64,
            space.top_emu as f64 + y * space.height_emu as f64,
        ];
    }
    Ok(result)
}

/// Replaces an attached line by the same visible segment.
pub(super) fn release(model: &Model, id: ObjectId, entry: &mut Entry) -> Result<()> {
    entry.object = Arc::new(Object::Drawing(segment(local(model, id)?)?));
    if let Some(settings) = &mut entry.slide_object
        && settings.connection != [None; 2]
    {
        Arc::make_mut(settings).connection = [None; 2];
        if **settings == crate::SlideObjectSettings::default() {
            entry.slide_object = None;
        }
    }
    if let Some(style) = &mut entry.drawing_style
        && (style.angle, style.flip_x, style.flip_y) != (0, false, false)
    {
        let style = Arc::make_mut(style);
        style.angle = 0;
        style.flip_x = false;
        style.flip_y = false;
    }
    if entry
        .drawing_style
        .as_deref()
        .is_some_and(|style| *style == crate::DrawingStyle::default())
    {
        entry.drawing_style = None;
    }
    Ok(())
}
