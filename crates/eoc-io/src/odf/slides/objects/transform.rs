use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::odf::slides) struct Turn {
    pub(super) angle: i32,
    pub(super) flip_x: bool,
    pub(super) flip_y: bool,
}

fn finite(value: &str) -> Result<f64> {
    value
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
        .ok_or(Error::InvalidXml)
}

fn emu(value: f64) -> Result<i64> {
    if value.abs() > (1_u64 << 52) as f64 || !value.is_finite() {
        return Err(Error::Unrepresentable);
    }
    Ok(value.round() as i64)
}

fn offset(value: &str) -> Result<f64> {
    Ok(slides::scaled_emu(value, 2)? as f64 / 2.)
}

fn degrees(y: f64, x: f64) -> i32 {
    ((y.atan2(x).to_degrees() * 60_000.).round() as i32).rem_euclid(360 * 60_000)
}

pub(in crate::odf::slides) fn read(frame: Node<'_, '_>, bounds: Bounds) -> Result<(Bounds, Turn)> {
    let Some(mut value) = frame.attribute((DRAW, "transform")) else {
        return Ok((bounds, Turn::default()));
    };
    let (left, top, width, height) = bounds;
    let mut center = [
        left as f64 + width as f64 * 0.5,
        top as f64 + height as f64 * 0.5,
    ];
    let mut angle = 0f64;
    let mut flip = [false, false];
    while !value.trim().is_empty() {
        let (operation, tail) = value
            .trim_start_matches(|c: char| c.is_whitespace() || c == ',')
            .split_once('(')
            .ok_or(Error::Unsupported)?;
        let (args, rest) = tail.split_once(')').ok_or(Error::Unsupported)?;
        value = rest;
        let args = args
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        let (sin, cos) = match (operation.trim(), args.as_slice()) {
            ("translate", [x] | [x, _]) => {
                center[0] += offset(x)?;
                if let Some(y) = args.get(1) {
                    center[1] += offset(y)?;
                }
                continue;
            }
            ("scale", [x] | [x, _]) => {
                let factors = [finite(x)?, finite(args.get(1).unwrap_or(x))?];
                if factors.iter().any(|n| n.abs() != 1.) {
                    return Err(Error::Unsupported);
                }
                for i in 0..2 {
                    center[i] *= factors[i];
                    flip[i] ^= factors[i] < 0.;
                }
                if factors[0] != factors[1] {
                    angle = -angle;
                }
                continue;
            }
            // PowerPoint 16 writes a negative angle for a clockwise turn, unlike a matrix.
            ("rotate", [radians]) => (-finite(radians)?).sin_cos(),
            ("matrix", [a, b, c, d, e, f]) => {
                let (cos, sin) = (finite(a)?, finite(b)?);
                if (cos.hypot(sin) - 1.).abs() > 1e-10
                    || (cos - finite(d)?).abs() > 1e-10
                    || (sin + finite(c)?).abs() > 1e-10
                    || finite(e)? != 0.
                    || finite(f)? != 0.
                {
                    return Err(Error::Unsupported);
                }
                (sin, cos)
            }
            _ => return Err(Error::Unsupported),
        };
        let [x, y] = center;
        center = [x * cos - y * sin, x * sin + y * cos];
        angle += sin.atan2(cos);
    }
    let bounds = (
        emu(center[0] - width as f64 * 0.5)?,
        emu(center[1] - height as f64 * 0.5)?,
        width,
        height,
    );
    let turn = Turn {
        angle: degrees(angle.sin(), angle.cos()),
        flip_x: flip[0],
        flip_y: flip[1],
    };
    Ok((bounds, turn))
}

pub(super) fn projected(model: &Model, id: ObjectId) -> Result<(Drawing, DrawingStyle)> {
    model.project_drawing(id).map_err(|error| match error {
        eoc_model::ModelError::InvalidLocation => Error::Unrepresentable,
        other => other.into(),
    })
}

fn half(value: i128) -> String {
    let sign = if value < 0 { "-" } else { "" };
    let scaled = (value.abs() * 1_000_000 + 360_000) / 720_000;
    format!("{sign}{}.{:06}cm", scaled / 1_000_000, scaled % 1_000_000)
}

pub(super) fn patch(
    node: Node<'_, '_>,
    bounds: Bounds,
    turn: Turn,
    edits: &mut Edits,
) -> Result<()> {
    let (_, _, w, h) = bounds;
    let current = geometry(node)?;
    let old = read(node, (0, 0, w, h))?.1;
    if bounds == current && turn == old {
        return Ok(());
    }
    write(node, bounds, turn, edits)
}

pub(super) fn write(
    node: Node<'_, '_>,
    bounds: Bounds,
    turn: Turn,
    edits: &mut Edits,
) -> Result<()> {
    let (x, y, w, h) = bounds;
    for (name, value) in [("width", i128::from(w)), ("height", i128::from(h))] {
        attribute(node, SVG, name, &cm(value), edits)?;
    }
    if turn == Turn::default() {
        if let Some(transform) = node.attribute_node((DRAW, "transform")) {
            edits.replace(transform.range(), String::new());
        }
        attribute(node, SVG, "x", &cm(i128::from(x)), edits)?;
        attribute(node, SVG, "y", &cm(i128::from(y)), edits)?;
    } else {
        for key in ["x", "y"] {
            if let Some(offset) = node.attribute_node((SVG, key)) {
                edits.replace(offset.range(), String::new());
            }
        }
        let (sin, cos) = (f64::from(turn.angle) / 60_000.).to_radians().sin_cos();
        let (w, h) = (i128::from(w), i128::from(h));
        let flip = |flipped| if flipped { -1 } else { 1 };
        // PowerPoint turns an object only by this function and mirrors none.
        let turned = if turn.flip_x || turn.flip_y {
            format!(
                "scale({} {}) matrix({cos:.16} {sin:.16} {:.16} {cos:.16} 0 0)",
                flip(turn.flip_x),
                flip(turn.flip_y),
                -sin
            )
        } else {
            format!("rotate({:.16})", (-sin).atan2(cos))
        };
        let transform = format!(
            "translate({} {}) {turned} translate({} {})",
            half(-w),
            half(-h),
            half(2 * i128::from(x) + w),
            half(2 * i128::from(y) + h)
        );
        attribute(node, DRAW, "transform", &transform, edits)?;
    }
    Ok(())
}
