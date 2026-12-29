use std::collections::BTreeMap;

use eoc_model::{Model, SlideSettings};

use crate::{DocumentApp, Error, Package, Parts, Result, keep, odf, opc};

pub(super) fn bind(
    model: &mut Model,
    start: usize,
    end: usize,
    records: &Result<BTreeMap<usize, SlideSettings>>,
) -> Result<()> {
    if model.slides().len() != end - start {
        return Err(Error::InvalidSlideIndex);
    }
    if let Ok(records) = records {
        for (&index, settings) in records.range(start..end) {
            let id = model.slides()[index - start];
            model.set_slide_settings(id, settings.clone())?;
        }
    }
    Ok(())
}

impl Package {
    pub fn check_show_comment(&self) -> Result<()> {
        if self.input.app() != DocumentApp::Show {
            return Err(Error::Unsupported);
        }
        self.show_settings.as_ref().map(|_| ()).map_err(|e| *e)
    }

    pub(super) fn write_deck(&self, after: &Model, out: &mut Parts) -> Result<()> {
        if self.input.app() != DocumentApp::Show {
            return Ok(());
        }
        let before = self.base.model();
        let changed_order = before.slides() != after.slides();
        if changed_order {
            let indices: BTreeMap<_, _> = before.slides().iter().copied().zip(0..).collect();
            let positions = after
                .slides()
                .iter()
                .map(|id| indices.get(id).copied().ok_or(Error::InvalidSlideIndex))
                .collect::<Result<Vec<_>>>()?;
            if self.parts.contains(odf::MIME) {
                odf::pages::reorder(out, &positions)?;
            } else {
                opc::pages::reorder(out, &positions)?;
            }
        }
        self.write_show_comment(after, out)
    }

    pub(super) fn write_show_comment(&self, after: &Model, out: &mut Parts) -> Result<()> {
        let before = self.base.model();
        let changed_order = before.slides() != after.slides();
        let original = self.parts.comment();
        let foreign = !original.is_empty() && !original.starts_with(b"ElyShow\n");
        let mut changed = changed_order && !foreign;
        for &id in after.slides() {
            let current = after.slide_settings(id)?;
            if current != before.slide_settings(id)? {
                changed = true;
            }
            if foreign && (current.score.is_some() || current.timer.is_some()) {
                return Err(Error::ShowCommentConflict);
            }
        }
        if changed {
            let comment = keep::encode(after)?;
            out.set_comment(comment)?;
        }
        Ok(())
    }
}
