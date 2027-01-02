//! Connects lines on slides to the four points at the middle of each side, which ODP numbers.
use eoc_model::{ConnectionSite, Drawing, EMU_PER_TWIP, Model, Object, ObjectId, Shape, Snapshot};

use super::{ConversionDifference, ConversionEffect, ConversionSubject};
use crate::Result;

/// How far an end may lie from the middle of a side.
const NEAR: f64 = 2. * EMU_PER_TWIP as f64;

/// Both ends of a line where the file has them, or `None` for a line in a group.
fn ends(model: &Model, line: ObjectId, frame: &Drawing) -> Result<Option<[[f64; 2]; 2]>> {
    if model.group_parent(line)?.is_some() {
        return Ok(None);
    }
    let style = model.drawing_style(line)?.cloned().unwrap_or_default();
    let half = [frame.width_emu, frame.height_emu].map(|length| length as f64 / 2.);
    let center = [
        frame.left_emu as f64 + half[0],
        frame.top_emu as f64 + half[1],
    ];
    let (sin, cos) = (f64::from(style.angle) / 60_000.).to_radians().sin_cos();
    let x = if style.flip_x { half[0] } else { -half[0] };
    let y = if style.flip_y { half[1] } else { -half[1] };
    let turned = [x * cos - y * sin, x * sin + y * cos];
    Ok(Some([1., -1.].map(|sign| {
        [center[0] + sign * turned[0], center[1] + sign * turned[1]]
    })))
}

/// The number of the site at the middle of a side, as `Model::connection_sites` counts it. Microsoft
/// PowerPoint 16.0.20625 numbers it in ODP by its place too, whatever the shape.
fn middle(
    model: &Model,
    target: ObjectId,
    site: ConnectionSite,
    end: Option<[f64; 2]>,
) -> Result<Option<u32>> {
    if let ConnectionSite::Site(index) = site {
        let ellipse = matches!(
            model.object(target)?,
            Object::Drawing(Drawing {
                shape: Shape::Ellipse,
                ..
            })
        );
        // The sites of an ellipse between its sides have odd numbers.
        let standard = if ellipse {
            index < 8 && index.is_multiple_of(2)
        } else {
            index < 4
        };
        return Ok(standard.then_some(index));
    }
    let Some([x, y]) = end else {
        return Ok(None);
    };
    let [a, b, c, d] = model.slide_geometry(target)?.corners_emu;
    let found = [(a, b), (a, d), (d, c), (b, c)]
        .iter()
        .position(|(from, to)| {
            let place = [(from[0] + to[0]) / 2., (from[1] + to[1]) / 2.];
            (place[0] - x).hypot(place[1] - y) <= NEAR
        });
    Ok(found.map(|side| side as u32))
}

pub(super) fn settle(
    source: &Snapshot,
    materialized: Option<Snapshot>,
    differences: &mut Vec<ConversionDifference>,
) -> Result<Option<Snapshot>> {
    let base = materialized.as_ref().unwrap_or(source);
    let model = base.model();
    let mut lines = Vec::new();
    for &id in model.order() {
        let Object::Drawing(drawing) = model.object(id)? else {
            continue;
        };
        let Shape::Connector { start, end } = drawing.shape else {
            continue;
        };
        let old = model.slide_object_settings(id)?.connection;
        let mut sites = [None; 2];
        let places = ends(model, id, drawing)?;
        for (i, target) in [start, end].into_iter().enumerate() {
            if let Some(old) = old[i] {
                sites[i] = middle(model, target, old, places.map(|ends| ends[i]))?;
            }
        }
        if sites.map(|site| site.map(ConnectionSite::Site)) == old {
            continue;
        }
        if (0..2).any(|i| old[i].is_some() && sites[i].is_none()) {
            differences.push(ConversionDifference {
                subject: ConversionSubject::Layout {
                    object: Some(id),
                    setting: "connection-site",
                },
                effect: ConversionEffect::Flatten,
            });
        }
        lines.push((id, sites));
    }
    if lines.is_empty() {
        return Ok(materialized);
    }
    let output = base.preview_edit(|tx| {
        for (id, sites) in lines {
            tx.attach_connector(id, sites)?;
        }
        Ok(())
    })?;
    Ok(Some(output))
}
