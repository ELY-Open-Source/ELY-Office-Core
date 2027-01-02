use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    AnimationBranch, AnimationBuild, AnimationEffect, AnimationStart, BarShape, ChartKind,
    DiagnosticKind, Drawing, DrawingStyle, Effects, Location, MediaCall, MediaSource, Model,
    ModelError, MotionGuide, MotionOrigin, Object, ObjectId, Shadow, Shape, ShowAction, ShowKind,
    ShowPages, SlideAnimation, SlideId, SlideTransition, Snapshot, Transaction, TransitionEffect,
};

use super::{ChartDetail, ConversionDifference, ConversionEffect, ConversionSubject};
use crate::chart::listed_or_several;
use crate::{DocumentApp, Error, FileFormat, Input, Package, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShowConflictKind {
    UnknownTransition,
    /// Saving in place never swaps the effect. A conversion lists it as a difference instead.
    Morph,
    /// OpenDocument has no name for this effect. A conversion treats it like Morph.
    ForeignTransition,
    /// OpenDocument stores one click rule for the whole presentation.
    MixedAdvanceClick,
    /// Position in the page's animation list.
    Animation(usize),
    CustomShowAction,
    /// An online or missing file has no address that a new package may carry.
    MediaSource,
    Kiosk,
    Scrollbar,
    PageRange,
    Pause,
    AnimationsOff,
    NarrationOff,
    /// OpenDocument shadows have neither blur, size nor slant, and groups have none at all.
    Shadow,
    /// OpenDocument has no glow, soft edge, inner shadow or reflection.
    Effects,
    SourceMarkup(DiagnosticKind),
}

/// Something the target format cannot store. Saving such an edit is refused. A conversion leaves it
/// out and names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShowConflict {
    pub slide: Option<SlideId>,
    pub object: Option<ObjectId>,
    pub source: Option<Location>,
    pub kind: ShowConflictKind,
}

fn exact(value: f64, scale: f64) -> bool {
    let scaled = value * scale;
    scaled.round() / scale == value && (0. ..=f64::from(u32::MAX)).contains(&scaled)
}

pub(crate) fn expressible(item: &SlideAnimation, odp: bool) -> bool {
    if odp {
        // These characters end or split a SMIL marker reference.
        if let AnimationStart::Bookmark { name, .. } = &item.start
            && (name != name.trim() || name.contains([';', '(', ')', '\r', '\n', '\t']))
        {
            return false;
        }
        if item.effect.media_call() == Some(MediaCall::Pause)
            || matches!(
                item.effect,
                AnimationEffect::Custom(_) | AnimationEffect::PlayBookmark(_)
            )
        {
            return false;
        }
        let placed = item.motion.origin == MotionOrigin::Parent || item.motion.fixed;
        if placed || !item.start.main() && item.branch_rules().1 != item.start.usual_next() {
            return false;
        }
        return !matches!(
            item.build,
            AnimationBuild::ListLevel(_) | AnimationBuild::Series(_) | AnimationBuild::Category(_)
        );
    }
    item.repeat.is_none_or(|n| exact(n, 1000.))
        && exact(item.accelerate, 100_000.)
        && exact(item.decelerate, 100_000.)
}

/// The effect with the same outcome that the target holds, or `None` where the object then stands
/// still.
fn nearest(item: &SlideAnimation, odp: bool) -> Option<SlideAnimation> {
    let mut next = item.clone();
    if !odp {
        // PowerPoint counts in thousandths.
        let round = |value: f64, scale: f64| (value * scale).round() / scale;
        next.repeat = next.repeat.map(|count| round(count, 1_000.));
        next.accelerate = round(next.accelerate, 100_000.);
        next.decelerate = round(next.decelerate, 100_000.);
        return expressible(&next, false).then_some(next);
    }
    if matches!(
        item.effect,
        AnimationEffect::Custom(_) | AnimationEffect::PlayBookmark(_)
    ) {
        next.effect = match (item.effect.entrance(), item.effect.exit()) {
            (true, _) => AnimationEffect::FadeIn,
            (_, true) => AnimationEffect::FadeOut,
            _ => return None,
        };
        next.direction = None;
        next.motion = MotionGuide::default();
    }
    if !expressible(&next, true) {
        next.motion = MotionGuide::default();
        next.branch = AnimationBranch::Standard;
        next.build = AnimationBuild::Whole;
    }
    expressible(&next, true).then_some(next)
}

fn setup(model: &Model, odp: bool, add: &mut impl FnMut(ShowConflictKind)) {
    use ShowConflictKind::*;
    let setup = model.show_setup();
    if !odp {
        if setup.pause_ms != 0 {
            add(Pause);
        }
        return;
    }
    match setup.kind {
        ShowKind::Kiosk { .. } => add(Kiosk),
        ShowKind::Window { scrollbar: true } => add(Scrollbar),
        _ => {}
    }
    if let ShowPages::Range {
        last: Some(last), ..
    } = setup.pages
        && last as usize != model.slides().len()
    {
        add(PageRange);
    }
    if !setup.animations {
        add(AnimationsOff);
    }
    if !setup.narration {
        add(NarrationOff);
    }
}

fn pages(
    model: &Model,
    odp: bool,
    converts: bool,
    foreign: bool,
    found: &mut Vec<ShowConflict>,
) -> Result<()> {
    use ShowConflictKind::{
        Animation, CustomShowAction, ForeignTransition, MixedAdvanceClick, Morph, UnknownTransition,
    };
    let mut rule = None;
    for &slide in model.slides() {
        let transition = model.slide_transition(slide)?;
        let mut add = |object, kind| {
            found.push(ShowConflict {
                slide: Some(slide),
                object,
                source: None,
                kind,
            })
        };
        if foreign && transition.effect == TransitionEffect::Unknown {
            add(None, UnknownTransition);
        }
        if odp && !converts {
            match transition.effect {
                TransitionEffect::Morph(_) => add(None, Morph),
                effect if foreign_to_odf(effect) => add(None, ForeignTransition),
                _ => {}
            }
        }
        if odp && *rule.get_or_insert(transition.advance_click) != transition.advance_click {
            add(None, MixedAdvanceClick);
        }
        for (index, item) in model.slide_animations(slide)?.iter().enumerate() {
            if !expressible(item, odp) {
                add(Some(item.target), Animation(index));
            }
        }
    }
    for &id in model.order() {
        let mut add = |kind| -> Result<()> {
            found.push(ShowConflict {
                slide: model.slide_of(id)?,
                object: Some(id),
                source: None,
                kind,
            });
            Ok(())
        };
        if odp && let Some(ShowAction::Custom { .. }) = model.show_action(id)? {
            add(CustomShowAction)?;
        }
        if converts
            && let Some(media) = model.slide_media(id)?
            && matches!(
                media.source,
                MediaSource::Online(_) | MediaSource::Missing(_)
            )
        {
            add(ShowConflictKind::MediaSource)?;
        }
    }
    Ok(())
}

pub(super) fn foreign_to_odf(effect: TransitionEffect) -> bool {
    effect != TransitionEffect::Unknown && !crate::odf::slides::transition::storable(effect)
}

/// ODF has no Morph and no names for some other effects. PowerPoint's own fallback for readers
/// that do not know an effect is a smooth fade.
pub(super) fn without_foreign_transitions(
    source: &Snapshot,
    materialized: Option<Snapshot>,
    differences: &mut Vec<ConversionDifference>,
) -> Result<Option<Snapshot>> {
    let foreign = |model: &Model| -> Result<Vec<(SlideId, SlideTransition)>> {
        let mut found = Vec::new();
        for &slide in model.slides() {
            let transition = *model.slide_transition(slide)?;
            if foreign_to_odf(transition.effect) {
                found.push((slide, transition));
            }
        }
        Ok(found)
    };
    let listed = foreign(source.model())?;
    if listed.is_empty() {
        return Ok(materialized);
    }
    differences.extend(listed.iter().map(|&(slide, _)| ConversionDifference {
        subject: ConversionSubject::Transition(slide),
        effect: ConversionEffect::Flatten,
    }));
    let base = materialized.as_ref().unwrap_or(source);
    let pages = foreign(base.model())?;
    let output = base.preview_edit(|tx| {
        for (slide, transition) in pages {
            tx.set_slide_transition(
                slide,
                SlideTransition {
                    effect: TransitionEffect::FadeSmoothly,
                    ..transition
                },
            )?;
        }
        Ok(())
    })?;
    Ok(Some(output))
}

/// ODF stores the text of a title. That of a chart with several series is not in the file.
pub(super) fn chart_titles(
    model: &Model,
    differences: &mut Vec<ConversionDifference>,
) -> Result<()> {
    for &id in model.order() {
        if let Object::Chart(chart) = model.object(id)?
            && chart.look.title.automatic
            && chart.title.is_empty()
            && chart.series.len() > 1
            && chart.series[0].kind != ChartKind::Pie
        {
            differences.push(ConversionDifference {
                subject: ConversionSubject::AutomaticTitle(id),
                effect: ConversionEffect::Discard,
            });
        }
    }
    Ok(())
}

/// A group has no place, size or turn of its own in ODF 1.4 (Part 3, 10.3.15 draw:g). A reader computes
/// its frame from the members.
pub(super) fn group_frames(
    model: &Model,
    differences: &mut Vec<ConversionDifference>,
) -> Result<()> {
    // A quarter of a point, which nobody sees.
    const SAME: f64 = 3_175.;
    let members = |id| match model.object(id)? {
        Object::Drawing(Drawing {
            shape: Shape::Group(members),
            ..
        }) => Ok::<_, Error>(Some(members)),
        _ => Ok(None),
    };
    for &id in model.order() {
        let (Some(own), Some(_)) = (members(id)?, model.slide_of(id)?) else {
            continue;
        };
        let mut pending = own.clone();
        let mut around: Option<[f64; 4]> = None;
        while let Some(member) = pending.pop() {
            if let Some(nested) = members(member)? {
                pending.extend(nested);
                continue;
            }
            let bounds = model.slide_geometry(member)?.bounds;
            let [left, top] = [bounds.left_emu, bounds.top_emu].map(|v| v as f64);
            let [right, bottom] = [
                left + bounds.width_emu as f64,
                top + bounds.height_emu as f64,
            ];
            around = Some(around.map_or([left, top, right, bottom], |[l, t, r, b]| {
                [l.min(left), t.min(top), r.max(right), b.max(bottom)]
            }));
        }
        let Some([left, top, right, bottom]) = around else {
            continue;
        };
        let expected = [[left, top], [right, top], [right, bottom], [left, bottom]];
        let corners = model.slide_geometry(id)?.corners_emu;
        let pairs = corners.iter().flatten().zip(expected.iter().flatten());
        if pairs.into_iter().any(|(a, b)| (a - b).abs() > SAME) {
            differences.push(ConversionDifference {
                subject: ConversionSubject::GroupFrame(id),
                effect: ConversionEffect::Flatten,
            });
        }
    }
    Ok(())
}

/// ODF 1.2 to 1.4 have no data table, no angles for charts with depth, and fewer error bars.
pub(super) fn chart_details(
    model: &Model,
    differences: &mut Vec<ConversionDifference>,
) -> Result<()> {
    for &id in model.order() {
        let Object::Chart(chart) = model.object(id)? else {
            continue;
        };
        let series = || chart.series.iter().map(|series| &series.look);
        let errors = || series().flat_map(|look| &look.errors);
        let highest = |body| matches!(body, BarShape::ConeToMax | BarShape::PyramidToMax);
        for (detail, lost, effect) in [
            (
                ChartDetail::DataTable,
                chart.look.table.is_some(),
                ConversionEffect::Discard,
            ),
            (
                ChartDetail::View,
                chart.look.view.is_some(),
                ConversionEffect::Discard,
            ),
            (
                ChartDetail::BodyToMaximum,
                series().any(|look| look.solid.is_some_and(highest)),
                ConversionEffect::Flatten,
            ),
            (
                ChartDetail::ErrorBars,
                errors().any(listed_or_several),
                ConversionEffect::Discard,
            ),
            (
                ChartDetail::OpenErrorBars,
                errors().any(|bars| !bars.capped && !listed_or_several(bars)),
                ConversionEffect::Flatten,
            ),
        ] {
            if lost {
                differences.push(ConversionDifference {
                    subject: ConversionSubject::ChartDetail { chart: id, detail },
                    effect,
                });
            }
        }
    }
    Ok(())
}

/// What OpenDocument holds of a shadow.
fn flat(
    model: &Model,
    id: ObjectId,
    shadow: Shadow,
) -> std::result::Result<Option<Shadow>, ModelError> {
    let group = matches!(model.object(id)?, Object::Drawing(drawing) if matches!(drawing.shape, Shape::Group(_)));
    Ok((!group).then(|| Shadow {
        offset_emu: shadow.offset_emu,
        rgba: shadow.rgba,
        ..Shadow::default()
    }))
}

fn listed(model: &Model, odp: bool, converts: bool, foreign: bool) -> Result<Vec<ShowConflict>> {
    let mut found = Vec::new();
    setup(model, odp, &mut |kind| {
        found.push(ShowConflict {
            slide: None,
            object: None,
            source: None,
            kind,
        })
    });
    pages(model, odp, converts, foreign, &mut found)?;
    if odp && converts {
        for (slide, mut pending) in model.page_objects()? {
            while let Some(id) = pending.pop() {
                if let Object::Drawing(drawing) = model.object(id)?
                    && let Shape::Group(members) = &drawing.shape
                {
                    pending.extend(members);
                }
                let style = model.drawing_style(id)?;
                if style.is_some_and(|style| style.effects != Effects::default()) {
                    found.push(ShowConflict {
                        slide: Some(slide),
                        object: Some(id),
                        source: None,
                        kind: ShowConflictKind::Effects,
                    });
                }
                if let Some(shadow) = style.and_then(|style| style.shadow)
                    && flat(model, id, shadow)? != Some(shadow)
                {
                    found.push(ShowConflict {
                        slide: Some(slide),
                        object: Some(id),
                        source: None,
                        kind: ShowConflictKind::Shadow,
                    });
                }
            }
        }
    }
    Ok(found)
}

/// Replaces or leaves out what the target cannot store and names it.
pub(super) fn settle(
    source: &Snapshot,
    materialized: Option<Snapshot>,
    odp: bool,
    foreign: bool,
    differences: &mut Vec<ConversionDifference>,
) -> Result<Option<Snapshot>> {
    let named = listed(source.model(), odp, true, foreign)?;
    if named.is_empty() {
        return Ok(materialized);
    }
    let base = materialized.as_ref().unwrap_or(source);
    let found = listed(base.model(), odp, true, foreign)?;
    let output = base.preview_edit(|tx| leave_out(tx, &found, odp))?;
    let model = source.model();
    differences.extend(named.into_iter().map(|conflict| {
        let replaced = |slide, index| {
            let items = model.slide_animations(slide).unwrap_or_default();
            items.get(index).and_then(|item| nearest(item, odp))
        };
        let effect = match conflict.kind {
            ShowConflictKind::Animation(index)
                if conflict
                    .slide
                    .is_some_and(|slide| replaced(slide, index).is_some()) =>
            {
                ConversionEffect::Flatten
            }
            ShowConflictKind::MixedAdvanceClick
            | ShowConflictKind::PageRange
            | ShowConflictKind::Shadow => ConversionEffect::Flatten,
            _ => ConversionEffect::Discard,
        };
        ConversionDifference {
            subject: ConversionSubject::Show(conflict),
            effect,
        }
    }));
    Ok(Some(output))
}

fn leave_out(
    tx: &mut Transaction<'_>,
    found: &[ShowConflict],
    odp: bool,
) -> std::result::Result<(), ModelError> {
    use ShowConflictKind::*;
    let mut setup = tx.model().show_setup().clone();
    let mut animations = BTreeMap::<SlideId, BTreeSet<usize>>::new();
    for conflict in found {
        match (conflict.kind, conflict.slide, conflict.object) {
            (Kiosk, ..) => {
                setup.kind = ShowKind::default();
                // A kiosk starts again at its end.
                setup.repeat = true;
            }
            (Scrollbar, ..) => setup.kind = ShowKind::Window { scrollbar: false },
            (PageRange, ..) => {
                if let ShowPages::Range { last, .. } = &mut setup.pages {
                    *last = None;
                }
            }
            (Pause, ..) => setup.pause_ms = 0,
            (AnimationsOff, ..) => setup.animations = true,
            (NarrationOff, ..) => setup.narration = true,
            (UnknownTransition, Some(slide), _) => tx.discard_unknown_transition(slide)?,
            (MixedAdvanceClick, Some(slide), _) => {
                let first = tx.model().slides()[0];
                let advance_click = tx.model().slide_transition(first)?.advance_click;
                let own = *tx.model().slide_transition(slide)?;
                let same = SlideTransition {
                    advance_click,
                    ..own
                };
                tx.set_slide_transition(slide, same)?;
            }
            (Animation(index), Some(slide), _) => {
                animations.entry(slide).or_default().insert(index);
            }
            (ShowConflictKind::Shadow, _, Some(object)) => {
                let mut style = tx
                    .model()
                    .drawing_style(object)?
                    .cloned()
                    .unwrap_or_default();
                if let Some(shadow) = style.shadow {
                    style.shadow = flat(tx.model(), object, shadow)?;
                    tx.set_drawing_style(object, style)?;
                }
            }
            (ShowConflictKind::Effects, _, Some(object)) => {
                if let Some(style) = tx.model().drawing_style(object)? {
                    let effects = Default::default();
                    let style = DrawingStyle {
                        effects,
                        ..style.clone()
                    };
                    tx.set_drawing_style(object, style)?;
                }
            }
            (CustomShowAction, _, Some(object)) => tx.set_show_action(object, None)?,
            // The picture of the medium stays.
            (MediaSource, _, Some(object)) => tx.set_slide_media(object, None)?,
            _ => {}
        }
    }
    for (slide, lost) in animations {
        let all = tx.model().slide_animations(slide)?.iter().enumerate();
        let kept = all.filter_map(|(index, item)| match lost.contains(&index) {
            true => nearest(item, odp),
            false => Some(item.clone()),
        });
        let kept = kept.collect();
        tx.set_slide_animations(slide, kept)?;
    }
    if setup != *tx.model().show_setup() {
        tx.set_show_setup(setup)?;
    }
    Ok(())
}

impl Package {
    /// Lists every transition, animation, action and show option that `target` cannot hold.
    pub fn show_conflicts(
        &self,
        snapshot: &Snapshot,
        target: FileFormat,
    ) -> Result<Vec<ShowConflict>> {
        if self.input.app() != DocumentApp::Show || target.app() != DocumentApp::Show {
            return Err(Error::Unsupported);
        }
        self.check_output(snapshot)?;
        let model = snapshot.model();
        let odp = matches!(target, FileFormat::Odp(_));
        let converts = !matches!(
            self.input,
            Input::Document(format) | Input::Template(format) if format == target
        );
        // An import lists its unknown effects as conversion differences and drops them.
        let foreign = converts && !matches!(self.input, Input::Import(_));
        let mut found = listed(model, odp, converts, foreign)?;
        if converts {
            for issue in model.diagnostics() {
                if matches!(
                    issue.kind,
                    DiagnosticKind::UnknownLayoutOption | DiagnosticKind::UnresolvedDependency
                ) && !issue.is_look()
                {
                    let object = issue.location.object();
                    let owner = object.map(|id| model.slide_of(id)).transpose()?.flatten();
                    found.push(ShowConflict {
                        slide: owner.or(issue.source_slide),
                        object,
                        source: Some(issue.location.clone()),
                        kind: ShowConflictKind::SourceMarkup(issue.kind),
                    });
                }
            }
        }
        eprintln!(
            "stage=show_conflicts revision={} target={target:?} conflicts={}",
            snapshot.version().revision,
            found.len()
        );
        Ok(found)
    }
}

#[cfg(test)]
mod tests;
