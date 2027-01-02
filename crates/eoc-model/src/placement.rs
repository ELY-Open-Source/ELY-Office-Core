use std::collections::BTreeMap;
use std::sync::Arc;

use crate::{
    DiagnosticKind, Drawing, EditTarget, Model, ModelError, Object, ObjectId, Shape, SlideRect,
    Transaction,
};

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
    /// Drawn behind the text although the text keeps clear of it. Word does this with tight wrapping.
    pub behind: bool,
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
            behind: false,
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

    /// Whether the object is drawn before the text.
    pub fn is_behind(&self) -> bool {
        match self.wrap {
            WrapMode::Behind => true,
            WrapMode::InFront | WrapMode::Inline => false,
            WrapMode::Square | WrapMode::Tight | WrapMode::Through | WrapMode::TopBottom => {
                self.behind
            }
        }
    }

    pub fn validate(&self, drawing: &Drawing) -> Result<(), ModelError> {
        if !matches!(drawing.shape, Shape::Picture(_) | Shape::StoryBox(_)) {
            return Err(ModelError::InvalidLocation);
        }
        self.validate_frame(drawing.into())
    }

    pub fn validate_frame(&self, frame: SlideRect) -> Result<(), ModelError> {
        if (self.align_x.is_some() && frame.left_emu != 0)
            || (self.align_y.is_some() && frame.top_emu != 0)
        {
            return Err(ModelError::InvalidLocation);
        }
        if self.wrap == WrapMode::Inline
            && (frame.left_emu != 0
                || frame.top_emu != 0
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

fn assign_layers(
    levels: &mut BTreeMap<ObjectId, u32>,
    pending: &mut Vec<ObjectId>,
    previous: Option<u32>,
    limit: u64,
) -> Result<(), ModelError> {
    if pending.is_empty() {
        return Ok(());
    }
    let first = previous.map_or(0, |z| u64::from(z) + 1);
    let available = limit.saturating_sub(first);
    let count = pending.len() as u64;
    if available < count {
        let floor = u64::from(previous.unwrap_or_default());
        let ceiling = limit.min(u64::from(u32::MAX));
        if floor > ceiling {
            return Err(ModelError::InvalidLocation);
        }
        // With no free integer levels, retain stable document order within equal levels.
        for (index, id) in pending.drain(..).enumerate() {
            let z = floor + (ceiling - floor) * (index as u64 + 1) / (count + 1);
            levels.insert(id, z as u32);
        }
        return Ok(());
    }
    let step = (available / count).min(1024);
    for (index, id) in pending.drain(..).enumerate() {
        levels.insert(id, (first + (index as u64 + 1) * step - 1) as u32);
    }
    Ok(())
}

impl Model {
    /// Resolve relativeHeight independently behind and in front of the text.
    pub fn picture_layers(&self) -> Result<BTreeMap<ObjectId, u32>, ModelError> {
        let mut levels = BTreeMap::new();
        let mut previous = [None; 2];
        let mut pending = [Vec::new(), Vec::new()];
        for id in self.walk() {
            let entry = self.entry(id)?;
            let Object::Drawing(drawing) = entry.object.as_ref() else {
                continue;
            };
            if !matches!(drawing.shape, Shape::Picture(_) | Shape::StoryBox(_))
                || self.slide_of(id)?.is_some()
            {
                continue;
            }
            let plain = PictureLayout::for_drawing(drawing);
            let layout = entry.picture_layout.as_deref().unwrap_or(&plain);
            if layout.wrap == WrapMode::Inline {
                continue;
            }
            let group = usize::from(layout.is_behind());
            if let Some(level) = entry.picture_layer {
                levels.insert(id, level);
                assign_layers(
                    &mut levels,
                    &mut pending[group],
                    previous[group],
                    u64::from(level),
                )?;
                previous[group] = Some(level);
            } else {
                pending[group].push(id);
            }
        }
        for (mut ids, last) in pending.into_iter().zip(previous) {
            assign_layers(&mut levels, &mut ids, last, u64::from(u32::MAX) + 1)?;
        }
        Ok(levels)
    }

    pub fn picture_layer(&self, id: ObjectId) -> Result<Option<u32>, ModelError> {
        Ok(self.entry(id)?.picture_layer)
    }

    pub fn set_picture_layer(&mut self, id: ObjectId, level: u32) -> Result<(), ModelError> {
        let Object::Drawing(drawing) = self.object(id)? else {
            return Err(ModelError::InvalidLocation);
        };
        if !matches!(drawing.shape, Shape::Picture(_) | Shape::StoryBox(_))
            || self.slide_of(id)?.is_some()
            || self
                .picture_layout(id)?
                .unwrap_or(&PictureLayout::for_drawing(drawing))
                .wrap
                == WrapMode::Inline
        {
            return Err(ModelError::InvalidLocation);
        }
        self.check_edit_target(EditTarget::Object(id))?;
        self.objects
            .get_mut(&id)
            .ok_or(ModelError::MissingObject(id))?
            .picture_layer = Some(level);
        Ok(())
    }

    pub(super) fn check_anchor_position(
        &self,
        owner: ObjectId,
        byte: usize,
    ) -> Result<(), ModelError> {
        self.check_edit_target(EditTarget::Object(owner))?;
        self.paragraph_properties(owner)?
            .check_content(owner, &(byte..byte))
    }

    /// Other content that is kept but cannot be edited does not hold on to a picture beside it.
    pub(super) fn check_anchor_removal(
        &self,
        owner: ObjectId,
        byte: usize,
    ) -> Result<(), ModelError> {
        match self.check_edit_target(EditTarget::Object(owner)) {
            Ok(())
            | Err(ModelError::Restricted {
                reason: DiagnosticKind::UnsupportedObject,
                ..
            }) => {}
            Err(error) => return Err(error),
        }
        self.paragraph_properties(owner)?
            .check_content(owner, &(byte..byte))
    }

    pub fn picture_anchor(&self, id: ObjectId) -> Result<Option<(ObjectId, usize)>, ModelError> {
        Ok(self.entry(id)?.picture_anchor)
    }

    /// Whether an equation has no text beside it. Word treats several of them alike, also before a line
    /// break, but a single space already puts the equation into a line of text.
    pub fn equation_stands_alone(&self, equation: ObjectId) -> Result<bool, ModelError> {
        let Some((paragraph, _)) = self.picture_anchor(equation)? else {
            return Ok(true);
        };
        Ok(
            matches!(self.object(paragraph)?, Object::Paragraph(text) if text.trim_end_matches('\n').is_empty()),
        )
    }

    /// Ties a picture or an equation to a place in the text of a paragraph. An equation stands in the
    /// line there. Keep the object after its paragraph in byte order when writing a Word story.
    pub fn set_picture_anchor(
        &mut self,
        picture: ObjectId,
        paragraph: ObjectId,
        byte: usize,
    ) -> Result<(), ModelError> {
        if !matches!(
            self.object(picture)?,
            Object::Equation(_)
                | Object::Drawing(Drawing {
                    shape: Shape::Picture(_) | Shape::StoryBox(_),
                    ..
                })
        ) || !matches!(self.object(paragraph)?, Object::Paragraph(text) if text.is_char_boundary(byte))
            || self.slide_of(picture)?.is_some()
            || self.slide_of(paragraph)?.is_some()
        {
            return Err(ModelError::InvalidLocation);
        }
        let old = self.picture_anchor(picture)?;
        if old == Some((paragraph, byte)) {
            return Ok(());
        }
        if let Some((owner, at)) = old {
            if self
                .picture_layout(picture)?
                .is_some_and(|layout| layout.locked)
            {
                return Err(ModelError::InvalidLocation);
            }
            self.check_anchor_position(owner, at)?;
        }
        self.check_edit_target(EditTarget::Object(picture))?;
        self.check_anchor_position(paragraph, byte)?;
        self.objects
            .get_mut(&picture)
            .ok_or(ModelError::MissingObject(picture))?
            .picture_anchor = Some((paragraph, byte));
        if let Some((owner, _)) = old {
            self.incoming.remove(&(owner, picture));
        }
        self.incoming.insert((paragraph, picture));
        Ok(())
    }

    pub(super) fn rebased_pictures(
        &self,
        paragraph: ObjectId,
        before: &str,
        edits: &[(std::ops::Range<usize>, &str)],
    ) -> Result<Vec<(ObjectId, usize)>, ModelError> {
        let mut anchors = Vec::new();
        if !matches!(self.object(paragraph)?, Object::Paragraph(_)) {
            return Ok(anchors);
        }
        for id in self.dependents(paragraph)? {
            if let Some((owner, at)) = self.picture_anchor(id)?
                && owner == paragraph
            {
                anchors.push((id, at));
            }
        }
        anchors.sort_unstable_by_key(|&(_, at)| at);
        let mut map = crate::runs::map_edges(edits, before);
        anchors.retain_mut(|(_, at)| {
            let old = *at;
            *at = map(old);
            *at != old
        });
        Ok(anchors)
    }

    pub(super) fn move_pictures(
        &mut self,
        moved: Vec<(ObjectId, usize)>,
    ) -> Result<(), ModelError> {
        for (id, byte) in moved {
            let anchor = self
                .objects
                .get_mut(&id)
                .ok_or(ModelError::MissingObject(id))?
                .picture_anchor
                .as_mut()
                .ok_or(ModelError::InvalidLocation)?;
            anchor.1 = byte;
        }
        Ok(())
    }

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
        let layout = PictureLayout {
            behind: layout.is_behind() && layout.wrap != WrapMode::Behind,
            ..layout
        };
        let entry = self
            .objects
            .get_mut(&id)
            .ok_or(ModelError::MissingObject(id))?;
        if layout.wrap == WrapMode::Inline {
            entry.picture_layer = None;
        }
        entry.picture_layout = Some(Arc::new(layout));
        Ok(())
    }
}

impl Transaction<'_> {
    pub fn set_picture_layer(&mut self, picture: ObjectId, level: u32) -> Result<(), ModelError> {
        self.0.set_picture_layer(picture, level)
    }

    pub fn set_picture_anchor(
        &mut self,
        picture: ObjectId,
        paragraph: ObjectId,
        byte: usize,
    ) -> Result<(), ModelError> {
        self.0.set_picture_anchor(picture, paragraph, byte)
    }

    pub fn set_picture_layout(
        &mut self,
        id: ObjectId,
        layout: PictureLayout,
    ) -> Result<(), ModelError> {
        self.0.set_picture_layout(id, layout)
    }
}
