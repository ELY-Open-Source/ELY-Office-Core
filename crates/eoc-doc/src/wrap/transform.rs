use eoc_model::{DrawingStyle, ModelError, WrapMode};
use eoc_render::Rotation;
use std::sync::Arc;

use super::{WrapRect, contour};

pub(crate) fn box_delta(
    width: i64,
    height: i64,
    style: Option<&DrawingStyle>,
) -> Result<(i64, i64), ModelError> {
    let Some(style) = style else {
        return Ok((0, 0));
    };
    if !style.transform_only() {
        return Err(ModelError::InvalidLocation);
    }
    if style.angle.rem_euclid(180 * 60_000) == 0 {
        return Ok((0, 0));
    }
    let (cos, sin) = Rotation::new(style.angle).apply(1., 0., 0., 0.);
    let delta = |a: i64, b: i64| {
        let n = (cos.abs() * a as f64 + sin.abs() * b as f64 - a as f64) * 0.5;
        if !n.is_finite() || a > 1_i64 << 52 || b > 1_i64 << 52 {
            return Err(ModelError::ResourceLimit);
        }
        Ok(n.ceil() as i64)
    };
    Ok((delta(width, height)?, delta(height, width)?))
}

pub(super) fn edges(
    layout: &eoc_model::PictureLayout,
    style: Option<&DrawingStyle>,
    size: [i64; 2],
    bounds: WrapRect,
) -> Result<Arc<[contour::Edge]>, ModelError> {
    let Some(style) = style else {
        return contour::edges(&layout.contour);
    };
    if !matches!(layout.wrap, WrapMode::Tight | WrapMode::Through)
        || *style == DrawingStyle::default()
    {
        return contour::edges(&layout.contour);
    }
    let vertices = if layout.contour.is_empty() {
        &[(0, 0), (21600, 0), (21600, 21600), (0, 21600)][..]
    } else {
        &layout.contour
    };
    let rotation = Rotation::new(style.angle);
    let local = |v: i32, dim: i64, reverse: bool| {
        let offset = (f64::from(v) - 10800.) * dim as f64;
        if reverse { -offset } else { offset }
    };
    let normalized = |p: f64, dim: i64| {
        let v = (10800. + p / dim as f64).round();
        if !(f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&v) {
            return Err(ModelError::ResourceLimit);
        }
        Ok(v as i32)
    };
    let mut transformed = Vec::with_capacity(vertices.len());
    for &(x, y) in vertices {
        let (u, v) = rotation.apply(
            local(x, size[0], style.flip_x),
            local(y, size[1], style.flip_y),
            0.,
            0.,
        );
        transformed.push((
            normalized(u, bounds.right - bounds.left)?,
            normalized(v, bounds.bottom - bounds.top)?,
        ));
    }
    contour::edges(&transformed)
}
