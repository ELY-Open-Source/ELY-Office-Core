use super::gradient::Gradient;
use super::*;
use eoc_model::Fill;
use eoc_model::memory::{self, Category};
use eoc_render::{
    DevicePoint, DeviceRect, DisplayList, Draw, EMU_PER_LOGICAL_PX, GlyphCanvas, Layout, Viewport,
    simd::Kernels,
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
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<()> {
    let width = area.width as usize;
    let height = area.height as usize;
    let dx = size.width_emu as f64 / width as f64;
    let dy = size.height_emu as f64 / height as f64;
    let gradient = Gradient::new(fill, [size.width_emu, size.height_emu]);
    let mut ink = Vec::new();
    ink.try_reserve_exact(width).map_err(|_| Error::Limit)?;
    match (fill, &gradient) {
        (_, Some(_)) => ink.resize(width, [0; 4]),
        (Fill::Solid(value), None) => ink.resize(width, premultiply(*value)),
        _ => return Err(Error::InvalidLayout),
    }
    let kernels = Kernels::active();
    for y in 0..height {
        if y.is_multiple_of(64) {
            checkpoint(cancelled)?;
        }
        let at = ((area.y as usize + y) * page.width as usize + area.x as usize) * 4;
        if let Some(g) = &gradient {
            for (x, color) in ink.iter_mut().enumerate() {
                *color = g.sample((x as f64 + 0.5) * dx, (y as f64 + 0.5) * dy)?;
            }
            kernels.premultiply(ink.as_flattened_mut());
        }
        kernels.blend(&mut page.rgba[at..at + width * 4], ink.as_flattened());
    }
    Ok(())
}

/// Device pixels that any command of the list can change.
pub(super) fn covered(list: &DisplayList) -> Option<DeviceRect> {
    let viewport = list.key().viewport;
    let areas = list
        .commands()
        .iter()
        .filter_map(|command| command.device_bounds(viewport));
    areas.reduce(|a, b| {
        let (x, y) = (a.x.min(b.x), a.y.min(b.y));
        DeviceRect {
            x,
            y,
            width: (a.x + a.width).max(b.x + b.width) - x,
            height: (a.y + a.height).max(b.y + b.height) - y,
        }
    })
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

fn drawing_tiles(
    list: &DisplayList,
    page: &mut ImagePage,
    area: DeviceRect,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<()> {
    let Some(DeviceRect {
        x,
        y: top,
        width,
        height,
    }) = covered(list)
    else {
        return Ok(());
    };
    let stride = width as usize * 4;
    let band = (1_048_576 / width).clamp(1, 128);
    let kernels = Kernels::active();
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
        for (i, src) in tile.pixels().chunks(stride).enumerate() {
            let at =
                (((area.y + y) as usize + i) * page.width as usize + (area.x + x) as usize) * 4;
            kernels.blend(&mut page.rgba[at..at + stride], src);
        }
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

fn structure(
    page: &mut ImagePage,
    area: DeviceRect,
    size: SlideSize,
    item: &scene::Item,
    fonts: &Fonts,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<()> {
    let (drawn, _room) = memory::collect(|| structured(area, size, item, fonts, cancelled));
    let (DeviceRect { x, y, width, .. }, rgba) = drawn?;
    let stride = width as usize * 4;
    let kernels = Kernels::active();
    for (row, src) in rgba.chunks(stride).enumerate() {
        if row.is_multiple_of(128) {
            checkpoint(cancelled)?;
        }
        let at = ((y as usize + row) * page.width as usize + x as usize) * 4;
        kernels.blend(&mut page.rgba[at..at + stride], src);
    }
    Ok(())
}

/// The part of a slide's scene to draw, in its original order.
pub(super) struct Scenery<'a> {
    pub snapshot: &'a Snapshot,
    pub size: SlideSize,
    pub background: Option<&'a Fill>,
    pub fields: &'a [scene::Field],
    pub roots: &'a [scene::Root],
    pub items: &'a [scene::Item],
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
    let size = scene.size;
    let area = rect(bounds, dpi)?;
    let DeviceRect { width, height, .. } = area;
    let layout = Layout {
        content_width_emu: NonZeroU64::new(size.width_emu).ok_or(Error::InvalidLayout)?,
        content_height_emu: NonZeroU64::new(size.height_emu).ok_or(Error::InvalidLayout)?,
    };
    let scale =
        (f64::from(width) / size.width_emu as f64).min(f64::from(height) / size.height_emu as f64);
    let viewport = Viewport::new(width, height, scale * EMU_PER_LOGICAL_PX as f64, 1.)?;
    if let Some(fill) = scene.background {
        background(page, area, size, fill, cancelled)?;
    }
    for field in scene.fields {
        checkpoint(cancelled)?;
        let dst = subrect(area, size, field.bounds)?;
        let field_size = SlideSize {
            width_emu: field.bounds.width_emu,
            height_emu: field.bounds.height_emu,
        };
        if let Some(fill) = &field.content.style.fill {
            background(page, dst, field_size, fill, cancelled)?;
        }
        let mut canvas = GlyphCanvas::new(dst.width, dst.height, LIMIT)?;
        let layout = eoc_render::layout_slide_text(fonts, &field.content)?;
        canvas.slide_text(fonts, &field.content, layout, [0, 0, 0, 255])?;
        let stride = dst.width as usize * 4;
        for (y, row) in canvas.premultiplied_rgba().chunks_exact(stride).enumerate() {
            if y.is_multiple_of(128) {
                checkpoint(cancelled)?;
            }
            let at = ((dst.y as usize + y) * page.width as usize + dst.x as usize) * 4;
            Kernels::active().blend(&mut page.rgba[at..at + stride], row);
        }
    }
    let mut draws = Vec::new();
    let mut roots = scene.roots.iter().peekable();
    while roots.peek().is_some() {
        checkpoint(cancelled)?;
        while let Some(scene::Root::Drawing(id)) = roots.peek() {
            draws.push(Draw::Drawing {
                id: *id,
                angle: 0,
                rgba: [0, 0, 0, 255],
            });
            roots.next();
        }
        if !draws.is_empty() {
            let list = DisplayList::with_fonts(scene.snapshot, 0, layout, viewport, &draws, fonts)?;
            drawing_tiles(&list, page, area, cancelled)?;
            draws.clear();
        }
        if let Some(scene::Root::Structured(index)) = roots.next() {
            structure(page, area, size, &scene.items[*index], fonts, cancelled)?;
        }
    }
    Ok(())
}

pub(super) fn render(
    output: &mut Output<'_>,
    index: usize,
    dpi: Resolution,
    background: [u8; 4],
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
