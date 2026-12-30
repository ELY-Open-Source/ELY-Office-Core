use std::sync::Arc;

use crate::{Drawing, EditTarget, Model, ModelError, Object, ObjectId, Shape, Transaction};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum WrapMode {
    #[default]
    Inline,
    Square,
    Tight,
    Through,
    TopBottom,
    Behind,
    InFront,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum WrapSide {
    #[default]
    Both,
    Left,
    Right,
    Largest,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum HorizontalOrigin {
    #[default]
    Page,
    Margin,
    Column,
    Character,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum VerticalOrigin {
    #[default]
    Page,
    Margin,
    Paragraph,
    Line,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AnchorAlign {
    Start,
    Center,
    End,
    Inside,
    Outside,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PictureLayout {
    pub wrap: WrapMode,
    pub side: WrapSide,
    pub horizontal: HorizontalOrigin,
    pub vertical: VerticalOrigin,
    pub align_x: Option<AnchorAlign>,
    pub align_y: Option<AnchorAlign>,
    pub locked: bool,
    pub allow_overlap: bool,
    pub layout_in_cell: bool,
    /// Top, right, bottom and left distances in EMU.
    pub distances: [u32; 4],
    /// Polygon vertices in a 21600 × 21600 coordinate system.
    pub contour: Vec<(i32, i32)>,
}

impl Default for PictureLayout {
    fn default() -> Self {
        Self {
            wrap: WrapMode::Inline,
            side: WrapSide::Both,
            horizontal: HorizontalOrigin::Page,
            vertical: VerticalOrigin::Page,
            align_x: None,
            align_y: None,
            locked: false,
            allow_overlap: true,
            layout_in_cell: true,
            distances: [0; 4],
            contour: Vec::new(),
        }
    }
}

impl PictureLayout {
    pub fn for_drawing(drawing: &Drawing) -> Self {
        let anchored = drawing.left_emu != 0 || drawing.top_emu != 0;
        Self {
            wrap: if anchored {
                WrapMode::InFront
            } else {
                WrapMode::Inline
            },
            ..Self::default()
        }
    }

    pub fn validate(&self, drawing: &Drawing) -> Result<(), ModelError> {
        if !matches!(drawing.shape, Shape::Picture(_))
            || (self.align_x.is_some() && drawing.left_emu != 0)
            || (self.align_y.is_some() && drawing.top_emu != 0)
        {
            return Err(ModelError::InvalidLocation);
        }
        if self.wrap == WrapMode::Inline
            && (drawing.left_emu != 0
                || drawing.top_emu != 0
                || self.horizontal != HorizontalOrigin::Page
                || self.vertical != VerticalOrigin::Page
                || self.align_x.is_some()
                || self.align_y.is_some()
                || self.locked
                || !self.allow_overlap
                || !self.layout_in_cell)
        {
            return Err(ModelError::InvalidLocation);
        }
        if self.side != WrapSide::Both
            && !matches!(
                self.wrap,
                WrapMode::Square | WrapMode::Tight | WrapMode::Through
            )
        {
            return Err(ModelError::InvalidLocation);
        }
        self.validate_contour()
    }

    pub fn validate_contour(&self) -> Result<(), ModelError> {
        if self.contour.len() > 65536 {
            return Err(ModelError::ResourceLimit);
        }
        if !self.contour.is_empty() {
            if !matches!(self.wrap, WrapMode::Tight | WrapMode::Through) || self.contour.len() < 3 {
                return Err(ModelError::InvalidLocation);
            }
            let origin = self.contour[0];
            let second = self
                .contour
                .iter()
                .find(|&&p| p != origin)
                .ok_or(ModelError::InvalidLocation)?;
            let delta = |point: (i32, i32)| {
                (
                    i128::from(point.0) - i128::from(origin.0),
                    i128::from(point.1) - i128::from(origin.1),
                )
            };
            let (ax, ay) = delta(*second);
            if self.contour.iter().all(|&p| {
                let (bx, by) = delta(p);
                ax * by == ay * bx
            }) {
                return Err(ModelError::InvalidLocation);
            }
        }
        Ok(())
    }
}

impl Model {
    pub fn picture_layout(&self, id: ObjectId) -> Result<Option<&PictureLayout>, ModelError> {
        Ok(self.entry(id)?.picture_layout.as_deref())
    }

    pub fn set_picture_layout(
        &mut self,
        id: ObjectId,
        layout: PictureLayout,
    ) -> Result<(), ModelError> {
        let Object::Drawing(drawing) = self.object(id)? else {
            return Err(ModelError::InvalidLocation);
        };
        layout.validate(drawing)?;
        self.check_edit_target(EditTarget::Object(id))?;
        self.objects
            .get_mut(&id)
            .ok_or(ModelError::MissingObject(id))?
            .picture_layout = Some(Arc::new(layout));
        Ok(())
    }
}

impl Transaction<'_> {
    pub fn set_picture_layout(
        &mut self,
        id: ObjectId,
        layout: PictureLayout,
    ) -> Result<(), ModelError> {
        self.0.set_picture_layout(id, layout)
    }
}
