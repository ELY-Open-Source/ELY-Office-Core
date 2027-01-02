//! Pages pasted from another presentation keep their own markup until the file is written.
use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    Model, ObjectId, SlideGuide, SlideId, SlideLimits, SlideLoss, SlideLossKind, SlidePaste,
    SlideReviewSupport, SlideSelection, SlideThemeMode, SlideTransfer, Snapshot, Transaction,
};

use crate::{
    DocumentApp, Error, FileFormat, Input, OdfVersion, Package, Parts, Result, conversion, held,
    odf, opc, slides,
};

mod import;
mod markup;
pub(crate) use import::retarget;

#[derive(Clone)]
pub(crate) struct Graft {
    donor: Parts,
    base: Snapshot,
    /// Source pages and the destination layout used while copying their markup.
    pages: BTreeMap<SlideId, String>,
    design: BTreeMap<String, String>,
    unbind: bool,
    copies: BTreeMap<SlideId, SlideId>,
}

/// Adds the text properties that the copies lost. Those of a design that stays behind do not count.
fn lost_text(
    losses: &held::Losses,
    input: &Model,
    target: &SlidePasteTarget,
    theme: SlideThemeMode,
    result: &mut SlidePaste,
) -> Result<()> {
    let first = match target {
        SlidePasteTarget::Slides { slides, .. } => slides.first().copied(),
        SlidePasteTarget::Objects { selection, .. } => match selection.objects().iter().next() {
            Some(&id) => input.slide_of(id)?,
            None => None,
        },
    };
    for &(object, property) in losses {
        let slide = match object {
            Some(id) if result.objects.contains_key(&id) => input.slide_of(id)?,
            None if theme == SlideThemeMode::KeepSource => first,
            _ => None,
        };
        if let Some(slide) = slide {
            result.losses.push(SlideLoss {
                slide,
                object,
                kind: SlideLossKind::TextProperty(property),
            });
        }
    }
    Ok(())
}

/// Adds what the copied charts lost.
fn lost_charts(
    losses: &[(ObjectId, SlideLossKind)],
    input: &Model,
    result: &mut SlidePaste,
) -> Result<()> {
    for (object, kind) in losses {
        if result.objects.contains_key(object)
            && let Some(slide) = input.slide_of(*object)?
        {
            result.losses.push(SlideLoss {
                slide,
                object: Some(*object),
                kind: kind.clone(),
            });
        }
    }
    Ok(())
}

/// Where the copied slides or objects go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SlidePasteTarget {
    /// Insert the listed source slides at this position.
    Slides { slides: Vec<SlideId>, at: usize },
    /// Add the selected source objects to this slide.
    Objects {
        selection: SlideSelection,
        slide: SlideId,
    },
}

fn themed(input: Input) -> bool {
    matches!(
        input,
        Input::Document(FileFormat::Pptx(_)) | Input::Template(FileFormat::Pptx(_))
    )
}

impl Package {
    fn conformance(&self) -> Option<crate::Conformance> {
        match self.input {
            Input::Document(FileFormat::Pptx(class))
            | Input::Template(FileFormat::Pptx(class))
            | Input::Slideshow(class) => Some(class),
            _ => None,
        }
    }

    pub(crate) fn grafts(&self) -> Result<Vec<Graft>> {
        Ok(self
            .grafts
            .lock()
            .map_err(|_| Error::SourceLockPoisoned)?
            .clone())
    }

    fn native(
        &self,
        donor: &Package,
        source: &Model,
        target: &Model,
        slides: &[SlideId],
        theme: SlideThemeMode,
    ) -> Result<Option<Graft>> {
        if !themed(self.input)
            || self.conformance() != donor.conformance()
            || donor.loader.is_some()
            || self.base.version().document == donor.base.version().document
        {
            return Ok(None);
        }
        let origin = donor.base.model();
        let mut design = BTreeMap::new();
        let known = self.grafts()?;
        for graft in &known {
            if graft.base.version().document == donor.base.version().document {
                design.extend(graft.design.clone());
            }
        }
        let mut reserved: BTreeSet<_> = import::reserved(&self.parts)?;
        for key in target
            .slide_design()
            .layouts
            .keys()
            .chain(target.slide_design().masters.keys())
            .chain(target.slide_design().themes.keys())
            .chain(known.iter().flat_map(|graft| graft.design.values()))
        {
            reserved.insert(key.to_ascii_lowercase());
        }
        let shared = self
            .base
            .model()
            .slide_design()
            .layouts
            .keys()
            .next()
            .cloned();
        let mut pages = BTreeMap::new();
        for &slide in slides {
            let page = source.slide_source(slide).unwrap_or(slide);
            let layout = source.page_design(slide)?.layout.as_ref();
            if !origin.slides().contains(&page) || layout.is_none() {
                return Ok(None);
            }
            let current =
                match theme {
                    SlideThemeMode::UseDestination => shared.clone(),
                    SlideThemeMode::KeepSource => {
                        let name = layout.ok_or(Error::InvalidPackage)?;
                        let stored = origin.slide_design();
                        let Some(entry) = stored.layouts.get(name).filter(|entry| {
                            source.slide_design().layouts.get(name) == Some(*entry)
                        }) else {
                            return Ok(None);
                        };
                        let Some(master) = stored.masters.get(&entry.master).filter(|master| {
                            source.slide_design().masters.get(&entry.master) == Some(*master)
                        }) else {
                            return Ok(None);
                        };
                        let Some(theme) = master.theme.as_ref().filter(|key| {
                            stored.themes.get(*key) == source.slide_design().themes.get(*key)
                        }) else {
                            return Ok(None);
                        };
                        for key in [name, &entry.master, theme] {
                            if !design.contains_key(key) {
                                let path = import::vacant(key, &mut reserved)?;
                                design.insert(key.clone(), path);
                            }
                        }
                        Some(design[name].clone())
                    }
                };
            let Some(current) = current else {
                return Ok(None);
            };
            pages.insert(page, current);
        }
        Ok(Some(Graft {
            donor: donor.parts.clone(),
            base: donor
                .materialize_media(&donor.base)?
                .unwrap_or_else(|| donor.base.clone()),
            pages,
            design,
            unbind: theme == SlideThemeMode::UseDestination,
            copies: BTreeMap::new(),
        }))
    }

    fn review_support(&self) -> SlideReviewSupport {
        match self.input {
            Input::Document(FileFormat::Odp(version))
            | Input::Template(FileFormat::Odp(version)) => match version {
                OdfVersion::V1_2 | OdfVersion::V1_3 => SlideReviewSupport::None,
                OdfVersion::V1_4 => SlideReviewSupport::Comments,
                OdfVersion::V1_4Extended => SlideReviewSupport::Threads,
            },
            _ => SlideReviewSupport::Threads,
        }
    }

    fn slide_limits(&self, source: &Model, target: &SlidePasteTarget) -> Result<SlideLimits> {
        let odp = self.parts.contains(odf::MIME);
        let pages = match target {
            SlidePasteTarget::Slides { slides, .. } => slides.clone(),
            SlidePasteTarget::Objects { selection, .. } => vec![selection.slide()],
        };
        let mut effects = BTreeSet::new();
        for page in pages {
            for (index, effect) in source.slide_animations(page)?.iter().enumerate() {
                if !conversion::expressible(effect, odp) {
                    effects.insert((page, index));
                }
            }
        }
        Ok(SlideLimits {
            no_morph: odp,
            no_custom_show_actions: odp,
            embedded_sounds_only: !odp,
            uniform_click: odp,
            joined_overflow: odp,
            effects,
        })
    }

    /// Runs one paste as a single edit and returns it only when the result can be written.
    pub fn paste_slides(
        &self,
        document: &eoc_model::Document,
        expected: eoc_model::Version,
        donor: Option<&Package>,
        source: &Snapshot,
        target: &SlidePasteTarget,
        theme: SlideThemeMode,
    ) -> Result<(Snapshot, SlidePaste)> {
        self.run(document, expected, donor, source, target, theme, true)
            .inspect_err(|code| {
                eprintln!(
                    "stage=slide_paste revision={} theme={theme:?} code={code:?}",
                    expected.revision
                )
            })
    }

    /// Reports what a paste would create and lose without changing the document.
    pub fn preview_slide_paste(
        &self,
        document: &eoc_model::Document,
        expected: eoc_model::Version,
        donor: Option<&Package>,
        source: &Snapshot,
        target: &SlidePasteTarget,
        theme: SlideThemeMode,
    ) -> Result<(Snapshot, SlidePaste)> {
        self.run(document, expected, donor, source, target, theme, false)
    }

    #[expect(clippy::too_many_arguments)]
    fn run(
        &self,
        document: &eoc_model::Document,
        expected: eoc_model::Version,
        donor: Option<&Package>,
        source: &Snapshot,
        target: &SlidePasteTarget,
        theme: SlideThemeMode,
        publish: bool,
    ) -> Result<(Snapshot, SlidePaste)> {
        if self.input.app() != DocumentApp::Show {
            return Err(Error::Unsupported);
        }
        if !matches!(self.input, Input::Document(_) | Input::Template(_)) {
            return Err(Error::NeedsNewFile);
        }
        let current = document.checked_snapshot(expected)?;
        self.check_output(&current)?;
        if let Some(donor) = donor {
            if donor.input.app() != DocumentApp::Show {
                return Err(Error::Unsupported);
            }
            if donor.base.version().document != source.version().document {
                return Err(eoc_model::ModelError::WrongDocument.into());
            }
        }
        let mut graft = match (donor, target) {
            (Some(donor), SlidePasteTarget::Slides { slides, .. }) => {
                self.native(donor, source.model(), current.model(), slides, theme)?
            }
            _ => None,
        };
        let media = donor
            .map(|donor| donor.materialize_media(source))
            .transpose()?
            .flatten();
        let base = media.as_ref().unwrap_or(source);
        let charts = match self.input {
            Input::Document(FileFormat::Odp(version))
            | Input::Template(FileFormat::Odp(version)) => conversion::hold_charts(base, version)?,
            _ => None,
        };
        let base = charts.as_ref().map_or(base, |(held, _)| held);
        // Native pages keep their own markup, so no text is written from the model.
        let text = match self.input {
            Input::Document(format) | Input::Template(format) if graft.is_none() => {
                held::project(base, format)?
            }
            _ => None,
        };
        let input = text.as_ref().map_or(base, |(held, _)| held).model();
        let how = SlideTransfer {
            theme,
            review: self.review_support(),
            limits: self.slide_limits(input, target)?,
            native: graft.as_ref().map(|graft| graft.design.clone()),
        };
        let native = how.native.is_some();
        let mut stored = self.grafts.lock().map_err(|_| Error::SourceLockPoisoned)?;
        let mut grafts = stored.clone();
        let mut result = SlidePaste::default();
        let mut failure = None;
        let apply = |tx: &mut Transaction<'_>| {
            result = match target {
                SlidePasteTarget::Slides { slides, at } => {
                    tx.paste_slides(input, slides, *at, &how)?
                }
                SlidePasteTarget::Objects { selection, slide } => {
                    tx.paste_slide_objects(input, selection, *slide, &how)?
                }
            };
            if let Some(mut graft) = graft.take()
                && let SlidePasteTarget::Slides { slides, .. } = target
            {
                for (&slide, &copy) in slides.iter().zip(&result.slides) {
                    graft
                        .copies
                        .insert(input.slide_source(slide).unwrap_or(slide), copy);
                }
                grafts.push(graft);
            }
            let mut complete = || -> Result<()> {
                self.place_guides(tx, input, target, &grafts, &mut result)?;
                if let Some(donor) = donor {
                    markup::losses(
                        (self, donor),
                        (source.model(), tx.model()),
                        target,
                        native,
                        theme == SlideThemeMode::KeepSource,
                        &mut result,
                    )?;
                }
                if let Some((_, losses)) = &charts {
                    lost_charts(losses, input, &mut result)?;
                }
                if let Some((_, losses)) = &text {
                    lost_text(losses, input, target, theme, &mut result)?;
                }
                // The complete writer decides whether this file format can hold the result.
                self.check_paste(tx.model(), &grafts)
            };
            complete().map_err(|error| {
                failure = Some(error);
                eoc_model::ModelError::Cancelled
            })
        };
        let edited = if publish {
            document.edit(expected, apply)
        } else {
            current.preview_edit(apply)
        };
        let snapshot = match (edited, failure) {
            (_, Some(error)) => return Err(error),
            (edited, None) => edited?,
        };
        if publish {
            *stored = grafts;
        }
        drop(stored);
        eprintln!(
            "stage=slide_paste revision={} slides={} objects={} losses={} native={native}",
            snapshot.version().revision,
            result.slides.len(),
            result.objects.len(),
            result.losses.len(),
        );
        Ok((snapshot, result))
    }

    /// Markup of pasted pages that a conversion cannot carry over.
    pub(crate) fn pasted_parts(&self, after: &Model) -> Result<Vec<String>> {
        let mut result = Vec::new();
        for graft in self.grafts()? {
            let paths = import::pages(&graft)?;
            for &page in after.slides() {
                if let Some(origin) = after.slide_source(page)
                    && graft.pages.contains_key(&origin)
                    && let Some(path) = paths.get(&origin)
                    && !result.contains(path)
                {
                    result.push(path.clone());
                }
            }
        }
        Ok(result)
    }

    fn layout_guides(&self, layout: &str, grafts: &[Graft]) -> Result<Vec<SlideGuide>> {
        if self.parts.contains(layout) {
            return opc::pages::guides::inherited(&self.parts, layout);
        }
        for graft in grafts {
            if let Some((from, _)) = graft.design.iter().find(|(_, to)| *to == layout) {
                return opc::pages::guides::inherited(&graft.donor, from);
            }
        }
        Ok(Vec::new())
    }

    // The new pages show the guides of their own master, then those shared by this file.
    fn place_guides(
        &self,
        tx: &mut Transaction<'_>,
        source: &Model,
        target: &SlidePasteTarget,
        grafts: &[Graft],
        result: &mut SlidePaste,
    ) -> Result<()> {
        let SlidePasteTarget::Slides { slides, .. } = target else {
            return Ok(());
        };
        if self.parts.contains(odf::MIME) {
            return Ok(());
        }
        let model = tx.model();
        let own = |page: SlideId| -> Result<Vec<SlideGuide>> {
            match &model.page_design(page)?.layout {
                Some(layout) => self.layout_guides(layout, grafts),
                None => Ok(Vec::new()),
            }
        };
        let mut shared = Vec::new();
        if let Some(&page) = self
            .base
            .model()
            .slides()
            .iter()
            .find(|page| model.slides().contains(page))
        {
            let all = model.slide_guides(page)?;
            shared = all[own(page)?.len().min(all.len())..].to_vec();
        }
        let mut placed = Vec::new();
        for (&slide, &page) in slides.iter().zip(&result.slides) {
            let mut guides = own(page)?;
            guides.extend_from_slice(&shared);
            if source
                .slide_guides(slide)?
                .iter()
                .all(|guide| guides.contains(guide))
            {
                result
                    .losses
                    .retain(|loss| loss.slide != slide || loss.kind != SlideLossKind::Guides);
            }
            placed.push((page, guides));
        }
        for (page, guides) in placed {
            tx.set_slide_guides(page, guides)?;
        }
        Ok(())
    }

    fn check_paste(&self, after: &Model, grafts: &[Graft]) -> Result<()> {
        let parts = self.write_model(after, grafts)?;
        let (package, document) = Self::decode(Parts::read(&parts.encode()?)?, None, None)?;
        let saved = document.snapshot()?;
        if package.input.app() != DocumentApp::Show
            || saved.model().slides().len() != after.slides().len()
            || saved.model().order().len() < after.order().len()
        {
            return Err(Error::InvalidPackage);
        }
        Ok(())
    }

    /// Writes page content. The caller has already checked the document state.
    pub(crate) fn write_model(&self, after: &Model, grafts: &[Graft]) -> Result<Parts> {
        let mut prepared = self.parts.clone();
        let base = self.base.model();
        let joined = import::join(&prepared, base, after, grafts)?;
        let (before, imported) = match &joined {
            Some(join) => {
                prepared = join.parts.clone();
                (&join.model, Some(&join.names))
            }
            None => (base, None),
        };
        if prepared.contains(odf::MIME) {
            odf::slides::animation::prepare(&mut prepared, before, after)?;
        } else {
            slides::animation::prepare(&mut prepared, before, after)?;
        }
        let mut out = prepared.clone();
        if prepared.contains(odf::MIME) {
            odf::write(self.input, &prepared, before, after, &mut out)
                .inspect_err(|code| eprintln!("stage=odf_write code={code:?}"))?;
        } else {
            opc::Opc::open(&prepared)?
                .write(before, after, &mut out)
                .inspect_err(|code| eprintln!("stage=opc_write code={code:?}"))?;
        }
        self.write_deck(&prepared, before, after, &mut out)?;
        if let Some(names) = imported {
            import::prune(&mut out, names)?;
        }
        Ok(out)
    }
}
