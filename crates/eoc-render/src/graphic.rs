use crate::geometry::Rotation;
use crate::image::MAX_PIXEL_BYTES;
use crate::simd::Kernels;
use crate::{
    Command, Draw, EMU_PER_LOGICAL_PX, ImageNotice, Point, Rect, RenderError, Target, Viewport,
};
use eoc_model::memory::{self, Category};
use eoc_model::{
    Drawing, DrawingStyle, Effects, Fill, LineJoin, Model, Object, ObjectId, ResolvedBox, Shape,
    SlideRect, Snapshot,
};
use eoc_text::Fonts;
use sha2::{Digest, Sha256};
use std::sync::OnceLock;
use tiny_skia::Pixmap;

mod aligned;
mod blend;
mod center;
pub(crate) use aligned::Area;
mod hit;
mod part;
mod paths;
mod pattern;
pub use blend::blended;
pub use center::CenterAxis;
pub use hit::{SlideHit, SlideHitMap, SlideRegion};
pub use paths::gradient_color;
pub use pattern::pattern_color;
mod picture;
mod picture_fill;
mod scaling;
use crate::display::Part;
use part::Choice;
pub use picture_fill::FillPicture;
pub use scaling::Medium;
mod effects;
mod shadow;
pub use shadow::CastShadow;
mod surface;
mod text;
pub(crate) use text::Outline;
pub use text::{
    AsianText, GlyphCanvas, LineRules, PositionedSlideLine, SlideTextInk, SlideTextLine, TextRule,
    layout_slide_text, styled_ranges, text_rules, text_style,
};
pub use text::{ColorGlyph, color_glyph};

type Result<T> = std::result::Result<T, RenderError>;
const PAINT_BATCH: usize = 256;

#[derive(Debug)]
pub(crate) struct Ink {
    texture: Option<Vec<u8>>,
    width: u32,
    height: u32,
    // Where the texture lies after the flips, before the turn. It can exceed the object's frame.
    area: Rect,
    shadow: Option<shadow::Mask>,
    flips: [bool; 2],
    digest: OnceLock<[u8; 32]>,
}

/// Bytes sampled by texel, four per texel for a color raster and one for a shadow mask.
pub(crate) struct Raster<'a> {
    pub(crate) bytes: &'a [u8],
    pub(crate) width: u32,
    pub(crate) height: u32,
}

fn mirror_rect(rect: Rect, center: Point, flips: [bool; 2]) -> Rect {
    let axis = |low: f64, high: f64, middle: f64, flip: bool| {
        if flip {
            (2. * middle - high, 2. * middle - low)
        } else {
            (low, high)
        }
    };
    let (left, right) = axis(rect.left, rect.right, center.x, flips[0]);
    let (top, bottom) = axis(rect.top, rect.bottom, center.y, flips[1]);
    Rect {
        left,
        top,
        right,
        bottom,
    }
}

pub(crate) fn multiply(a: u8, b: u8) -> u8 {
    ((u16::from(a) * u16::from(b) + 127) / 255) as u8
}

/// `Pixmap::take_demultiplied`, dividing only where a partly covered color differs from the last one.
pub(crate) fn straight(mut canvas: Pixmap) -> Vec<u8> {
    let mut last = [0; 4];
    let mut result = last;
    for pixel in canvas.data_mut().as_chunks_mut::<4>().0 {
        let alpha = pixel[3];
        if matches!(alpha, 0 | 255) {
            continue;
        }
        if *pixel != last {
            last = *pixel;
            let share = f64::from(alpha) / 255.;
            let [r, g, b, _] = last;
            let [r, g, b] = [r, g, b].map(|v| (f64::from(v) / share + 0.5) as u8);
            result = [r, g, b, alpha];
        }
        *pixel = result;
    }
    canvas.take()
}

fn pixel(u: f64, size: u32, flip: bool) -> usize {
    let position = (crate::nearest(u * f64::from(size)) as u32).min(size - 1);
    if flip {
        (size - 1 - position) as usize
    } else {
        position as usize
    }
}

impl Ink {
    fn plain(area: Rect) -> Self {
        Self {
            texture: None,
            width: 0,
            height: 0,
            area,
            shadow: None,
            flips: [false; 2],
            digest: OnceLock::new(),
        }
    }

    /// Where the texture and its shadow lie before the turn.
    pub(crate) fn extents(&self) -> impl Iterator<Item = Rect> {
        std::iter::once(self.area).chain(self.shadow.as_ref().map(|mask| mask.bounds))
    }

    /// Identifies the texels wherever the object lies.
    pub(crate) fn digest(&self) -> &[u8; 32] {
        self.digest.get_or_init(|| {
            let mut hash = Sha256::new();
            hash.update([self.flips[0].into(), self.flips[1].into()]);
            hash.update(self.width.to_le_bytes());
            hash.update(self.height.to_le_bytes());
            if let Some(texture) = &self.texture {
                hash.update(texture);
            }
            if let Some(shadow) = &self.shadow {
                shadow.hash(&mut hash);
            }
            hash.finalize().into()
        })
    }

    #[cfg(feature = "gpu")]
    pub(crate) fn raster(&self) -> Option<(Rect, Raster<'_>)> {
        let bytes = self.texture.as_ref()?;
        let raster = Raster {
            bytes,
            width: self.width,
            height: self.height,
        };
        Some((self.area, raster))
    }

    pub(crate) fn shadow(&self) -> Option<(Rect, Raster<'_>, [u8; 4])> {
        self.shadow.as_ref().map(shadow::Mask::raster)
    }

    #[cfg(feature = "gpu")]
    pub(crate) fn flips(&self) -> [bool; 2] {
        self.flips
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
        let area = self.area;
        if !area.contains(at) {
            return [0; 4];
        }
        let x = pixel(
            (at.x - area.left) / (area.right - area.left),
            self.width,
            self.flips[0],
        );
        let y = pixel(
            (at.y - area.top) / (area.bottom - area.top),
            self.height,
            self.flips[1],
        );
        let mut color = texture.as_chunks::<4>().0[y * self.width as usize + x];
        color[3] = multiply(color[3], command.rgba[3]);
        color
    }

    pub(crate) fn paint(
        &self,
        kernels: &Kernels,
        command: &Command,
        row: &mut [[u8; 4]],
        point: impl Fn(usize) -> Point,
    ) {
        let mut colors = [[0; 4]; PAINT_BATCH];
        for (batch, dst) in row.chunks_mut(PAINT_BATCH).enumerate() {
            let first = batch * PAINT_BATCH;
            let colors = &mut colors[..dst.len()];
            if let Some(shadow) = &self.shadow {
                for (index, color) in colors.iter_mut().enumerate() {
                    let at = command.local(point(first + index));
                    *color = shadow.at(at, self.flips, command.rgba[3]);
                }
                kernels.cover(dst.as_flattened_mut(), colors.as_flattened());
            }
            for (index, color) in colors.iter_mut().enumerate() {
                *color = self.color(command, point(first + index));
            }
            kernels.cover(dst.as_flattened_mut(), colors.as_flattened());
        }
    }
}

/// The part of an object that the texture of its effects holds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kept {
    Whole,
    /// Everything but the text, which still has its mirror picture.
    WithoutText,
    /// Only what lies below the body.
    Below,
}

/// Parts of an object as pictures, for outputs that keep shapes as paths.
#[derive(Default)]
pub struct Pictured {
    pub shadow: Option<CastShadow>,
    pub effects: Option<EffectPicture>,
}

/// The body of an object with its effects but without its text. A group without a soft edge keeps
/// its members out of it.
pub struct EffectPicture {
    /// As for a [`CastShadow`].
    pub corners: [Point; 3],
    pub size: [u32; 2],
    /// Straight colors, four bytes for each pixel.
    pub rgba: Vec<u8>,
}

/// Shadow and effects of an object on its slide, with two pixels for each logical one.
pub fn slide_pictures(snapshot: &Snapshot, fonts: &mut Fonts, id: ObjectId) -> Result<Pictured> {
    let model = snapshot.model();
    let effects = model.drawing_style(id)?.map(|style| style.effects);
    let effects = effects.unwrap_or_default();
    let group = matches!(drawing(model, id)?.shape, Shape::Group(_));
    let viewport = Viewport::new(1, 1, 2., 1.)?;
    let mut builder = Builder::new(snapshot, fonts, viewport, Medium::Paper);
    builder.kept = if group && effects.soft_edge_emu == 0 {
        Kept::Below
    } else if group {
        Kept::Whole
    } else {
        Kept::WithoutText
    };
    let draw = Draw::Drawing {
        id,
        angle: 0,
        rgba: [0, 0, 0, 255],
    };
    let (command, ink) = builder.prepare(draw)?;
    let corners = |area: Rect| {
        let [across, down] = ink.flips;
        let (mut xs, mut ys) = ([area.left, area.right], [area.top, area.bottom]);
        if across {
            xs.reverse();
        }
        if down {
            ys.reverse();
        }
        let corners = [(xs[0], ys[0]), (xs[1], ys[0]), (xs[0], ys[1])];
        corners.map(|(x, y)| command.placed(Point { x, y }))
    };
    let opacity = command.rgba[3];
    let shadow = ink.shadow().map(|(area, raster, [r, g, b, a])| CastShadow {
        corners: corners(area),
        size: [raster.width, raster.height],
        coverage: raster.bytes.to_vec(),
        rgba: [r, g, b, multiply(a, opacity)],
    });
    let picture = ink
        .texture
        .as_ref()
        .filter(|_| effects != Effects::default());
    let effects = picture.map(|texture| {
        let mut rgba = texture.clone();
        for color in rgba.as_chunks_mut::<4>().0 {
            color[3] = multiply(color[3], opacity);
        }
        EffectPicture {
            corners: corners(ink.area),
            size: [ink.width, ink.height],
            rgba,
        }
    });
    Ok(Pictured { shadow, effects })
}

pub(crate) struct Builder<'a> {
    snapshot: &'a Snapshot,
    model: &'a Model,
    text: Option<part::TextLayout>,
    plot: Option<(ObjectId, crate::chart::ChartLayout)>,
    fonts: &'a mut Fonts,
    scale: f64,
    remaining: usize,
    notices: Vec<(ObjectId, ImageNotice)>,
    kept: Kept,
    medium: Medium,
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

type PlacedText = ([u64; 2], Vec<PositionedSlideLine>);

// A scaled group enlarges the box. The type size stays and line breaking follows the new size.
fn slide_text(
    model: &Model,
    fonts: &mut Fonts,
    id: ObjectId,
    zoom: [f64; 2],
) -> Result<(ResolvedBox, Option<PlacedText>)> {
    let mut content = model.presented_box(id)?;
    content.width = (content.width as f64 * zoom[0]).round().max(1.) as u64;
    content.height = (content.height as f64 * zoom[1]).round().max(1.) as u64;
    if content.text().is_empty() {
        return Ok((content, None));
    }
    let layout = text::layout_slide_text(fonts, &content)?;
    let size = [layout.width, layout.height];
    let rows = SlideTextLine::positioned(layout, &content)?;
    Ok((content, Some((size, rows))))
}

fn drawing(model: &Model, id: ObjectId) -> Result<&Drawing> {
    let Object::Drawing(value) = model.object(id)? else {
        return Err(RenderError::UnsupportedObject(id));
    };
    Ok(value)
}

// Whole pixels added around the frame keep its own pixel grid in place.
struct Surface {
    width: u32,
    height: u32,
    pads: [u32; 4],
    area: Rect,
}

impl Surface {
    fn new(bounds: Rect, ink: Rect, scale: [f64; 2], remaining: &mut usize) -> Result<Self> {
        let width = ((bounds.right - bounds.left) * scale[0]).ceil().max(1.) as u32;
        let height = ((bounds.bottom - bounds.top) * scale[1]).ceil().max(1.) as u32;
        let dx = (bounds.right - bounds.left) / f64::from(width);
        let dy = (bounds.bottom - bounds.top) / f64::from(height);
        let pads = [
            (bounds.left - ink.left) / dx,
            (bounds.top - ink.top) / dy,
            (ink.right - bounds.right) / dx,
            (ink.bottom - bounds.bottom) / dy,
        ]
        .map(|n| (n - 1e-6).ceil().max(0.) as u32);
        let [left, top, right, bottom] = pads;
        let total = |size: u32, low: u32, high: u32| {
            size.checked_add(low)
                .and_then(|n| n.checked_add(high))
                .ok_or(RenderError::ResourceLimit)
        };
        let surface = Self {
            width: total(width, left, right)?,
            height: total(height, top, bottom)?,
            pads,
            area: Rect {
                left: bounds.left - f64::from(left) * dx,
                top: bounds.top - f64::from(top) * dy,
                right: bounds.right + f64::from(right) * dx,
                bottom: bounds.bottom + f64::from(bottom) * dy,
            },
        };
        surface.charge(remaining)?;
        Ok(surface)
    }

    fn charge(&self, remaining: &mut usize) -> Result<()> {
        let bytes = crate::image::pixel_bytes(self.width, self.height)
            .map_err(|_| RenderError::ResourceLimit)?;
        *remaining = remaining
            .checked_sub(bytes)
            .ok_or(RenderError::ResourceLimit)?;
        memory::claim(Category::Tiles, bytes as u64)?;
        Ok(())
    }

    fn canvas(&self) -> Result<Pixmap> {
        Pixmap::new(self.width, self.height).ok_or(RenderError::ResourceLimit)
    }

    fn body(&self) -> (u32, u32) {
        let [left, top, right, bottom] = self.pads;
        (self.width - left - right, self.height - top - bottom)
    }

    fn origin(&self) -> [f64; 2] {
        [f64::from(self.pads[0]), f64::from(self.pads[1])]
    }
}

fn stamp(canvas: &mut Pixmap, source: &Pixmap, [left, top]: [u32; 2], mirrored: bool) {
    let stride = canvas.width() as usize;
    let columns = source.width() as usize;
    let output = canvas.data_mut().as_chunks_mut::<4>().0;
    for (y, row) in source
        .data()
        .as_chunks::<4>()
        .0
        .chunks_exact(columns)
        .enumerate()
    {
        let start = (top as usize + y) * stride + left as usize;
        for (x, pixel) in output[start..start + columns].iter_mut().enumerate() {
            let front = row[if mirrored { columns - 1 - x } else { x }];
            let rest = 255 - front[3];
            for (out, value) in pixel.iter_mut().zip(front) {
                *out = value + multiply(*out, rest);
            }
        }
    }
}

fn grown(rect: Rect, by: f64) -> Rect {
    Rect {
        left: rect.left - by,
        top: rect.top - by,
        right: rect.right + by,
        bottom: rect.bottom + by,
    }
}

impl<'a> Builder<'a> {
    pub(crate) fn new(
        snapshot: &'a Snapshot,
        fonts: &'a mut Fonts,
        viewport: Viewport,
        medium: Medium,
    ) -> Self {
        Self {
            snapshot,
            model: snapshot.model(),
            text: None,
            plot: None,
            fonts,
            scale: viewport.ratio() / EMU_PER_LOGICAL_PX as f64,
            remaining: MAX_PIXEL_BYTES,
            notices: Vec::new(),
            kept: Kept::Whole,
            medium,
        }
    }

    /// Pixel bytes left for the objects of this frame.
    pub(crate) fn remaining(&self) -> usize {
        self.remaining
    }

    pub(crate) fn spend(&mut self, bytes: usize) -> Result<()> {
        let left = self.remaining.checked_sub(bytes);
        self.remaining = left.ok_or(RenderError::ResourceLimit)?;
        Ok(())
    }

    pub(crate) fn take_notices(&mut self) -> Vec<(ObjectId, ImageNotice)> {
        std::mem::take(&mut self.notices)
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
                        place: None,
                    },
                    Ink::plain(bounds),
                ))
            }
            Draw::Drawing { id, angle, rgba } => self.top(id, angle, rgba, None),
            Draw::Part {
                id,
                part,
                angle,
                rgba,
            } => {
                if matches!(self.model.object(id)?, Object::Chart(_)) {
                    return self.chart(id, part, angle, rgba);
                }
                let layer = self.top(id, angle, rgba, Some(Choice::Part(part)))?;
                Ok(match part {
                    Part::Text { .. } => self.cropped(layer),
                    _ => layer,
                })
            }
            Draw::PicturePage {
                id,
                page_index,
                angle,
                opacity,
            } => self.top(
                id,
                angle,
                [255, 255, 255, opacity],
                Some(Choice::Page(page_index)),
            ),
        }
    }

    // A group member can be drawn on its own, for example while only it is animated.
    fn top(
        &mut self,
        id: ObjectId,
        angle: i32,
        mut rgba: [u8; 4],
        choice: Option<Choice>,
    ) -> Result<(Command, Ink)> {
        let model = self.model;
        let parent = if model.slide_of(id)?.is_some() {
            model.group_parent(id)?
        } else {
            None
        };
        let mut owner = parent;
        while let Some(group) = owner {
            if !model.slide_object_visible(group)? {
                rgba[3] = 0;
            }
            if let Some(style) = model.drawing_style(group)? {
                if style.clip.is_some() {
                    return Err(RenderError::UnsupportedObject(id));
                }
                rgba[3] = multiply(rgba[3], style.opacity);
            }
            owner = model.group_parent(group)?;
        }
        let connector = matches!(drawing(model, id)?.shape, Shape::Connector { .. });
        if parent.is_none() || connector {
            return self.layer(id, angle, rgba, choice, 0, None);
        }
        self.layer(id, angle, rgba, choice, 0, parent)
    }

    /// The scale that gives an upright picture, or a shape that holds one, the pixels between its
    /// rounded edges, as Office places it.
    fn whole(&self, id: ObjectId, bounds: Rect) -> Result<[f64; 2]> {
        let place = self.model.slide_geometry(id)?.bounds;
        let sides = [
            (place.left_emu, place.width_emu, bounds.right - bounds.left),
            (place.top_emu, place.height_emu, bounds.bottom - bounds.top),
        ];
        Ok(sides.map(|(start, size, length)| {
            let start = start as f64;
            let covered =
                ((start + size as f64) * self.scale).round() - (start * self.scale).round();
            // A little less, so that rounding up gives this number again.
            (covered.max(1.) - 1e-6) / length
        }))
    }

    fn layer(
        &mut self,
        id: ObjectId,
        angle: i32,
        mut rgba: [u8; 4],
        choice: Option<Choice>,
        depth: u32,
        parent: Option<ObjectId>,
    ) -> Result<(Command, Ink)> {
        if depth > 64 {
            return Err(RenderError::ResourceLimit);
        }
        let object = drawing(self.model, id)?;
        let slide = self.model.slide_of(id)?.is_some();
        let edge = matches!(object.shape, Shape::Connector { .. });
        // A member is enlarged before it is drawn, so that a group stretches neither its lines nor
        // its shadow. Within its group it lies in a space of the size that the group has.
        let member = if edge || parent.is_none() || !slide {
            None
        } else if depth == 0 {
            Some(self.model.project_drawing(id)?)
        } else {
            Some(self.model.member_drawing(id)?)
        };
        let object = member.as_ref().map_or(object, |(drawing, _)| drawing);
        let shape = &object.shape;
        if slide && !self.model.slide_object_visible(id)? {
            rgba[3] = 0;
        }
        let (page, part) = match choice {
            Some(Choice::Page(page)) => (Some(page), Part::Object),
            Some(Choice::Part(part)) => (None, part),
            None => (None, Part::Object),
        };
        if page.is_some() && !matches!(shape, Shape::Picture(_)) {
            return Err(RenderError::UnsupportedObject(id));
        }
        let zoom = if slide {
            self.model.slide_zoom(id)?
        } else {
            [1.; 2]
        };
        let (content, rows) = if slide && matches!(shape, Shape::TextBox(_)) {
            let (mut content, rows) = self.placed_text(id, part, zoom)?;
            if let Some((_, placed)) = &member {
                let own = self.model.drawing_style(id)?.and_then(|s| s.fill.as_ref());
                if content.style.fill.as_ref() == own {
                    content.style.fill.clone_from(&placed.fill);
                }
                content.style.angle = placed.angle;
                content.style.flip_x = placed.flip_x;
                content.style.flip_y = placed.flip_y;
            }
            (Some(content), rows)
        } else {
            (None, None)
        };
        let range = match part {
            Part::Object | Part::Background => None,
            Part::Text { start, end }
                if content
                    .as_ref()
                    .is_some_and(|b| b.text().get(start..end).is_some()) =>
            {
                Some(start..end)
            }
            _ => return Err(RenderError::UnsupportedObject(id)),
        };
        let default = DrawingStyle::default();
        let style = content
            .as_ref()
            .map(|b| &b.style)
            .or(member.as_ref().map(|(_, style)| style))
            .or(self.model.drawing_style(id)?)
            .unwrap_or(&default);
        // A connector on a slide is defined by its end points alone.
        let stored = !(slide && edge);
        let flips = [stored && style.flip_x, stored && style.flip_y];
        let angle = angle
            .checked_add(if stored { style.angle } else { 0 })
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
        let bounds = match (&connector, &rows, &content) {
            (Some(edge), ..) => edge.bounds,
            (None, Some(([w, h], _)), Some(content))
                if (*w, *h) != (content.width, content.height) =>
            {
                let rect = SlideRect::from(object).resized(style, (*w).max(1), (*h).max(1))?;
                Rect::from_emu(rect.left_emu, rect.top_emu, rect.width_emu, rect.height_emu)?
            }
            _ => bounds(object)?,
        };
        let mut command = Command {
            target: Target::Drawing(id),
            bounds,
            coverage: bounds,
            ellipse: matches!(shape, Shape::Ellipse),
            angle,
            rgba,
            rotation: Rotation::new(angle),
            place: None,
        };
        if matches!(shape, Shape::Rectangle | Shape::Ellipse)
            && style.stroke.is_none()
            && style.clip.is_none()
            && style.fill.is_none()
            && style.shadow.is_none()
            && style.effects == Effects::default()
        {
            return Ok((command, Ink::plain(bounds)));
        }
        let mirrored = rows.is_some() && self.model.slide_transform(id)?.mirrored();
        // The children's textures are only needed until they are composed into this one.
        let (mut children, composed) = if let Shape::Group(members) = shape {
            let (children, room) = memory::collect(|| self.members(id, members, depth + 1));
            (children?, room)
        } else {
            (Vec::new(), Vec::new())
        };
        let form = match (&style.form, shape) {
            (Some(form), Shape::TextBox(_)) if slide => {
                let size = [bounds.right - bounds.left, bounds.bottom - bounds.top];
                let layout = form.layout(size.map(|v| v.round() as u64));
                Some(layout.ok_or(RenderError::InvalidGeometry)?)
            }
            _ => None,
        };
        // Effects belong to the body, so a text that is drawn on its own has none.
        let effects = if slide && part.paints_body() {
            style.effects
        } else {
            Effects::default()
        };
        let axes = if slide {
            self.model.slide_transform(id)?.enlarged(zoom).axes()
        } else {
            [[1., 0.], [0., 1.]]
        };
        let mirror = effects
            .reflection
            .and_then(|effect| effects::Mirror::new(effect, bounds, axes));
        let mut area = bounds;
        let mut source = None;
        if slide {
            let reached = match shape {
                Shape::Path(path) => path.hull(),
                _ => form.as_ref().and_then(|form| form.outline().hull()),
            };
            if let Some([l, t, r, b]) = reached {
                area = union(
                    area,
                    Rect {
                        left: bounds.left + l as f64,
                        top: bounds.top + t as f64,
                        right: bounds.left + r as f64,
                        bottom: bounds.top + b as f64,
                    },
                );
            }
            if let Shape::Group(_) = shape {
                let inner = Rect::from_emu(0, 0, object.width_emu, object.height_emu)?;
                for (command, _) in children.iter().filter(|(c, _)| c.rgba[3] != 0) {
                    let r = command.rotated_bounds();
                    area = union(
                        area,
                        Rect {
                            left: bounds.left + r.left,
                            top: bounds.top + r.top,
                            right: bounds.left + r.right,
                            bottom: bounds.top + r.bottom,
                        },
                    );
                }
                source = Some(inner);
            }
            if let Some((size, rows)) = &rows {
                for [x, y] in rows.iter().filter_map(|row| row.corners(*size)).flatten() {
                    let x = if mirrored { size[0] as f64 - x } else { x };
                    let (x, y) = (bounds.left + x, bounds.top + y);
                    area = Rect {
                        left: area.left.min(x),
                        top: area.top.min(y),
                        right: area.right.max(x),
                        bottom: area.bottom.max(y),
                    };
                }
            }
            if let Some(stroke) = style.stroke.filter(|_| !edge) {
                // The points of a path reach out as far as their limit lets them.
                let joins = match style.join {
                    LineJoin::Miter(limit) if matches!(shape, Shape::Path(_)) || form.is_some() => {
                        (f64::from(limit) / 100_000.).max(1.)
                    }
                    _ => 1.,
                };
                area = grown(area, stroke.width_emu as f64 / 2. * joins);
            }
            if let Some(glow) = effects.glow {
                area = grown(area, glow.radius_emu as f64);
            }
            // The blur reads what lies around the body.
            if let Some(inner) = effects.inner_shadow {
                area = grown(area, inner.blur_emu as f64);
            }
            if let Some(mirror) = &mirror {
                let shadow = style.shadow.map(|shadow| shadow::reach(area, shadow, axes));
                let painted = shadow.transpose()?.map_or(area, |cast| union(area, cast));
                area = union(area, mirror.reach(painted));
            }
            area.validate()?;
        }
        // A document alone has drawings outside slides, apart from worksheets with their own painter.
        let medium = match self.medium {
            Medium::Window if !slide => Medium::DocumentWindow,
            medium => medium,
        };
        let upright = axes[0][1] == 0. && axes[1][0] == 0.;
        let holds_picture = matches!(style.fill, Some(Fill::Picture(_)))
            || medium != Medium::Paper && matches!(shape, Shape::Picture(_));
        let scale = if slide && upright && holds_picture {
            self.whole(id, bounds)?
        } else {
            [self.scale; 2]
        };
        let surface = Surface::new(bounds, area, scale, &mut self.remaining)?;
        let (width, height) = surface.body();
        let mut canvas = surface.canvas()?;
        let mut casting = None;
        // With effects the text waits on a layer of its own until the body is finished.
        let mut words = if effects != Effects::default() && rows.is_some() {
            surface.charge(&mut self.remaining)?;
            Some(surface.canvas()?)
        } else {
            None
        };
        let steps = [
            (surface.area.right - surface.area.left) / f64::from(surface.width),
            (surface.area.bottom - surface.area.top) / f64::from(surface.height),
        ];
        let unit = paths::Scale::new(width, height, bounds).at(surface.origin());
        let on_slide =
            if slide && matches!(style.fill, Some(Fill::Pattern { .. } | Fill::Picture(_))) {
                Some(self.model.slide_transform(id)?.enlarged(zoom))
            } else {
                None
            };
        let [r, g, b, _] = rgba;
        let base = [r, g, b, 255];
        if let Some(form) = form.as_ref().filter(|_| part.paints_body()) {
            for piece in &form.parts {
                let shape = Shape::Path(piece.path.clone());
                let fill = style.fill.as_ref().and_then(|fill| piece.shade.apply(fill));
                if fill.is_some() {
                    paths::fill(
                        &mut canvas,
                        &shape,
                        fill.as_ref(),
                        unit,
                        base,
                        on_slide,
                        (self.fonts, medium),
                    )?;
                }
                if let Some(stroke) = style.stroke
                    && piece.stroked
                    && effects.inner_shadow.is_none()
                {
                    paths::outline(&mut canvas, &shape, unit, stroke, style.join)?;
                }
            }
        } else if part.paints_body()
            && style.fill.is_some()
            && matches!(
                shape,
                Shape::TextBox(_) | Shape::Picture(_) | Shape::Group(_)
            )
        {
            paths::fill(
                &mut canvas,
                shape,
                style.fill.as_ref(),
                unit,
                base,
                on_slide,
                (self.fonts, medium),
            )?;
        }
        match shape {
            Shape::Group(_) => {
                group(&mut canvas, &surface, source, &children)?;
                // The shadow of a group leaves out those that its members cast themselves.
                if style.shadow.is_some() && children.iter().any(|(_, ink)| ink.shadow.is_some()) {
                    let (charged, _room) = memory::collect(|| surface.charge(&mut self.remaining));
                    charged?;
                    for (_, ink) in &mut children {
                        ink.shadow = None;
                    }
                    let mut plain = surface.canvas()?;
                    group(&mut plain, &surface, source, &children)?;
                    casting = Some(plain);
                }
                drop(composed);
            }
            Shape::Picture(picture) => {
                let page = page.unwrap_or(0);
                let notice = if surface.pads == [0; 4] {
                    picture::draw(&mut canvas, picture, page, self.fonts, medium)?
                } else {
                    let _room = memory::reserve(
                        Category::Scratch,
                        u64::from(width) * u64::from(height) * 4,
                    )?;
                    let mut body = Pixmap::new(width, height).ok_or(RenderError::ResourceLimit)?;
                    let notice = picture::draw(&mut body, picture, page, self.fonts, medium)?;
                    let [left, top, ..] = surface.pads;
                    stamp(&mut canvas, &body, [left, top], false);
                    notice
                };
                if let Some(notice) = notice {
                    self.notices.push((id, notice));
                }
            }
            Shape::TextBox(_) if part == Part::Background => {}
            Shape::TextBox(value) => {
                if let (Some(content), Some(([w, h], rows))) = (&content, &rows) {
                    let size = Rect::from_emu(0, 0, *w, *h)?;
                    let [left, top] = surface.origin();
                    if mirrored {
                        let (charged, _room) =
                            memory::collect(|| surface.charge(&mut self.remaining));
                        charged?;
                        let mut layer = surface.canvas()?;
                        let right = f64::from(surface.pads[2]);
                        let unit = paths::Scale::new(width, height, size).at([right, top]);
                        text::paint_slide(
                            &mut layer, unit, self.fonts, content, rows, base, range,
                        )?;
                        stamp(words.as_mut().unwrap_or(&mut canvas), &layer, [0, 0], true);
                    } else {
                        let unit = paths::Scale::new(width, height, size).at([left, top]);
                        text::paint_slide(
                            words.as_mut().unwrap_or(&mut canvas),
                            unit,
                            self.fonts,
                            content,
                            rows,
                            base,
                            range,
                        )?;
                    }
                } else if !value.is_empty() && !slide {
                    text::draw(&mut canvas, unit, self.fonts, self.model, id, value, base)?;
                }
            }
            Shape::Connector { .. } => {
                connector
                    .ok_or(RenderError::InvalidGeometry)?
                    .draw(&mut canvas, unit, base)?
            }
            Shape::Rectangle | Shape::Ellipse | Shape::Path(_) | Shape::StoryBox(_) => paths::fill(
                &mut canvas,
                shape,
                style.fill.as_ref(),
                unit,
                base,
                on_slide,
                (self.fonts, medium),
            )?,
        }
        if let Some(inner) = effects.inner_shadow.filter(|_| source.is_none() && !edge) {
            effects::shade(&mut canvas, inner, steps)?;
            if let (Some(form), Some(stroke)) = (&form, style.stroke) {
                for piece in form.parts.iter().filter(|piece| piece.stroked) {
                    paths::outline(
                        &mut canvas,
                        &Shape::Path(piece.path.clone()),
                        unit,
                        stroke,
                        style.join,
                    )?;
                }
            }
        }
        if part.paints_body()
            && !edge
            && form.is_none()
            && let Some(stroke) = style.stroke
        {
            paths::outline(&mut canvas, shape, unit, stroke, style.join)?;
        }
        if let Some(clip) = &style.clip {
            paths::clip(&mut canvas, clip, unit)?;
        }
        let mut below = None;
        if self.kept == Kept::Below
            && depth == 0
            && let Some(glow) = effects.glow
        {
            let mut light = surface.canvas()?;
            effects::light(&mut light, &canvas, glow, steps)?;
            below = Some(light);
        }
        for body in [Some(&mut canvas), casting.as_mut()].into_iter().flatten() {
            if effects.soft_edge_emu > 0 {
                effects::soften(body, effects.soft_edge_emu, steps)?;
            }
            if let Some(glow) = effects.glow {
                effects::glow(body, glow, steps)?;
            }
        }
        // The members of a group have outputs of their own, and ask only for what lies below them.
        let kept = if depth == 0 { self.kept } else { Kept::Whole };
        let bare = style.fill.is_none() && style.stroke.is_none();
        if let Some(words) = words.take_if(|_| bare) {
            effects::lay(&mut canvas, &words);
        }
        let center = bounds.center();
        let area = mirror_rect(surface.area, center, flips);
        command.coverage = area;
        // Text on a filled or outlined shape lies inside the shadow that its body casts.
        let casts = part.paints_body() || bare;
        let mut shadow = if let Some(effect) = style.shadow.filter(|_| casts) {
            Some(shadow::Mask::new(
                casting.as_ref().unwrap_or(&canvas),
                surface.area,
                effect,
                axes,
                &mut self.remaining,
            )?)
        } else {
            None
        };
        let body = (kept == Kept::WithoutText).then(|| canvas.clone());
        if let Some(words) = &words {
            effects::lay(&mut canvas, words);
        }
        let whole = mirror.is_some().then(|| canvas.clone());
        if let Some(body) = body {
            canvas = body;
        } else if kept == Kept::Below {
            canvas = below.unwrap_or(surface.canvas()?);
        }
        if let (Some(mirror), Some(whole)) = (&mirror, &whole) {
            let under = |at| {
                let shadow = shadow.as_ref().map(|mask| mask.under(at));
                shadow.unwrap_or(tiny_skia::PremultipliedColorU8::TRANSPARENT)
            };
            mirror.paint(&mut canvas, whole, surface.area, steps, under)?;
        }
        if let Some(mask) = &mut shadow {
            mask.flip(center, flips);
            command.coverage = union(area, mask.bounds);
        }
        Ok((
            command,
            Ink {
                texture: Some(straight(canvas)),
                width: surface.width,
                height: surface.height,
                area,
                shadow,
                flips,
                digest: OnceLock::new(),
            },
        ))
    }

    fn members(
        &mut self,
        id: ObjectId,
        members: &[ObjectId],
        depth: u32,
    ) -> Result<Vec<(Command, Ink)>> {
        members
            .iter()
            .map(|&member| self.layer(member, 0, [0, 0, 0, 255], None, depth, Some(id)))
            .collect()
    }
}

// Members of a slide are drawn in the size that they have on it, those of other drawings in their own
// space, which the body of the group maps onto its frame.
fn group(
    canvas: &mut Pixmap,
    surface: &Surface,
    space: Option<Rect>,
    children: &[(Command, Ink)],
) -> Result<()> {
    let space = match space {
        Some(space) => space,
        None => children
            .iter()
            .map(|(c, _)| c.rotated_bounds())
            .reduce(union)
            .ok_or(RenderError::InvalidGeometry)?,
    };
    space.validate()?;
    let (body_width, body_height) = surface.body();
    let dx = (space.right - space.left) / f64::from(body_width);
    let dy = (space.bottom - space.top) / f64::from(body_height);
    let [x, y] = surface.origin();
    let (left, top) = (space.left - x * dx, space.top - y * dy);
    let width = canvas.width() as usize;
    let pixels = canvas.data_mut().as_chunks_mut::<4>().0;
    let kernels = Kernels::active();
    for (command, ink) in children {
        if command.rgba[3] == 0 {
            continue;
        }
        let area = command.rotated_bounds();
        let x0 = ((area.left - left) / dx).floor() as usize;
        let x1 = (((area.right - left) / dx).ceil() as usize).min(width);
        let y0 = ((area.top - top) / dy).floor() as usize;
        let y1 = (((area.bottom - top) / dy).ceil() as usize).min(pixels.len() / width);
        let area = Area {
            stride: width,
            columns: x0..x1,
            rows: y0..y1,
        };
        ink.paint_area(&kernels, command, pixels, &area, true, |x, y| Point {
            x: left + (x as f64 + 0.5) * dx,
            y: top + (y as f64 + 0.5) * dy,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn straight_colors_equal_the_library_for_every_channel_and_alpha() {
        let mut canvas = Pixmap::new(256, 256).unwrap();
        for (index, pixel) in canvas
            .data_mut()
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .enumerate()
        {
            let (alpha, value) = (index / 256, index % 256);
            let value = value.min(alpha) as u8;
            *pixel = [value, value / 2, alpha as u8 - value, alpha as u8];
        }
        assert_eq!(straight(canvas.clone()), canvas.take_demultiplied());
    }
}
