use std::sync::Arc;

use super::{PlaceholderKind, SlideGuide, SlideId, SlideRect, SlideSize, arrange};
use crate::{
    CommentTarget, Drawing, Model, ModelError, Object, ObjectId, Shape, Snapshot, Transaction,
};

mod content;
mod scale;
use scale::Scale;

type Result<T> = std::result::Result<T, ModelError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlideResize {
    Fit,
    Fill,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlideOverflowTarget {
    Object(ObjectId),
    Field(PlaceholderKind),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlideOverflow {
    pub slide: SlideId,
    pub target: SlideOverflowTarget,
    /// Present only when the target already extended past an edge of the original page.
    pub before: Option<SlideRect>,
    pub after: SlideRect,
}

pub struct SlideResizePreview {
    pub snapshot: Snapshot,
    pub overflow: Vec<SlideOverflow>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SlideViewport {
    pub left_px: f64,
    pub top_px: f64,
    pub width_px: f64,
    pub height_px: f64,
    pub pixels_per_emu: f64,
}

impl SlideViewport {
    pub fn project(self, [x, y]: [f64; 2]) -> Option<[f64; 2]> {
        let point = [
            self.left_px + x * self.pixels_per_emu,
            self.top_px + y * self.pixels_per_emu,
        ];
        point.iter().all(|v| v.is_finite()).then_some(point)
    }

    /// The letterbox bars and the exclusive bottom and right edges are outside the slide.
    pub fn unproject(self, [x, y]: [f64; 2]) -> Option<[f64; 2]> {
        if !(self.left_px..self.left_px + self.width_px).contains(&x)
            || !(self.top_px..self.top_px + self.height_px).contains(&y)
            || !self.pixels_per_emu.is_finite()
            || self.pixels_per_emu <= 0.
        {
            return None;
        }
        Some([
            (x - self.left_px) / self.pixels_per_emu,
            (y - self.top_px) / self.pixels_per_emu,
        ])
    }
}

impl SlideSize {
    /// Display an existing layout in device pixels without changing its line breaking.
    pub fn fit_screen(self, width: u32, height: u32) -> Result<SlideViewport> {
        Scale::screen(self, width, height)
    }

    fn outside(self, bounds: SlideRect) -> bool {
        bounds.left_emu < 0
            || bounds.top_emu < 0
            || i128::from(bounds.left_emu) + i128::from(bounds.width_emu)
                > i128::from(self.width_emu)
            || i128::from(bounds.top_emu) + i128::from(bounds.height_emu)
                > i128::from(self.height_emu)
    }
}

fn visible(model: &Model, id: ObjectId) -> Result<Option<SlideRect>> {
    match model.object(id)? {
        Object::Drawing(_) => Ok(model.slide_geometry(id)?.visible_bounds),
        Object::Table(_) | Object::Chart(_) => {
            if model.slide_object_settings(id)?.hidden {
                return Ok(None);
            }
            model.slide_frame(id)
        }
        _ => Err(ModelError::InvalidLocation),
    }
}

impl Snapshot {
    pub fn preview_slide_resize(
        &self,
        size: SlideSize,
        mode: SlideResize,
    ) -> Result<SlideResizePreview> {
        let old_size = self
            .model()
            .slide_size()
            .ok_or(ModelError::InvalidLocation)?;
        let snapshot = self.preview_edit(|tx| tx.resize_slides(size, mode))?;
        let mut overflow = Vec::new();
        let model = snapshot.model();
        let pages = model.page_objects()?;
        for &slide in model.slides() {
            let objects = &pages[&slide];
            for &object in objects {
                if let Some(after) = visible(model, object)?.filter(|r| size.outside(*r)) {
                    let before = visible(self.model(), object)?.filter(|r| old_size.outside(*r));
                    overflow.push(SlideOverflow {
                        slide,
                        target: SlideOverflowTarget::Object(object),
                        before,
                        after,
                    });
                }
            }
            let mut fields = model.slide_field_boxes(slide, objects.iter().copied())?;
            fields.retain(|_, field| size.outside(field.frame));
            if fields.is_empty() {
                continue;
            }
            let original = self
                .model()
                .slide_field_boxes(slide, objects.iter().copied())?;
            for (slot, field) in fields {
                let before = original
                    .get(&slot)
                    .map(|previous| previous.frame)
                    .filter(|r| old_size.outside(*r));
                overflow.push(SlideOverflow {
                    slide,
                    target: SlideOverflowTarget::Field(slot.kind),
                    before,
                    after: field.frame,
                });
            }
        }
        Ok(SlideResizePreview { snapshot, overflow })
    }
}

impl Transaction<'_> {
    pub fn resize_slides(&mut self, size: SlideSize, mode: SlideResize) -> Result<()> {
        let old = self.0.slide_size().ok_or(ModelError::InvalidLocation)?;
        let scale = Scale::new(old, size, mode)?;
        self.0.check_document_input()?;
        self.0.check_complete()?;
        if old == size {
            return Ok(());
        }
        let mut next = self.0.fork();
        next.set_slide_size(size)?;
        let pages = self.0.slide_layers_by_page()?;
        for (page, layers) in pages {
            let mut guides = self.0.slide_guides(page)?.to_vec();
            for guide in &mut guides {
                match guide {
                    SlideGuide::Vertical(x) => *x = scale.coordinate(*x, 0)?,
                    SlideGuide::Horizontal(y) => *y = scale.coordinate(*y, 1)?,
                }
            }
            next.set_slide_guides(page, guides)?;
            for layer in layers {
                let id = layer.id;
                match self.0.object(id)? {
                    Object::Drawing(original) => {
                        scale.drawing(self.0, &mut next, id, original, layer.parent.is_some())?;
                    }
                    Object::Table(_) | Object::Chart(_) => {
                        if let Some(rect) = self.0.slide_frame(id)? {
                            next.set_slide_frame(id, scale.rect(rect, false)?)?;
                        }
                    }
                    _ => return Err(ModelError::InvalidLocation),
                }
            }
        }
        scale.content(self.0, &mut next)?;
        scale.comments(self.0, &mut next)?;
        for &id in next.order() {
            if matches!(next.object(id)?, Object::Drawing(_)) {
                next.slide_geometry(id)?;
            }
        }
        self.0.publish_deck(next)
    }
}

impl Scale {
    fn drawing(
        &self,
        before: &Model,
        next: &mut Model,
        id: ObjectId,
        original: &Drawing,
        local: bool,
    ) -> Result<()> {
        let mut drawing = original.clone();
        let frame = self.frame(
            original.into(),
            local,
            matches!(drawing.shape, Shape::Connector { .. }),
        )?;
        drawing.left_emu = frame.left_emu;
        drawing.top_emu = frame.top_emu;
        drawing.width_emu = frame.width_emu;
        drawing.height_emu = frame.height_emu;
        let mut style = before.drawing_style(id)?.cloned().unwrap_or_default();
        arrange::scale_local_by(&mut drawing, &mut style, self.ratio(), self.ratio(), true)?;
        next.replace(id, Object::Drawing(drawing))?;
        if before.drawing_style(id)?.is_some_and(|old| *old != style) {
            next.set_drawing_style(id, style)?;
        }
        let settings = before.slide_object_settings(id)?;
        if let Some(space) = settings.child_space {
            let mut settings = settings.clone();
            settings.child_space = Some(self.rect(space, true)?);
            next.set_slide_object_settings(id, settings)?;
        }
        Ok(())
    }

    fn comments(&self, before: &Model, next: &mut Model) -> Result<()> {
        for (id, comment) in before.comments() {
            let CommentTarget::Slide {
                slide,
                x_emu,
                y_emu,
            } = comment.target
            else {
                return Err(ModelError::InvalidComment);
            };
            let target = CommentTarget::Slide {
                slide,
                x_emu: self.coordinate(x_emu, 0)?,
                y_emu: self.coordinate(y_emu, 1)?,
            };
            if target != comment.target {
                target.validate(next)?;
                target.check_permission(next)?;
                let entry = next
                    .comments
                    .by_id
                    .get_mut(&id)
                    .ok_or(ModelError::MissingComment(id))?;
                Arc::make_mut(entry).target = target;
            }
        }
        Ok(())
    }
}
