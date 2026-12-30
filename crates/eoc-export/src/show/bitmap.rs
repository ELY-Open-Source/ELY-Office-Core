use super::gradient::Gradient;
use super::*;
use eoc_model::Fill;
use eoc_render::{
    DevicePoint, DeviceRect, DisplayList, Draw, EMU_PER_LOGICAL_PX, GlyphCanvas, Layout, Viewport,
};
use std::num::NonZeroU64;

const INCH: u64 = 914_400;

fn pixels(value: u64, dpi: u32) -> Result<u32> {
    let px = (value * u64::from(dpi) + INCH / 2) / INCH;
    u32::try_from(px).map_err(|_| Error::Limit)
}

fn rect(bounds: SlideRect, dpi: u32) -> Result<DeviceRect> {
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

fn premultiply([r, g, b, a]: [u8; 4]) -> [u8; 4] {
    let scale = |v: u8| ((u16::from(v) * u16::from(a) + 127) / 255) as u8;
    [scale(r), scale(g), scale(b), a]
}

pub(super) fn blend(dst: &mut [u8], src: &[u8]) {
    let rest = 255 - u16::from(src[3]);
    for (d, s) in dst.iter_mut().zip(src) {
        *d = s.saturating_add(((u16::from(*d) * rest + 127) / 255) as u8);
    }
}

pub(super) fn straight(rgba: &mut [u8]) {
    for pixel in rgba.as_chunks_mut::<4>().0 {
        let a = u16::from(pixel[3]);
        if a != 0 && a != 255 {
            for value in &mut pixel[..3] {
                *value = ((u16::from(*value) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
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
    let solid = if let Fill::Solid(value) = fill {
        Some(premultiply(*value))
    } else {
        None
    };
    let gradient = Gradient::new(fill, [size.width_emu, size.height_emu]);
    for y in 0..height {
        if y.is_multiple_of(64) {
            checkpoint(cancelled)?;
        }
        let at = ((area.y as usize + y) * page.width as usize + area.x as usize) * 4;
        let row = &mut page.rgba[at..at + width * 4];
        for (x, dst) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let bg = if let Some(g) = &gradient {
                premultiply(g.sample((x as f64 + 0.5) * dx, (y as f64 + 0.5) * dy)?)
            } else {
                solid.ok_or(Error::InvalidLayout)?
            };
            blend(dst, &bg);
        }
    }
    Ok(())
}

fn drawing_tiles(
    list: &DisplayList,
    page: &mut ImagePage,
    area: DeviceRect,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<()> {
    let DeviceRect { width, height, .. } = area;
    let stride = width as usize * 4;
    let band = (1_048_576 / width).clamp(1, 128);
    for y in (0..height).step_by(band as usize) {
        checkpoint(cancelled)?;
        let tile = list.paint(
            DeviceRect {
                x: 0,
                y,
                width,
                height: band.min(height - y),
            },
            LIMIT,
        )?;
        for (i, src) in tile.pixels().chunks(stride).enumerate() {
            let at = (((area.y + y) as usize + i) * page.width as usize + area.x as usize) * 4;
            let row = &mut page.rgba[at..at + stride];
            for (dst, pixel) in row
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(src.as_chunks::<4>().0)
            {
                blend(dst, pixel);
            }
        }
    }
    Ok(())
}

fn subrect(area: DeviceRect, size: SlideSize, rect: SlideRect) -> Result<DeviceRect> {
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

fn structure(
    page: &mut ImagePage,
    area: DeviceRect,
    size: SlideSize,
    item: &scene::Item,
    fonts: &Fonts,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<()> {
    let scene::Ink::Structured(data) = &item.ink else {
        return Err(Error::InvalidLayout);
    };
    let DeviceRect {
        x,
        y,
        width,
        height,
    } = subrect(area, size, item.bounds)?;
    let image = data.image(fonts, width, height, cancelled)?;
    let stride = width as usize * 4;
    if image.width != width
        || image.height != height
        || image.rgba.len() != stride * height as usize
    {
        return Err(Error::InvalidLayout);
    }
    for (row, src) in image.rgba.chunks(stride).enumerate() {
        if row.is_multiple_of(128) {
            checkpoint(cancelled)?;
        }
        let at = ((y as usize + row) * page.width as usize + x as usize) * 4;
        let dst = &mut page.rgba[at..at + stride];
        for (dst, pixel) in dst
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(src.as_chunks::<4>().0)
        {
            blend(dst, &premultiply(*pixel));
        }
    }
    Ok(())
}

fn slide(
    output: &mut Output<'_>,
    page: &mut ImagePage,
    position: Placement,
    dpi: u32,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<()> {
    checkpoint(cancelled)?;
    let area = rect(position.bounds, dpi)?;
    let DeviceRect { width, height, .. } = area;
    let scene = &output.scenes[&position.slide];
    let layout = Layout {
        content_width_emu: NonZeroU64::new(output.size.width_emu).ok_or(Error::InvalidLayout)?,
        content_height_emu: NonZeroU64::new(output.size.height_emu).ok_or(Error::InvalidLayout)?,
    };
    let scale = (f64::from(width) / output.size.width_emu as f64)
        .min(f64::from(height) / output.size.height_emu as f64);
    let viewport = Viewport::new(width, height, scale * EMU_PER_LOGICAL_PX as f64, 1.)?;
    if let Some(fill) = &scene.background {
        background(page, area, output.size, fill, cancelled)?;
    }
    for field in &scene.fields {
        checkpoint(cancelled)?;
        let dst = subrect(area, output.size, field.bounds)?;
        let size = SlideSize {
            width_emu: field.bounds.width_emu,
            height_emu: field.bounds.height_emu,
        };
        if let Some(fill) = &field.content.style.fill {
            background(page, dst, size, fill, cancelled)?;
        }
        let mut canvas = GlyphCanvas::new(dst.width, dst.height, LIMIT)?;
        let layout = eoc_render::layout_slide_text(output.fonts, &field.content)?;
        canvas.slide_text(output.fonts, &field.content, layout, [0, 0, 0, 255])?;
        let stride = dst.width as usize * 4;
        for (y, row) in canvas.premultiplied_rgba().chunks_exact(stride).enumerate() {
            if y.is_multiple_of(128) {
                checkpoint(cancelled)?;
            }
            let at = ((dst.y as usize + y) * page.width as usize + dst.x as usize) * 4;
            for (pixel, src) in page.rgba[at..at + stride]
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(row.as_chunks::<4>().0)
            {
                blend(pixel, src);
            }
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
            let list = DisplayList::with_fonts(
                output.snapshot,
                0,
                layout,
                viewport,
                &draws,
                output.fonts,
            )?;
            drawing_tiles(&list, page, area, cancelled)?;
            draws.clear();
        }
        if let Some(scene::Root::Structured(index)) = roots.next() {
            structure(
                page,
                area,
                output.size,
                &scene.items[*index],
                output.fonts,
                cancelled,
            )?;
        }
    }
    Ok(())
}
pub(super) fn render(
    output: &mut Output<'_>,
    index: usize,
    dpi: u32,
    background: [u8; 4],
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<ImagePage> {
    checkpoint(cancelled)?;
    if dpi == 0 {
        return Err(Error::InvalidResolution);
    }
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
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(count as usize * 4)
        .map_err(|_| Error::Limit)?;
    for i in 0..count {
        if i.is_multiple_of(1_048_576) {
            checkpoint(cancelled)?;
        }
        rgba.extend_from_slice(&initial);
    }
    let mut image = ImagePage {
        width,
        height,
        rgba,
    };
    for i in 0..page.slides.len() {
        let position = output.pages[index].slides[i];
        slide(output, &mut image, position, dpi, cancelled)?;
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
        let scale = f64::from(dpi) / INCH as f64;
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
        for (dst, src) in image
            .rgba
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(canvas.premultiplied_rgba().as_chunks::<4>().0)
        {
            blend(dst, src);
        }
    }
    for pixels in image.rgba.chunks_mut(4 * 1_048_576) {
        checkpoint(cancelled)?;
        straight(pixels);
    }
    checkpoint(cancelled)?;
    Ok(image)
}
