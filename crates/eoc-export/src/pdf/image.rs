use super::{Id, PdfError, PdfPictures, Result, Writer, points};
use eoc_doc::{OutputPage, PrintedImage};
use eoc_model::{Crop, DrawingStyle, Model, Object, Picture, PictureData, Shape};
use eoc_render::{ImageError, ImagePage, Rotation, decode_image_with_fonts};
use eoc_text::Fonts;
use std::fmt::Write;
use std::ops::Range;

mod reduced;
mod stored;
#[cfg(test)]
mod tests;

pub(super) use stored::Stored;

type Point = [f64; 2];

struct Transform {
    origin: Point,
    right: Point,
    down: Point,
}

impl Transform {
    fn new(image: &PrintedImage, style: &DrawingStyle) -> Self {
        let (cos, sin) = Rotation::new(style.angle).apply(1., 0., 0., 0.);
        let sx = if style.flip_x { -1. } else { 1. };
        let sy = if style.flip_y { -1. } else { 1. };
        let right = [cos * sx, sin * sx];
        let down = [-sin * sy, cos * sy];
        let (w, h) = (image.width as f64 * 0.5, image.height as f64 * 0.5);
        let origin = [
            image.x as f64 + w - right[0] * w - down[0] * h,
            image.y as f64 + h - right[1] * w - down[1] * h,
        ];
        Self {
            origin,
            right,
            down,
        }
    }

    fn position(&self, [x, y]: Point) -> Point {
        std::array::from_fn(|i| self.origin[i] + self.right[i] * x + self.down[i] * y)
    }

    fn aligned(&self) -> bool {
        self.right[0] == 0. || self.right[1] == 0.
    }

    // ISO 32000-1 §§8.3.3 and 8.9.4. The image unit square starts at its lower left in PDF.
    fn matrix(&self, x: &Axis, y: &Axis, height: f64) -> [f64; 6] {
        let [left, bottom] = self.position([x.start, y.start + y.size]);
        [
            self.right[0] * x.size,
            -self.right[1] * x.size,
            -self.down[0] * y.size,
            self.down[1] * y.size,
            left,
            height - bottom,
        ]
    }

    // Intersect in the unflipped picture coordinate system, where the source crop is rectangular.
    fn visible(&self, size: Point, page: Point) -> Vec<Point> {
        let [w, h] = size;
        if self.aligned() {
            let projected = |direction: Point, size: f64| {
                let i = usize::from(direction[0] == 0.);
                let start = if direction[i] > 0. {
                    -self.origin[i]
                } else {
                    self.origin[i] - page[i]
                };
                start.max(0.)..(start + page[i]).min(size)
            };
            let x = projected(self.right, w);
            let y = projected(self.down, h);
            if x.is_empty() || y.is_empty() {
                return Vec::new();
            }
            return vec![
                [x.start, y.start],
                [x.end, y.start],
                [x.end, y.end],
                [x.start, y.end],
            ];
        }
        let mut vertices = vec![[0., 0.], [w, 0.], [w, h], [0., h]];
        let mut output = Vec::with_capacity(8);
        for (i, edge, direction) in [
            (0, 0., 1.),
            (0, page[0], -1.),
            (1, 0., 1.),
            (1, page[1], -1.),
        ] {
            let Some(mut prev) = vertices.last().copied() else {
                break;
            };
            let distance = |v| (self.position(v)[i] - edge) * direction;
            let mut before = distance(prev);
            output.clear();
            for &v in &vertices {
                let after = distance(v);
                if before < 0. && after > 0. || before > 0. && after < 0. {
                    let t = before / (before - after);
                    output.push(std::array::from_fn(|k| prev[k] + (v[k] - prev[k]) * t));
                }
                if after >= 0. {
                    output.push(v);
                }
                prev = v;
                before = after;
            }
            std::mem::swap(&mut vertices, &mut output);
        }
        vertices
    }

    fn clip(&self, vertices: &[Point], page: Point) -> Result<Option<String>> {
        if vertices.len() < 3 {
            return Ok(None);
        }
        let mapped: Vec<_> = vertices
            .iter()
            .map(|&point| {
                let [x, y] = self.position(point);
                [x.clamp(0., page[0]), (page[1] - y).clamp(0., page[1])]
            })
            .collect();
        let [a, b] = mapped[0];
        if mapped[1..].windows(2).all(|pair| {
            let [[x, y], [u, v]] = [pair[0], pair[1]];
            (x - a) * (v - b) == (y - b) * (u - a)
        }) {
            return Ok(None);
        }
        if self.aligned() {
            let [x, y] = ranges(&mapped);
            return Ok(Some(format!(
                "{} {} {} {} re W n\n",
                points(x.start),
                points(y.start),
                points(x.end - x.start),
                points(y.end - y.start)
            )));
        }
        let mut clip = format!("{} {} m\n", points(a), points(b));
        for &[x, y] in &mapped[1..] {
            writeln!(clip, "{} {} l", points(x), points(y))?;
        }
        clip.push_str("h W n\n");
        Ok(Some(clip))
    }
}

fn ranges(vertices: &[Point]) -> [Range<f64>; 2] {
    std::array::from_fn(|i| {
        vertices
            .iter()
            .fold(f64::INFINITY..f64::NEG_INFINITY, |range, p| {
                range.start.min(p[i])..range.end.max(p[i])
            })
    })
}

struct Axis {
    samples: Range<usize>,
    start: f64,
    size: f64,
}

// A rotated clipping edge can land a few floating-point units either side of an exact sample edge.
fn sample_edge(value: f64, extent: usize) -> f64 {
    let integer = value.round();
    if (value - integer).abs() <= 32. * f64::EPSILON * extent as f64 {
        integer
    } else {
        value
    }
}

/// The samples that are left between two cuts. Word, Excel and PowerPoint 16.0.20625 round the
/// start and the length, and stretch the result over the whole frame.
pub(super) fn cut(pixels: u32, [first, last]: [u32; 2]) -> Range<usize> {
    let count = |share: u32| {
        let exact = f64::from(pixels) * f64::from(share) / f64::from(Crop::SCALE);
        exact.round_ties_even() as usize
    };
    let all = pixels as usize;
    let start = count(first).min(all.saturating_sub(1));
    start..(start + count(Crop::SCALE - first - last).max(1)).min(all)
}

// Places the visible samples exactly, including half-EMU quarter turns.
fn axis(size: i64, kept: Range<usize>, visible: Range<f64>, aligned: bool) -> Result<Axis> {
    let full = i128::from(size);
    let span = kept.len() as i128;
    let offset = kept.start as i128 * full;
    if span == 0 {
        return Err(PdfError::InvalidStructure);
    }
    let sample = |at: f64, upper: bool| -> usize {
        let at = at.clamp(0., size as f64);
        if aligned || at == 0. || at == size as f64 {
            let n = 2 * offset + (at * 2.) as i128 * span;
            let d = 2 * full;
            ((n + if upper { d - 1 } else { 0 }) / d) as usize
        } else {
            let raw = sample_edge((offset as f64 + at * span as f64) / full as f64, kept.end);
            (if upper { raw.ceil() } else { raw.floor() }) as usize
        }
    };
    let samples = sample(visible.start, false)..sample(visible.end, true);
    if samples.is_empty() || samples.end > kept.end {
        return Err(PdfError::ResourceLimit);
    }
    let start = (samples.start as i128 * full - offset) as f64 / span as f64;
    let size = samples.len() as f64 * full as f64 / span as f64;
    Ok(Axis {
        samples,
        start,
        size,
    })
}

// A diagonal page edge can leave entirely invisible samples inside the rectangular image stream.
fn row_span(vertices: &[Point], row: usize, width: usize) -> Range<usize> {
    let Some(&last) = vertices.last() else {
        return 0..width;
    };
    let (top, bottom) = (row as f64, (row + 1) as f64);
    let mut lo = width as f64;
    let mut hi = 0f64;
    let mut include = |x: f64| {
        lo = lo.min(x);
        hi = hi.max(x);
    };
    let [mut x0, mut y0] = last;
    for &[x, y] in vertices {
        if (top..=bottom).contains(&y) {
            include(x);
        }
        for edge in [top, bottom] {
            if y.min(y0) < edge && edge < y.max(y0) {
                include(x0 + (x - x0) * ((edge - y0) / (y - y0)));
            }
        }
        (x0, y0) = (x, y);
    }
    sample_edge(lo, width).floor() as usize..sample_edge(hi, width).ceil() as usize
}

/// Colors and coverage of a picture, row by row. Invisible samples are black.
struct Samples {
    size: [usize; 2],
    rgb: Vec<u8>,
    alpha: Vec<u8>,
    opaque: bool,
}

impl Samples {
    fn room(size: [usize; 2], len: usize) -> Result<Self> {
        let mut rgb = Vec::new();
        let mut alpha = Vec::new();
        rgb.try_reserve_exact(len.checked_mul(3).ok_or(PdfError::ResourceLimit)?)
            .map_err(|_| PdfError::ResourceLimit)?;
        alpha
            .try_reserve_exact(len)
            .map_err(|_| PdfError::ResourceLimit)?;
        Ok(Self {
            size,
            rgb,
            alpha,
            opaque: true,
        })
    }

    fn push(&mut self, [r, g, b, a]: [u8; 4]) {
        self.rgb
            .extend_from_slice(&if a == 0 { [0; 3] } else { [r, g, b] });
        self.alpha.push(a);
        self.opaque &= a == 255;
    }
}

fn pixels(
    out: &mut Writer<'_>,
    page: ImagePage,
    [x, y]: &[Range<usize>; 2],
    visible: &[Point],
) -> Result<Samples> {
    let [width, height] = [x.len(), y.len()];
    let len = width.checked_mul(height).ok_or(PdfError::ResourceLimit)?;
    let mut made = Samples::room([width, height], len)?;
    let source = page.rgba.as_chunks::<4>().0;
    for row in y.clone() {
        if row.is_multiple_of(128) {
            out.check()?;
        }
        let first = row * page.width as usize + x.start;
        let coverage = row_span(visible, row - y.start, width);
        for (index, &[r, g, b, a]) in source[first..first + width].iter().enumerate() {
            if index != 0 && index.is_multiple_of(65536) {
                out.check()?;
            }
            made.push([r, g, b, if coverage.contains(&index) { a } else { 0 }]);
        }
    }
    Ok(made)
}

fn attributes([width, height]: [usize; 2], space: &str, bits: u8) -> String {
    let smooth = bits > 1;
    format!(
        " /Type /XObject /Subtype /Image /Width {width} /Height {height} /BitsPerComponent {bits} /Interpolate {smooth} /ColorSpace /{space}"
    )
}

fn mask(out: &mut Writer<'_>, made: &Samples) -> Result<String> {
    if made.opaque {
        return Ok(String::new());
    }
    let attrs = attributes(made.size, "DeviceGray", 8);
    let id = samples(out, &attrs, &made.alpha, made.size[0], 1)?;
    Ok(format!(" /SMask {id} 0 R"))
}

/// One bit for each sample of a picture in pure black and white. Every row fills whole bytes.
fn bits(made: &Samples) -> Option<Vec<u8>> {
    let colors = made.rgb.as_chunks::<3>().0;
    let plain = |color: &[u8; 3]| matches!(color, [0, 0, 0] | [255, 255, 255]);
    colors.iter().all(plain).then(|| {
        let rows = colors.chunks(made.size[0].max(1));
        rows.flat_map(|row| row.chunks(8))
            .map(|part| {
                (0..)
                    .zip(part)
                    .fold(0, |byte, (i, color)| byte | (color[0] & 128) >> i)
            })
            .collect()
    })
}

fn store(out: &mut Writer<'_>, made: &Samples) -> Result<Id> {
    let mask = mask(out, made)?;
    if let Some(bits) = bits(made) {
        return out.text(&(attributes(made.size, "DeviceGray", 1) + &mask), &bits);
    }
    let attrs = attributes(made.size, "DeviceRGB", 8) + &mask;
    samples(out, &attrs, &made.rgb, made.size[0], 3)
}

/// One color that shows with this coverage.
pub(super) fn tinted(
    out: &mut Writer<'_>,
    size: [u32; 2],
    coverage: &[u8],
    color: [u8; 3],
) -> Result<Id> {
    let size = size.map(|n| n as usize);
    let attrs = attributes(size, "DeviceGray", 8);
    let mask = samples(out, &attrs, coverage, size[0], 1)?;
    let attrs = attributes([1, 1], "DeviceRGB", 8) + &format!(" /SMask {mask} 0 R");
    samples(out, &attrs, &color, 1, 3)
}

fn samples(
    out: &mut Writer<'_>,
    attrs: &str,
    data: &[u8],
    width: usize,
    colors: usize,
) -> Result<Id> {
    match stored::packed(out, data, width, colors)? {
        Some((filter, packed)) => out.stream(&format!("{attrs}{filter}"), &packed),
        None => out.stream(attrs, data),
    }
}

/// A photograph that is shown whole keeps its own data. A cut one would take its hidden part along.
fn photograph(data: &PictureData, [x, y]: &[Range<usize>; 2]) -> Option<stored::Photograph> {
    let whole =
        (x.clone(), y.clone()) == (0..data.width_px() as usize, 0..data.height_px() as usize);
    whole.then(|| stored::photograph(data.bytes())).flatten()
}

fn jpeg(out: &mut Writer<'_>, size: [usize; 2], gray: bool, mask: &str, data: &[u8]) -> Result<Id> {
    let space = if gray { "DeviceGray" } else { "DeviceRGB" };
    let attrs = attributes(size, space, 8) + mask + " /Filter /DCTDecode";
    out.stream(&attrs, data)
}

/// Writes at most `size` samples, as JPEG where no lossless form or data at hand is smaller.
fn reduced(
    out: &mut Writer<'_>,
    made: Samples,
    size: [usize; 2],
    own: Option<stored::Photograph>,
) -> Result<(Id, Option<&'static str>)> {
    let own = own.filter(|_| made.size == size);
    let mut made = match made.size == size {
        true => made,
        false => reduced::shrink(out, &made, size)?,
    };
    out.check()?;
    if bits(&made).is_some() {
        return Ok((store(out, &made)?, None));
    }
    let exact = stored::packed(out, &made.rgb, size[0], 3)?;
    let exact = exact.map_or(made.rgb.len(), |(_, data)| data.len());
    let Some((data, gray)) = reduced::jpeg(&mut made) else {
        return Ok((store(out, &made)?, None));
    };
    if let Some(own) = own.filter(|own| own.data.len() <= data.len().min(exact)) {
        let size = own.size.map(|side| side as usize);
        return Ok((jpeg(out, size, own.gray, "", &own.data)?, own.turn));
    }
    if exact <= data.len() {
        return Ok((store(out, &made)?, None));
    }
    let mask = mask(out, &made)?;
    Ok((jpeg(out, size, gray, &mask, &data)?, None))
}

/// A finished surface as an image object.
pub(super) fn surface(out: &mut Writer<'_>, page: &ImagePage) -> Result<Id> {
    straight(out, [page.width, page.height], &page.rgba)
}

/// Straight colours and their opacity as an image object.
pub(super) fn straight(out: &mut Writer<'_>, size: [u32; 2], rgba: &[u8]) -> Result<Id> {
    let pixels = rgba.as_chunks::<4>().0;
    let size = size.map(|side| side as usize);
    let mut made = Samples::room(size, pixels.len())?;
    for &pixel in pixels {
        made.push(pixel);
    }
    out.check()?;
    store(out, &made)
}

pub(super) struct Placed {
    pub(super) id: Id,
    pub(super) commands: String,
}

pub(super) fn place(
    out: &mut Writer<'_>,
    model: &Model,
    fonts: &Fonts,
    page: &OutputPage,
    image: &PrintedImage,
) -> Result<Option<Placed>> {
    let default = DrawingStyle::default();
    let style = model.drawing_style(image.object)?.unwrap_or(&default);
    place_in(
        out,
        model,
        fonts,
        page.physical,
        [page.width, page.height],
        image,
        style,
    )
}

pub(super) fn place_in(
    out: &mut Writer<'_>,
    model: &Model,
    fonts: &Fonts,
    physical: u32,
    dimensions: [i64; 2],
    image: &PrintedImage,
    style: &DrawingStyle,
) -> Result<Option<Placed>> {
    let object = image.object;
    let Object::Drawing(drawing) = model.object(object)? else {
        return Err(PdfError::Unsupported(object));
    };
    let Shape::Picture(source) = &drawing.shape else {
        return Err(PdfError::Unsupported(object));
    };
    picture(out, source, fonts, physical, dimensions, image, style)
}

/// `image` gives the place and the object that errors name.
pub(super) fn picture(
    out: &mut Writer<'_>,
    Picture { data, crop, .. }: &Picture,
    fonts: &Fonts,
    physical: u32,
    dimensions: [i64; 2],
    image: &PrintedImage,
    style: &DrawingStyle,
) -> Result<Option<Placed>> {
    out.check()?;
    let object = image.object;
    if image.width <= 0 || image.height <= 0 {
        return Err(PdfError::InvalidPage(physical));
    }
    if !style.transform_only() {
        return Err(PdfError::Unsupported(object));
    }
    if image.width > 1 << 52
        || image.height > 1 << 52
        || image.x.checked_add(image.width).is_none()
        || image.y.checked_add(image.height).is_none()
    {
        return Err(PdfError::ResourceLimit);
    }
    let transform = Transform::new(image, style);
    let extent = dimensions.map(|v| v as f64);
    let size = [image.width as f64, image.height as f64];
    let mut visible = transform.visible(size, extent);
    let Some(clip) = transform.clip(&visible, extent)? else {
        return Ok(None);
    };
    let [horizontal, vertical] = ranges(&visible);
    let aligned = transform.aligned();
    let x = axis(
        image.width,
        cut(data.width_px(), [crop.left(), crop.right()]),
        horizontal,
        aligned,
    )?;
    let y = axis(
        image.height,
        cut(data.height_px(), [crop.top(), crop.bottom()]),
        vertical,
        aligned,
    )?;
    if aligned
        || visible.len() == 4
            && visible
                .iter()
                .all(|&[u, v]| (u == 0. || u == size[0]) && (v == 0. || v == size[1]))
    {
        visible.clear();
    } else {
        for [u, v] in &mut visible {
            *u = sample_edge(
                (*u - x.start) * x.samples.len() as f64 / x.size,
                x.samples.len(),
            );
            *v = sample_edge(
                (*v - y.start) * y.samples.len() as f64 / y.size,
                y.samples.len(),
            );
        }
    }
    let samples = [x.samples.clone(), y.samples.clone()];
    let failed = |source| PdfError::Image { object, source };
    let (id, turn) = embed(
        out,
        data,
        samples,
        [x.size, y.size],
        &visible,
        fonts,
        failed,
    )?;
    let [a, b, c, d, e, f] = transform.matrix(&x, &y, extent[1]).map(points);
    let turn = turn.map_or(String::new(), |turn| format!("{turn} cm\n"));
    let commands = format!("q\n{clip}{a} {b} {c} {d} {e} {f} cm\n{turn}/Im{id} Do\nQ\n");
    Ok(Some(Placed { id, commands }))
}

/// Stores a part of a picture once for all places that show it, and names the matrix that turns
/// it upright. `lengths` is its extent in EMU, `visible` what a diagonal edge leaves of it.
pub(super) fn embed(
    out: &mut Writer<'_>,
    data: &PictureData,
    samples: [Range<usize>; 2],
    lengths: [f64; 2],
    visible: &[Point],
    fonts: &Fonts,
    failed: impl FnOnce(ImageError) -> PdfError,
) -> Result<(Id, Option<&'static str>)> {
    let full = [samples[0].len(), samples[1].len()];
    let fewer = out.pictures_as == PdfPictures::Reduced && !reduced::stays_sharp(data.bytes());
    let size = match fewer {
        true => [0, 1].map(|axis| reduced::target(full[axis], lengths[axis])),
        false => full,
    };
    if visible.is_empty() {
        let mut stored = out.pictures.iter();
        if let Some(known) = stored.find(|known| known.holds(data, &samples, size)) {
            return Ok((known.id, known.turn));
        }
    }
    let decoded = decode_image_with_fonts(data.bytes(), 0, fonts)
        .and_then(|decoded| {
            let same =
                (decoded.page.width, decoded.page.height) == (data.width_px(), data.height_px());
            same.then_some(decoded).ok_or(ImageError::DimensionMismatch)
        })
        .map_err(failed)?;
    out.check()?;
    let own = match visible.is_empty() {
        true => photograph(data, &samples),
        false => None,
    };
    let made = match own {
        Some(own) if !fewer => {
            let size = own.size.map(|side| side as usize);
            (jpeg(out, size, own.gray, "", &own.data)?, own.turn)
        }
        own => {
            let made = pixels(out, decoded.page, &samples, visible)?;
            match fewer {
                true => reduced(out, made, size, own)?,
                false => (store(out, &made)?, None),
            }
        }
    };
    if visible.is_empty() {
        let stored = Stored::new(data, samples, size, made);
        out.pictures.push(stored);
    }
    Ok(made)
}
