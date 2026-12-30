use crate::cpu::source_over;
use crate::geometry::Rotation;
use crate::image::MAX_PIXEL_BYTES;
use crate::{
    Command, Draw, EMU_PER_LOGICAL_PX, ImageNotice, Point, Rect, RenderError, Target, Viewport,
};
use eoc_model::{Drawing, DrawingStyle, Model, Object, ObjectId, Shape};
use eoc_text::Fonts;
use tiny_skia::Pixmap;

mod paths;
pub use paths::gradient_color;
mod picture;
mod shadow;
mod text;
pub(crate) use text::Outline;
pub use text::{
    GlyphCanvas, PositionedSlideLine, SlideTextLine, layout_slide_text, styled_ranges, text_style,
};

type Result<T> = std::result::Result<T, RenderError>;

#[derive(Debug)]
pub(crate) struct Ink {
    texture: Option<Vec<u8>>,
    width: u32,
    height: u32,
    shadow: Option<shadow::Mask>,
    flips: [bool; 2],
}

fn multiply(a: u8, b: u8) -> u8 {
    ((u16::from(a) * u16::from(b) + 127) / 255) as u8
}

fn pixel(u: f64, size: u32, flip: bool) -> usize {
    let position = ((u * f64::from(size)) as u32).min(size - 1);
    if flip {
        (size - 1 - position) as usize
    } else {
        position as usize
    }
}

impl Ink {
    fn plain() -> Self {
        Self {
            texture: None,
            width: 0,
            height: 0,
            shadow: None,
            flips: [false; 2],
        }
    }

    pub(crate) fn color(&self, command: &Command, point: Point) -> [u8; 4] {
        let Some(texture) = &self.texture else {
            return if command.contains(point) {
                command.rgba()
            } else {
                [0; 4]
            };
        };
        let at = command.local(point);
        let bounds = command.bounds;
        if !bounds.contains(at) {
            return [0; 4];
        }
        let x = pixel(
            (at.x - bounds.left) / (bounds.right - bounds.left),
            self.width,
            self.flips[0],
        );
        let y = pixel(
            (at.y - bounds.top) / (bounds.bottom - bounds.top),
            self.height,
            self.flips[1],
        );
        let mut color = texture.as_chunks::<4>().0[y * self.width as usize + x];
        color[3] = multiply(color[3], command.rgba[3]);
        color
    }

    pub(crate) fn paint(&self, command: &Command, point: Point, dst: &mut [u8; 4]) {
        if let Some(shadow) = &self.shadow {
            source_over(
                dst,
                shadow.at(command.local(point), self.flips, command.rgba[3]),
            );
        }
        let color = self.color(command, point);
        if color[3] != 0 {
            source_over(dst, color);
        }
    }
}

pub(crate) struct Builder<'a> {
    model: &'a Model,
    fonts: &'a mut Fonts,
    scale: f64,
    remaining: usize,
    pub(crate) notices: Vec<(ObjectId, ImageNotice)>,
}

fn bounds(drawing: &Drawing) -> Result<Rect> {
    Rect::from_emu(
        drawing.left_emu,
        drawing.top_emu,
        drawing.width_emu,
        drawing.height_emu,
    )
}

fn union(a: Rect, b: Rect) -> Rect {
    Rect {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    }
}

fn drawing(model: &Model, id: ObjectId) -> Result<&Drawing> {
    let Object::Drawing(value) = model.object(id)? else {
        return Err(RenderError::UnsupportedObject(id));
    };
    Ok(value)
}

fn local_size(bounds: Rect, scale: f64, remaining: &mut usize) -> Result<(u32, u32)> {
    let width = ((bounds.right - bounds.left) * scale).ceil().max(1.) as u32;
    let height = ((bounds.bottom - bounds.top) * scale).ceil().max(1.) as u32;
    let bytes = crate::image::pixel_bytes(width, height).map_err(|_| RenderError::ResourceLimit)?;
    *remaining = remaining
        .checked_sub(bytes)
        .ok_or(RenderError::ResourceLimit)?;
    Ok((width, height))
}

impl<'a> Builder<'a> {
    pub(crate) fn new(model: &'a Model, fonts: &'a mut Fonts, viewport: Viewport) -> Self {
        Self {
            model,
            fonts,
            scale: viewport.ratio() / EMU_PER_LOGICAL_PX as f64,
            remaining: MAX_PIXEL_BYTES,
            notices: Vec::new(),
        }
    }

    pub(crate) fn prepare(&mut self, draw: Draw) -> Result<(Command, Ink)> {
        match draw {
            Draw::Overlay {
                id,
                role,
                bounds,
                rgba,
            } => {
                self.model.object(id)?;
                bounds.validate()?;
                Ok((
                    Command {
                        target: Target::Overlay(id, role),
                        bounds,
                        coverage: bounds,
                        ellipse: false,
                        angle: 0,
                        rgba,
                        rotation: Rotation::new(0),
                    },
                    Ink::plain(),
                ))
            }
            Draw::Drawing { id, angle, rgba } => self.layer(id, angle, rgba, None, 0, None),
            Draw::PicturePage {
                id,
                page_index,
                angle,
                opacity,
            } => self.layer(
                id,
                angle,
                [255, 255, 255, opacity],
                Some(page_index),
                0,
                None,
            ),
        }
    }

    fn layer(
        &mut self,
        id: ObjectId,
        angle: i32,
        mut rgba: [u8; 4],
        page: Option<u32>,
        depth: u32,
        parent: Option<ObjectId>,
    ) -> Result<(Command, Ink)> {
        if depth > 64 {
            return Err(RenderError::ResourceLimit);
        }
        let object = drawing(self.model, id)?;
        let shape = &object.shape;
        if self.model.slide_of(id)?.is_some() && !self.model.slide_object_visible(id)? {
            rgba[3] = 0;
        }
        if page.is_some() && !matches!(shape, Shape::Picture(_)) {
            return Err(RenderError::UnsupportedObject(id));
        }
        let content = if self.model.slide_of(id)?.is_some() && matches!(shape, Shape::TextBox(_)) {
            Some(self.model.presented_box(id)?)
        } else {
            None
        };
        let layout = content
            .as_ref()
            .filter(|b| !b.text().is_empty())
            .map(|b| text::layout_slide_text(self.fonts, b))
            .transpose()?;
        let default = DrawingStyle::default();
        let style = content
            .as_ref()
            .map(|b| &b.style)
            .or(self.model.drawing_style(id)?)
            .unwrap_or(&default);
        let angle = angle
            .checked_add(style.angle)
            .ok_or(RenderError::InvalidGeometry)?;
        rgba[3] = multiply(rgba[3], style.opacity);
        let connector = if let Shape::Connector { start, end } = *shape {
            Some(paths::Connector::new(
                self.model,
                id,
                [start, end],
                style,
                parent,
            )?)
        } else {
            None
        };
        let bounds = match &connector {
            Some(edge) => edge.bounds,
            None => match &layout {
                Some(layout) => {
                    Rect::from_emu(object.left_emu, object.top_emu, layout.width, layout.height)?
                }
                None => bounds(object)?,
            },
        };
        let mut command = Command {
            target: Target::Drawing(id),
            bounds,
            coverage: bounds,
            ellipse: matches!(shape, Shape::Ellipse),
            angle,
            rgba,
            rotation: Rotation::new(angle),
        };
        if matches!(shape, Shape::Rectangle | Shape::Ellipse)
            && style.stroke.is_none()
            && style.clip.is_none()
            && style.fill.is_none()
            && style.shadow.is_none()
        {
            return Ok((command, Ink::plain()));
        }
        let (width, height) = local_size(bounds, self.scale, &mut self.remaining)?;
        let mut canvas = Pixmap::new(width, height).ok_or(RenderError::ResourceLimit)?;
        let unit = paths::Scale::new(width, height, bounds);
        let [r, g, b, _] = rgba;
        let base = [r, g, b, 255];
        if style.fill.is_some()
            && matches!(
                shape,
                Shape::TextBox(_) | Shape::Picture(_) | Shape::Group(_)
            )
        {
            paths::fill(&mut canvas, shape, style.fill.as_ref(), unit, base)?;
        }
        match shape {
            Shape::Group(members) => self.group(&mut canvas, id, members, depth + 1)?,
            Shape::Picture(picture) => {
                let decoded = picture::draw(&mut canvas, picture, page.unwrap_or(0), self.fonts)?;
                if let Some(notice) = decoded {
                    self.notices.push((id, notice));
                }
            }
            Shape::TextBox(value) => {
                if let (Some(content), Some(layout)) = (&content, layout) {
                    text::paint_slide(&mut canvas, unit, self.fonts, content, layout, base)?;
                } else if !value.is_empty() {
                    text::draw(&mut canvas, unit, self.fonts, self.model, id, value, base)?;
                }
            }
            Shape::Connector { .. } => {
                connector
                    .ok_or(RenderError::InvalidGeometry)?
                    .draw(&mut canvas, unit, base)?
            }
            Shape::Rectangle | Shape::Ellipse | Shape::Path(_) => {
                paths::fill(&mut canvas, shape, style.fill.as_ref(), unit, base)?
            }
        }
        if !matches!(shape, Shape::Connector { .. })
            && let Some(stroke) = style.stroke
        {
            paths::outline(&mut canvas, shape, unit, stroke)?;
        }
        if let Some(clip) = &style.clip {
            paths::clip(&mut canvas, clip, unit)?;
        }
        let shadow = if let Some(effect) = style.shadow {
            let mask = shadow::Mask::new(&canvas, bounds, effect, &mut self.remaining)?;
            command.coverage = union(bounds, mask.bounds);
            Some(mask)
        } else {
            None
        };
        Ok((
            command,
            Ink {
                texture: Some(canvas.take_demultiplied()),
                width,
                height,
                shadow,
                flips: [style.flip_x, style.flip_y],
            },
        ))
    }

    fn group(
        &mut self,
        canvas: &mut Pixmap,
        id: ObjectId,
        members: &[ObjectId],
        depth: u32,
    ) -> Result<()> {
        let children = members
            .iter()
            .map(|&member| self.layer(member, 0, [0, 0, 0, 255], None, depth, Some(id)))
            .collect::<Result<Vec<_>>>()?;
        let source = if self.model.slide_of(id)?.is_some() {
            let space = self.model.group_space(id)?;
            Rect::from_emu(
                space.left_emu,
                space.top_emu,
                space.width_emu,
                space.height_emu,
            )?
        } else {
            children
                .iter()
                .map(|(c, _)| c.rotated_bounds())
                .reduce(union)
                .ok_or(RenderError::InvalidGeometry)?
        };
        source.validate()?;
        let dx = (source.right - source.left) / f64::from(canvas.width());
        let dy = (source.bottom - source.top) / f64::from(canvas.height());
        let width = canvas.width() as usize;
        let pixels = canvas.data_mut().as_chunks_mut::<4>().0;
        for (command, ink) in children {
            let area = command.rotated_bounds();
            let x0 = ((area.left - source.left) / dx).floor() as usize;
            let x1 = (((area.right - source.left) / dx).ceil() as usize).min(width);
            let y0 = ((area.top - source.top) / dy).floor() as usize;
            let y1 = (((area.bottom - source.top) / dy).ceil() as usize).min(pixels.len() / width);
            for y in y0..y1 {
                for x in x0..x1 {
                    let at = Point {
                        x: source.left + (x as f64 + 0.5) * dx,
                        y: source.top + (y as f64 + 0.5) * dy,
                    };
                    ink.paint(&command, at, &mut pixels[y * width + x]);
                }
            }
        }
        Ok(())
    }
}
