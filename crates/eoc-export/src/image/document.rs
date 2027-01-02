use eoc_doc::{OutputPage, PrintedImage, PrintedLine, PrintedRect, Turn};
use eoc_model::{DrawingStyle, Object, ObjectId, Shape};
use eoc_render::{DevicePoint, DeviceRect, GlyphCanvas, ImagePage, Medium, Rect, RenderError};

use super::{PageError, Result, checkpoint};
use crate::PrintJob;
use crate::screen::Window;

struct Page<'a> {
    job: &'a PrintJob<'a>,
    source: &'a OutputPage,
    canvas: GlyphCanvas,
    scale: f64,
    origin: [i64; 2],
    medium: Medium,
}

/// Both edges round to whole pixels and a visible mark keeps at least one.
pub(crate) fn snap(canvas: &GlyphCanvas, scale: f64, area: [f64; 4]) -> Option<DeviceRect> {
    snap_in(canvas, scale, [0; 2], area)
}

/// Rounds on the page before the window moves it, so scrolling never changes a mark's size.
fn snap_in(
    canvas: &GlyphCanvas,
    scale: f64,
    [left, top]: [i64; 2],
    [x, y, w, h]: [f64; 4],
) -> Option<DeviceRect> {
    let (width, height) = canvas.size();
    let axis = |start: f64, span: f64, origin: i64, limit: u32| {
        let first = (start * scale).round();
        let last = ((start + span) * scale).round().max(first + 1.) - origin as f64;
        let first = first - origin as f64;
        let first = first.clamp(0., f64::from(limit)) as u32;
        let last = last.clamp(0., f64::from(limit)) as u32;
        (first < last).then_some((first, last - first))
    };
    let (x, width) = axis(x, w, left, width)?;
    let (y, height) = axis(y, h, top, height)?;
    Some(DeviceRect {
        x,
        y,
        width,
        height,
    })
}

pub(crate) fn render(
    job: &PrintJob<'_>,
    source: &OutputPage,
    window: &Window,
    (background, medium): ([u8; 4], Medium),
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<ImagePage> {
    let mut page = Page {
        job,
        source,
        canvas: GlyphCanvas::window(window.width, window.height, background, window.origin)?,
        scale: window.scale,
        origin: window.origin,
        medium,
    };
    for image in source.images.iter().filter(|image| image.behind) {
        checkpoint(cancelled)?;
        page.image(image)?;
    }
    for (index, rect) in source.rects.iter().enumerate() {
        if index.is_multiple_of(256) {
            checkpoint(cancelled)?;
        }
        page.rect(rect)?;
    }
    for rect in crate::placeholders(job.snapshot, source, job.marks) {
        page.rect(&rect)?;
    }
    for line in &source.lines {
        checkpoint(cancelled)?;
        page.line(line)?;
    }
    for item in &source.equations {
        checkpoint(cancelled)?;
        let origin = page.at(item.x, item.y);
        page.canvas
            .equation(&item.layout, origin, page.scale, item.color)
            .map_err(|source| page.failed(item.object, source))?;
    }
    for image in source.images.iter().filter(|image| !image.behind) {
        checkpoint(cancelled)?;
        page.image(image)?;
    }
    checkpoint(cancelled)?;
    Ok(page.canvas.into_image())
}

impl Page<'_> {
    fn at(&self, x: i64, y: i64) -> DevicePoint {
        DevicePoint {
            x: x as f64 * self.scale,
            y: y as f64 * self.scale,
        }
    }

    fn failed(&self, object: ObjectId, source: RenderError) -> PageError {
        if matches!(source, RenderError::ResourceLimit | RenderError::Memory(_)) {
            return source.into();
        }
        PageError::Object {
            physical: self.source.physical,
            object,
            source: Some(source),
        }
    }

    fn unsupported(&self, object: ObjectId) -> PageError {
        PageError::Object {
            physical: self.source.physical,
            object,
            source: None,
        }
    }

    fn rect(&mut self, rect: &PrintedRect) -> Result<()> {
        let area = [rect.x, rect.y, rect.width, rect.height].map(|v| v as f64);
        if let Some(area) = snap_in(&self.canvas, self.scale, self.origin, area) {
            self.canvas.fill(area, rect.color)?;
        }
        Ok(())
    }

    fn line(&mut self, item: &PrintedLine) -> Result<()> {
        let line = &item.line;
        if !line.ruby.is_empty() || line.clusters.iter().any(|c| c.sideways) {
            return Err(self.unsupported(item.object));
        }
        if line.clusters.is_empty() {
            return Ok(());
        }
        let [r, g, b] = item.color;
        let origin = self.at(item.x, item.baseline);
        let angle = match item.turn {
            Turn::None => 0,
            Turn::Clockwise => 90 * 60_000,
            Turn::Counterclockwise => 270 * 60_000,
        };
        let fonts = self.job.fonts();
        if !item.clip {
            return self
                .canvas
                .line(fonts, line, origin, self.scale, angle, [r, g, b, 255])
                .and_then(|()| {
                    self.canvas
                        .rules(&item.rules, origin, self.scale, angle, [r, g, b, 255])
                })
                .map_err(|source| self.failed(item.object, source));
        }
        let bounds = item.bounds();
        let (width, height) = (self.source.width, self.source.height);
        let band = match item.turn {
            Turn::None => [0, bounds.top, width, line.thickness],
            Turn::Clockwise | Turn::Counterclockwise => [bounds.left, 0, line.thickness, height],
        };
        let band = band.map(|v| v as f64);
        let Some(band) = snap_in(&self.canvas, self.scale, self.origin, band) else {
            return Ok(());
        };
        let [left, top] = self.origin;
        let corner = [left + i64::from(band.x), top + i64::from(band.y)];
        let mut strip = GlyphCanvas::window(band.width, band.height, [0; 4], corner)?;
        strip
            .line(fonts, line, origin, self.scale, angle, [r, g, b, 255])
            .and_then(|()| strip.rules(&item.rules, origin, self.scale, angle, [r, g, b, 255]))
            .map_err(|source| self.failed(item.object, source))?;
        self.canvas.place(&strip, band.x, band.y)?;
        Ok(())
    }

    fn image(&mut self, item: &PrintedImage) -> Result<()> {
        let model = self.job.snapshot().model();
        let invalid = |error| PageError::Render(RenderError::Model(error));
        let Object::Drawing(drawing) = model.object(item.object).map_err(invalid)? else {
            return Err(self.unsupported(item.object));
        };
        let default = DrawingStyle::default();
        let style = model
            .drawing_style(item.object)
            .map_err(invalid)?
            .unwrap_or(&default);
        let Shape::Picture(picture) = &drawing.shape else {
            return Err(self.unsupported(item.object));
        };
        if !style.transform_only() {
            return Err(self.unsupported(item.object));
        }
        let corner = self.at(item.x, item.y);
        let frame = Rect {
            left: corner.x,
            top: corner.y,
            right: corner.x + item.width as f64 * self.scale,
            bottom: corner.y + item.height as f64 * self.scale,
        };
        self.canvas
            .picture(
                picture,
                frame,
                style.angle,
                [style.flip_x, style.flip_y],
                self.job.fonts(),
                self.medium,
            )
            .map_err(|source| self.failed(item.object, source))
    }
}
