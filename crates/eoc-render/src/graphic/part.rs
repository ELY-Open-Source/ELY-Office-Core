use std::sync::OnceLock;

use super::{
    Builder, Command, Ink, PlacedText, Rect, RenderError, Result, Surface, Target, slide_text,
};
use crate::display::Part;
use crate::geometry::Rotation;
use crate::{EMU_PER_LOGICAL_PX, chart};
use eoc_model::{ObjectId, ResolvedBox};
use eoc_text::TextStyle;

pub(super) type TextLayout = (ObjectId, ResolvedBox, Option<PlacedText>);

pub(super) enum Choice {
    Page(u32),
    Part(Part),
}

impl Part {
    pub(super) fn paints_body(self) -> bool {
        matches!(self, Self::Object | Self::Background)
    }
}

/// Keeps only the drawn pixels, so that many small parts do not each hold a full-size texture.
pub(super) fn crop(command: &mut Command, ink: &mut Ink) {
    let Some(texture) = &ink.texture else {
        return;
    };
    let width = ink.width as usize;
    let pixels = texture.as_chunks::<4>().0;
    let mut rows = pixels
        .chunks_exact(width)
        .enumerate()
        .filter(|(_, row)| row.iter().any(|p| p[3] != 0))
        .map(|(y, _)| y);
    let Some(top) = rows.next() else {
        command.rgba[3] = 0;
        ink.texture = None;
        return;
    };
    let bottom = rows.next_back().unwrap_or(top) + 1;
    let (mut left, mut right) = (width, 0);
    for row in pixels[top * width..bottom * width].chunks_exact(width) {
        let used = |p: &[u8; 4]| p[3] != 0;
        if let Some(x) = row.iter().position(used) {
            left = left.min(x);
        }
        if let Some(x) = row.iter().rposition(used) {
            right = right.max(x + 1);
        }
    }
    let part = pixels[top * width..bottom * width]
        .chunks_exact(width)
        .flat_map(|row| &row[left..right])
        .flatten()
        .copied()
        .collect();
    let edges = |low: usize, high: usize, size: u32, flip: bool| {
        let size = f64::from(size);
        let (low, high) = (low as f64 / size, high as f64 / size);
        if flip {
            (1. - high, 1. - low)
        } else {
            (low, high)
        }
    };
    let (x0, x1) = edges(left, right, ink.width, ink.flips[0]);
    let (y0, y1) = edges(top, bottom, ink.height, ink.flips[1]);
    let whole = ink.area;
    let (w, h) = (whole.right - whole.left, whole.bottom - whole.top);
    ink.area = Rect {
        left: whole.left + x0 * w,
        top: whole.top + y0 * h,
        right: whole.left + x1 * w,
        bottom: whole.top + y1 * h,
    };
    command.coverage = ink.area;
    ink.width = (right - left) as u32;
    ink.height = (bottom - top) as u32;
    ink.texture = Some(part);
}

impl Builder<'_> {
    pub(super) fn cropped(&mut self, (mut command, mut ink): (Command, Ink)) -> (Command, Ink) {
        if ink.shadow.is_none() {
            let before = ink.texture.as_ref().map_or(0, Vec::len);
            crop(&mut command, &mut ink);
            self.remaining += before - ink.texture.as_ref().map_or(0, Vec::len);
        }
        (command, ink)
    }

    pub(super) fn chart(
        &mut self,
        id: ObjectId,
        part: Part,
        angle: i32,
        mut rgba: [u8; 4],
    ) -> Result<(Command, Ink)> {
        let frame = self
            .model
            .slide_frame(id)?
            .ok_or(RenderError::UnsupportedObject(id))?;
        if !self.model.slide_object_visible(id)? {
            rgba[3] = 0;
        }
        let bounds = Rect::from_emu(
            frame.left_emu,
            frame.top_emu,
            frame.width_emu,
            frame.height_emu,
        )?;
        let surface = Surface::new(bounds, bounds, [self.scale; 2], &mut self.remaining)?;
        let (width, height) = surface.body();
        let plot = match self.plot.take().filter(|(key, _)| *key == id) {
            Some((_, plot)) => plot,
            None => {
                let unit = EMU_PER_LOGICAL_PX as u64;
                let pixels = |size: u64| {
                    u32::try_from(((size + unit / 2) / unit).max(1))
                        .map_err(|_| RenderError::ResourceLimit)
                };
                let plot = chart::layout(
                    self.snapshot,
                    id,
                    self.fonts,
                    &TextStyle::default(),
                    pixels(frame.width_emu)?,
                    pixels(frame.height_emu)?,
                )?;
                self.remaining = self
                    .remaining
                    .checked_sub(plot.layout_bytes())
                    .ok_or(RenderError::ResourceLimit)?;
                plot
            }
        };
        let image = plot.paint_part(part, width, height)?;
        self.plot = Some((id, plot));
        let ink = Ink {
            texture: Some(image.rgba),
            width,
            height,
            area: bounds,
            shadow: None,
            flips: [false; 2],
            digest: OnceLock::new(),
        };
        let command = Command {
            target: Target::Drawing(id),
            bounds,
            coverage: bounds,
            ellipse: false,
            angle,
            rgba,
            rotation: Rotation::new(angle),
            place: None,
        };
        if part == Part::Object {
            return Ok((command, ink));
        }
        Ok(self.cropped((command, ink)))
    }

    /// Parts of one text box share its line breaks and fitted size.
    pub(super) fn placed_text(
        &mut self,
        id: ObjectId,
        part: Part,
        zoom: [f64; 2],
    ) -> Result<(ResolvedBox, Option<PlacedText>)> {
        if let Some((_, content, rows)) = self.text.as_ref().filter(|cached| cached.0 == id) {
            return Ok((content.clone(), rows.clone()));
        }
        let (content, rows) = slide_text(self.model, self.fonts, id, zoom)?;
        if part != Part::Object {
            self.text = Some((id, content.clone(), rows.clone()));
        }
        Ok((content, rows))
    }
}
