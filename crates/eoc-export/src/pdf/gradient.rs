use super::vector::Paints;
use super::*;
use crate::show::gradient::{Axis, Gradient};
use eoc_model::ColorStop;
use eoc_render::CenterAxis;

fn triplet(stop: &ColorStop) -> String {
    let [r, g, b, _] = stop.rgba.map(|v| real(f64::from(v) / 255.));
    format!("[{r} {g} {b}]")
}

// ISO 32000-1 §7.10.4. Stitch adjacent ramps, extending the end colours to 0 and 1.
pub(super) fn function(
    out: &mut Writer<'_>,
    stops: &[ColorStop],
    unsupported: PdfError,
) -> Result<String> {
    if stops.len() > 4096 {
        return Err(PdfError::ResourceLimit);
    }
    let first = stops.first().ok_or(unsupported)?;
    let last = stops.last().ok_or(unsupported)?;
    let mut previous = first;
    let mut at = 0;
    let mut functions = String::new();
    let mut bounds = String::new();
    let mut encode = String::new();
    for (i, next) in stops.iter().enumerate() {
        if i.is_multiple_of(128) {
            out.check()?;
        }
        if next.rgba[3] != first.rgba[3] {
            return Err(unsupported);
        }
        if next.offset > at {
            if at > 0 {
                write!(bounds, " {}", real(f64::from(at) / 100_000.))?;
            }
            write!(
                functions,
                " << /FunctionType 2 /Domain [0 1] /N 1 /C0 {} /C1 {} >>",
                triplet(previous),
                triplet(next)
            )?;
            encode.push_str(" 0 1");
        }
        previous = next;
        at = next.offset;
    }
    if at < 100_000 {
        if at > 0 {
            write!(bounds, " {}", real(f64::from(at) / 100_000.))?;
        }
        let rgb = triplet(last);
        write!(
            functions,
            " << /FunctionType 2 /Domain [0 1] /N 1 /C0 {rgb} /C1 {rgb} >>"
        )?;
        encode.push_str(" 0 1");
    }
    Ok(format!(
        "<< /FunctionType 3 /Domain [0 1] /Functions [{functions} ] /Bounds [{bounds} ] /Encode [{encode} ] >>"
    ))
}

impl Paints {
    pub(super) fn gradient(
        &mut self,
        out: &mut Writer<'_>,
        page: &mut Page,
        fill: Gradient<'_>,
        opacity: u8,
        unsupported: PdfError,
    ) -> Result<()> {
        let function = function(out, &fill.stops, unsupported)?;
        let alpha = fill.stops.first().ok_or(unsupported)?.rgba[3];
        self.opacity(
            page,
            ((u16::from(opacity) * u16::from(alpha) + 127) / 255) as u8,
        )?;
        let mut shade = |page: &mut Page, kind: u8, coords: [[f64; 2]; 2], radius: f64| {
            let [[x, y], [u, v]] = coords.map(|at| at.map(points));
            let coords = if kind == 2 {
                format!("{x} {y} {u} {v}")
            } else {
                format!("{x} {y} 0 {u} {v} {}", points(radius))
            };
            let id = out.reserve()?;
            out.object(id, &format!(
                "<< /ShadingType {kind} /ColorSpace /DeviceRGB /Coords [{coords}] /Function {function} /Extend [true true] >>"
            ))?;
            write!(self.shadings, " /S{id} {id} 0 R")?;
            writeln!(page.content, "/S{id} sh")?;
            Ok::<_, PdfError>(())
        };
        match fill.axis {
            Axis::Linear { start, end } => shade(page, 2, [start, end], 0.),
            Axis::Radial { center, radius } => shade(page, 3, [center, center], radius),
            Axis::Center(CenterAxis::Circle {
                focus,
                center,
                radius,
            }) => shade(page, 3, [focus, center], radius),
            Axis::Center(CenterAxis::Ellipse { center, radii }) => {
                let flat = real(radii[1] / radii[0]);
                let middle = points(center[1]);
                writeln!(page.content, "q 1 0 0 {flat} 0 {middle} cm")?;
                let center = [center[0], 0.];
                shade(page, 3, [center, center], radii[0])?;
                page.content.push_str("Q\n");
                Ok(())
            }
            Axis::Center(CenterAxis::Rectangle { inner, outer }) => {
                let [l, t, r, b] = inner;
                let [left, top, right, bottom] = outer;
                // Above and below cover the halves at the sides, so that no gap shows between
                // them. Clear colors would count twice there.
                let whole = alpha == u8::MAX && opacity == u8::MAX;
                let side = |edge: f64, inner: f64| {
                    if whole {
                        [[edge, top], [inner, top], [inner, bottom], [edge, bottom]]
                    } else {
                        [[edge, top], [inner, t], [inner, b], [edge, bottom]]
                    }
                };
                let middle = (l + r) / 2.;
                let (near, far) = if whole { (middle, middle) } else { (l, r) };
                for (corners, ends) in [
                    (side(left, near), [[l, t], [left, t]]),
                    (side(right, far), [[r, t], [right, t]]),
                    (
                        [[left, top], [l, t], [r, t], [right, top]],
                        [[l, t], [l, top]],
                    ),
                    (
                        [[left, bottom], [l, b], [r, b], [right, bottom]],
                        [[l, b], [l, bottom]],
                    ),
                ] {
                    // A side on which the first color reaches the edge.
                    if ends[0] == ends[1] {
                        continue;
                    }
                    page.content.push_str("q\n");
                    for (at, step) in corners.into_iter().zip(["m", "l", "l", "l"]) {
                        let [x, y] = at.map(points);
                        writeln!(page.content, "{x} {y} {step}")?;
                    }
                    page.content.push_str("h W n\n");
                    shade(page, 2, ends, 0.)?;
                    page.content.push_str("Q\n");
                }
                if l < r && t < b {
                    let [x, y, w, h] = [l, t, r - l, b - t].map(points);
                    let [red, green, blue] =
                        [0, 1, 2].map(|i| real(f64::from(fill.stops[0].rgba[i]) / 255.));
                    writeln!(page.content, "{red} {green} {blue} rg {x} {y} {w} {h} re f")?;
                }
                Ok(())
            }
        }
    }
}
