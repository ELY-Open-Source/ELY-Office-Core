use super::gradient::Gradient;
use super::*;
use eoc_model::Fill;
use eoc_model::memory::{self, Category};
use eoc_render::{
    DevicePoint, DeviceRect, DisplayList, Draw, EMU_PER_LOGICAL_PX, FillPicture, GlyphCanvas,
    Layout, Medium, Viewport, simd::Kernels,
};
use std::num::NonZeroU64;

pub(super) fn pixels(value: u64, dpi: Resolution) -> Result<u32> {
    dpi.pixels(value).ok_or(Error::Limit)
}

fn rect(bounds: SlideRect, dpi: Resolution) -> Result<DeviceRect> {
    let left = u64::try_from(bounds.left_emu).map_err(|_| Error::InvalidLayout)?;
    let top = u64::try_from(bounds.top_emu).map_err(|_| Error::InvalidLayout)?;
    let x = pixels(left, dpi)?;
    let y = pixels(top, dpi)?;
    let width = pixels(left + bounds.width_emu, dpi)? - x;
    let height = pixels(top + bounds.height_emu, dpi)? - y;
    if width == 0 || height == 0 {
        return Err(Error::InvalidResolution);
    }
    Ok(DeviceRect {
        x,
        y,
        width,
        height,
    })
}

pub(super) fn premultiply(mut rgba: [u8; 4]) -> [u8; 4] {
    Kernels::active().premultiply(&mut rgba);
    rgba
}

fn background(
    page: &mut ImagePage,
    area: DeviceRect,
    size: SlideSize,
    fill: &Fill,
    clip: DeviceRect,
    (fonts, medium): (&Fonts, Medium),
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<()> {
    let Some(part) = meet(area, clip) else {
        return Ok(());
    };
    let (width, height) = (area.width as usize, area.height as usize);
    let dx = size.width_emu as f64 / width as f64;
    let dy = size.height_emu as f64 / height as f64;
    let gradient = Gradient::new(fill, [size.width_emu, size.height_emu]);
    let picture = if let Fill::Picture(picture) = fill {
        let sides = [width as f64, height as f64];
        let found = FillPicture::new(
            picture,
            [sides, [1. / dx, 1. / dy]],
            [true; 2],
            fonts,
            medium,
        )?;
        let Some(found) = found else { return Ok(()) };
        Some(found)
    } else {
        None
    };
    let mut ink = Vec::new();
    let columns = part.width as usize;
    ink.try_reserve_exact(columns).map_err(|_| Error::Limit)?;
    match (fill, &gradient) {
        (_, Some(_)) | (Fill::Pattern { .. } | Fill::Picture(_), _) => ink.resize(columns, [0; 4]),
        (Fill::Solid(value), None) => ink.resize(columns, premultiply(*value)),
        _ => return Err(Error::InvalidLayout),
    }
    let kernels = Kernels::active();
    let (left, top) = (part.x - area.x, part.y - area.y);
    for row in 0..part.height {
        if row.is_multiple_of(64) {
            checkpoint(cancelled)?;
        }
        let at = offset(page, part.x, part.y + row);
        if let Some(g) = &gradient {
            let y = f64::from(top + row) + 0.5;
            for (x, color) in (left..).zip(&mut ink) {
                *color = g.sample((f64::from(x) + 0.5) * dx, y * dy)?;
            }
            kernels.premultiply(ink.as_flattened_mut());
        } else if let Some(picture) = &picture {
            let y = f64::from(top + row) + 0.5;
            for (x, color) in (left..).zip(&mut ink) {
                *color = picture.at([f64::from(x) + 0.5, y]);
            }
        } else if matches!(fill, Fill::Pattern { .. }) {
            let y = f64::from(top + row);
            for (x, color) in (left..).zip(&mut ink) {
                let at = |[u, v]: [f64; 2]| [(f64::from(x) + u) * dx, (y + v) * dy];
                *color = eoc_render::pattern_color(fill, at).ok_or(Error::InvalidLayout)?;
            }
            kernels.premultiply(ink.as_flattened_mut());
        }
        kernels.blend(&mut page.rgba[at..at + columns * 4], ink.as_flattened());
    }
    Ok(())
}

/// The smallest area with both areas.
pub(super) fn join(a: DeviceRect, b: DeviceRect) -> DeviceRect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    DeviceRect {
        x,
        y,
        width: (a.x + a.width).max(b.x + b.width) - x,
        height: (a.y + a.height).max(b.y + b.height) - y,
    }
}

fn meet(a: DeviceRect, b: DeviceRect) -> Option<DeviceRect> {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    let right = (a.x + a.width).min(b.x + b.width);
    let bottom = (a.y + a.height).min(b.y + b.height);
    (x < right && y < bottom).then(|| DeviceRect {
        x,
        y,
        width: right - x,
        height: bottom - y,
    })
}

/// Where a pixel of the page starts in its bytes.
fn offset(page: &ImagePage, x: u32, y: u32) -> usize {
    (y as usize * page.width as usize + x as usize) * 4
}

/// Blends the part of premultiplied pixels that lies in `clip`. Their area is `place`.
fn stamp(
    page: &mut ImagePage,
    place: DeviceRect,
    pixels: &[u8],
    clip: DeviceRect,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<()> {
    let Some(part) = meet(place, clip) else {
        return Ok(());
    };
    let kernels = Kernels::active();
    let length = part.width as usize * 4;
    for row in 0..part.height {
        if row.is_multiple_of(128) {
            checkpoint(cancelled)?;
        }
        let line = (part.y - place.y + row) as usize * place.width as usize;
        let from = (line + (part.x - place.x) as usize) * 4;
        let at = offset(page, part.x, part.y + row);
        kernels.blend(
            &mut page.rgba[at..at + length],
            &pixels[from..from + length],
        );
    }
    Ok(())
}

/// Device pixels that any command of the list can change.
pub(super) fn covered(list: &DisplayList) -> Option<DeviceRect> {
    let viewport = list.key().viewport;
    let commands = list.commands().iter();
    commands
        .filter_map(|command| command.device_bounds(viewport))
        .reduce(join)
}

/// Every pixel is one premultiplied color.
pub(super) fn plain(
    count: usize,
    color: [u8; 4],
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<Vec<u8>> {
    let (mut pixels, room) = memory::vector(Category::Tiles, count)?;
    memory::pledge(room);
    while pixels.len() < count {
        checkpoint(cancelled)?;
        pixels.resize((pixels.len() + 1_048_576).min(count), color);
    }
    Ok(pixels.into_flattened())
}

/// Makes a part of an opaque picture white again.
pub(super) fn clear(page: &mut ImagePage, part: DeviceRect) {
    for row in 0..part.height {
        let at = offset(page, part.x, part.y + row);
        page.rgba[at..at + part.width as usize * 4].fill(255);
    }
}

fn drawing_tiles(
    list: &DisplayList,
    page: &mut ImagePage,
    area: DeviceRect,
    clip: DeviceRect,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<()> {
    let on_page = |inner: DeviceRect| DeviceRect {
        x: area.x + inner.x,
        y: area.y + inner.y,
        ..inner
    };
    let Some(part) = covered(list).and_then(|inner| meet(on_page(inner), clip)) else {
        return Ok(());
    };
    let (x, top, width, height) = (part.x - area.x, part.y - area.y, part.width, part.height);
    let band = (1_048_576 / width).clamp(1, 128);
    for y in (top..top + height).step_by(band as usize) {
        checkpoint(cancelled)?;
        let tile = list.paint(
            DeviceRect {
                x,
                y,
                width,
                height: band.min(top + height - y),
            },
            LIMIT,
        )?;
        let place = on_page(tile.area());
        stamp(page, place, tile.pixels(), clip, cancelled)?;
    }
    Ok(())
}

pub(super) fn subrect(area: DeviceRect, size: SlideSize, rect: SlideRect) -> Result<DeviceRect> {
    let axis = |start: i64, span: u64, full: u64, pixels: u32| {
        let edge = |value: u64| ((value * u64::from(pixels) + full / 2) / full) as u32;
        let x = edge(start as u64);
        (x, edge(start as u64 + span) - x)
    };
    let (x, width) = axis(rect.left_emu, rect.width_emu, size.width_emu, area.width);
    let (y, height) = axis(rect.top_emu, rect.height_emu, size.height_emu, area.height);
    if width == 0 || height == 0 {
        return Err(Error::InvalidResolution);
    }
    Ok(DeviceRect {
        x: area.x + x,
        y: area.y + y,
        width,
        height,
    })
}

/// Premultiplied pixels of a table or chart and their place in the slide's area.
pub(super) fn structured(
    area: DeviceRect,
    size: SlideSize,
    item: &scene::Item,
    fonts: &Fonts,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<(DeviceRect, Vec<u8>)> {
    let scene::Ink::Structured(data) = &item.ink else {
        return Err(Error::InvalidLayout);
    };
    let place = subrect(area, size, item.bounds)?;
    let DeviceRect { width, height, .. } = place;
    let mut image = data.image(fonts, width, height, cancelled)?;
    let stride = width as usize * 4;
    if image.width != width
        || image.height != height
        || image.rgba.len() != stride * height as usize
    {
        return Err(Error::InvalidLayout);
    }
    for rows in image.rgba.chunks_mut(stride * 128) {
        checkpoint(cancelled)?;
        Kernels::active().premultiply(rows);
    }
    Ok((place, image.rgba))
}

/// The part of a slide's scene to draw, in its original order.
pub(super) struct Scenery<'a> {
    pub snapshot: &'a Snapshot,
    pub size: SlideSize,
    pub background: Option<&'a Fill>,
    pub fields: &'a [scene::Field],
    pub roots: &'a [scene::Root],
    pub items: &'a [scene::Item],
    pub medium: Medium,
}

impl Scenery<'_> {
    /// Prepares the drawings between tables and charts, which are painted one run after another.
    /// `last` are the lists of an earlier picture in the same area and what changed since then.
    pub fn lists(
        &self,
        fonts: &mut Fonts,
        area: DeviceRect,
        last: (&[DisplayList], &BTreeSet<ObjectId>),
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Vec<DisplayList>> {
        let size = self.size;
        let layout = Layout {
            content_width_emu: NonZeroU64::new(size.width_emu).ok_or(Error::InvalidLayout)?,
            content_height_emu: NonZeroU64::new(size.height_emu).ok_or(Error::InvalidLayout)?,
        };
        let scale = (f64::from(area.width) / size.width_emu as f64)
            .min(f64::from(area.height) / size.height_emu as f64);
        let zoom = scale * EMU_PER_LOGICAL_PX as f64;
        let viewport = Viewport::new(area.width, area.height, zoom, 1.)?;
        let runs = self
            .roots
            .split(|root| matches!(root, scene::Root::Structured(_)));
        let mut lists = Vec::new();
        for (index, run) in runs.enumerate() {
            checkpoint(cancelled)?;
            let draws = run.iter().filter_map(|root| match root {
                scene::Root::Drawing(id) => Some(Draw::Drawing {
                    id: *id,
                    angle: 0,
                    rgba: [0, 0, 0, 255],
                }),
                scene::Root::Structured(_) => None,
            });
            let draws: Vec<_> = draws.collect();
            lists.push(match last.0.get(index) {
                Some(base) => DisplayList::next(base, self.snapshot, &draws, fonts, |id| {
                    !last.1.contains(&id)
                })?,
                None => DisplayList::drawn_for(
                    self.medium,
                    self.snapshot,
                    0,
                    layout,
                    viewport,
                    &draws,
                    fonts,
                )?,
            });
        }
        Ok(lists)
    }

    /// Paints what lies in `clip`. `area` is the place of the whole slide on the page.
    pub fn paint(
        &self,
        lists: &[DisplayList],
        fonts: &mut Fonts,
        page: &mut ImagePage,
        (area, clip): (DeviceRect, DeviceRect),
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<()> {
        let size = self.size;
        if let Some(fill) = self.background {
            background(
                page,
                area,
                size,
                fill,
                clip,
                (fonts, self.medium),
                cancelled,
            )?;
        }
        for field in self.fields {
            checkpoint(cancelled)?;
            let place = subrect(area, size, field.bounds)?;
            if meet(place, clip).is_none() {
                continue;
            }
            let field_size = SlideSize {
                width_emu: field.bounds.width_emu,
                height_emu: field.bounds.height_emu,
            };
            if let Some(fill) = &field.content.style.fill {
                background(
                    page,
                    place,
                    field_size,
                    fill,
                    clip,
                    (fonts, self.medium),
                    cancelled,
                )?;
            }
            let mut canvas = GlyphCanvas::new(place.width, place.height, LIMIT)?;
            let layout = eoc_render::layout_slide_text(fonts, &field.content)?;
            canvas.slide_text(fonts, &field.content, layout, [0, 0, 0, 255])?;
            stamp(page, place, canvas.premultiplied_rgba(), clip, cancelled)?;
        }
        let mut tables = self.roots.iter().filter_map(|root| match root {
            scene::Root::Structured(index) => Some(&self.items[*index]),
            scene::Root::Drawing(_) => None,
        });
        for list in lists {
            checkpoint(cancelled)?;
            drawing_tiles(list, page, area, clip, cancelled)?;
            let Some(item) = tables.next() else {
                continue;
            };
            if meet(subrect(area, size, item.bounds)?, clip).is_none() {
                continue;
            }
            let (drawn, _room) = memory::collect(|| structured(area, size, item, fonts, cancelled));
            let (place, pixels) = drawn?;
            stamp(page, place, &pixels, clip, cancelled)?;
        }
        Ok(())
    }
}

pub(super) fn scenery(
    scene: &Scenery<'_>,
    fonts: &mut Fonts,
    page: &mut ImagePage,
    bounds: SlideRect,
    dpi: Resolution,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<()> {
    checkpoint(cancelled)?;
    let area = rect(bounds, dpi)?;
    let lists = scene.lists(fonts, area, (&[], &BTreeSet::new()), cancelled)?;
    scene.paint(&lists, fonts, page, (area, area), cancelled)
}

pub(super) fn render(
    output: &mut Output<'_>,
    index: usize,
    dpi: Resolution,
    (background, medium): ([u8; 4], Medium),
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<ImagePage> {
    checkpoint(cancelled)?;
    let page = output.pages.get(index).ok_or(Error::InvalidRange)?;
    let width = pixels(page.size.width_emu, dpi)?;
    let height = pixels(page.size.height_emu, dpi)?;
    if width == 0 || height == 0 {
        return Err(Error::InvalidResolution);
    }
    let count = u64::from(width) * u64::from(height);
    if count > (LIMIT / 4) as u64 {
        return Err(Error::Limit);
    }
    let initial = page
        .background
        .map_or_else(|| premultiply(background), |[r, g, b]| [r, g, b, 255]);
    let mut image = ImagePage {
        width,
        height,
        rgba: plain(count as usize, initial, cancelled)?,
    };
    for i in 0..page.slides.len() {
        let position = output.pages[index].slides[i];
        let scene = &output.scenes[&position.slide];
        let whole = Scenery {
            snapshot: output.snapshot,
            size: output.size,
            background: scene.background.as_ref(),
            fields: &scene.fields,
            roots: &scene.roots,
            items: &scene.items,
            medium,
        };
        scenery(
            &whole,
            output.fonts,
            &mut image,
            position.bounds,
            dpi,
            cancelled,
        )?;
    }
    let page = &output.pages[index];
    let mut lines = page
        .header
        .iter()
        .chain(page.annotations.values().flatten())
        .chain(&page.footer)
        .peekable();
    if lines.peek().is_some() {
        let mut canvas = GlyphCanvas::new(width, height, LIMIT)?;
        let scale = dpi.scale();
        for line in lines {
            checkpoint(cancelled)?;
            let [r, g, b] = line.color;
            canvas.line(
                output.fonts,
                &line.line,
                DevicePoint {
                    x: line.x as f64 * scale,
                    y: line.baseline as f64 * scale,
                },
                scale,
                0,
                [r, g, b, 255],
            )?;
        }
        Kernels::active().blend(&mut image.rgba, canvas.premultiplied_rgba());
    }
    // Nothing drawn over an opaque page can make it transparent.
    if initial[3] != 255 {
        for pixels in image.rgba.chunks_mut(4 * 1_048_576) {
            checkpoint(cancelled)?;
            Kernels::active().straighten(pixels);
        }
    }
    checkpoint(cancelled)?;
    Ok(image)
}
