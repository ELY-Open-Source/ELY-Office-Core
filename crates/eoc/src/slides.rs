use eoc_io::Result;
use eoc_model::{EditTarget, ModelError, SlideId, SlidePaste, SlideThemeMode, Snapshot, Version};

use crate::{DocumentApp, EditOutcome, FileError, Session, SlidePasteTarget, View};

impl Session<'_> {
    /// Copies slides or objects of any open presentation as one undo step.
    ///
    /// The edit is published only after the destination format has stored and reopened the result.
    pub fn paste_slides(
        &self,
        expected: Version,
        source: &Snapshot,
        target: &SlidePasteTarget,
        theme: SlideThemeMode,
    ) -> Result<(Snapshot, SlidePaste)> {
        let opened = self.lookup(expected.document)?;
        let donor = self.documents.get(&source.version().document);
        opened
            .package
            .as_ref()
            .ok_or(FileError::Unsupported)?
            .paste_slides(
                &opened.document,
                expected,
                donor.and_then(|donor| donor.package.as_deref()),
                source,
                target,
                theme,
            )
    }

    /// Pastes the object of `set_clipboard_source` on a slide and selects the copy.
    pub fn paste_clipboard(
        &self,
        view: &mut View,
        expected: Version,
        slide: SlideId,
        theme: SlideThemeMode,
    ) -> Result<(EditOutcome, SlidePaste)> {
        if view.document() != expected.document {
            return Err(ModelError::WrongDocument.into());
        }
        let (source, object) = self.clipboard_source().ok_or(ModelError::InvalidLocation)?;
        let model = source.model();
        let page = model.slide_of(object)?.ok_or(ModelError::InvalidLocation)?;
        let target = SlidePasteTarget::Objects {
            selection: model.select_objects(page, &[object])?,
            slide,
        };
        let (snapshot, paste) = self.paste_slides(expected, source, &target, theme)?;
        let copy = EditTarget::Object(paste.objects[&object]);
        self.select_targets(view, snapshot.version(), &[copy])?;
        Ok((self.outcome(view, snapshot), paste))
    }

    pub(crate) fn pastes_object(&self, view: &View) -> bool {
        let slide = self
            .clipboard_source()
            .and_then(|(source, id)| source.model().slide_of(id).ok().flatten());
        slide.is_some()
            && view.preedit().is_none()
            && self
                .input(view.document())
                .is_ok_and(|input| input.app() == DocumentApp::Show)
            && self.text_ranges(view).is_ok_and(|ranges| ranges.is_empty())
    }

    /// Returns the result and losses of a paste without changing the document.
    pub fn preview_slide_paste(
        &self,
        expected: Version,
        source: &Snapshot,
        target: &SlidePasteTarget,
        theme: SlideThemeMode,
    ) -> Result<(Snapshot, SlidePaste)> {
        let opened = self.lookup(expected.document)?;
        let donor = self.documents.get(&source.version().document);
        opened
            .package
            .as_ref()
            .ok_or(FileError::Unsupported)?
            .preview_slide_paste(
                &opened.document,
                expected,
                donor.and_then(|donor| donor.package.as_deref()),
                source,
                target,
                theme,
            )
    }
}
