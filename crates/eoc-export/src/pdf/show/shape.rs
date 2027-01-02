use super::{content::Body, *};
use crate::pdf::vector::path;
use crate::show::gradient::Gradient;
use eoc_model::{DrawingStyle, Fill, LineJoin, Stroke, VectorPath};
use eoc_render::{EMU_PER_LOGICAL_PX, Rotation};

/// Turns and mirrors about the middle. The last two numbers are in EMU.
fn matrix(position: [i64; 2], dimensions: [u64; 2], angle: i32, flip: [bool; 2]) -> [f64; 6] {
    let turn = Rotation::new(angle);
    let (a, b) = turn.apply(if flip[0] { -1. } else { 1. }, 0., 0., 0.);
    let (c, d) = turn.apply(0., if flip[1] { -1. } else { 1. }, 0., 0.);
    let [x, y] = position.map(|v| v as f64);
    let [w, h] = dimensions.map(|v| v as f64 / 2.);
    let e = x + w - a * w - c * h;
    let f = y + h - b * w - d * h;
    [a, b, c, d, e, f]
}

fn transform(page: &mut Page, [a, b, c, d, e, f]: [f64; 6]) -> Result<()> {
    let [a, b, c, d] = [a, b, c, d].map(real);
    writeln!(
        page.content,
        "{a} {b} {c} {d} {} {} cm",
        points(e),
        points(f)
    )?;
    Ok(())
}

fn ellipse(page: &mut Page, w: u64, h: u64) -> Result<()> {
    let k = 4. * (std::f64::consts::SQRT_2 - 1.) / 3.;
    let x = |n: f64| points(n * w as f64 / 2.);
    let y = |n: f64| points(n * h as f64 / 2.);
    writeln!(page.content, "{} {} m", x(2.), y(1.))?;
    for [a, b, c, d, u, v] in [
        [2., 1. + k, 1. + k, 2., 1., 2.],
        [1. - k, 2., 0., 1. + k, 0., 1.],
        [0., 1. - k, 1. - k, 0., 1., 0.],
        [1. + k, 0., 2., 1. - k, 2., 1.],
    ] {
        writeln!(
            page.content,
            "{} {} {} {} {} {} c",
            x(a),
            y(b),
            x(c),
            y(d),
            x(u),
            y(v)
        )?;
    }
    page.content.push_str("h\n");
    Ok(())
}

/// `part` is a part of the outline of a text box.
fn geometry(
    page: &mut Page,
    item: &Item,
    part: Option<&VectorPath>,
    out: &mut Writer<'_>,
) -> Result<()> {
    if let Some(part) = part {
        return path(page, part, out);
    }
    let w = item.bounds.width_emu;
    let h = item.bounds.height_emu;
    match &item.ink {
        Ink::Path(v) => path(page, v, out),
        Ink::Ellipse => ellipse(page, w, h),
        Ink::Connector([[x, y], [u, v]]) => {
            writeln!(
                page.content,
                "{} {} m {} {} l",
                points(*x),
                points(*y),
                points(*u),
                points(*v)
            )?;
            Ok(())
        }
        _ => {
            writeln!(page.content, "0 0 {} {} re", pt(w as i64), pt(h as i64))?;
            Ok(())
        }
    }
}

fn multiply(a: u8, b: u8) -> u8 {
    ((u16::from(a) * u16::from(b) + 127) / 255) as u8
}

impl Painter<'_, '_> {
    pub(super) fn rows(
        &mut self,
        page: &mut Page,
        lines: &[crate::show::scene::Row],
        dimensions: [u64; 2],
        opacity: u8,
        mut body: Option<Body>,
    ) -> Result<()> {
        for group in lines.chunk_by(|a, b| a.rotation == b.rotation) {
            page.content.push_str("q\n");
            let rotation = group[0].rotation;
            if rotation != 0 {
                transform(page, matrix([0, 0], dimensions, rotation, [false; 2]))?;
            }
            self.paints.opacity(page, opacity)?;
            for row in group {
                let node = match &mut body {
                    Some(body) => Some(self.row_node(body, row)?),
                    None => None,
                };
                self.line(page, &row.data, &row.formats, node)?;
            }
            page.content.push_str("Q\n");
        }
        Ok(())
    }

    fn stroke(
        &mut self,
        page: &mut Page,
        item: &Item,
        part: Option<&VectorPath>,
        stroke: Stroke,
    ) -> Result<()> {
        let [r, g, b, a] = stroke.rgba;
        if a == 0 {
            return Ok(());
        }
        page.content.push_str("/Artifact BMC\nq\n");
        self.paints.opacity(page, multiply(item.style.opacity, a))?;
        let [r, g, b] = [r, g, b].map(|v| real(f64::from(v) / 255.));
        writeln!(
            page.content,
            "{r} {g} {b} RG 1 J {} w",
            pt(stroke.width_emu as i64)
        )?;
        match item.style.join {
            LineJoin::Miter(limit) => {
                writeln!(
                    page.content,
                    "{} M",
                    real((f64::from(limit) / 100_000.).max(1.))
                )?;
            }
            LineJoin::Round => page.content.push_str("1 j\n"),
            LineJoin::Bevel => page.content.push_str("2 j\n"),
        }
        geometry(page, item, part, &mut self.out)?;
        page.content.push_str("S\nQ\nEMC\n");
        Ok(())
    }

    fn cover(
        &mut self,
        page: &mut Page,
        item: &Item,
        part: Option<&VectorPath>,
        fill: Option<&Fill>,
        fonts: &Fonts,
    ) -> Result<()> {
        let Some(fill) = fill.filter(|fill| !matches!(fill, Fill::Solid([_, _, _, 0]))) else {
            return Ok(());
        };
        let style = &item.style;
        let invalid = PdfError::Unsupported(item.id);
        let dimensions = [item.bounds.width_emu, item.bounds.height_emu];
        page.content.push_str("/Artifact BMC\nq\n");
        let even = matches!(&item.ink,Ink::Path(v) if v.even_odd);
        if let Fill::Solid([r, g, b, a]) = *fill {
            self.paints.opacity(page, multiply(a, style.opacity))?;
            page.content.push_str(&color([r, g, b]));
            geometry(page, item, part, &mut self.out)?;
            page.content.push_str(if even { "f*\n" } else { "f\n" });
        } else if let Fill::Picture(picture) = fill {
            geometry(page, item, part, &mut self.out)?;
            page.content.push_str(if even { "W* n\n" } else { "W n\n" });
            self.paints
                .opacity(page, multiply(picture.alpha, style.opacity))?;
            let flips = [style.flip_x, style.flip_y];
            let corner = [item.bounds.left_emu, item.bounds.top_emu];
            let area = Area {
                size: dimensions,
                angle: style.angle,
                flips,
                place: matrix(corner, dimensions, style.angle, flips),
            };
            self.paints
                .pictured(&mut self.out, page, picture, &area, fonts, invalid)?;
        } else if matches!(fill, Fill::Pattern { .. }) {
            self.paints
                .pattern(&mut self.out, page, fill, style.opacity, invalid)?;
            geometry(page, item, part, &mut self.out)?;
            page.content.push_str(if even { "f*\n" } else { "f\n" });
        } else {
            geometry(page, item, part, &mut self.out)?;
            page.content.push_str(if even { "W* n\n" } else { "W n\n" });
            self.paints.gradient(
                &mut self.out,
                page,
                Gradient::new(fill, dimensions).ok_or(invalid)?,
                style.opacity,
                invalid,
            )?;
        }
        page.content.push_str("Q\nEMC\n");
        Ok(())
    }

    pub(super) fn shape(
        &mut self,
        page: &mut Page,
        item: &Item,
        body: Body,
        fonts: &Fonts,
    ) -> Result<()> {
        let invalid = PdfError::Unsupported(item.id);
        // The body with its effects is on the page already, as a picture.
        let plain = item.effects.is_some().then(|| DrawingStyle {
            form: None,
            fill: None,
            stroke: None,
            clip: None,
            ..item.style.clone()
        });
        if plain.is_some() && !matches!(item.ink, Ink::Text { .. }) {
            return Ok(());
        }
        let style = plain.as_ref().unwrap_or(&item.style);
        if matches!(item.ink, Ink::Connector(_)) {
            if style.clip.is_some() || style.angle != 0 || style.flip_x || style.flip_y {
                return Err(invalid);
            }
            let stroke = style.stroke.unwrap_or(Stroke {
                width_emu: EMU_PER_LOGICAL_PX as u64,
                rgba: [0, 0, 0, 255],
            });
            return self.stroke(page, item, None, stroke);
        }
        let b = item.bounds;
        let dimensions = [b.width_emu, b.height_emu];
        page.content.push_str("q\n");
        let flips = [style.flip_x, style.flip_y];
        let place = matrix([b.left_emu, b.top_emu], dimensions, style.angle, flips);
        transform(page, place)?;
        if let Some(clip) = &style.clip {
            if matches!(item.ink, Ink::Text { .. }) {
                return Err(invalid);
            }
            path(page, clip, &mut self.out)?;
            page.content
                .push_str(if clip.even_odd { "W* n\n" } else { "W n\n" });
        }
        const BLACK: Fill = Fill::Solid([0, 0, 0, 255]);
        let fill = match &style.fill {
            Some(fill) => Some(fill),
            None if matches!(item.ink, Ink::Text { .. }) => None,
            None => Some(&BLACK),
        };
        if fill.is_some_and(|fill| !matches!(fill, Fill::Solid([_, _, _, 0])))
            && style.opacity < 255
            && (style.stroke.is_some() || matches!(item.ink, Ink::Text { .. }))
        {
            return Err(invalid);
        }
        let form = match (&style.form, &item.ink) {
            (Some(form), Ink::Text { .. }) => Some(form.layout(dimensions).ok_or(invalid)?),
            _ => None,
        };
        if let Some(form) = &form {
            for part in &form.parts {
                let shaded = fill.and_then(|fill| part.shade.apply(fill));
                self.cover(page, item, Some(&part.path), shaded.as_ref(), fonts)?;
                if let Some(stroke) = style.stroke.filter(|_| part.stroked) {
                    self.stroke(page, item, Some(&part.path), stroke)?;
                }
            }
        } else {
            self.cover(page, item, None, fill, fonts)?;
        }
        if let Ink::Text { lines } = &item.ink {
            let mirrored = style.flip_x != style.flip_y;
            if mirrored {
                writeln!(page.content, "q -1 0 0 1 {} 0 cm", pt(b.width_emu as i64))?;
            }
            self.rows(page, lines, dimensions, style.opacity, Some(body))?;
            if mirrored {
                page.content.push_str("Q\n");
            }
        }
        if let Some(stroke) = style.stroke.filter(|_| form.is_none()) {
            self.stroke(page, item, None, stroke)?;
        }
        page.content.push_str("Q\n");
        Ok(())
    }
}
