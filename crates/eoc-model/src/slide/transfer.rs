//! Copies pages and page objects between presentations without aliasing either side.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::{
    BoxOverflow, BoxProperties, Placeholder, PlaceholderKind, SlideId, SlideSelection, arrange,
};
use crate::{
    CellAddress, ChartLoss, CommentId, CommentTarget, Diagnostic, DiagnosticKind, Drawing, Entry,
    FormatProperty, Location, MediaSource, Model, ModelError, NEXT_ID, Object, ObjectId, Shape,
    ShowAction, SlideTransition, Transaction, TransitionEffect, TransitionSound, allocate,
};

mod effects;
pub(in crate::slide) use effects::Steps;
mod formats;
mod lines;
mod pages;
mod split;
#[cfg(test)]
mod tests;
use pages::{Look, Target};
pub use split::SlideSplit;

type Result<T> = std::result::Result<T, ModelError>;
type Ids = BTreeMap<ObjectId, ObjectId>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SlideThemeMode {
    #[default]
    KeepSource,
    UseDestination,
}

/// The review data that the destination format can store.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SlideReviewSupport {
    None,
    Comments,
    #[default]
    Threads,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlideTransfer {
    pub theme: SlideThemeMode,
    pub review: SlideReviewSupport,
    pub limits: SlideLimits,
    /// Set when the writer copies the source pages' markup. Maps source design keys to new ones.
    pub native: Option<BTreeMap<String, String>>,
}

/// Show features that the destination format cannot store. The default has no limits.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlideLimits {
    pub no_morph: bool,
    pub no_custom_show_actions: bool,
    pub embedded_sounds_only: bool,
    /// One click rule applies to every page.
    pub uniform_click: bool,
    /// Text is clipped in both directions or in neither.
    pub joined_overflow: bool,
    /// Source pages with the positions of effects that have no stored form.
    pub effects: BTreeSet<(SlideId, usize)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SlideLossKind {
    SlideLink(SlideId),
    ConnectorStart(ObjectId),
    ConnectorEnd(ObjectId),
    AnimationTarget(ObjectId),
    AnimationTrigger(ObjectId),
    AnimationSequence,
    /// Position in the source page's animation list.
    Animation(usize),
    /// The named show belongs to the source file.
    CustomShowAction(String),
    SoundLink(String),
    AdvanceClick(bool),
    Overflow,
    /// The recorded address has no meaning outside the source file.
    MediaLink(String),
    Placeholder(Placeholder),
    MasterField(PlaceholderKind),
    MasterGraphics,
    Guides,
    NotesLayout,
    Section(String),
    CustomShow(String),
    EmbeddedFont(String),
    /// A text property that the destination format does not hold. Without an object it was stated
    /// by the design that the page keeps.
    TextProperty(FormatProperty),
    /// A setting of a chart that the destination format does not hold.
    Chart(ChartLoss),
    /// Formulas, formats and sizes of the worksheet with the data of a chart. The values stay.
    ChartWorkbook,
    Transition(TransitionEffect),
    Comment(CommentId),
    CommentReplies(CommentId),
    Diagnostic(DiagnosticKind, Location),
    Markup {
        location: Location,
        name: String,
    },
}

/// A reference or property that was removed. The identifiers belong to the source model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlideLoss {
    pub slide: SlideId,
    pub object: Option<ObjectId>,
    pub kind: SlideLossKind,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlidePaste {
    /// New pages in presentation order.
    pub slides: Vec<SlideId>,
    /// Source identifiers and their copies, including chart data.
    pub objects: BTreeMap<ObjectId, ObjectId>,
    pub losses: Vec<SlideLoss>,
}

struct Copy<'a> {
    source: &'a Model,
    how: &'a SlideTransfer,
    ids: Ids,
    pages: BTreeMap<SlideId, SlideId>,
    losses: Vec<SlideLoss>,
}

impl Copy<'_> {
    fn lose(&mut self, slide: SlideId, object: Option<ObjectId>, kind: SlideLossKind) {
        self.losses.push(SlideLoss {
            slide,
            object,
            kind,
        });
    }

    fn allocate(&mut self, members: &[ObjectId]) -> Result<()> {
        for &id in members {
            self.ids.insert(id, ObjectId(allocate(&NEXT_ID)?));
        }
        Ok(())
    }

    fn check(&self, id: ObjectId) -> Result<()> {
        match self.source.check_copy(id) {
            Err(ModelError::Restricted {
                reason: DiagnosticKind::UnsupportedObject,
                ..
            }) if self.how.native.is_some() => Ok(()),
            result => result,
        }
    }

    // A chart keeps its data even when the source table is not selected.
    fn data(&self, members: &BTreeSet<ObjectId>) -> Result<BTreeSet<ObjectId>> {
        let mut data = BTreeSet::new();
        for &id in members {
            if let Object::Chart(chart) = self.source.object(id)? {
                data.extend(
                    Object::Chart(chart.clone())
                        .relations()
                        .map(|link| link.target())
                        .filter(|table| !members.contains(table)),
                );
            }
        }
        Ok(data)
    }

    fn page_issues(&mut self, model: &mut Model, page: SlideId, to: SlideId) -> Result<()> {
        let issues: Vec<Diagnostic> = self
            .source
            .issues
            .get(&None)
            .into_iter()
            .flatten()
            .filter(|issue| issue.source_slide == Some(page))
            .cloned()
            .collect();
        for issue in issues {
            if self.how.native.is_some() {
                model.report_slide(to, issue.kind, issue.location)?;
            } else if issue.level > crate::Capability::Editable {
                return Err(ModelError::Restricted {
                    object: None,
                    level: issue.level,
                    reason: issue.kind,
                });
            } else {
                self.lose(
                    page,
                    None,
                    SlideLossKind::Diagnostic(issue.kind, issue.location),
                );
            }
        }
        Ok(())
    }

    fn object_issues(
        &mut self,
        model: &mut Model,
        page: SlideId,
        old: ObjectId,
        new: ObjectId,
        to: SlideId,
    ) {
        let source = self.source;
        let mut kept = perennial::Vector::new();
        for issue in source.issues.get(&Some(old)).into_iter().flatten() {
            let mut issue = issue.clone();
            match &mut issue.location {
                Location::Source { object, .. } if self.how.native.is_some() => {
                    *object = Some(new);
                    issue.source_slide = Some(to);
                }
                Location::Object(object) => *object = new,
                Location::Cells(range) => range.table = new,
                _ => {
                    let location = issue.location;
                    let loss = match issue.setting {
                        Some(name) => SlideLossKind::Markup {
                            location,
                            name: name.to_owned(),
                        },
                        None => SlideLossKind::Diagnostic(issue.kind, location),
                    };
                    self.lose(page, Some(old), loss);
                    continue;
                }
            }
            kept.push_back(issue);
        }
        if !kept.is_empty() {
            model.issues.insert(Some(new), kept);
        }
        model.copy_fonts(source, old, new);
        let edge = |n| CellAddress {
            table: old,
            row: n,
            column: n,
        };
        for (&cell, value) in source.formula_cache.range(edge(0)..=edge(u32::MAX)) {
            let copy = CellAddress { table: new, ..cell };
            model.formula_cache.insert(copy, value.clone());
            if source.stale_caches.contains(&cell) {
                model.stale_caches.insert(copy);
            }
        }
    }

    // A show of the same name in another file has other pages.
    fn shares_show(&self, model: &Model, name: &str) -> bool {
        fn pages<'m>(model: &'m Model, name: &str) -> Option<&'m [SlideId]> {
            let mut shows = model.custom_shows().iter();
            shows
                .find(|show| show.name == name)
                .map(|show| show.slides.as_slice())
        }
        let own = pages(model, name);
        model.same_presentation(self.source) && own.is_some() && own == pages(self.source, name)
    }

    fn action(&mut self, model: &Model, entry: &mut Entry, page: SlideId, old: ObjectId) {
        if let Some(ShowAction::Custom { name, .. }) = entry.show_action.as_deref()
            && (self.how.limits.no_custom_show_actions || !self.shares_show(model, name))
        {
            let name = name.clone();
            entry.show_action = None;
            self.lose(page, Some(old), SlideLossKind::CustomShowAction(name));
        }
    }

    fn sound(&mut self, model: &mut Model, page: SlideId, to: SlideId) -> Result<()> {
        let Some(sound) = self.source.slide_sound(page)? else {
            return Ok(());
        };
        if let TransitionSound::Play { source, .. } = sound {
            let native = self.how.native.is_some();
            let linked = native || !self.how.limits.embedded_sounds_only;
            let lost = match source {
                MediaSource::Embedded { .. } => None,
                MediaSource::Part { .. } => return Err(ModelError::InvalidMedia),
                MediaSource::Absolute(_) if linked => None,
                MediaSource::Relative(_) if linked && model.same_presentation(self.source) => None,
                MediaSource::Online(_) if native => None,
                MediaSource::Absolute(link)
                | MediaSource::Relative(link)
                | MediaSource::Online(link)
                | MediaSource::Missing(link) => Some(link.clone()),
            };
            if let Some(link) = lost {
                self.lose(page, None, SlideLossKind::SoundLink(link));
                return Ok(());
            }
        }
        model.record_slide_sound(to, Some(sound.clone()))
    }

    fn transition(&mut self, model: &mut Model, page: SlideId, to: SlideId) -> Result<()> {
        let source = self.source;
        let mut value = *source.slide_transition(page)?;
        let effect = value.effect;
        if effect == TransitionEffect::Unknown && self.how.native.is_none() {
            value = SlideTransition {
                advance_click: value.advance_click,
                advance_after_ms: value.advance_after_ms,
                ..Default::default()
            };
            self.lose(page, None, SlideLossKind::Transition(effect));
        } else if matches!(effect, TransitionEffect::Morph(_)) && self.how.limits.no_morph {
            // PowerPoint writes the same fade for readers without Morph.
            value.effect = TransitionEffect::FadeSmoothly;
            self.lose(page, None, SlideLossKind::Transition(effect));
        }
        if self.how.limits.uniform_click {
            let own = model
                .slides()
                .iter()
                .find(|id| !self.pages.values().any(|page| page == *id));
            let rule = match own {
                Some(&id) => model.slide_transition(id)?.advance_click,
                None => {
                    let first = self.pages.keys().next().copied().unwrap_or(page);
                    source.slide_transition(first)?.advance_click
                }
            };
            let click = value.on_click();
            value.advance_click = rule;
            if value.on_click() != click {
                self.lose(page, None, SlideLossKind::AdvanceClick(click));
            }
        }
        model.record_slide_transition(to, value)
    }

    fn overflow(
        &mut self,
        model: &Model,
        properties: &mut BoxProperties,
        page: SlideId,
        old: ObjectId,
    ) {
        if !self.how.limits.joined_overflow {
            return;
        }
        let design = &model.deck.design;
        let clips = [&design.defaults]
            .into_iter()
            .chain(design.masters.values().map(|master| &master.layer))
            .chain(design.layouts.values().map(|layout| &layout.layer))
            .flat_map(|layer| layer.placeholders.values().chain([&layer.text]))
            .any(|p| {
                p.vertical_overflow == Some(BoxOverflow::Clip) || p.clip_horizontal == Some(true)
            });
        let lost = match (properties.vertical_overflow, properties.clip_horizontal) {
            (None, None) | (Some(BoxOverflow::Clip), Some(true)) => return,
            (None | Some(BoxOverflow::Visible), None | Some(false)) => clips,
            _ => true,
        };
        properties.vertical_overflow = None;
        properties.clip_horizontal = None;
        let known =
            |loss: &SlideLoss| loss.object == Some(old) && loss.kind == SlideLossKind::Overflow;
        if lost && !self.losses.iter().any(known) {
            self.lose(page, Some(old), SlideLossKind::Overflow);
        }
    }

    // Sections and shows group pages of the source file.
    fn groups(&mut self, slides: &[SlideId]) {
        let source = self.source;
        let mut open = None;
        let mut sections = BTreeMap::new();
        for page in source.slides() {
            let starts = |section: &super::SlideSection| section.first == *page;
            open = source.slide_sections().iter().position(starts).or(open);
            if let Some(index) = open {
                sections.insert(*page, index);
            }
        }
        let mut seen = BTreeSet::new();
        for &page in slides {
            if let Some(&index) = sections.get(&page)
                && seen.insert(index)
            {
                let name = source.slide_sections()[index].name.clone();
                self.lose(page, None, SlideLossKind::Section(name));
            }
        }
        for show in source.custom_shows() {
            if let Some(&page) = slides.iter().find(|page| show.slides.contains(page)) {
                self.lose(page, None, SlideLossKind::CustomShow(show.name.clone()));
            }
        }
    }

    fn media(
        &mut self,
        model: &Model,
        entry: &mut Entry,
        page: SlideId,
        old: ObjectId,
    ) -> Result<()> {
        let Some(media) = &entry.slide_media else {
            return Ok(());
        };
        let address = match &media.source {
            MediaSource::Part { .. } => return Err(ModelError::InvalidMedia),
            MediaSource::Embedded { .. } | MediaSource::Absolute(_) => return Ok(()),
            MediaSource::Online(_) if self.how.native.is_some() => return Ok(()),
            MediaSource::Relative(_) if model.same_presentation(self.source) => return Ok(()),
            MediaSource::Relative(link)
            | MediaSource::Online(link)
            | MediaSource::Missing(link) => link.clone(),
        };
        entry.slide_media = None;
        self.lose(page, Some(old), SlideLossKind::MediaLink(address));
        Ok(())
    }

    fn relations(&mut self, entry: &mut Entry, page: SlideId, old: ObjectId) -> Result<()> {
        if let Object::Drawing(Drawing {
            shape: Shape::Connector { start, end },
            ..
        }) = *entry.object
        {
            if self.ids.contains_key(&start) && self.ids.contains_key(&end) {
                let object = Arc::make_mut(&mut entry.object);
                let Object::Drawing(line) = object else {
                    return Err(ModelError::InternalError);
                };
                arrange::remap_slide_shape(&mut line.shape, &self.ids);
                return Ok(());
            }
            // The model has no line with one attached end, so both attachments are released.
            lines::release(self.source, old, entry)?;
            self.lose(page, Some(old), SlideLossKind::ConnectorStart(start));
            self.lose(page, Some(old), SlideLossKind::ConnectorEnd(end));
            return Ok(());
        }
        let lookup = |id: &mut ObjectId| -> Result<()> {
            *id = *self.ids.get(id).ok_or(ModelError::MissingObject(*id))?;
            Ok(())
        };
        match entry.object.as_ref() {
            Object::Drawing(Drawing {
                shape: Shape::Group(_),
                ..
            }) => {
                let Object::Drawing(group) = Arc::make_mut(&mut entry.object) else {
                    return Err(ModelError::InternalError);
                };
                if let Shape::Group(members) = &mut group.shape {
                    members.iter_mut().try_for_each(lookup)?;
                }
            }
            Object::Chart(_) => {
                let Object::Chart(chart) = Arc::make_mut(&mut entry.object) else {
                    return Err(ModelError::InternalError);
                };
                for series in &mut chart.series {
                    series.tables_mut().try_for_each(lookup)?;
                }
            }
            Object::Table(table) => {
                if !table.structured_tables().is_empty()
                    || !table.pivots().is_empty()
                    || !table.annotations().is_empty()
                    || table.cells().any(|(_, cell)| cell.style.is_some())
                {
                    return Err(ModelError::InvalidLocation);
                }
            }
            Object::Drawing(_) => {}
            _ => return Err(ModelError::InvalidLocation),
        }
        Ok(())
    }

    fn insert(
        &mut self,
        model: &mut Model,
        page: SlideId,
        members: &[ObjectId],
        data: &BTreeSet<ObjectId>,
        target: &Target,
    ) -> Result<()> {
        let source = self.source;
        let to = target.page;
        for (at, &old) in (model.page_end(to)?..).zip(members) {
            self.check(old)?;
            let mut entry = source.entry(old)?.clone();
            if entry.style.is_some()
                || entry.picture_anchor.is_some()
                || entry.picture_layout.is_some()
                || entry.properties.is_some()
                || entry.revisions.is_some()
            {
                return Err(ModelError::InvalidLocation);
            }
            entry.source = self
                .how
                .native
                .is_some()
                .then(|| entry.source.unwrap_or(old));
            entry.slide = Some(to);
            if data.contains(&old) {
                entry.slide_frame = None;
                entry.slide_link = None;
                entry.show_action = None;
            }
            if target.project.contains(&old) {
                let (drawing, style) = source.project_drawing(old)?;
                entry.object = Arc::new(Object::Drawing(drawing));
                entry.drawing_style =
                    (style != crate::DrawingStyle::default()).then(|| Arc::new(style));
            }
            self.relations(&mut entry, page, old)?;
            self.media(model, &mut entry, page, old)?;
            self.action(model, &mut entry, page, old);
            self.format(model, &mut entry, page, old, target)?;
            if let Some(link) = entry.slide_link {
                let known = self
                    .pages
                    .get(&link)
                    .copied()
                    .or_else(|| model.deck.settings.contains_key(&link).then_some(link));
                if known.is_none() {
                    self.lose(page, Some(old), SlideLossKind::SlideLink(link));
                }
                entry.slide_link = known;
            }
            let new = self.ids[&old];
            model
                .incoming
                .extend(entry.object.relations().map(|link| (link.target(), new)));
            model.objects.insert(new, entry);
            model.edit_order().insert(at, new);
            self.object_issues(model, page, old, new, to);
        }
        for old in members {
            let new = self.ids[old];
            let object = Arc::clone(&model.entry(new)?.object);
            model.validate(Some(new), &object, Some(to))?;
        }
        if self.how.theme == SlideThemeMode::KeepSource {
            for &old in members {
                self.keep_look(model, old)?;
            }
        }
        Ok(())
    }

    fn page_properties(&mut self, model: &mut Model, page: SlideId, to: SlideId) -> Result<()> {
        let source = self.source;
        if source.deck.hidden.contains(&page) {
            model.deck.hidden.insert(to);
        }
        // Guides belong to a master, a layout or the whole file, never to one stored page.
        let guides = source.deck.guides.get(&page);
        if guides.is_some() && guides != model.deck.guides.get(&to) {
            self.lose(page, None, SlideLossKind::Guides);
        }
        let mut settings = source.slide_settings(page)?.clone();
        if let Some(timer) = &mut settings.timer {
            while model.deck.timers.contains_key(&timer.id)
                || source.deck.timers.contains_key(&timer.id)
            {
                timer.id = allocate(&NEXT_ID)?;
            }
        }
        model.set_slide_settings(to, settings)?;
        self.transition(model, page, to)?;
        if source.deck.notes_layouts.contains_key(&page) {
            self.lose(page, None, SlideLossKind::NotesLayout);
        }
        if let Some(notes) = source.deck.notes.get(&page) {
            model.deck.notes.insert(to, notes.clone());
        }
        for (key, comment) in source.comments() {
            let CommentTarget::Slide {
                slide,
                x_emu,
                y_emu,
            } = comment.target
            else {
                continue;
            };
            if slide != page {
                continue;
            }
            if self.how.review == SlideReviewSupport::None {
                self.lose(page, None, SlideLossKind::Comment(key));
                continue;
            }
            let mut thread = source.comment_thread(key)?.clone();
            if self.how.review == SlideReviewSupport::Comments && thread != Default::default() {
                thread = Default::default();
                self.lose(page, None, SlideLossKind::CommentReplies(key));
            }
            let mut copy = comment.clone();
            copy.target = CommentTarget::Slide {
                slide: to,
                x_emu,
                y_emu,
            };
            model.record_comment(copy, thread)?;
        }
        Ok(())
    }

    fn finish(self, slides: Vec<SlideId>) -> SlidePaste {
        SlidePaste {
            slides,
            objects: self.ids,
            losses: self.losses,
        }
    }
}

// The markup of a page without its sound file is copied without the sound.
fn missing(sound: &TransitionSound) -> bool {
    matches!(
        sound,
        TransitionSound::Play {
            source: MediaSource::Missing(_),
            ..
        }
    )
}

impl Model {
    fn page_end(&self, page: SlideId) -> Result<usize> {
        let position = self.deck.position(page)?;
        let later: BTreeSet<_> = self.deck.order.iter().skip(position + 1).copied().collect();
        Ok(self
            .order
            .iter()
            .position(|id| self.objects[id].slide.is_some_and(|s| later.contains(&s)))
            .unwrap_or(self.order.len()))
    }

    fn paste_slides(
        &mut self,
        source: &Model,
        slides: &[SlideId],
        at: usize,
        how: &SlideTransfer,
    ) -> Result<SlidePaste> {
        let len = self.deck.order.len();
        if at > len {
            return Err(ModelError::InvalidPosition { index: at, len });
        }
        if slides.is_empty() {
            return Err(ModelError::InvalidLocation);
        }
        source.check_complete()?;
        let mut copy = Copy {
            source,
            how,
            ids: Ids::new(),
            pages: BTreeMap::new(),
            losses: Vec::new(),
        };
        let groups = source.page_objects()?;
        let mut next = self.fork();
        let neighbor = at
            .checked_sub(1)
            .or((at < len).then_some(at))
            .and_then(|index| self.deck.order.get(index))
            .copied();
        for (offset, &page) in slides.iter().enumerate() {
            copy.allocate(groups.get(&page).ok_or(ModelError::MissingSlide(page))?)?;
            let new = next.insert_slide(at + offset)?;
            if copy.pages.insert(page, new).is_some() {
                return Err(ModelError::InvalidLocation);
            }
        }
        for &page in slides {
            let to = copy.pages[&page];
            let members = &groups[&page];
            copy.page_issues(&mut next, page, to)?;
            let target = copy.page_design(&mut next, page, to, neighbor, members)?;
            copy.insert(&mut next, page, members, &BTreeSet::new(), &target)?;
            copy.page_properties(&mut next, page, to)?;
            copy.sound(&mut next, page, to)?;
            copy.effects(&mut next, page, to, source.slide_animations(page)?, true)?;
            if how.native.is_some() {
                next.deck
                    .sources
                    .insert(to, source.slide_source(page).unwrap_or(page));
            }
        }
        next.validate_slide_design()?;
        self.publish_deck(next)?;
        copy.groups(slides);
        let slides = slides.iter().map(|page| copy.pages[page]).collect();
        Ok(copy.finish(slides))
    }

    fn paste_slide_objects(
        &mut self,
        source: &Model,
        selected: &SlideSelection,
        to: SlideId,
        how: &SlideTransfer,
    ) -> Result<SlidePaste> {
        self.slide_settings(to)?;
        if how.native.is_some() {
            return Err(ModelError::InvalidLocation);
        }
        source.check_complete()?;
        let page = selected.slide();
        let picked = source.select_objects(page, selected.objects())?;
        if picked.objects().is_empty() {
            return Err(ModelError::InvalidLocation);
        }
        let mut members = BTreeSet::new();
        let mut inside = None;
        let mut project = BTreeSet::new();
        for layer in source.slide_layers(page)? {
            if inside.is_some_and(|depth| layer.depth <= depth) {
                inside = None;
            }
            if inside.is_none() && picked.objects().contains(&layer.id) {
                inside = Some(layer.depth);
                if layer.parent.is_some() {
                    project.insert(layer.id);
                }
            }
            if inside.is_some() {
                members.insert(layer.id);
            }
        }
        let mut copy = Copy {
            source,
            how,
            ids: Ids::new(),
            pages: BTreeMap::new(),
            losses: Vec::new(),
        };
        let data = copy.data(&members)?;
        let ordered: Vec<_> = source
            .page_objects()?
            .remove(&page)
            .ok_or(ModelError::MissingSlide(page))?
            .into_iter()
            .filter(|id| members.contains(id) || data.contains(id))
            .collect();
        if ordered.len() != members.len() + data.len() {
            return Err(ModelError::InvalidLocation);
        }
        copy.allocate(&ordered)?;
        let target = Target {
            page: to,
            look: match how.theme {
                SlideThemeMode::KeepSource => Look::Explicit,
                SlideThemeMode::UseDestination => Look::Local,
            },
            placeholders: BTreeMap::new(),
            project,
        };
        let mut next = self.fork();
        copy.insert(&mut next, page, &ordered, &data, &target)?;
        let effects: Vec<_> = source.slide_animations(page)?.to_vec();
        copy.effects(&mut next, page, to, &effects, false)?;
        next.validate_slide_design()?;
        self.publish_deck(next)?;
        Ok(copy.finish(Vec::new()))
    }

    /// Adds pages of another file under their own identifiers, as the origin of copied markup.
    pub fn with_source_slides(
        &self,
        source: &Model,
        pages: &[(SlideId, Option<String>)],
        design: super::SlideDesign,
    ) -> Result<Model> {
        let mut next = self.fork();
        next.deck.design = Arc::new(design);
        let included: BTreeSet<_> = pages.iter().map(|(id, _)| *id).collect();
        let mut groups = source.page_objects()?;
        for (page, layout) in pages {
            let page = *page;
            if next
                .deck
                .settings
                .insert(page, source.slide_settings(page)?.clone())
                .is_some()
            {
                return Err(ModelError::WrongDocument);
            }
            next.deck.edit_order().push_back(page);
            let mut local = source.page_design(page)?.clone();
            local.layout.clone_from(layout);
            next.deck.page_designs.insert(page, Arc::new(local));
            if source.deck.hidden.contains(&page) {
                next.deck.hidden.insert(page);
            }
            if let Some(value) = source.deck.transitions.get(&page) {
                next.deck.transitions.insert(page, value.clone());
            }
            if let Some(value) = source.deck.sounds.get(&page)
                && !missing(value)
            {
                next.deck.sounds.insert(page, value.clone());
            }
            if let Some(value) = source.deck.animations.get(&page) {
                next.deck.animations.insert(page, value.clone());
            }
            if let Some(value) = source.deck.guides.get(&page) {
                next.deck.guides.insert(page, value.clone());
            }
            for id in groups.remove(&page).ok_or(ModelError::MissingSlide(page))? {
                let mut entry = source.entry(id)?.clone();
                entry.slide_link = entry.slide_link.filter(|link| included.contains(link));
                entry.show_action = entry
                    .show_action
                    .filter(|action| !matches!(**action, ShowAction::Custom { .. }));
                next.incoming
                    .extend(entry.object.relations().map(|link| (link.target(), id)));
                next.objects.insert(id, entry);
                next.edit_order().push_back(id);
            }
        }
        Ok(next)
    }
}

impl Transaction<'_> {
    /// Inserts copies of pages from any presentation. A failure leaves the transaction unchanged.
    pub fn paste_slides(
        &mut self,
        source: &Model,
        slides: &[SlideId],
        at: usize,
        how: &SlideTransfer,
    ) -> Result<SlidePaste> {
        self.0.paste_slides(source, slides, at, how)
    }

    /// Copies selected objects above the objects of an existing page.
    pub fn paste_slide_objects(
        &mut self,
        source: &Model,
        selected: &SlideSelection,
        to: SlideId,
        how: &SlideTransfer,
    ) -> Result<SlidePaste> {
        self.0.paste_slide_objects(source, selected, to, how)
    }
}
