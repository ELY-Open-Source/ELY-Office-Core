//! Names of text properties, and one pass over every text format that a document stores.
use std::sync::Arc;

use super::append;
use crate::{
    BoxDesign, Entry, Format, Model, ModelError, Numbering, Object, ObjectId, ParagraphFlow,
    ParagraphProperties, ReferenceKind, RevisionKind, TextFormat, Transaction,
};

crate::limits::listed! {
/// A property of [`Format`] that not every file format can hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FormatProperty {
    Spacing,
    WidthPercent,
    Position,
    Kern,
    SnapToGrid,
    Hidden,
    UnderlineColor,
    Underline,
    Strike,
    Caps,
    SmallCaps,
    Emphasis,
    Ligatures,
    RightToLeft,
    Baseline,
    Language,
    AltLanguage,
    /// A gradient or pattern of a shape, slide, layout or master. No [`Format`] states it.
    MixedFill,
    /// The outline of a text box that is not a rectangle. No [`Format`] states it.
    Outline,
    /// How long the point of a corner may be before it is cut off. No [`Format`] states it.
    MiterLimit,
    /// The role of a box that only pages for notes have in the target. No [`Format`] states it.
    PaperRole,
}
}

impl Format {
    pub fn states(&self, property: FormatProperty) -> bool {
        match property {
            FormatProperty::Spacing => self.spacing.is_some(),
            FormatProperty::WidthPercent => self.width_percent.is_some(),
            FormatProperty::Position => self.position.is_some(),
            FormatProperty::Kern => self.kern.is_some(),
            FormatProperty::SnapToGrid => self.snap_to_grid.is_some(),
            FormatProperty::Hidden => self.hidden.is_some(),
            FormatProperty::UnderlineColor => self.underline_rgb.is_some(),
            FormatProperty::Underline => self.underline.is_some(),
            FormatProperty::Strike => self.strike.is_some(),
            FormatProperty::Caps => self.caps.is_some(),
            FormatProperty::SmallCaps => self.small_caps.is_some(),
            FormatProperty::Emphasis => self.emphasis.is_some(),
            FormatProperty::Ligatures => self.ligatures.is_some(),
            FormatProperty::RightToLeft => self.rtl.is_some(),
            FormatProperty::Baseline => self.baseline.is_some(),
            FormatProperty::Language => self.language.is_some(),
            FormatProperty::AltLanguage => self.alt_language.is_some(),
            FormatProperty::MixedFill
            | FormatProperty::Outline
            | FormatProperty::MiterLimit
            | FormatProperty::PaperRole => false,
        }
    }

    /// Removes the property. Returns whether its value differed from plain text.
    pub fn clear(&mut self, property: FormatProperty) -> bool {
        match property {
            FormatProperty::Spacing => self.spacing.take().is_some_and(|v| v != 0),
            FormatProperty::WidthPercent => self.width_percent.take().is_some_and(|v| v != 100),
            FormatProperty::Position => self.position.take().is_some_and(|v| v != 0),
            FormatProperty::Kern => self.kern.take().is_some_and(|v| v != 0),
            FormatProperty::SnapToGrid => self.snap_to_grid.take() == Some(false),
            FormatProperty::Hidden => self.hidden.take() == Some(true),
            FormatProperty::UnderlineColor => {
                let lined = self.underline.is_some_and(|v| v != Default::default());
                self.underline_rgb.take().is_some() && lined
            }
            FormatProperty::Underline => self
                .underline
                .take()
                .is_some_and(|v| v != Default::default()),
            FormatProperty::Strike => self.strike.take().is_some_and(|v| v != Default::default()),
            FormatProperty::Caps => self.caps.take() == Some(true),
            FormatProperty::SmallCaps => self.small_caps.take() == Some(true),
            FormatProperty::Ligatures => {
                (self.ligatures.take()).is_some_and(|v| v != Default::default())
            }
            FormatProperty::Emphasis => {
                (self.emphasis.take()).is_some_and(|v| v != Default::default())
            }
            FormatProperty::RightToLeft => self.rtl.take() == Some(true),
            FormatProperty::Baseline => self.baseline.take().is_some_and(|v| v != 0),
            FormatProperty::Language => self.language.take().is_some(),
            FormatProperty::AltLanguage => self.alt_language.take().is_some(),
            FormatProperty::MixedFill
            | FormatProperty::Outline
            | FormatProperty::MiterLimit
            | FormatProperty::PaperRole => false,
        }
    }
}

pub(crate) type Change<'a> = &'a mut dyn FnMut(&mut Format);

pub(crate) fn revise<T: Clone + PartialEq>(value: &mut Arc<T>, change: impl FnOnce(&mut T)) {
    let mut next = T::clone(value);
    change(&mut next);
    if next != **value {
        *value = Arc::new(next);
    }
}

fn runs(old: &[TextFormat], change: Change<'_>) -> Option<Vec<TextFormat>> {
    let mut next = old.to_vec();
    next.iter_mut().for_each(|run| change(&mut run.format));
    if next == old {
        return None;
    }
    let mut result = Vec::new();
    for run in next {
        append(&mut result, run.bytes, &run.format);
    }
    Some(result)
}

fn stored(formats: &mut Vec<TextFormat>, change: Change<'_>) {
    if let Some(changed) = runs(formats, change) {
        *formats = changed;
    }
}

fn numbering(list: &mut Numbering, change: Change<'_>) {
    let mut levels = list.levels.to_vec();
    levels
        .iter_mut()
        .for_each(|level| change(&mut level.format));
    if levels != *list.levels {
        list.levels = levels.into();
    }
}

pub(crate) fn flow(flow: &mut ParagraphFlow, change: Change<'_>) {
    if let Some(list) = &mut flow.numbering {
        numbering(list, change);
    }
}

fn properties(value: &mut ParagraphProperties, change: Change<'_>) {
    change(&mut value.mark);
    flow(&mut value.flow, change);
    for reference in &mut value.references {
        if let ReferenceKind::Footnote(note) | ReferenceKind::Endnote(note) = &mut reference.kind {
            if let Some(next) = runs(&note.format.runs, change) {
                note.format.runs = next;
            }
            for local in &mut note.format.paragraphs {
                flow(&mut local.flow, change);
            }
        }
    }
}

fn entry(value: &mut Entry, change: Change<'_>) {
    if let Object::Table(table) = &*value.object
        && table.document_layout().is_some()
    {
        let mut next = table.clone();
        next.revise_cells(&mut |cell| {
            change(&mut cell.format);
            if let Some(local) = &mut cell.flow {
                flow(local, change);
            }
        });
        if next != *table {
            value.object = Arc::new(Object::Table(next));
        }
    }
    if let Some(next) = value.formats.as_ref().and_then(|old| runs(old, change)) {
        value.formats = (!next.is_empty()).then(|| next.into());
    }
    if let Some(local) = &mut value.properties {
        revise(local, |local| properties(local, change));
    }
    if let Some(local) = &mut value.box_design {
        revise(local, |local| local.change_formats(change));
    }
    if value.box_design.as_deref() == Some(&BoxDesign::default()) {
        value.box_design = None;
    }
    if let Some(list) = &value.revisions {
        let mut next = list.to_vec();
        for revision in &mut next {
            for part in &mut revision.removed {
                stored(&mut part.previous, change);
            }
            match &mut revision.kind {
                RevisionKind::Deletion { formats, .. } | RevisionKind::MoveFrom { formats, .. } => {
                    stored(formats, change);
                }
                RevisionKind::Formatting { previous, mark } => {
                    stored(previous, change);
                    if let Some(format) = mark {
                        change(format);
                    }
                }
                RevisionKind::Paragraph { previous } => flow(&mut previous.flow, change),
                RevisionKind::Insertion | RevisionKind::MoveTo => {}
            }
        }
        if next != **list {
            value.revisions = Some(next.into());
        }
    }
}

impl Model {
    /// Passes every stored text format to `change`, with the object that holds it, or `None` for
    /// styles, masters, layouts and defaults. Formats in printed headers of worksheets are left out.
    pub fn change_formats(&mut self, mut change: impl FnMut(Option<ObjectId>, &mut Format)) {
        let model = self;
        let mut entries = Vec::new();
        for (&id, old) in &model.objects {
            let mut next = old.clone();
            entry(&mut next, &mut |format| change(Some(id), format));
            if next != *old {
                entries.push((id, next));
            }
        }
        for (id, next) in entries {
            model.objects.insert(id, next);
        }
        let common = &mut |format: &mut Format| change(None, format);
        let mut styles = Vec::new();
        for (&id, old) in &model.styles {
            let mut next = old.clone();
            common(&mut next.format);
            if next != *old {
                styles.push((id, next));
            }
        }
        for (id, next) in styles {
            model.styles.insert(id, next);
        }
        let mut names = Vec::new();
        for (&id, old) in &model.names {
            let mut next = Arc::clone(old);
            revise(&mut next, |named| flow(&mut named.flow, common));
            if !Arc::ptr_eq(&next, old) {
                names.push((id, next));
            }
        }
        for (id, next) in names {
            model.names.insert(id, next);
        }
        if let Some(format) = &mut model.document_format {
            revise(format, |format| common(format));
        }
        if let Some(settings) = &mut model.word_settings {
            revise(settings, |settings| {
                common(&mut settings.default_format);
                flow(&mut settings.default_flow, common);
            });
        }
        model.deck.change_formats(common);
    }

    /// Passes the properties of every paragraph to `change`, also of one that is closed to editing.
    pub fn change_properties(
        &mut self,
        mut change: impl FnMut(ObjectId, &mut ParagraphProperties),
    ) {
        let mut entries = Vec::new();
        for (&id, old) in &self.objects {
            if !matches!(*old.object, crate::Object::Paragraph(_)) {
                continue;
            }
            let mut next = old.clone();
            let mut own = old.properties.clone().unwrap_or_default();
            revise(&mut own, |own| change(id, own));
            next.properties = (*own != ParagraphProperties::default()).then_some(own);
            if next != *old {
                entries.push((id, next));
            }
        }
        for (id, next) in entries {
            self.objects.insert(id, next);
        }
    }
}

impl Transaction<'_> {
    /// See [`Model::change_properties`].
    pub fn change_properties(
        &mut self,
        change: impl FnMut(ObjectId, &mut ParagraphProperties),
    ) -> Result<(), ModelError> {
        self.0.change_properties(change);
        Ok(())
    }

    /// See [`Model::change_formats`].
    pub fn change_formats(
        &mut self,
        change: impl FnMut(Option<ObjectId>, &mut Format),
    ) -> Result<(), ModelError> {
        self.0.change_formats(change);
        Ok(())
    }
}
