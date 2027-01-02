use super::vector::Paints;
use super::*;
use crate::show::gradient::{Axis, Gradient};
use eoc_model::ColorStop;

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
        let (kind, coords) = match fill.axis {
            Axis::Linear { start, end } => {
                let [x, y] = start.map(points);
                let [u, v] = end.map(points);
                (2, format!("{x} {y} {u} {v}"))
            }
            Axis::Radial { center, radius } => {
                let [x, y] = center.map(points);
                (3, format!("{x} {y} 0 {x} {y} {}", points(radius)))
            }
        };
        let function = function(out, &fill.stops, unsupported)?;
        let alpha = fill.stops.first().ok_or(unsupported)?.rgba[3];
        self.opacity(
            page,
            ((u16::from(opacity) * u16::from(alpha) + 127) / 255) as u8,
        )?;
        let id = out.reserve()?;
        out.object(id,&format!(
            "<< /ShadingType {kind} /ColorSpace /DeviceRGB /Coords [{coords}] /Function {function} /Extend [true true] >>"
        ))?;
        write!(self.shadings, " /S{id} {id} 0 R")?;
        writeln!(page.content, "/S{id} sh")?;
        Ok(())
    }
}
