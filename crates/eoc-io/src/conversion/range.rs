use std::collections::{BTreeMap, BTreeSet};

use crate::{DocumentApp, Error, FileFormat, Input, Package, Result, encryption, held};
use eoc_model::{
    CommentTarget, DiagnosticKind, FormatProperty, MediaSource, MediaTrack, Model, ModelError,
    Object, ObjectId, Shape, ShowAction, SlideId, SlideRect, SlideSettings, SlideTransition,
    Snapshot, TransitionEffect, TransitionSound,
};

use super::presentation;
mod data;
mod flat;
mod images;
mod sheets;
mod words;
pub use sheets::{
    SheetDependency, SheetDependencyKind, SheetOmission, SheetRange, SheetRangeOptions,
};
pub use words::{
    DocumentContent, DocumentDependency, DocumentDependencyKind, DocumentOmission, DocumentPart,
    DocumentRange, DocumentRangeOptions, DocumentSelection, NotePages, SectionPages, SplitCell,
};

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
    /// The target format has no name for the effect.
    ForeignTransition,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlideDependency {
    pub slide: SlideId,
    pub object: Option<ObjectId>,
    pub kind: SlideDependencyKind,
}

/// Content of a selected or skipped slide that the copy leaves out by default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlideOmission {
    HiddenSlide(SlideId),
    Notes(SlideId),
    Comments(SlideId),
    Captions(ObjectId),
    Settings(SlideId),
    Sections,
    CustomShows,
    ShowSetup,
    /// A text property that the target format does not hold, stated by the object or by the design.
    TextProperty {
        object: Option<ObjectId>,
        property: FormatProperty,
    },
    /// A setting of the text that the model names and does not hold.
    Undrawn {
        object: ObjectId,
        name: &'static str,
    },
    /// A fill or line that is not drawn and stays behind in the original file.
    Paint(ObjectId),
}

pub struct SlideRange<'a> {
    package: &'a Package,
    snapshot: Snapshot,
    target: FileFormat,
    slides: Vec<SlideId>,
    options: SlideRangeOptions,
    dependencies: Vec<SlideDependency>,
    accepted: Vec<SlideDependency>,
    omitted: Vec<SlideOmission>,
}

/// Slides on which a looped transition sound plays, up to the next sound event.
fn sound_span(model: &Model, source: &[SlideId], start: usize) -> Result<u32> {
    if !matches!(
        model.slide_sound(source[start])?,
        Some(TransitionSound::Play { looped: true, .. })
    ) {
        return Ok(1);
    }
    let mut count = 1;
    for &slide in &source[start + 1..] {
        if model.slide_sound(slide)?.is_some() {
            break;
        }
        count += 1;
    }
    Ok(count)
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
        let count = sound_span(model, source, start)?;
        if selected_positions
            .range(start + 1..start + count as usize)
            .next()
            .is_some()
        {
            deps.push(SlideDependency {
                slide,
                object: None,
                kind: AcrossSlides(count),
            });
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
        let effect = model.slide_transition(slide)?.effect;
        if matches!(target, FileFormat::Odp(_)) && super::show::foreign_to_odf(effect) {
            deps.push(SlideDependency {
                slide,
                object: None,
                kind: match effect {
                    TransitionEffect::Morph(_) => MorphTransition,
                    _ => ForeignTransition,
                },
            });
        }
        if let Some(TransitionSound::Play { source, .. }) = model.slide_sound(slide)? {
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
        let start = index[&slide];
        let count = sound_span(model, source, start)?;
        if pages.get(at..at + count as usize) != source.get(start..start + count as usize) {
            deps.push(SlideDependency {
                slide,
                object: None,
                kind: AcrossSlides(count),
            });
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
        ) || diagnostic.is_look()
        {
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

fn omissions(
    model: &Model,
    requested: &[SlideId],
    selected: &[SlideId],
    options: SlideRangeOptions,
) -> Result<Vec<SlideOmission>> {
    let mut out = Vec::new();
    let mut discussed = BTreeSet::new();
    for (_, comment) in model.comments() {
        if let CommentTarget::Slide { slide, .. } = comment.target {
            discussed.insert(slide);
        }
    }
    if !model.slide_sections().is_empty() {
        out.push(SlideOmission::Sections);
    }
    if !model.custom_shows().is_empty() {
        out.push(SlideOmission::CustomShows);
    }
    if model.show_setup() != &Default::default() {
        out.push(SlideOmission::ShowSetup);
    }
    let members = model.page_objects()?;
    for &slide in requested {
        if !selected.contains(&slide) {
            out.push(SlideOmission::HiddenSlide(slide));
            continue;
        }
        if !options.notes && !model.slide_notes(slide)?.is_empty() {
            out.push(SlideOmission::Notes(slide));
        }
        if !options.comments && discussed.contains(&slide) {
            out.push(SlideOmission::Comments(slide));
        }
        if model.slide_settings(slide)? != &SlideSettings::default() {
            out.push(SlideOmission::Settings(slide));
        }
        for &id in &members[&slide] {
            if !options.captions
                && model
                    .slide_media(id)?
                    .is_some_and(|m| !m.captions.is_empty())
            {
                out.push(SlideOmission::Captions(id));
            }
        }
    }
    Ok(out)
}

fn accepts(kind: SlideDependencyKind) -> bool {
    use SlideDependencyKind::*;
    matches!(
        kind,
        HiddenContent | OriginalImage | TrimmedMedia | EmbeddedData
    )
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
        let omitted = omissions(model, slides, &selected, options)?;
        self.slide_range(snapshot, target, selected, options, omitted, false)
    }

    fn slide_range(
        &self,
        snapshot: &Snapshot,
        target: FileFormat,
        slides: Vec<SlideId>,
        options: SlideRangeOptions,
        mut omitted: Vec<SlideOmission>,
        widened: bool,
    ) -> Result<SlideRange<'_>> {
        if let Some((held, losses)) = held::project(snapshot, target)? {
            for (object, property) in losses {
                let page = object
                    .map(|id| held.model().slide_of(id))
                    .transpose()?
                    .flatten();
                if object.is_none() || page.is_some_and(|page| slides.contains(&page)) {
                    omitted.push(SlideOmission::TextProperty { object, property });
                }
            }
        }
        let model = snapshot.model();
        for issue in model.diagnostics().filter(|issue| issue.is_look()) {
            if let Some(object) = issue.location.object()
                && let Some(page) = model.slide_of(object)?
                && slides.contains(&page)
            {
                let loss = match issue.setting {
                    Some(name) => SlideOmission::Undrawn { object, name },
                    None => SlideOmission::Paint(object),
                };
                if !omitted.contains(&loss) {
                    omitted.push(loss);
                }
            }
        }
        let deps = dependencies(model, &slides, target, options)?;
        let (accepted, dependencies): (Vec<_>, Vec<_>) = deps
            .into_iter()
            .partition(|item| widened && accepts(item.kind));
        eprintln!(
            "stage=slide_range_plan revision={} target={target:?} pages={} dependencies={} accepted={}",
            snapshot.version().revision,
            slides.len(),
            dependencies.len(),
            accepted.len()
        );
        Ok(SlideRange {
            package: self,
            snapshot: snapshot.clone(),
            target,
            slides,
            options,
            dependencies,
            accepted,
            omitted,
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
    /// Data stored inside the slides that widening agreed to write.
    pub fn accepted(&self) -> &[SlideDependency] {
        &self.accepted
    }
    pub fn omitted(&self) -> &[SlideOmission] {
        &self.omitted
    }
    pub fn options(&self) -> SlideRangeOptions {
        self.options
    }
    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }
    pub fn target(&self) -> FileFormat {
        self.target
    }

    /// Adds linked slides and the slides of a split sound track, and accepts embedded originals.
    pub fn widen(&self) -> Result<Self> {
        use SlideDependencyKind::*;
        let model = self.snapshot.model();
        let source = model.slides();
        let mut slides = self.slides.clone();
        let mut options = self.options;
        loop {
            let mut wanted = BTreeSet::new();
            for item in dependencies(model, &slides, self.target, options)? {
                match item.kind {
                    LinkedSlide(id) => {
                        wanted.insert(id);
                    }
                    AcrossSlides(count) => {
                        let start = source
                            .iter()
                            .position(|&id| id == item.slide)
                            .ok_or(Error::InvalidRange)?;
                        wanted.extend(source.iter().skip(start).take(count as usize));
                    }
                    _ => {}
                }
            }
            wanted.retain(|id| !slides.contains(id));
            if wanted.is_empty() {
                break;
            }
            for &id in &wanted {
                options.hidden |= model.slide_hidden(id)?;
            }
            // Keep the chosen order. An added slide follows its nearest selected predecessor.
            for id in source.iter().copied().filter(|id| wanted.contains(id)) {
                let place = source.iter().position(|&s| s == id).unwrap_or(0);
                let at = source[..place]
                    .iter()
                    .rev()
                    .find_map(|s| slides.iter().position(|v| v == s))
                    .map_or(0, |i| i + 1);
                slides.insert(at, id);
            }
        }
        let mut omitted = omissions(model, &slides, &slides, options)?;
        omitted.extend(
            self.omitted.iter().copied().filter(
                |item| matches!(item, SlideOmission::HiddenSlide(id) if !slides.contains(id)),
            ),
        );
        self.package
            .slide_range(&self.snapshot, self.target, slides, options, omitted, true)
    }

    /// The slides with every dependency cut. Whatever cannot be cut needs a static page instead.
    fn flattened(&self) -> Result<Snapshot> {
        use SlideDependencyKind::*;
        let model = self.snapshot.model();
        let mut removed = BTreeSet::new();
        let mut pictures = BTreeMap::new();
        let mut silent = BTreeSet::new();
        let mut links = BTreeSet::new();
        let mut actions = BTreeSet::new();
        let mut cuts = BTreeMap::new();
        let mut quiet = BTreeSet::new();
        for item in &self.dependencies {
            let id = item.object.ok_or(Error::Unrepresentable);
            match item.kind {
                LinkedSlide(_) => {
                    links.insert(id?);
                }
                HiddenContent => {
                    let id = id?;
                    let clear = model
                        .drawing_style(id)?
                        .is_some_and(|style| style.opacity == 0);
                    if !clear && !model.slide_object_settings(id)?.hidden {
                        return Err(Error::Unrepresentable);
                    }
                    removed.insert(id);
                }
                OriginalImage => {
                    let id = id?;
                    let Object::Drawing(drawing) = model.object(id)? else {
                        return Err(Error::Unrepresentable);
                    };
                    let Shape::Picture(picture) = &drawing.shape else {
                        return Err(Error::Unrepresentable);
                    };
                    let next = flat::picture(picture)?;
                    // A clip path or the slide edge still hides pixels of the new picture.
                    if images::original(model, id, &next)? {
                        return Err(Error::Unrepresentable);
                    }
                    let mut drawing = drawing.clone();
                    drawing.shape = Shape::Picture(next);
                    pictures.insert(id, drawing);
                }
                CustomShow => {
                    actions.insert(id?);
                }
                // Without an object the sound belongs to the slide transition.
                ExternalMedia | MissingMedia | TrimmedMedia | AcrossSlides(_) => {
                    match item.object {
                        Some(id) => silent.insert(id),
                        None => quiet.insert(item.slide),
                    };
                }
                UnknownTransition => {
                    cuts.insert(item.slide, TransitionEffect::None);
                }
                MorphTransition | ForeignTransition => {
                    cuts.insert(item.slide, TransitionEffect::FadeSmoothly);
                }
                UnsupportedComment => {}
                // The model holds no target for these links, so the copy cannot contain one.
                OriginalMarkup(
                    DiagnosticKind::BrokenLink
                    | DiagnosticKind::ExternalReference
                    | DiagnosticKind::InvalidAction,
                ) => {
                    id?;
                }
                EmbeddedData | OriginalMarkup(_) => return Err(Error::Unrepresentable),
            }
        }
        let snapshot = self.snapshot.preview_edit(|tx| {
            for &id in &links {
                tx.set_slide_link(id, None)?;
            }
            for &id in &silent {
                tx.set_slide_media(id, None)?;
            }
            for &id in &actions {
                tx.set_show_action(id, None)?;
            }
            for &slide in &quiet {
                tx.set_slide_sound(slide, None)?;
            }
            for (&slide, &effect) in &cuts {
                let old = *model.slide_transition(slide)?;
                tx.set_slide_transition(slide, SlideTransition { effect, ..old })?;
            }
            for (&id, drawing) in &pictures {
                if !removed.contains(&id) {
                    tx.replace(id, Object::Drawing(drawing.clone()))?;
                }
            }
            for &id in &removed {
                tx.remove(id)?;
            }
            Ok(())
        })?;
        Ok(snapshot)
    }

    fn selected(&self, source: &Snapshot, comments: bool) -> Result<Snapshot> {
        let model = source.model();
        let keep = self.slides.iter().copied().collect::<BTreeSet<_>>();
        let filtered = source.preview_edit(|tx| {
            tx.set_show_setup(Default::default())?;
            tx.set_slide_sections(Vec::new())?;
            for (id, comment) in model.comments() {
                let CommentTarget::Slide { slide, .. } = comment.target else {
                    return Err(ModelError::InvalidComment);
                };
                if !comments || !keep.contains(&slide) {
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
        if !self.dependencies.is_empty() {
            return self.logged(Err(Error::Unrepresentable));
        }
        self.logged(self.write(&self.snapshot, self.options.comments))
    }

    /// Writes editable slides without links, media or image data that reach past the selection.
    pub fn encode_flattened(&self) -> Result<Vec<u8>> {
        let comments = self.options.comments
            && self
                .dependencies
                .iter()
                .all(|d| d.kind != SlideDependencyKind::UnsupportedComment);
        self.logged(self.flattened().and_then(|s| self.write(&s, comments)))
    }

    fn logged(&self, result: Result<Vec<u8>>) -> Result<Vec<u8>> {
        result.inspect_err(|code| {
            eprintln!(
                "stage=slide_range_encode revision={} target={:?} pages={} code={code:?}",
                self.snapshot.version().revision,
                self.target,
                self.slides.len()
            )
        })
    }

    fn write(&self, source: &Snapshot, comments: bool) -> Result<Vec<u8>> {
        let filtered = self.selected(source, comments)?;
        let filtered = match held::project(&filtered, self.target)? {
            Some((held, _)) => held,
            None => filtered,
        };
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
