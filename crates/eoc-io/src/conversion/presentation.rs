use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    BoxParagraph, Drawing, Location, Model, Object, ObjectId, Shape, SlideId, Snapshot, TextFormat,
};

use super::{ConversionDifference, ConversionEffect, ConversionSubject};
use crate::{Error, MAX_EXPANDED_BYTES, Result, slides};

#[cfg(test)]
mod tests;

pub(crate) fn pages(model: &Model) -> Result<BTreeMap<SlideId, Vec<ObjectId>>> {
    if model.has_styles() {
        return Err(Error::Unrepresentable);
    }
    let pages = model.page_objects().map_err(|_| Error::Unrepresentable)?;
    let mut remaining = MAX_EXPANDED_BYTES;
    let mut data = BTreeSet::new();
    let mut embedded = BTreeSet::new();
    for &id in model.order() {
        if model.object_style(id)?.is_some() {
            return Err(Error::Unrepresentable);
        }
        let size = match model.object(id)? {
            Object::Drawing(Drawing {
                shape: Shape::TextBox(text),
                ..
            }) => text.len(),
            Object::Drawing(Drawing {
                shape: Shape::Picture(image),
                ..
            }) => image.alt_text.len(),
            Object::Drawing(_) => 0,
            Object::Table(_) => {
                if model.slide_frame(id)?.is_none() {
                    data.insert(id);
                }
                0
            }
            Object::Chart(chart) => {
                if model.slide_frame(id)?.is_none() {
                    return Err(Error::Unrepresentable);
                }
                embedded.extend(slides::structured::sources(chart));
                0
            }
            _ => return Err(Error::Unrepresentable),
        };
        remaining = remaining
            .checked_sub(size_of::<Object>())
            .and_then(|n| n.checked_sub(size))
            .ok_or(Error::Limit)?;
    }
    if data != embedded {
        return Err(Error::Unrepresentable);
    }
    Ok(pages)
}

pub(crate) fn styled(model: &Model) -> Result<bool> {
    for &page in model.slides() {
        if model.page_design(page)?.layer.background.is_some() {
            return Ok(true);
        }
    }
    for &id in model.order() {
        if model.box_design(id)?.is_some() || !model.text_formats(id)?.is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
}

fn paragraph_runs(
    model: &Model,
    id: ObjectId,
    paragraphs: &BTreeMap<u32, BoxParagraph>,
    remaining: &mut usize,
) -> Result<Option<(usize, Vec<TextFormat>)>> {
    let runs = model.text_formats(id)?;
    if runs.is_empty() || paragraphs.is_empty() {
        return Ok(None);
    }
    let (_, text) = crate::textbox(model, id)?;
    let mut cuts = text
        .match_indices('\n')
        .enumerate()
        .filter_map(|(index, (at, _))| {
            let n = index as u32;
            if paragraphs.get(&n) == paragraphs.get(&(n + 1)) {
                return None;
            }
            let next = runs.partition_point(|r| r.bytes.end <= at);
            runs.get(next).filter(|r| r.bytes.contains(&at)).map(|_| at)
        })
        .peekable();
    if cuts.peek().is_none() {
        return Ok(None);
    }
    let mut split = Vec::new();
    for run in runs {
        let mut start = run.bytes.start;
        loop {
            let end = cuts
                .next_if(|&at| at < run.bytes.end)
                .unwrap_or(run.bytes.end);
            if end > start {
                let size = size_of::<TextFormat>()
                    + run.format.font_family.as_ref().map_or(0, String::len)
                    + run.format.language.as_ref().map_or(0, String::len);
                *remaining = remaining.checked_sub(size).ok_or(Error::Limit)?;
                split.push(TextFormat {
                    bytes: start..end,
                    format: run.format.clone(),
                });
            }
            if end == run.bytes.end {
                break;
            }
            start = end + 1;
        }
    }
    Ok(Some((text.len(), split)))
}

pub(super) fn imported(
    source: &Snapshot,
    odp: bool,
    differences: &mut Vec<ConversionDifference>,
) -> Result<Option<Snapshot>> {
    let mut edits = Vec::new();
    let mut remaining = MAX_EXPANDED_BYTES;
    for &id in source.model().order() {
        let Some(old) = source.model().box_design(id)? else {
            continue;
        };
        let mut next = old.clone();
        // Binary placeholder indices belong to the source master and cannot bind a target layout.
        if let Some(role) = &mut next.placeholder {
            role.index = None;
        }
        if odp {
            next.paragraphs.retain(|_, p| {
                if p.flow.numbering.is_none() {
                    p.level = None;
                }
                *p != BoxParagraph::default()
            });
        }
        let runs = if odp && !old.paragraphs.is_empty() && old.theme_runs.is_empty() {
            // ODF stores each differently formatted paragraph separately, without a styled separator.
            paragraph_runs(source.model(), id, &next.paragraphs, &mut remaining)?
        } else {
            None
        };
        if next != *old || runs.is_some() {
            differences.push(ConversionDifference {
                subject: ConversionSubject::Diagnostic(Location::Object(id)),
                effect: ConversionEffect::Flatten,
            });
            edits.push((id, next, runs));
        }
    }
    if edits.is_empty() {
        return Ok(None);
    }
    let materialized = source.preview_edit(|tx| {
        for (id, design, runs) in edits {
            if let Some((len, runs)) = runs {
                tx.set_text_format(id, 0..len, Default::default())?;
                tx.record_text_formats(id, &runs)?;
            }
            tx.set_box_design(id, design)?;
        }
        Ok(())
    })?;
    Ok(Some(materialized))
}

#[track_caller]
fn require(ok: bool) -> Result<()> {
    if ok {
        return Ok(());
    }
    eprintln!(
        "stage=convert_slide_verify line={}",
        std::panic::Location::caller().line()
    );
    Err(Error::Unrepresentable)
}

fn ordered(model: &Model, page: &[ObjectId]) -> Result<Vec<ObjectId>> {
    let roots = slides::order::roots(model, page)?;
    slides::ordered_objects(model, roots)
}

fn navigation(old: &Model, new: &Model, pages: &BTreeMap<SlideId, SlideId>) -> Result<()> {
    require(old.slide_size().is_none() || old.slide_size() == new.slide_size())?;
    require(old.custom_shows().len() == new.custom_shows().len())?;
    for (a, b) in old.custom_shows().iter().zip(new.custom_shows()) {
        require(
            a.name == b.name
                && a.slides
                    .iter()
                    .map(|p| pages.get(p))
                    .eq(b.slides.iter().map(Some)),
        )?;
    }
    require(old.slide_sections().len() == new.slide_sections().len())?;
    for (a, b) in old.slide_sections().iter().zip(new.slide_sections()) {
        require(a.name == b.name && pages.get(&a.first) == Some(&b.first))?;
    }
    for (&source, &saved) in pages {
        require(
            old.slide_settings(source)? == new.slide_settings(saved)?
                && old.slide_transition(source)? == new.slide_transition(saved)?
                && old.slide_hidden(source)? == new.slide_hidden(saved)?
                && old.slide_guides(source)? == new.slide_guides(saved)?,
        )?;
        if let Some(background) = &old.page_design(source)?.layer.background {
            require(Some(background) == new.page_design(saved)?.layer.background.as_ref())?;
        }
    }
    Ok(())
}

fn same_points(a: [[f64; 2]; 2], b: [[f64; 2]; 2]) -> bool {
    // Connector endpoints in ODF use whole EMUs.
    a.into_iter()
        .flatten()
        .zip(b.into_iter().flatten())
        .all(|(x, y)| (x - y).abs() <= 1.0)
}

struct Frames<'a> {
    before: &'a Model,
    after: &'a Model,
    objects: BTreeMap<ObjectId, ObjectId>,
    pages: BTreeMap<SlideId, SlideId>,
    odp: bool,
}

impl Frames<'_> {
    fn drawing(&self, id: ObjectId, copy: ObjectId, a: &Drawing, b: &Drawing) -> Result<()> {
        let old = self.before;
        let new = self.after;
        let mut style = old.drawing_style(id)?.cloned().unwrap_or_default();
        let current = new.drawing_style(copy)?.cloned().unwrap_or_default();
        match (&a.shape, &b.shape) {
            (Shape::Group(source), Shape::Group(saved)) => {
                require(
                    source
                        .iter()
                        .map(|id| self.objects.get(id))
                        .eq(saved.iter().map(Some)),
                )?;
                if self.odp {
                    // ODF stores group transforms on its children, which are compared separately.
                    style.angle = 0;
                    style.flip_x = false;
                    style.flip_y = false;
                } else {
                    require(eoc_model::SlideRect::from(a) == eoc_model::SlideRect::from(b))?;
                }
            }
            (Shape::Connector { start, end }, Shape::Connector { start: s, end: e }) => {
                require(self.objects.get(start) == Some(s) && self.objects.get(end) == Some(e))?;
                require(same_points(
                    old.connector_points(id)?,
                    new.connector_points(copy)?,
                ))?;
            }
            _ if self.odp => {
                let (projected, paint) = old
                    .project_drawing(id)
                    .map_err(|_| Error::Unrepresentable)?;
                require(&projected == b)?;
                style = paint;
                style.angle = style.angle.rem_euclid(360 * 60_000);
            }
            _ => require(a == b)?,
        }
        require(style == current)
    }

    fn check(&self, id: ObjectId, copy: ObjectId) -> Result<()> {
        let old = self.before;
        let new = self.after;
        require(old.slide_frame(id)? == new.slide_frame(copy)?)?;
        require(old.slide_media(id)? == new.slide_media(copy)?)?;
        require(
            old.slide_link(id)?
                .and_then(|slide| self.pages.get(&slide).copied())
                == new.slide_link(copy)?,
        )?;
        let first = old.slide_object_settings(id)?;
        let second = new.slide_object_settings(copy)?;
        require(
            first.hidden == second.hidden
                && first.lock_position == second.lock_position
                && first.lock_size == second.lock_size
                && (first.name.is_empty() || first.name == second.name)
                && (self.odp
                    || first.child_space.is_none()
                    || first.child_space == second.child_space),
        )?;
        require(
            old.text_formats(id)? == new.text_formats(copy)?
                && old.box_design(id)? == new.box_design(copy)?,
        )?;
        match (old.object(id)?, new.object(copy)?) {
            (Object::Drawing(a), Object::Drawing(b)) => self.drawing(id, copy, a, b),
            (Object::Chart(a), Object::Chart(b)) => {
                require(slides::structured::rebind(a, &self.objects)? == *b)
            }
            (Object::Table(a), Object::Table(b)) => require(a == b),
            _ => Err(Error::Unrepresentable),
        }
    }
}

pub(super) fn verify(old: &Model, new: &Model, odp: bool) -> Result<()> {
    require(old.slides().len() == new.slides().len() && old.order().len() == new.order().len())?;
    let mut frames = Frames {
        before: old,
        after: new,
        odp,
        pages: old
            .slides()
            .iter()
            .copied()
            .zip(new.slides().iter().copied())
            .collect(),
        objects: BTreeMap::new(),
    };
    navigation(old, new, &frames.pages)
        .inspect_err(|code| eprintln!("stage=convert_navigation code={code:?}"))?;
    let before = pages(old)?;
    let after = pages(new)?;
    for (&source, &saved) in &frames.pages {
        let a = &before[&source];
        let b = &after[&saved];
        let mut left = ordered(old, a)?;
        let mut right = ordered(new, b)?;
        require(a.len() == b.len() && left.len() == right.len())?;
        // Worksheets embedded in charts are not part of the page's z-order.
        for (model, ids, all) in [(old, a, &mut left), (new, b, &mut right)] {
            for &id in ids {
                if matches!(model.object(id)?, Object::Table(_)) && model.slide_frame(id)?.is_none()
                {
                    all.push(id);
                }
            }
        }
        require(a.len() == left.len() && b.len() == right.len())?;
        frames.objects.extend(left.into_iter().zip(right));
    }
    require(frames.objects.len() == old.order().len())?;
    for (&source, &saved) in &frames.pages {
        let left = old.slide_animations(source)?;
        let right = new.slide_animations(saved)?;
        require(left.len() == right.len())?;
        for (a, b) in left.iter().zip(right) {
            require(crate::odf::slides::animation::equivalent(
                &a.rebound(&frames.objects)?,
                b,
            ))?;
        }
    }
    for (&id, &copy) in &frames.objects {
        frames.check(id, copy).inspect_err(|code| {
            eprintln!("stage=convert_slide_object object={id:?} saved={copy:?} code={code:?}")
        })?;
    }
    Ok(())
}
