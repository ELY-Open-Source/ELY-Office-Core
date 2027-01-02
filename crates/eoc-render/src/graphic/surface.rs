//! Finished page surfaces shared by image export, preview and print.
use super::{
    MAX_PIXEL_BYTES, Result, multiply, paths,
    paths::color,
    picture,
    scaling::Medium,
    text::{GlyphCanvas, paste, surface},
};
use crate::math::MathLayout;
use crate::{DevicePoint, DeviceRect, ImagePage, Rect, RenderError, Rotation};
use eoc_model::memory::pledge;
use eoc_model::{LineJoin, Picture, Shape, Stroke, VectorPath};
use eoc_text::Fonts;
use tiny_skia::{Color, FilterQuality, Paint, Pattern, PixmapPaint, SpreadMode, Transform};

const QUARTER: i32 = 90 * 60_000;

impl GlyphCanvas {
    /// The background is straight sRGB RGBA8.
    pub fn filled(width: u32, height: u32, [r, g, b, a]: [u8; 4]) -> Result<Self> {
        let mut canvas = Self::new(width, height, MAX_PIXEL_BYTES)?;
        canvas.0.fill(Color::from_rgba8(r, g, b, a));
        Ok(canvas)
    }

    /// Shows the part of a page whose top left pixel is `origin`. Lines, formulas and pictures are
    /// then placed in page pixels, and every part of a page gets the pixels of the whole page.
    pub fn window(width: u32, height: u32, rgba: [u8; 4], origin: [i64; 2]) -> Result<Self> {
        Ok(Self {
            2: Some(origin),
            ..Self::filled(width, height, rgba)?
        })
    }

    pub fn size(&self) -> (u32, u32) {
        (self.0.width(), self.0.height())
    }

    pub(crate) fn pixels_mut(&mut self) -> &mut [[u8; 4]] {
        self.0.data_mut().as_chunks_mut::<4>().0
    }

    pub fn fill(&mut self, area: DeviceRect, [r, g, b]: [u8; 3]) -> Result<()> {
        let rect = tiny_skia::Rect::from_xywh(
            area.x as f32,
            area.y as f32,
            area.width as f32,
            area.height as f32,
        )
        .ok_or(RenderError::InvalidGeometry)?;
        let mut paint = color([r, g, b, 255]);
        paint.anti_alias = false;
        self.0.fill_rect(rect, &paint, Transform::identity(), None);
        Ok(())
    }

    /// Composite another surface with its top left at a whole device pixel.
    pub fn place(&mut self, source: &Self, x: u32, y: u32) -> Result<()> {
        let at = |v| i32::try_from(v).map_err(|_| RenderError::InvalidGeometry);
        self.0.draw_pixmap(
            at(x)?,
            at(y)?,
            source.0.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
        Ok(())
    }

    /// Fit the cropped picture into an unrotated device frame, then flip and turn it about the center.
    pub fn picture(
        &mut self,
        picture: &Picture,
        frame: Rect,
        angle: i32,
        flips: [bool; 2],
        fonts: &Fonts,
        medium: Medium,
    ) -> Result<()> {
        frame.validate()?;
        let size = [frame.right - frame.left, frame.bottom - frame.top];
        let center = frame.center();
        let mut origin = [center.x, center.y];
        let aligned = angle % QUARTER == 0;
        let turned = aligned && angle / QUARTER % 2 != 0;
        let mut placed = size;
        if aligned {
            // Snap the visible edges, so unrotated pixels are copied without a second filter.
            for i in 0..2 {
                let half = size[if turned { 1 - i } else { i }] * 0.5;
                let start = (origin[i] - half).round();
                let extent = ((origin[i] + half).round() - start).max(1.);
                origin[i] = start + extent * 0.5;
                placed[if turned { 1 - i } else { i }] = extent;
            }
        }
        let (sin, cos) = {
            let (cos, sin) = Rotation::new(angle).apply(1., 0., 0., 0.);
            (sin, cos)
        };
        let reach = [
            (placed[0] * cos.abs() + placed[1] * sin.abs()) * 0.5,
            (placed[0] * sin.abs() + placed[1] * cos.abs()) * 0.5,
        ];
        let window = self.2.unwrap_or_default();
        let page = [f64::from(self.0.width()), f64::from(self.0.height())];
        if (0..2).any(|i| {
            let at = origin[i] - window[i] as f64;
            at + reach[i] <= 0. || at - reach[i] >= page[i]
        }) {
            return Ok(());
        }
        let low = std::array::from_fn(|i| origin[i] - reach[i]);
        let high = std::array::from_fn(|i| origin[i] + reach[i]);
        // Snapped pictures copy whole pixels, so only a turned one depends on where it is cut.
        let mut own = match self.2 {
            Some(window) if !aligned => surface(&self.0, window, [low, high])?,
            _ => None,
        };
        let corner = own
            .as_ref()
            .map_or(window.map(|v| v as f64), |(_, start)| *start);
        origin = std::array::from_fn(|i| origin[i] - corner[i]);
        let [width, height] = placed.map(|v| v.ceil() as u32);
        let mut source = Self::new(width, height, MAX_PIXEL_BYTES)?;
        picture::draw(&mut source.0, picture, 0, fonts, medium)?;
        let sx = placed[0] / f64::from(width) * if flips[0] { -1. } else { 1. };
        let sy = placed[1] / f64::from(height) * if flips[1] { -1. } else { 1. };
        let right = [cos * sx, sin * sx];
        let down = [-sin * sy, cos * sy];
        let offset: [f64; 2] = std::array::from_fn(|i| {
            origin[i] - right[i] * f64::from(width) * 0.5 - down[i] * f64::from(height) * 0.5
        });
        let transform = Transform::from_row(
            right[0] as f32,
            right[1] as f32,
            down[0] as f32,
            down[1] as f32,
            offset[0] as f32,
            offset[1] as f32,
        );
        let quality = if aligned {
            FilterQuality::Nearest
        } else {
            FilterQuality::Bilinear
        };
        let paint = Paint {
            shader: Pattern::new(
                source.0.as_ref(),
                SpreadMode::Pad,
                quality,
                1.,
                Transform::identity(),
            ),
            anti_alias: !aligned,
            ..Paint::default()
        };
        let area = tiny_skia::Rect::from_xywh(0., 0., width as f32, height as f32)
            .ok_or(RenderError::InvalidGeometry)?;
        let target = own.as_mut().map_or(&mut self.0, |(own, _)| &mut own.0);
        target.fill_rect(area, &paint, transform, None);
        if let Some((own, start)) = &own {
            paste(&mut self.0, window, own, *start);
        }
        Ok(())
    }

    /// Path coordinates are EMUs from `origin`, which is in device pixels.
    pub fn path(
        &mut self,
        path: &VectorPath,
        fill: Option<[u8; 4]>,
        stroke: Option<Stroke>,
        origin: [f64; 2],
        scale: f64,
    ) -> Result<()> {
        if !scale.is_finite() || scale <= 0. || origin.iter().any(|v| !v.is_finite()) {
            return Err(RenderError::InvalidGeometry);
        }
        let unit = paths::Scale {
            x: scale,
            y: scale,
            width: 1.,
            height: 1.,
            origin,
        };
        let shape = Shape::Path(path.clone());
        if let Some(rgba) = fill {
            paths::fill(
                &mut self.0,
                &shape,
                None,
                unit,
                rgba,
                None,
                (&Fonts::default(), Medium::Window),
            )?;
        }
        if let Some(stroke) = stroke {
            paths::outline(&mut self.0, &shape, unit, stroke, LineJoin::default())?;
        }
        Ok(())
    }

    /// Composite straight RGBA with its top left at a whole device pixel, which may lie outside.
    pub fn image(&mut self, page: &ImagePage, [left, top]: [i64; 2]) -> Result<()> {
        let mut source = Self::new(page.width, page.height, MAX_PIXEL_BYTES)?;
        let pixels = source.0.data_mut().as_chunks_mut::<4>().0;
        for (out, &[r, g, b, a]) in pixels.iter_mut().zip(page.rgba.as_chunks::<4>().0) {
            *out = [multiply(r, a), multiply(g, a), multiply(b, a), a];
        }
        let at = |v| i32::try_from(v).map_err(|_| RenderError::InvalidGeometry);
        self.0.draw_pixmap(
            at(left)?,
            at(top)?,
            source.0.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
        Ok(())
    }

    /// The origin is the top left of the formula in device pixels, the scale in pixels per EMU.
    pub fn equation(
        &mut self,
        layout: &MathLayout,
        origin: DevicePoint,
        scale: f64,
        [r, g, b]: [u8; 3],
    ) -> Result<()> {
        if !origin.x.is_finite() || !origin.y.is_finite() || !scale.is_finite() || scale <= 0. {
            return Err(RenderError::InvalidGeometry);
        }
        let paint = color([r, g, b, 255]);
        let Some(window) = self.2 else {
            let place = Transform::from_translate(origin.x as f32, origin.y as f32);
            layout.draw(&mut self.0, &paint, place, scale);
            return Ok(());
        };
        let height = layout.height_emu() as f64 * scale;
        // Slanted letters and accents can reach a little out of the formula's box.
        let spare = height * 0.25;
        let low = [origin.x - spare, origin.y - spare];
        let high = [
            origin.x + layout.width_emu() as f64 * scale + spare,
            origin.y + height + spare,
        ];
        if let Some((mut own, start)) = surface(&self.0, window, [low, high])? {
            let place = Transform::from_translate(
                (origin.x - start[0]) as f32,
                (origin.y - start[1]) as f32,
            );
            layout.draw(&mut own.0, &paint, place, scale);
            paste(&mut self.0, window, &own, start);
        }
        Ok(())
    }

    /// Straight sRGB RGBA8. The charge goes to the closest `memory::collect`.
    pub fn into_image(self) -> ImagePage {
        pledge(self.1);
        ImagePage {
            width: self.0.width(),
            height: self.0.height(),
            rgba: super::straight(self.0),
        }
    }
}
