//! What the scale of fitted slide text belongs to: the one in the file, and the one a layout found
//! after a change.
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use super::{BoxDesign, BoxFit};
use crate::{Entry, Model, ModelError, Object, ObjectId, TextFormat};

/// The text, size and design that a scale was made for.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct FittedText {
    object: Arc<Object>,
    formats: Option<Arc<[TextFormat]>>,
    design: Option<Arc<BoxDesign>>,
}

impl FittedText {
    fn of(entry: &Entry) -> Self {
        Self {
            object: entry.object.clone(),
            formats: entry.formats.clone(),
            design: entry.box_design.clone(),
        }
    }

    pub(super) fn holds(&self, entry: &Entry) -> bool {
        let same = match (&*self.object, &*entry.object) {
            (Object::Drawing(a), Object::Drawing(b)) => {
                (a.width_emu, a.height_emu, &a.shape) == (b.width_emu, b.height_emu, &b.shape)
            }
            _ => false,
        };
        same && self.formats == entry.formats && self.design == entry.box_design
    }
}

/// Shared by all states of a document. A scale counts only for the text it was found for.
#[derive(Clone, Default)]
pub(crate) struct FoundFits(Arc<Mutex<HashMap<ObjectId, (FittedText, u32)>>>);

/// Where the scale of this box comes from, or who wants to know the one that a layout finds. Boxes
/// with the same content are equal whatever this says.
#[derive(Clone, Default)]
pub(crate) enum Report {
    #[default]
    Nobody,
    /// The file decided how its text fits, and nothing that this depends on has changed.
    Stored,
    Wanted {
        /// The text came with another scale, which says nothing about this content.
        changed: bool,
        by: Arc<(FoundFits, ObjectId, FittedText)>,
    },
}

impl Report {
    pub(super) fn new(model: &Model, id: ObjectId, entry: &Entry) -> Self {
        if entry.fitted.as_ref().is_some_and(|text| text.holds(entry)) {
            Self::Stored
        } else {
            Self::Wanted {
                changed: entry.fitted.is_some(),
                by: Arc::new((model.fits.clone(), id, FittedText::of(entry))),
            }
        }
    }

    pub(super) fn stored(&self) -> bool {
        matches!(self, Self::Stored)
    }

    pub(super) fn changed(&self) -> bool {
        matches!(self, Self::Wanted { changed: true, .. })
    }

    /// For content that is not the text of the file, such as the value of a field.
    pub(super) fn forget(&mut self) {
        if let Self::Wanted { .. } = self {
            *self = Self::Nobody;
        }
    }

    pub(super) fn found(&self, scale: u32) {
        if let Self::Wanted { by, .. } = self {
            let (fits, id, text) = &**by;
            let mut all = fits.0.lock().unwrap_or_else(PoisonError::into_inner);
            all.insert(*id, (text.clone(), scale));
        }
    }
}

impl PartialEq for Report {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Report {}

impl fmt::Debug for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Report")
    }
}

impl Model {
    /// Keep the stored scale of this text, or its full size without one, until the text, its size or
    /// its design changes. PowerPoint 16.0.20625 opens files like that, also where text overflows.
    pub fn record_fitted_text(&mut self, id: ObjectId) -> Result<(), ModelError> {
        let fitted = FittedText::of(self.entry(id)?);
        let entry = self.objects.get_mut(&id);
        entry.ok_or(ModelError::MissingObject(id))?.fitted = Some(Arc::new(fitted));
        Ok(())
    }

    /// Changed slide text whose last layout needs another scale than its design states. A file with
    /// these shows the text in the same size.
    pub fn found_fits(&self) -> Result<Vec<(ObjectId, BoxFit)>, ModelError> {
        let all = self.fits.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut known: Vec<_> = all
            .iter()
            .filter(|(id, (text, _))| {
                self.objects.get(id).is_some_and(|entry| {
                    text.holds(entry) && !entry.fitted.as_ref().is_some_and(|f| f.holds(entry))
                })
            })
            .map(|(id, (_, scale))| (*id, *scale))
            .collect();
        drop(all);
        known.sort_unstable();
        let mut fits = Vec::new();
        for (id, found) in known {
            let stated = self.effective_box(id)?.fit;
            let (scale, line_reduction) = match stated {
                BoxFit::Shrink { .. } => (100_000, 0),
                BoxFit::Scaled {
                    scale,
                    line_reduction,
                } => (scale, line_reduction),
                BoxFit::None | BoxFit::ResizeShape => continue,
            };
            if found != scale {
                fits.push((
                    id,
                    BoxFit::Scaled {
                        scale: found,
                        line_reduction,
                    },
                ));
            }
        }
        Ok(fits)
    }
}
