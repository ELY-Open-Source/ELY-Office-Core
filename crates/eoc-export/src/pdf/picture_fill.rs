//! Pictures as fills: the whole picture is embedded once and laid into the clipped area.
use super::vector::Paints;
use super::*;
use eoc_model::{PictureCover, PictureFill};
use eoc_render::{Rotation, decode_image_with_fonts};
use eoc_text::Fonts;

/// More tiles than this would be finer than any paper shows.
const MOST: f64 = 250_000.;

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

impl Paints {
    /// The caller has clipped the page to the area, whose corner is the origin. `turn` is how the
    /// area lies on the slide.
    pub(super) fn pictured(
        &mut self,
        out: &mut Writer<'_>,
        page: &mut Page,
        fill: &PictureFill,
        ([width, height], angle, flips): ([u64; 2], i32, [bool; 2]),
        fonts: &Fonts,
        invalid: PdfError,
    ) -> Result<()> {
        let bytes = fill.data.bytes();
        let key = (bytes.as_ptr() as usize, bytes.len());
        let id = if let Some(id) = self.pictures.get(&key) {
            *id
        } else {
            let image = decode_image_with_fonts(bytes, 0, fonts).map_err(|_| invalid)?;
            let size = [image.page.width, image.page.height];
            let id = image::colored(out, size, &image.page.rgba)?;
            self.pictures.insert(key, id);
            id
        };
        page.picture(id);
        let mut area = [width as f64, height as f64];
        let turned = fill.upright && (angle != 0 || flips != [false; 2]);
        if turned {
            let (cos, sin) = Rotation::new(angle).apply(1., 0., 0., 0.);
            let [w, h] = area;
            let [x, y] = flips.map(|flip| if flip { -1. } else { 1. });
            area = [w * cos.abs() + h * sin.abs(), w * sin.abs() + h * cos.abs()];
            let [a, b, c, d] = [x * cos, -y * sin, x * sin, y * cos];
            let shift = |p: f64, q: f64, middle: f64| {
                points(middle / 2. - p * area[0] / 2. - q * area[1] / 2.)
            };
            writeln!(
                page.content,
                "{} {} {} {} {} {} cm",
                real(a),
                real(b),
                real(c),
                real(d),
                shift(a, c, w),
                shift(b, d, h)
            )?;
        }
        let tiled = match fill.cover {
            PictureCover::Stretched(_) => None,
            PictureCover::Tiled(tiles) => Some(tiles.mirrored),
        };
        let cells = [0, 1].map(|axis| cell(fill, axis, area[axis]));
        let runs = [0, 1].map(|axis| {
            let [start, size] = cells[axis];
            match tiled {
                Some(_) => [
                    (-start / size).floor(),
                    ((area[axis] - start) / size).ceil() - 1.,
                ],
                None => [0., 0.],
            }
        });
        if (0..2)
            .map(|axis| runs[axis][1] - runs[axis][0] + 1.)
            .product::<f64>()
            > MOST
        {
            return Err(PdfError::ResourceLimit);
        }
        let cuts = [0, 1].map(|axis| PictureFill::span(fill.crop, axis));
        for row in runs[1][0] as i64..=runs[1][1] as i64 {
            for column in runs[0][0] as i64..=runs[0][1] as i64 {
                // From and to along each axis: the cell, then the whole picture.
                let places = [(0, column), (1, row)].map(|(axis, index)| {
                    let [start, size] = cells[axis];
                    let low = start + index as f64 * size;
                    let [cut, end] = cuts[axis];
                    let whole = size / (1. - cut - end);
                    if tiled.is_some_and(|flip| flip[axis]) && index.rem_euclid(2) == 1 {
                        let high = low + size + cut * whole;
                        [[low, low + size], [high, high - whole]]
                    } else {
                        let first = low - cut * whole;
                        [[low, low + size], [first, first + whole]]
                    }
                });
                let [[across, x], [down, y]] = places;
                page.content.push_str("q\n");
                if fill.crop.iter().any(|&side| side > 0) {
                    writeln!(
                        page.content,
                        "{} {} {} {} re W n",
                        points(across[0]),
                        points(down[0]),
                        points(across[1] - across[0]),
                        points(down[1] - down[0])
                    )?;
                }
                // The rows of a picture in a PDF begin at the top of its unit square.
                writeln!(
                    page.content,
                    "{} 0 0 {} {} {} cm\n/Im{id} Do\nQ",
                    points(x[1] - x[0]),
                    points(y[0] - y[1]),
                    points(x[0]),
                    points(y[1])
                )?;
            }
        }
        Ok(())
    }
}
