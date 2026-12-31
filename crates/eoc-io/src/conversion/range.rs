use std::collections::{BTreeMap, BTreeSet};

use crate::{DocumentApp, Error, FileFormat, Input, Package, Result, encryption};
use eoc_model::{
    CommentTarget, DiagnosticKind, MediaSource, MediaTrack, Model, ModelError, Object, ObjectId,
    Shape, ShowAction, SlideId, SlideRect, SlideSettings, Snapshot,
};

use super::presentation;
mod data;
mod images;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct SlideRangeOptions {
    pub hidden: bool,
    pub notes: bool,
    pub comments: bool,
    pub captions: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlideDependencyKind {
    LinkedSlide(SlideId),
    CustomShow,
    HiddenContent,
    OriginalImage,
    ExternalMedia,
    MissingMedia,
    TrimmedMedia,
    AcrossSlides(u32),
    EmbeddedData,
    OriginalMarkup(DiagnosticKind),
    UnsupportedComment,
    UnknownTransition,
    /// The target format has no Morph.
    MorphTransition,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlideDependency {
    pub slide: SlideId,
    pub object: Option<ObjectId>,
    pub kind: SlideDependencyKind,
}

pub struct SlideRange<'a> {
    package: &'a Package,
    snapshot: Snapshot,
    target: FileFormat,
    slides: Vec<SlideId>,
    options: SlideRangeOptions,
    dependencies: Vec<SlideDependency>,
}

fn outside(model: &Model, rect: SlideRect) -> bool {
    model.slide_size().is_some_and(|size| {
        rect.left_emu < 0
            || rect.top_emu < 0
            || rect.left_emu as i128 + rect.width_emu as i128 > size.width_emu as i128
            || rect.top_emu as i128 + rect.height_emu as i128 > size.height_emu as i128
    })
}

fn dependencies(
    model: &Model,
    pages: &[SlideId],
    target: FileFormat,
    options: SlideRangeOptions,
) -> Result<Vec<SlideDependency>> {
    use SlideDependencyKind::*;
    let members = model.page_objects()?;
    let source = model.slides();
    let index = source
        .iter()
        .copied()
        .zip(0..)
        .collect::<BTreeMap<_, usize>>();
    let selected = pages.iter().copied().collect::<BTreeSet<_>>();
    let selected_positions = pages
        .iter()
        .map(|page| index[page])
        .collect::<BTreeSet<_>>();
    let mut deps = Vec::new();
    if let FileFormat::Odp(version) = target
        && options.comments
    {
        use crate::OdfVersion::{V1_2, V1_3, V1_4};
        for (id, comment) in model.comments() {
            let CommentTarget::Slide { slide, .. } = comment.target else {
                return Err(Error::Unrepresentable);
            };
            if selected.contains(&slide)
                && (matches!(version, V1_2 | V1_3)
                    || version == V1_4 && model.comment_thread(id)? != &Default::default())
            {
                deps.push(SlideDependency {
                    slide,
                    object: None,
                    kind: UnsupportedComment,
                });
            }
        }
    }
    for (start, &slide) in source.iter().enumerate() {
        if selected.contains(&slide) {
            continue;
        }
        for &id in &members[&slide] {
            if let Some(media) = model.slide_media(id)?
                && let MediaTrack::Across(count) = media.track
                && selected_positions
                    .range(start + 1..start.saturating_add(count as usize))
                    .next()
                    .is_some()
            {
                deps.push(SlideDependency {
                    slide,
                    object: Some(id),
                    kind: AcrossSlides(count),
                });
            }
        }
    }
    for (at, &slide) in pages.iter().enumerate() {
        let objects = &members[&slide];
        if model.slide_transition(slide)?.effect == eoc_model::TransitionEffect::Unknown {
            deps.push(SlideDependency {
                slide,
                object: None,
                kind: UnknownTransition,
            });
        }
        if matches!(target, FileFormat::Odp(_))
            && matches!(
                model.slide_transition(slide)?.effect,
                eoc_model::TransitionEffect::Morph(_)
            )
        {
            deps.push(SlideDependency {
                slide,
                object: None,
                kind: MorphTransition,
            });
        }
        if let Some(eoc_model::TransitionSound::Play { source, .. }) = model.slide_sound(slide)? {
            let kind = match source {
                MediaSource::Missing(_) => Some(MissingMedia),
                MediaSource::Online(_) | MediaSource::Absolute(_) | MediaSource::Relative(_) => {
                    Some(ExternalMedia)
                }
                MediaSource::Embedded { .. } | MediaSource::Part { .. } => None,
            };
            if let Some(kind) = kind {
                deps.push(SlideDependency {
                    slide,
                    object: None,
                    kind,
                });
            }
        }
        for &id in objects {
            let mut add = |kind| {
                deps.push(SlideDependency {
                    slide,
                    object: Some(id),
                    kind,
                })
            };
            if let Some(dst) = model.slide_link(id)?
                && !selected.contains(&dst)
            {
                add(LinkedSlide(dst));
            }
            if let Some(ShowAction::Custom { .. }) = model.show_action(id)? {
                add(CustomShow);
            }
            let mut hidden = model.slide_object_settings(id)?.hidden;
            match model.object(id)? {
                Object::Drawing(drawing) => {
                    let style = model.drawing_style(id)?;
                    hidden |= style.is_some_and(|s| s.opacity == 0);
                    match &drawing.shape {
                        Shape::Picture(p) => {
                            if images::original(model, id, p)? {
                                add(OriginalImage);
                            }
                        }
                        Shape::TextBox(text) if !text.is_empty() => {
                            hidden |= outside(model, model.slide_geometry(id)?.bounds)
                                || model.effective_box(id)?.paragraphs.iter().any(|p| {
                                    p.formats.iter().any(|r| r.format.hidden == Some(true))
                                });
                        }
                        _ => {}
                    }
                }
                Object::Table(_) | Object::Chart(_) => {
                    hidden |= model.slide_frame(id)?.is_some_and(|r| outside(model, r));
                }
                _ => return Err(Error::Unrepresentable),
            }
            if hidden {
                add(HiddenContent);
            }
            if let Some(media) = model.slide_media(id)? {
                match media.source {
                    MediaSource::Missing(_) => add(MissingMedia),
                    MediaSource::Online(_)
                    | MediaSource::Absolute(_)
                    | MediaSource::Relative(_) => add(ExternalMedia),
                    _ => {}
                }
                if media.trim_start_ms != 0
                    || media.trim_tail_ms != 0
                    || media
                        .trim_end_ms
                        .is_some_and(|limit| Some(limit) != media.duration_ms)
                {
                    add(TrimmedMedia);
                }
                if let MediaTrack::Across(count) = media.track {
                    let count_usize = count as usize;
                    let start = index[&slide];
                    if count_usize > source.len() - start
                        || count_usize > pages.len() - at
                        || source[start..start + count_usize] != pages[at..at + count_usize]
                    {
                        add(AcrossSlides(count));
                    }
                }
            }
        }
        for id in data::extra(model, slide, objects)? {
            deps.push(SlideDependency {
                slide,
                object: Some(id),
                kind: EmbeddedData,
            });
        }
    }
    for diagnostic in model.diagnostics() {
        if !matches!(
            diagnostic.kind,
            DiagnosticKind::BrokenLink
                | DiagnosticKind::ExternalReference
                | DiagnosticKind::InvalidAction
                | DiagnosticKind::UnsupportedObject
                | DiagnosticKind::UnknownLayoutOption
                | DiagnosticKind::UnresolvedDependency
        ) {
            continue;
        }
        let object = diagnostic.location.object();
        let scope = object
            .map(|id| model.slide_of(id))
            .transpose()?
            .flatten()
            .or(diagnostic.source_slide);
        let mut report = |slide| {
            deps.push(SlideDependency {
                slide,
                object,
                kind: OriginalMarkup(diagnostic.kind),
            })
        };
        match scope {
            Some(slide) if selected.contains(&slide) => report(slide),
            Some(_) => {}
            None => pages.iter().copied().for_each(report),
        }
    }
    Ok(deps)
}

impl Package {
    pub fn plan_slide_range(
        &self,
        snapshot: &Snapshot,
        slides: &[SlideId],
        target: FileFormat,
        options: SlideRangeOptions,
    ) -> Result<SlideRange<'_>> {
        if self.input.app() != DocumentApp::Show || target.app() != DocumentApp::Show {
            return Err(Error::Unsupported);
        }
        self.check_output(snapshot)?;
        if self.protection.as_ref().is_some_and(|p| !p.allows(target)) {
            return Err(Error::ProtectionRequired);
        }
        let model = snapshot.model();
        if slides.len() > model.slides().len() {
            return Err(Error::InvalidRange);
        }
        let mut selected = Vec::new();
        let mut seen = BTreeSet::new();
        for &id in slides {
            if !seen.insert(id) {
                return Err(Error::InvalidRange);
            }
            let hidden = model.slide_hidden(id)?;
            if !hidden || options.hidden {
                selected.push(id);
            }
        }
        if selected.is_empty() {
            return Err(Error::InvalidRange);
        }
        let deps = dependencies(model, &selected, target, options)?;
        eprintln!(
            "stage=slide_range_plan revision={} target={target:?} pages={} dependencies={}",
            snapshot.version().revision,
            selected.len(),
            deps.len()
        );
        Ok(SlideRange {
            package: self,
            snapshot: snapshot.clone(),
            target,
            slides: selected,
            options,
            dependencies: deps,
        })
    }
}

impl SlideRange<'_> {
    pub fn slides(&self) -> &[SlideId] {
        &self.slides
    }
    pub fn dependencies(&self) -> &[SlideDependency] {
        &self.dependencies
    }
    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }
    pub fn target(&self) -> FileFormat {
        self.target
    }

    fn selected(&self) -> Result<Snapshot> {
        let model = self.snapshot.model();
        let keep = self.slides.iter().copied().collect::<BTreeSet<_>>();
        let filtered = self.snapshot.preview_edit(|tx| {
            tx.set_show_setup(Default::default())?;
            tx.set_slide_sections(Vec::new())?;
            for (id, comment) in model.comments() {
                let CommentTarget::Slide { slide, .. } = comment.target else {
                    return Err(ModelError::InvalidComment);
                };
                if !self.options.comments || !keep.contains(&slide) {
                    tx.remove_comment(id)?;
                }
            }
            tx.retain_slides(&self.slides)?;
            tx.set_custom_shows(Vec::new())?;
            let mut layouts = BTreeSet::new();
            for &id in &self.slides {
                tx.set_slide_settings(id, SlideSettings::default())?;
                if !self.options.notes {
                    tx.set_slide_notes(id, String::new())?;
                }
                if let Some(layout) = &model.page_design(id)?.layout {
                    layouts.insert(layout.as_str());
                }
            }
            let mut design = model.slide_design().clone();
            design
                .layouts
                .retain(|name, _| layouts.contains(name.as_str()));
            let masters = design
                .layouts
                .values()
                .map(|l| l.master.as_str())
                .collect::<BTreeSet<_>>();
            design
                .masters
                .retain(|name, _| masters.contains(name.as_str()));
            let themes = design
                .masters
                .values()
                .filter_map(|m| m.theme.as_deref())
                .collect::<BTreeSet<_>>();
            design
                .themes
                .retain(|name, _| themes.contains(name.as_str()));
            tx.set_slide_design(design)?;
            if !self.options.captions {
                for &id in model.order() {
                    if let Some(media) = model.slide_media(id)?
                        && !media.captions.is_empty()
                        && model.slide_of(id)?.is_some_and(|s| keep.contains(&s))
                    {
                        let mut clean = media.clone();
                        clean.selected_caption = None;
                        clean.captions.clear();
                        tx.set_slide_media(id, Some(clean))?;
                    }
                }
            }
            Ok(())
        })?;
        Ok(self
            .package
            .materialize_media(&filtered)?
            .unwrap_or(filtered))
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        self.write().inspect_err(|code| {
            eprintln!(
                "stage=slide_range_encode revision={} target={:?} pages={} code={code:?}",
                self.snapshot.version().revision,
                self.target,
                self.slides.len()
            )
        })
    }

    fn write(&self) -> Result<Vec<u8>> {
        if !self.dependencies.is_empty() {
            return Err(Error::Unrepresentable);
        }
        let filtered = self.selected()?;
        let model = filtered.model();
        let out = presentation::build(&filtered, self.target)?;
        let bytes = out.encode()?;
        let (reopened, doc) = Package::open(&bytes)?;
        if reopened.input() != Input::Document(self.target)
            || !reopened.parts.comment().is_empty()
            || doc.is_read_only()
        {
            return Err(Error::InvalidPackage);
        }
        presentation::verify(
            model,
            doc.snapshot()?.model(),
            matches!(self.target, FileFormat::Odp(_)),
        )?;
        encryption::protect(self.package.protection.as_deref(), bytes)
    }
}
