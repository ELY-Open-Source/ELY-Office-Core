use eoc_doc::{OutputPage, PrintedImage, PrintedLine, PrintedRect};
use eoc_model::{DrawingStyle, Object, ObjectId, Shape};
use eoc_render::{DevicePoint, DeviceRect, GlyphCanvas, ImagePage, Rect, RenderError};

use super::{PageError, Resolution, Result, checkpoint};
use crate::PrintJob;

struct Page<'a> {
    job: &'a PrintJob<'a>,
    source: &'a OutputPage,
    canvas: GlyphCanvas,
    scale: f64,
}

/// Both edges round to whole pixels and a visible mark keeps at least one.
pub(crate) fn snap(canvas: &GlyphCanvas, scale: f64, [x, y, w, h]: [f64; 4]) -> Option<DeviceRect> {
    let (width, height) = canvas.size();
    let axis = |start: f64, span: f64, limit: u32| {
        let first = (start * scale).round();
        let last = ((start + span) * scale).round().max(first + 1.);
        let first = first.clamp(0., f64::from(limit)) as u32;
        let last = last.clamp(0., f64::from(limit)) as u32;
        (first < last).then_some((first, last - first))
    };
    let (x, width) = axis(x, w, width)?;
    let (y, height) = axis(y, h, height)?;
    Some(DeviceRect {
        x,
        y,
        width,
        height,
    })
}

pub(super) fn render(
    job: &PrintJob<'_>,
    source: &OutputPage,
    resolution: Resolution,
    background: [u8; 4],
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<ImagePage> {
    let size = [source.width, source.height].map(|v| u64::try_from(v).unwrap_or(0));
    let (width, height) = resolution.page(size)?;
    let mut page = Page {
        job,
        source,
        canvas: GlyphCanvas::filled(width, height, background)?,
        scale: resolution.scale(),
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
    for line in &source.lines {
        checkpoint(cancelled)?;
        page.line(line)?;
    }
    for item in &source.equations {
        checkpoint(cancelled)?;
        let origin = DevicePoint {
            x: item.x as f64 * page.scale,
            y: item.y as f64 * page.scale,
        };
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
        if let Some(area) = snap(&self.canvas, self.scale, area) {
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
        let mut origin = DevicePoint {
            x: item.x as f64 * self.scale,
            y: item.baseline as f64 * self.scale,
        };
        let fonts = self.job.fonts();
        if !item.clip {
            return self
                .canvas
                .line(fonts, line, origin, self.scale, 0, [r, g, b, 255])
                .map_err(|source| self.failed(item.object, source));
        }
        let band = [
            0.,
            (item.baseline - line.ascent) as f64,
            self.source.width as f64,
            line.thickness as f64,
        ];
        let Some(band) = snap(&self.canvas, self.scale, band) else {
            return Ok(());
        };
        origin.y -= f64::from(band.y);
        let mut strip = GlyphCanvas::filled(band.width, band.height, [0; 4])?;
        strip
            .line(fonts, line, origin, self.scale, 0, [r, g, b, 255])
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
        let at = |v: i64| v as f64 * self.scale;
        let frame = Rect {
            left: at(item.x),
            top: at(item.y),
            right: at(item.x) + at(item.width),
            bottom: at(item.y) + at(item.height),
        };
        self.canvas
            .picture(
                picture,
                frame,
                style.angle,
                [style.flip_x, style.flip_y],
                self.job.fonts(),
            )
            .map_err(|source| self.failed(item.object, source))
    }
}
