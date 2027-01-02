use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, LazyLock};

use super::SlideId;
use crate::{
    Crop, Drawing, DrawingStyle, EditTarget, Effects, Model, ModelError, Object, ObjectId,
    Reflection, Shape, Transaction,
};

mod connect;
mod edit;
mod geometry;
mod layers;
mod locks;
mod outline;

pub use connect::ConnectionSite;
pub(super) use geometry::scale_local_by;
pub use geometry::{SlideGeometry, SlideRect};
pub use outline::SlideTransform;

type Result<T> = std::result::Result<T, ModelError>;

const LIMIT: i64 = 1 << 52;
const MAX_DEPTH: usize = 64;

pub(crate) fn remap_slide_shape(shape: &mut Shape, ids: &BTreeMap<ObjectId, ObjectId>) {
    let rebind = |id: &mut ObjectId| {
        if let Some(&new) = ids.get(id) {
            *id = new;
        }
    };
    match shape {
        Shape::Group(members) => members.iter_mut().for_each(rebind),
        Shape::Connector { start, end } => {
            rebind(start);
            rebind(end);
        }
        _ => {}
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlideObjectSettings {
    pub name: String,
    pub lock_position: bool,
    pub lock_size: bool,
    pub hidden: bool,
    pub child_space: Option<SlideRect>,
    /// Where a connector starts and ends. None lets that end face the other shape.
    pub connection: [Option<ConnectionSite>; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlideGuide {
    Horizontal(i64),
    Vertical(i64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlideObjectLayer {
    pub id: ObjectId,
    pub parent: Option<ObjectId>,
    pub depth: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlideSelection {
    slide: SlideId,
    ids: Vec<ObjectId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlideAlign {
    Left,
    Center,
    Right,
    Top,
    Middle,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignTo {
    Selection,
    Slide,
    First,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchSize {
    Width,
    Height,
    Both,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerOrder {
    Back,
    Backward,
    Forward,
    Front,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlideAxis {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SlideSnap {
    pub grid_emu: Option<i64>,
    pub guides: bool,
    pub objects: bool,
    pub tolerance_emu: i64,
}

impl SlideSelection {
    pub fn slide(&self) -> SlideId {
        self.slide
    }

    pub fn objects(&self) -> &[ObjectId] {
        &self.ids
    }

    fn check(&self, model: &Model, minimum: usize) -> Result<Option<ObjectId>> {
        model.slide_settings(self.slide)?;
        if self.ids.len() < minimum {
            return Err(ModelError::InvalidLocation);
        }
        let mut parent = None;
        let mut seen = BTreeSet::new();
        for (index, &id) in self.ids.iter().enumerate() {
            if !seen.insert(id) || model.slide_of(id)? != Some(self.slide) {
                return Err(ModelError::InvalidLocation);
            }
            let owner = model.group_parent(id)?;
            if index == 0 {
                parent = owner;
            } else if parent != owner {
                return Err(ModelError::InvalidLocation);
            }
        }
        Ok(parent)
    }

    fn roots(&self, model: &Model, minimum: usize) -> Result<()> {
        if self.check(model, minimum)?.is_some() {
            return Err(ModelError::InvalidLocation);
        }
        Ok(())
    }
}

impl Model {
    pub fn select_objects(&self, slide: SlideId, ids: &[ObjectId]) -> Result<SlideSelection> {
        let selection = SlideSelection {
            slide,
            ids: ids.to_vec(),
        };
        selection.check(self, 0)?;
        Ok(selection)
    }

    pub fn slide_object_settings(&self, id: ObjectId) -> Result<&SlideObjectSettings> {
        static DEFAULT: LazyLock<SlideObjectSettings> = LazyLock::new(SlideObjectSettings::default);
        let entry = self.entry(id)?;
        entry.slide.ok_or(ModelError::InvalidLocation)?;
        Ok(entry.slide_object.as_deref().unwrap_or(&DEFAULT))
    }

    pub fn set_slide_object_settings(
        &mut self,
        id: ObjectId,
        settings: SlideObjectSettings,
    ) -> Result<()> {
        let old = self.slide_object_settings(id)?;
        if old == &settings {
            return Ok(());
        }
        if settings.name.contains('\0') {
            return Err(ModelError::InvalidLocation);
        }
        if old.child_space != settings.child_space {
            if !matches!(
                self.object(id)?,
                Object::Drawing(Drawing {
                    shape: Shape::Group(_),
                    ..
                })
            ) {
                return Err(ModelError::InvalidLocation);
            }
            if let Some(space) = settings.child_space {
                space.validate()?;
            }
            self.check_slide_movement(id)?;
        }
        if old.connection != settings.connection {
            if !matches!(
                self.object(id)?,
                Object::Drawing(Drawing {
                    shape: Shape::Connector { .. },
                    ..
                })
            ) {
                return Err(ModelError::InvalidLocation);
            }
            self.check_slide_movement(id)?;
        }
        self.check_edit_target(EditTarget::Object(id))?;
        self.objects
            .get_mut(&id)
            .ok_or(ModelError::MissingObject(id))?
            .slide_object =
            (settings != SlideObjectSettings::default()).then(|| Arc::new(settings));
        Ok(())
    }

    pub fn slide_guides(&self, slide: SlideId) -> Result<&[SlideGuide]> {
        self.slide_settings(slide)?;
        Ok(self.deck.guides.get(&slide).map_or(&[], Arc::as_ref))
    }

    pub fn set_slide_guides(&mut self, slide: SlideId, guides: Vec<SlideGuide>) -> Result<()> {
        self.slide_settings(slide)?;
        self.check_document_input()?;
        for &guide in &guides {
            let (SlideGuide::Horizontal(at) | SlideGuide::Vertical(at)) = guide;
            if !(-LIMIT..=LIMIT).contains(&at) {
                return Err(ModelError::InvalidLocation);
            }
        }
        if guides.is_empty() {
            self.deck.guides.remove(&slide);
        } else {
            self.deck.guides.insert(slide, guides.into());
        }
        Ok(())
    }

    fn slide_drawing(&self, id: ObjectId) -> Result<&Drawing> {
        match self.object(id)? {
            Object::Drawing(drawing) if self.slide_of(id)?.is_some() => Ok(drawing),
            _ => Err(ModelError::InvalidLocation),
        }
    }

    pub fn group_parent(&self, id: ObjectId) -> Result<Option<ObjectId>> {
        let mut owner = None;
        for source in self.dependents(id)? {
            if matches!(
                self.object(source)?,
                Object::Drawing(Drawing {
                    shape: Shape::Group(_),
                    ..
                })
            ) && owner.replace(source).is_some()
            {
                return Err(ModelError::InvalidLocation);
            }
        }
        Ok(owner)
    }

    fn arrange<T>(&mut self, edit: impl FnOnce(&mut Model) -> Result<T>) -> Result<T> {
        let mut next = self.fork();
        let result = edit(&mut next)?;
        self.publish_deck(next)?;
        Ok(result)
    }
}

impl Transaction<'_> {
    pub fn set_slide_object_settings(
        &mut self,
        id: ObjectId,
        settings: SlideObjectSettings,
    ) -> Result<()> {
        self.0.set_slide_object_settings(id, settings)
    }

    pub fn set_slide_guides(&mut self, slide: SlideId, guides: Vec<SlideGuide>) -> Result<()> {
        self.0.set_slide_guides(slide, guides)
    }

    pub fn add_slide_guide(&mut self, slide: SlideId, guide: SlideGuide) -> Result<usize> {
        let mut guides = self.0.slide_guides(slide)?.to_vec();
        let index = guides.len();
        guides.push(guide);
        self.set_slide_guides(slide, guides)?;
        Ok(index)
    }

    pub fn move_slide_guide(
        &mut self,
        slide: SlideId,
        index: usize,
        position_emu: i64,
    ) -> Result<()> {
        let mut guides = self.0.slide_guides(slide)?.to_vec();
        let len = guides.len();
        let guide = guides
            .get_mut(index)
            .ok_or(ModelError::InvalidPosition { index, len })?;
        match guide {
            SlideGuide::Horizontal(at) | SlideGuide::Vertical(at) => *at = position_emu,
        }
        self.set_slide_guides(slide, guides)
    }

    pub fn remove_slide_guide(&mut self, slide: SlideId, index: usize) -> Result<()> {
        let mut guides = self.0.slide_guides(slide)?.to_vec();
        if index >= guides.len() {
            return Err(ModelError::InvalidPosition {
                index,
                len: guides.len(),
            });
        }
        guides.remove(index);
        self.set_slide_guides(slide, guides)
    }

    pub fn lock_objects(
        &mut self,
        selected: &SlideSelection,
        position: bool,
        size: bool,
    ) -> Result<()> {
        selected.check(self.0, 1)?;
        self.0.arrange(|next| {
            for &id in &selected.ids {
                let mut settings = next.slide_object_settings(id)?.clone();
                settings.lock_position = position;
                settings.lock_size = size;
                next.set_slide_object_settings(id, settings)?;
            }
            Ok(())
        })
    }
}
