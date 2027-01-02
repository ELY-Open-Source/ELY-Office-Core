use crate::{Drawing, EditTarget, Form, Model, ModelError, Object, ObjectId, Shape, SlideId};
use std::collections::BTreeSet;
use std::sync::Arc;

mod effects;
mod picture_fill;
mod shadow;
pub use effects::{Effects, Glow, InnerShadow, Reflection};
pub use picture_fill::{PictureCover, PictureFill, PictureTiles};
pub use shadow::Shadow;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Segment {
    Move([i64; 2]),
    Line([i64; 2]),
    Quadratic([i64; 2], [i64; 2]),
    Cubic([i64; 2], [i64; 2], [i64; 2]),
    Close,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VectorPath {
    pub segments: Vec<Segment>,
    pub even_odd: bool,
}

impl VectorPath {
    fn validate(&self) -> Result<(), ModelError> {
        let mut open = false;
        let mut edge = false;
        for segment in &self.segments {
            match segment {
                Segment::Move(_) => open = true,
                _ if !open => return Err(ModelError::InvalidLocation),
                Segment::Close => open = false,
                _ => edge = true,
            }
        }
        edge.then_some(()).ok_or(ModelError::InvalidLocation)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorStop {
    pub offset: u32,
    pub rgba: [u8; 4],
}

/// The lines of equal color in a gradient that starts inside its shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CenterForm {
    /// Circles up to the one around the whole area, whatever its proportions.
    Circle,
    Rectangle,
    /// The ellipse that fills the area, and smaller ones.
    Ellipse,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fill {
    Solid([u8; 4]),
    Linear {
        angle: i32,
        stops: Vec<ColorStop>,
    },
    Radial {
        center: [i64; 2],
        radius_emu: u64,
        stops: Vec<ColorStop>,
    },
    /// From the inside of the shape to its edge. Both lists are insets from left, top, right and
    /// bottom in parts of 100000: `area` that of the gradient in the shape, negative beyond it,
    /// and `focus` that of the place with the first color in the area.
    Center {
        form: CenterForm,
        focus: [u32; 4],
        area: [i32; 4],
        stops: Vec<ColorStop>,
    },
    /// Eight by eight dots. On a slide they start at its corner and keep their size and direction
    /// when the shape is moved, turned or stretched, as in PowerPoint.
    Pattern {
        rows: [u8; 8],
        foreground: [u8; 4],
        background: [u8; 4],
        unit_emu: u64,
    },
    Picture(Arc<PictureFill>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stroke {
    pub width_emu: u64,
    pub rgba: [u8; 4],
}

/// How the lines of an outline meet at a corner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineJoin {
    Round,
    Bevel,
    /// A point of at most this length, in thousandths of a percent of the width of the line. A
    /// longer one is cut off.
    Miter(u32),
}

impl Default for LineJoin {
    fn default() -> Self {
        Self::Miter(400_000)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrawingStyle {
    /// The outline of a text box that is not a plain rectangle.
    pub form: Option<Arc<Form>>,
    pub fill: Option<Fill>,
    pub stroke: Option<Stroke>,
    /// The corners of the stroke.
    pub join: LineJoin,
    pub opacity: u8,
    pub shadow: Option<Shadow>,
    pub effects: Effects,
    pub clip: Option<VectorPath>,
    pub flip_x: bool,
    pub flip_y: bool,
    pub angle: i32,
}

impl Default for DrawingStyle {
    fn default() -> Self {
        Self {
            form: None,
            fill: None,
            stroke: None,
            join: LineJoin::default(),
            opacity: 255,
            shadow: None,
            effects: Effects::default(),
            clip: None,
            flip_x: false,
            flip_y: false,
            angle: 0,
        }
    }
}

impl DrawingStyle {
    pub fn transform_only(&self) -> bool {
        self.fill.is_none()
            && self.stroke.is_none()
            && self.shadow.is_none()
            && self.effects == Effects::default()
            && self.clip.is_none()
            && self.opacity == u8::MAX
    }

    pub(crate) fn validate(&self) -> Result<(), ModelError> {
        if let Some(path) = &self.clip {
            path.validate()?;
        }
        if self.stroke.is_some_and(|s| s.width_emu == 0) {
            return Err(ModelError::InvalidLocation);
        }
        match &self.fill {
            Some(Fill::Picture(picture)) => picture.validate(),
            Some(Fill::Pattern { unit_emu: 0, .. } | Fill::Radial { radius_emu: 0, .. }) => {
                Err(ModelError::InvalidLocation)
            }
            Some(Fill::Center { focus, area, .. })
                if [0, 1].iter().any(|&i| {
                    focus[i].saturating_add(focus[i + 2]) > 100_000
                        || i64::from(area[i]) + i64::from(area[i + 2]) >= 100_000
                }) =>
            {
                Err(ModelError::InvalidLocation)
            }
            Some(
                Fill::Linear { stops, .. }
                | Fill::Radial { stops, .. }
                | Fill::Center { stops, .. },
            ) if stops.len() < 2
                || stops.iter().any(|stop| stop.offset > 100_000)
                || stops.windows(2).any(|w| w[0].offset > w[1].offset) =>
            {
                Err(ModelError::InvalidLocation)
            }
            _ => Ok(()),
        }
    }
}

impl Model {
    pub fn drawing_style(&self, id: ObjectId) -> Result<Option<&DrawingStyle>, ModelError> {
        Ok(self.entry(id)?.drawing_style.as_deref())
    }

    /// Stores what a file states, also for an object that is locked or kept as it is.
    pub fn record_drawing_style(
        &mut self,
        id: ObjectId,
        style: DrawingStyle,
    ) -> Result<(), ModelError> {
        if !matches!(self.object(id)?, Object::Drawing(_)) {
            return Err(ModelError::InvalidLocation);
        }
        style.validate()?;
        self.check_slide_rotation(id, &style)?;
        self.keep_drawing_style(id, style)
    }

    fn keep_drawing_style(&mut self, id: ObjectId, style: DrawingStyle) -> Result<(), ModelError> {
        self.objects
            .get_mut(&id)
            .ok_or(ModelError::MissingObject(id))?
            .drawing_style = (style != DrawingStyle::default()).then(|| Arc::new(style));
        Ok(())
    }

    pub fn set_drawing_style(
        &mut self,
        id: ObjectId,
        style: DrawingStyle,
    ) -> Result<(), ModelError> {
        if !matches!(self.object(id)?, Object::Drawing(_)) {
            return Err(ModelError::InvalidLocation);
        }
        style.validate()?;
        self.check_slide_rotation(id, &style)?;
        self.check_edit_target(EditTarget::Object(id))?;
        self.keep_drawing_style(id, style)
    }

    pub(super) fn check_graphic(
        &self,
        id: Option<ObjectId>,
        shape: &Shape,
        owner: Option<SlideId>,
    ) -> Result<(), ModelError> {
        match shape {
            Shape::Path(p) => p.validate(),
            Shape::Group(children) => {
                if children.is_empty() {
                    return Err(ModelError::InvalidLocation);
                }
                let mut stack = children.clone();
                let mut seen = BTreeSet::new();
                while let Some(member) = stack.pop() {
                    if Some(member) == id {
                        return Err(ModelError::SelfReference(member));
                    }
                    if !seen.insert(member) || self.slide_of(member)? != owner {
                        return Err(ModelError::InvalidLocation);
                    }
                    if let Object::Drawing(Drawing {
                        shape: Shape::Group(group),
                        ..
                    }) = self.object(member)?
                    {
                        stack.extend(group);
                    }
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    pub fn insert_on_slide(
        &mut self,
        slide: SlideId,
        drawing: Drawing,
    ) -> Result<ObjectId, ModelError> {
        self.insert_slide_object(slide, Object::Drawing(drawing))
    }

    pub(crate) fn insert_slide_object(
        &mut self,
        slide: SlideId,
        object: Object,
    ) -> Result<ObjectId, ModelError> {
        if Some(slide) == self.deck.last() {
            return self.insert_at(object, Some(slide), self.order.len());
        }
        let index = self
            .slides()
            .iter()
            .position(|id| *id == slide)
            .ok_or(ModelError::MissingSlide(slide))?;
        let mut at = self.order.len();
        let later: BTreeSet<_> = self.slides()[index + 1..].iter().copied().collect();
        for (i, &id) in self.order().iter().enumerate() {
            if self.slide_of(id)?.is_some_and(|s| later.contains(&s)) {
                at = i;
                break;
            }
        }
        self.insert_at(object, Some(slide), at)
    }
}
