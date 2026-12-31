use std::collections::BTreeMap;

use eoc_model::{Model, ObjectId, SlideId, SlideNavigation, SlideSettings};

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

fn page_list(model: &Model, pages: &mut Vec<(SlideId, Vec<ObjectId>)>) -> Result<()> {
    let mut groups = model.page_objects()?;
    for &id in model.slides() {
        let ids = groups.remove(&id).ok_or(Error::InvalidSlideIndex)?;
        pages.push((
            id,
            crate::slides::ordered_objects(model, crate::slides::order::roots(model, &ids)?)?,
        ));
    }
    Ok(())
}

pub(super) fn navigation(
    parts: &Parts,
    previous: Option<&Model>,
    batch: &Model,
) -> Result<SlideNavigation> {
    let mut pages = Vec::new();
    if let Some(old) = previous {
        page_list(old, &mut pages)?;
    }
    page_list(batch, &mut pages)?;
    if parts.contains(odf::MIME) {
        odf::pages::read_navigation(parts, &pages)
    } else {
        opc::pages::read_navigation(parts, &pages)
    }
}

pub(super) fn properties(
    parts: &Parts,
    model: &mut Model,
    start: usize,
    total: usize,
    defer: bool,
) -> Result<()> {
    if model.slides().is_empty() {
        return Ok(());
    }
    if parts.contains(odf::MIME) {
        odf::pages::read_properties(parts, model, start, total)?;
        odf::slides::media::read(parts, model, start, defer)?;
        odf::slides::transition::read(parts, model, start)?;
        odf::slides::transition::sound::read(parts, model, start)?;
        odf::slides::animation::read(parts, model, start)?;
        odf::slides::review::read(parts, model, start).inspect_err(|code| {
            eprintln!("stage=odf_slides_review_read start={start} code={code:?}")
        })
    } else {
        opc::pages::read_properties(parts, model, start, total)?;
        crate::slides::media::read(parts, model, start, defer)?;
        crate::slides::transition::read(parts, model, start)?;
        crate::slides::media::sound::read(parts, model, start)?;
        crate::slides::animation::read(parts, model, start)?;
        crate::slides::review::read(parts, model, start)
            .inspect_err(|code| eprintln!("stage=slides_review_read start={start} code={code:?}"))
    }
}

impl Package {
    pub fn edit_slideshow(&self) -> Result<(Self, eoc_model::Document)> {
        let crate::Input::Slideshow(class) = self.input else {
            return Err(Error::Unsupported);
        };
        if self.loader.is_some() {
            return Err(Error::Incomplete);
        }
        self.check_show_comment()?;
        let book = opc::Opc::open(&self.parts)?;
        if book.has_macros || book.signed || book.write_protected {
            return Err(Error::ReadOnly);
        }
        let format = crate::FileFormat::Pptx(class);
        if self.protection.as_ref().is_some_and(|p| !p.allows(format)) {
            return Err(Error::ProtectionRequired);
        }
        let mut out = self.parts.clone();
        book.declare_document(&mut out)?;
        let (mut copy, document) = Self::decode(out, None, None)?;
        if copy.input != crate::Input::Document(format) || document.is_read_only() {
            return Err(Error::Unrepresentable);
        }
        copy.protection = self.protection.clone();
        eprintln!(
            "stage=slideshow_edit class={class:?} pages={}",
            copy.body.total
        );
        Ok((copy, document))
    }

    pub fn check_show_comment(&self) -> Result<()> {
        if self.input.app() != DocumentApp::Show {
            return Err(Error::Unsupported);
        }
        self.show_settings.as_ref().map(|_| ()).map_err(|e| *e)
    }

    pub(super) fn write_deck(&self, source: &Parts, after: &Model, out: &mut Parts) -> Result<()> {
        if self.input.app() != DocumentApp::Show {
            return Ok(());
        }
        let before = self.base.model();
        if source.contains(odf::MIME) {
            odf::pages::write_properties(source, out, before, after)
                .inspect_err(|code| eprintln!("stage=odf_pages_write_properties code={code:?}"))?;
            odf::slides::design::write(source, out, before, after)
                .inspect_err(|code| eprintln!("stage=odf_slides_design_write code={code:?}"))?;
            odf::pages::write_layout(out, before, after)
                .inspect_err(|code| eprintln!("stage=odf_pages_write_layout code={code:?}"))?;
            odf::slides::media::write(out, before, after)
                .inspect_err(|code| eprintln!("stage=odf_slides_media_write code={code:?}"))?;
            odf::slides::transition::write(out, before, after)
                .inspect_err(|code| eprintln!("stage=odf_slides_transition_write code={code:?}"))?;
            odf::slides::transition::sound::write(out, before, after)
                .inspect_err(|code| eprintln!("stage=odf_slides_sound_write code={code:?}"))?;
            odf::slides::animation::write(out, before, after)
                .inspect_err(|code| eprintln!("stage=odf_slides_animation_write code={code:?}"))?;
            odf::slides::review::write(out, before, after)
                .inspect_err(|code| eprintln!("stage=odf_slides_review_write code={code:?}"))?;
        } else {
            opc::pages::write_properties(source, out, before, after)
                .inspect_err(|code| eprintln!("stage=opc_pages_write_properties code={code:?}"))?;
            crate::slides::write_design(&opc::Opc::open(source)?, out, before, after)?;
            opc::pages::guides::write(out, before, after)?;
            crate::slides::media::write(out, before, after)
                .inspect_err(|code| eprintln!("stage=slides_media_write code={code:?}"))?;
            crate::slides::transition::write(out, before, after)
                .inspect_err(|code| eprintln!("stage=slides_transition_write code={code:?}"))?;
            crate::slides::media::sound::write(out, before, after)
                .inspect_err(|code| eprintln!("stage=slides_sound_write code={code:?}"))?;
            crate::slides::animation::write(out, before, after)
                .inspect_err(|code| eprintln!("stage=slides_animation_write code={code:?}"))?;
            crate::slides::review::write(out, before, after)
                .inspect_err(|code| eprintln!("stage=slides_review_write code={code:?}"))?;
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
            if !changed_order && current != before.slide_settings(id)? {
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
