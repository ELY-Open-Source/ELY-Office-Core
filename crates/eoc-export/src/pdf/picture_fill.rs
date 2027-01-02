//! Pictures as fills: the file holds the picture once, and tiles are a pattern of it as in the
//! PDFs of PowerPoint.
use super::vector::Paints;
use super::*;
use eoc_model::{PictureCover, PictureFill};
use eoc_render::Rotation;
use eoc_text::Fonts;

/// The box that a fill covers. `place` takes it to the slide, with its shift in EMU.
pub(super) struct Area {
    pub(super) size: [u64; 2],
    pub(super) angle: i32,
    pub(super) flips: [bool; 2],
    pub(super) place: [f64; 6],
}

/// Start and size of the first cell along one axis of the area, in EMU.
fn cell(fill: &PictureFill, axis: usize, area: f64) -> [f64; 2] {
    match fill.cover {
        PictureCover::Stretched(insets) => {
            let [low, high] = PictureFill::span(insets, axis);
            [low * area, (1. - low - high) * area]
        }
        PictureCover::Tiled(tiles) => {
            let size = tiles.size_emu[axis] as f64;
            let free = f64::from(tiles.anchor[axis]) / 2. * (area - size);
            [free + tiles.offset_emu[axis] as f64, size]
        }
    }
}

/// Where the picture lies in a cell of this size. Only a negative cut leaves room beside it.
fn inside(fill: &PictureFill, axis: usize, size: f64) -> [f64; 2] {
    let [low, high] = PictureFill::span(fill.crop, axis);
    let whole = size / (1. - low - high);
    [(-low).max(0.) * whole, size - (-high).max(0.) * whole]
}

/// The rows of a picture in a PDF begin at the top of its unit square.
fn draw(content: &mut String, (id, turn): (Id, Option<&str>), [x, y]: [[f64; 2]; 2]) -> Result<()> {
    writeln!(
        content,
        "q\n{} 0 0 {} {} {} cm",
        points(x[1] - x[0]),
        points(y[0] - y[1]),
        points(x[0]),
        points(y[1])
    )?;
    if let Some(turn) = turn {
        writeln!(content, "{turn} cm")?;
    }
    writeln!(content, "/Im{id} Do\nQ")?;
    Ok(())
}

impl Paints {
    /// The caller has clipped the page to the area, whose corner is the origin.
    pub(super) fn pictured(
        &mut self,
        out: &mut Writer<'_>,
        page: &mut Page,
        fill: &PictureFill,
        area: &Area,
        fonts: &Fonts,
        invalid: PdfError,
    ) -> Result<()> {
        let [w, h] = area.size.map(|side| side as f64);
        let mut covered = [w, h];
        // Turns the area back, so that the picture stays upright on the slide.
        let mut upright = None;
        if fill.upright && (area.angle != 0 || area.flips != [false; 2]) {
            let (cos, sin) = Rotation::new(area.angle).apply(1., 0., 0., 0.);
            let [x, y] = area.flips.map(|flip| if flip { -1. } else { 1. });
            covered = [w * cos.abs() + h * sin.abs(), w * sin.abs() + h * cos.abs()];
            let [a, b, c, d] = [x * cos, -y * sin, x * sin, y * cos];
            let [u, v] = covered;
            upright = Some([
                a,
                b,
                c,
                d,
                (w - a * u - c * v) / 2.,
                (h - b * u - d * v) / 2.,
            ]);
        }
        let cells = [0, 1].map(|axis| cell(fill, axis, covered[axis]));
        let places = [0, 1].map(|axis| inside(fill, axis, cells[axis][1]));
        let sizes = [fill.data.width_px(), fill.data.height_px()];
        let samples = [0, 1].map(|axis| {
            let cuts = [fill.crop[axis], fill.crop[axis + 2]];
            image::cut(sizes[axis], cuts.map(|cut| cut.max(0).unsigned_abs()))
        });
        let lengths = places.map(|[low, high]| high - low);
        let image = image::embed(out, &fill.data, samples, lengths, &[], fonts, |_| invalid)?;
        let PictureCover::Tiled(tiles) = fill.cover else {
            page.picture(image.0);
            if let Some([a, b, c, d, e, f]) = upright {
                let [a, b, c, d] = [a, b, c, d].map(real);
                let [e, f] = [e, f].map(points);
                writeln!(page.content, "{a} {b} {c} {d} {e} {f} cm")?;
            }
            let shifted = [0, 1].map(|axis| places[axis].map(|at| cells[axis][0] + at));
            return draw(&mut page.content, image, shifted);
        };
        let copies = [0, 1].map(|axis| {
            let [low, high] = places[axis];
            let far = 2. * cells[axis][1];
            let count = 1 + usize::from(tiles.mirrored[axis]);
            [[low, high], [far - low, far - high]]
                .into_iter()
                .take(count)
        });
        let mut content = String::new();
        let [columns, rows] = copies.clone();
        for y in rows {
            for x in columns.clone() {
                draw(&mut content, image, [x, y])?;
            }
        }
        let [width, height] = [0, 1].map(|axis| points(cells[axis][1] * copies[axis].len() as f64));
        // Patterns ignore the transform of the shape (ISO 32000-1 8.7.3.1).
        let [a, b, c, d, e, f] = match upright {
            None => area.place,
            Some(back) => joined(back, area.place),
        };
        let [[x, _], [y, _]] = cells;
        let point = |emu: f64| emu / EMU_PER_PT as f64;
        let [across, down, left, top] = self.slide;
        let matrix = [
            a * across,
            -b * down,
            c * across,
            -d * down,
            left + point(a * x + c * y + e) * across,
            top - point(b * x + d * y + f) * down,
        ];
        let id = image.0;
        let attrs = format!(
            " /Type /Pattern /PatternType 1 /PaintType 1 /TilingType 2 /BBox [0 0 {width} {height}] /XStep {width} /YStep {height} /Resources << /XObject << /Im{id} {id} 0 R >> >> /Matrix [{}]",
            matrix.map(real).join(" ")
        );
        let pattern = out.text(&attrs, content.as_bytes())?;
        write!(self.patterns, " /P{pattern} {pattern} 0 R")?;
        let [w, h] = [w, h].map(points);
        writeln!(
            page.content,
            "/Pattern cs /P{pattern} scn\n0 0 {w} {h} re f"
        )?;
        Ok(())
    }
}

/// The first matrix, then the second.
fn joined([a, b, c, d, e, f]: [f64; 6], [p, q, r, s, t, u]: [f64; 6]) -> [f64; 6] {
    [
        a * p + b * r,
        a * q + b * s,
        c * p + d * r,
        c * q + d * s,
        e * p + f * r + t,
        e * q + f * s + u,
    ]
}
