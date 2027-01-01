//! Cell fills and borders as vector content. Coordinates point down in page EMUs.
use super::*;
use crate::pdf::gradient::function;
use eoc_model::{BorderLine, CellFill, ColorStop, FillPattern, GradientStop, LineStyle};
use eoc_render::{
    CellArea, CellLine, EMU_PER_LOGICAL_PX, LineRun, Rect, dash_lengths, pattern_bits, relief,
};

fn clip(content: &mut String, rect: &Rect, operator: &str) -> Result<()> {
    writeln!(
        content,
        "{} {} {} {} re {operator}",
        points(rect.left),
        points(rect.top),
        points(rect.right - rect.left),
        points(rect.bottom - rect.top)
    )?;
    Ok(())
}

pub(super) fn stroke_color([r, g, b]: [u8; 3]) -> String {
    let [r, g, b] = [r, g, b].map(|v| real(f64::from(v) / 255.));
    format!("{r} {g} {b} RG\n")
}

fn stops(source: &[GradientStop]) -> Vec<ColorStop> {
    source
        .iter()
        .map(|stop| ColorStop {
            offset: stop.offset,
            rgba: [stop.rgb[0], stop.rgb[1], stop.rgb[2], 255],
        })
        .collect()
}

/// Size of one logical pixel and the start of patterns and dashes.
struct Unit {
    pixel: f64,
    origin: [f64; 2],
}

impl Painter<'_, '_> {
    pub(super) fn scene(&mut self, page: &mut Page, source: &PlacedPage) -> Result<()> {
        let scene = &source.cells;
        if scene.areas.is_empty() && scene.shapes.is_empty() && scene.lines.is_empty() {
            return Ok(());
        }
        let factor = f64::from(source.source.percent) / 100.;
        let unit = Unit {
            pixel: EMU_PER_LOGICAL_PX as f64 * factor,
            origin: scene.origin,
        };
        page.content.push_str("/Artifact BMC\n");
        for (index, area) in scene.areas.iter().enumerate() {
            if index.is_multiple_of(256) {
                self.out.check()?;
            }
            self.area(page, area, &unit)?;
        }
        for (index, shape) in scene.shapes.iter().enumerate() {
            if index.is_multiple_of(256) {
                self.out.check()?;
            }
            page.content.push_str("q\n");
            clip(&mut page.content, &shape.clip, "W n")?;
            page.content.push_str(&color(shape.rgb));
            for (index, [x, y]) in shape.corners.iter().enumerate() {
                let step = if index == 0 { "m" } else { "l" };
                writeln!(page.content, "{} {} {step}", points(*x), points(*y))?;
            }
            page.content.push_str("h f\nQ\n");
        }
        for (index, line) in scene.lines.iter().enumerate() {
            if index.is_multiple_of(256) {
                self.out.check()?;
            }
            match line.run {
                LineRun::Horizontal | LineRun::Vertical => {
                    edge(page, line, factor, source.rtl, &unit)?;
                }
                LineRun::Down | LineRun::Up => diagonal(page, line, factor, source.rtl, &unit)?,
            }
        }
        page.content.push_str("EMC\n");
        Ok(())
    }

    // Shadings and patterns live in a form, which brings its own resources.
    fn form(&mut self, page: &mut Page, rect: &Rect, resources: &str, content: &str) -> Result<()> {
        let [l, t, r, b] = [rect.left, rect.top, rect.right, rect.bottom].map(points);
        let id = self.out.stream(
            &format!(
                " /Type /XObject /Subtype /Form /BBox [{l} {t} {r} {b}] /Resources << {resources} >>"
            ),
            content.as_bytes(),
        )?;
        page.forms.insert(id);
        writeln!(page.content, "/G{id} Do")?;
        Ok(())
    }

    fn shading(&mut self, from: [f64; 2], to: [f64; 2], stops: &[ColorStop]) -> Result<Id> {
        let function = function(&mut self.out, stops, PdfError::InvalidStructure)?;
        let id = self.out.reserve()?;
        let [x, y] = from.map(points);
        let [u, v] = to.map(points);
        self.out.object(
            id,
            &format!(
                "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [{x} {y} {u} {v}] /Function {function} /Extend [true true] >>"
            ),
        )?;
        Ok(id)
    }

    fn area(&mut self, page: &mut Page, area: &CellArea, unit: &Unit) -> Result<()> {
        let frame = &area.frame;
        let size = [frame.right - frame.left, frame.bottom - frame.top];
        match &area.fill {
            CellFill::Solid(rgb) => {
                page.content.push_str(&color(*rgb));
                clip(&mut page.content, &area.rect, "f")
            }
            CellFill::Pattern {
                pattern,
                ink,
                paper,
            } => {
                let tile = self.tile(*pattern, *ink, unit)?;
                let mut content = color(*paper);
                clip(&mut content, &area.rect, "f")?;
                writeln!(content, "/Pattern cs /P{tile} scn")?;
                clip(&mut content, &area.rect, "f")?;
                let resources = format!("/Pattern << /P{tile} {tile} 0 R >>");
                self.form(page, &area.rect, &resources, &content)
            }
            CellFill::Linear { angle, stops: list } => {
                let (dx, dy) = Rotation::new(*angle).apply(1., 0., 0., 0.);
                let half = (dx.abs() * size[0] + dy.abs() * size[1]) / 2.;
                let center = [frame.left + size[0] / 2., frame.top + size[1] / 2.];
                let end = |sign: f64| [center[0] + sign * dx * half, center[1] + sign * dy * half];
                let id = self.shading(end(-1.), end(1.), &stops(list))?;
                let mut content = String::new();
                clip(&mut content, &area.rect, "W n")?;
                writeln!(content, "/S{id} sh")?;
                self.form(
                    page,
                    &area.rect,
                    &format!("/Shading << /S{id} {id} 0 R >>"),
                    &content,
                )
            }
            CellFill::Path { inner, stops: list } => {
                let at = |i: usize| {
                    let start = [frame.left, frame.top][i % 2];
                    start + f64::from(inner[i]) / 100_000. * size[i % 2]
                };
                let core = Rect {
                    left: at(0),
                    top: at(1),
                    right: at(2),
                    bottom: at(3),
                };
                let list = stops(list);
                let mut content = String::new();
                let mut resources = String::from("/Shading <<");
                clip(&mut content, &area.rect, "W n")?;
                // Each side has its own ramp, and the four meet along the lines between the corners.
                let (f, c) = (frame, &core);
                for (corners, from, to) in [
                    (
                        [
                            [f.left, f.top],
                            [f.right, f.top],
                            [c.right, c.top],
                            [c.left, c.top],
                        ],
                        [f.left, c.top],
                        [f.left, f.top],
                    ),
                    (
                        [
                            [f.right, f.top],
                            [f.right, f.bottom],
                            [c.right, c.bottom],
                            [c.right, c.top],
                        ],
                        [c.right, f.top],
                        [f.right, f.top],
                    ),
                    (
                        [
                            [f.right, f.bottom],
                            [f.left, f.bottom],
                            [c.left, c.bottom],
                            [c.right, c.bottom],
                        ],
                        [f.left, c.bottom],
                        [f.left, f.bottom],
                    ),
                    (
                        [
                            [f.left, f.bottom],
                            [f.left, f.top],
                            [c.left, c.top],
                            [c.left, c.bottom],
                        ],
                        [c.left, f.top],
                        [f.left, f.top],
                    ),
                ] {
                    if from == to {
                        continue;
                    }
                    let id = self.shading(from, to, &list)?;
                    write!(resources, " /S{id} {id} 0 R")?;
                    content.push_str("q\n");
                    for (index, corner) in corners.into_iter().enumerate() {
                        let [x, y] = corner.map(points);
                        writeln!(content, "{x} {y} {}", if index == 0 { "m" } else { "l" })?;
                    }
                    writeln!(content, "h W n\n/S{id} sh\nQ")?;
                }
                resources.push_str(" >>");
                if core.left < core.right && core.top < core.bottom {
                    let first = list.first().ok_or(PdfError::InvalidStructure)?.rgba;
                    content.push_str(&color([first[0], first[1], first[2]]));
                    clip(&mut content, &core, "f")?;
                }
                self.form(page, &area.rect, &resources, &content)
            }
        }
    }

    fn tile(&mut self, pattern: FillPattern, ink: [u8; 3], unit: &Unit) -> Result<Id> {
        let key = (
            pattern,
            ink,
            unit.pixel.to_bits(),
            unit.origin.map(f64::to_bits),
        );
        if let Some(&id) = self.tiles.get(&key) {
            return Ok(id);
        }
        let mut content = color(ink);
        for (y, row) in pattern_bits(pattern).into_iter().enumerate() {
            for x in (0..8).filter(|x| row & (128 >> x) != 0) {
                writeln!(content, "{x} {y} 1 1 re")?;
            }
        }
        content.push_str("f\n");
        let scale = points(unit.pixel);
        let [x, y] = unit.origin.map(points);
        let id = self.out.stream(
            &format!(
                " /Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 8 4] /XStep 8 /YStep 4 /Resources << >> /Matrix [{scale} 0 0 {scale} {x} {y}]"
            ),
            content.as_bytes(),
        )?;
        self.tiles.insert(key, id);
        Ok(id)
    }
}

/// Offsets from the middle of the line, widths and colors of its parallel strips.
fn strips(line: &BorderLine, width: f64) -> Vec<(f64, f64, [u8; 3])> {
    match line.style {
        LineStyle::Double => vec![
            (-width / 3., width / 3., line.rgb),
            (width / 3., width / 3., line.rgb),
        ],
        LineStyle::Groove | LineStyle::Ridge => {
            let [first, second] = relief(line);
            vec![
                (-width / 4., width / 2., first),
                (width / 4., width / 2., second),
            ]
        }
        _ => vec![(0., width, line.rgb)],
    }
}

fn stroke(
    page: &mut Page,
    [from, to]: [[f64; 2]; 2],
    width: f64,
    rgb: [u8; 3],
    dash: (LineStyle, f64),
    unit: &Unit,
) -> Result<()> {
    page.content.push_str(&stroke_color(rgb));
    let lengths = dash_lengths(dash.0);
    let list: Vec<_> = lengths
        .iter()
        .map(|&n| points(f64::from(n) * unit.pixel))
        .collect();
    let period: f64 = lengths.iter().map(|&n| f64::from(n) * unit.pixel).sum();
    let phase = if period > 0. {
        dash.1.rem_euclid(period)
    } else {
        0.
    };
    let [x, y] = from.map(points);
    let [u, v] = to.map(points);
    writeln!(
        page.content,
        "{} w [{}] {} d {x} {y} m {u} {v} l S",
        points(width),
        list.join(" "),
        points(phase)
    )?;
    Ok(())
}

fn edge(page: &mut Page, item: &CellLine, factor: f64, rtl: bool, unit: &Unit) -> Result<()> {
    let level = item.run == LineRun::Horizontal;
    let width = f64::from(item.line.width_emu) * factor;
    let frame = &item.frame;
    let (mut start, mut end, mut at) = if level {
        (frame.left, frame.right, frame.top)
    } else {
        (frame.top, frame.bottom, frame.left)
    };
    if item.inside {
        // A mirrored sheet begins at the right edge of the page.
        at += if !level && rtl { -width } else { width } / 2.;
    }
    start -= f64::from(item.joins[0]) * factor / 2.;
    end += f64::from(item.joins[1]) * factor / 2.;
    let phase = start - unit.origin[usize::from(!level)];
    for (offset, width, rgb) in strips(&item.line, width) {
        let at = at + offset;
        let ends = if level {
            [[start, at], [end, at]]
        } else {
            [[at, start], [at, end]]
        };
        stroke(page, ends, width, rgb, (item.line.style, phase), unit)?;
    }
    Ok(())
}

fn diagonal(page: &mut Page, item: &CellLine, factor: f64, rtl: bool, unit: &Unit) -> Result<()> {
    let frame = &item.frame;
    let down = (item.run == LineRun::Down) != rtl;
    let (y0, y1) = if down {
        (frame.top, frame.bottom)
    } else {
        (frame.bottom, frame.top)
    };
    let (dx, dy) = (frame.right - frame.left, y1 - y0);
    let length = dx.hypot(dy);
    if length == 0. {
        return Ok(());
    }
    page.content.push_str("q\n");
    clip(&mut page.content, &item.clip, "W n")?;
    let width = f64::from(item.line.width_emu) * factor;
    for (offset, width, rgb) in strips(&item.line, width) {
        let (nx, ny) = (-dy / length * offset, dx / length * offset);
        let ends = [[frame.left + nx, y0 + ny], [frame.right + nx, y1 + ny]];
        stroke(page, ends, width, rgb, (item.line.style, 0.), unit)?;
    }
    page.content.push_str("Q\n");
    Ok(())
}
