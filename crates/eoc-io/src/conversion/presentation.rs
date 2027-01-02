use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use eoc_model::{
    Alignment, BoxDesign, BoxOverflow, BoxParagraph, BoxProperties, ConnectionSite, Drawing,
    Format, Location, Model, Object, ObjectId, PageDesign, ParagraphFlow, ResolvedBox,
    ResolvedParagraph, Shape, SlideDesign, SlideId, SlideLayout, SlideMaster, SlidePaint,
    SlidePaper, SlideRect, Snapshot, TextFormat, Theme, ThemeColor,
};

use super::{ConversionDifference, ConversionEffect, ConversionSubject};
use crate::{Error, FileFormat, MAX_EXPANDED_BYTES, Parts, Result, slides};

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

fn blank_theme() -> Result<&'static Theme> {
    use crate::word::theme::{SLOTS, Scheme};
    static TEMPLATE: OnceLock<Theme> = OnceLock::new();
    if let Some(theme) = TEMPLATE.get() {
        return Ok(theme);
    }
    let class = crate::Conformance::Transitional;
    let source = slides::theme(class.drawing());
    let doc = crate::xml::parse(&source)?;
    let identity = SLOTS.into_iter().map(|slot| (slot, slot)).collect();
    let theme = Scheme::parse(doc.root_element(), class)?.theme(&identity)?;
    Ok(TEMPLATE.get_or_init(|| theme))
}

fn inherited_text(model: &Model, id: SlideId) -> Result<bool> {
    let page = model.page_design(id)?;
    let defaults = page
        .defaults
        .as_ref()
        .unwrap_or(&model.slide_design().defaults);
    let plain = BoxProperties::default();
    // Every PPTX file has default insets.
    let own = BoxProperties {
        margins: plain.margins,
        ..defaults.text.clone()
    };
    if own != plain
        || page.layer.text != plain
        || model
            .slide_master(id)?
            .is_some_and(|m| m.layer.text != plain)
        || model
            .slide_layout(id)?
            .is_some_and(|l| l.layer.text != plain)
    {
        return Ok(true);
    }
    let Some(theme) = model.effective_slide_theme(id)? else {
        return Ok(false);
    };
    let blank = blank_theme()?;
    Ok(theme.minor != blank.minor
        || Some(&model.slide_color(id, ThemeColor::Text1)?) != blank.colors.get(&ThemeColor::Dark1))
}

pub(crate) fn styled(model: &Model) -> Result<bool> {
    for &page in model.slides() {
        if model.page_design(page)?.layer.background.is_some()
            || inherited_background(model, page)?.is_some()
        {
            return Ok(true);
        }
    }
    let mut checked = BTreeSet::new();
    for &id in model.order() {
        if model.box_design(id)?.is_some() || !model.text_formats(id)?.is_empty() {
            return Ok(true);
        }
        if matches!(
            model.object(id)?,
            Object::Drawing(Drawing {
                shape: Shape::TextBox(_),
                ..
            })
        ) && let Some(page) = model.slide_of(id)?
            && checked.insert(page)
            && inherited_text(model, page)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn paint(model: &Model, page: SlideId, value: &SlidePaint) -> Result<SlidePaint> {
    if let SlidePaint::Theme(slot) = value {
        let [r, g, b] = model.slide_color(page, *slot)?;
        Ok(SlidePaint::Fill(eoc_model::Fill::Solid([r, g, b, 255])))
    } else {
        Ok(value.clone())
    }
}

fn inherited_background(model: &Model, id: SlideId) -> Result<Option<SlidePaint>> {
    let page = model.page_design(id)?;
    let defaults = page
        .defaults
        .as_ref()
        .unwrap_or(&model.slide_design().defaults);
    let layout = model.slide_layout(id)?;
    let master = model.slide_master(id)?;
    layout
        .and_then(|l| l.layer.background.as_ref())
        .or_else(|| master.and_then(|m| m.layer.background.as_ref()))
        .or(defaults.background.as_ref())
        .map(|v| paint(model, id, v))
        .transpose()
}

pub(super) fn inherited_frame(model: &Model, id: ObjectId) -> Result<Option<BoxDesign>> {
    if model.box_design(id)?.is_some() {
        return Ok(None);
    }
    let mut resolved = model.effective_box(id)?;
    let first = resolved
        .paragraphs
        .first_mut()
        .ok_or(Error::Unrepresentable)?;
    clear_template(first, blank_theme()?);
    if first.level != 0 || first.flow.numbering.is_some() {
        return Err(Error::Unrepresentable);
    }
    let paragraph = BoxParagraph {
        format: std::mem::take(&mut first.format),
        alignment: (first.alignment != Alignment::Start).then_some(first.alignment),
        flow: std::mem::take(&mut first.flow),
        ..Default::default()
    };
    Ok((paragraph != BoxParagraph::default()).then_some(BoxDesign {
        properties: BoxProperties {
            paragraph,
            ..Default::default()
        },
        ..Default::default()
    }))
}

// OpenDocument assigns the drawing-page background to the master, not to the placeholder layout.
fn odp_design(source: &Snapshot) -> Result<Snapshot> {
    let model = source.model();
    let original = model.slide_design();
    let mut target = SlideDesign::default();
    let mut layouts = BTreeMap::new();
    let mut pages = Vec::new();
    let mut next = 0;
    for &id in model.slides() {
        let page = model.page_design(id)?;
        let mut saved = PageDesign::default();
        if let Some(background) = inherited_background(model, id)? {
            let rgb = match &background {
                SlidePaint::Fill(eoc_model::Fill::Solid(rgb)) => Some(*rgb),
                SlidePaint::None => None,
                _ => return Err(Error::Unrepresentable),
            };
            let name = layouts
                .entry((page.layout.as_deref(), rgb))
                .or_insert_with(|| {
                    let name = loop {
                        next += 1;
                        let candidate = format!("EOCMaster{next}");
                        if !original.masters.contains_key(&candidate)
                            && !original.layouts.contains_key(&candidate)
                        {
                            break candidate;
                        }
                    };
                    let mut master = SlideMaster::default();
                    master.layer.background = Some(background);
                    target.masters.insert(name.clone(), master);
                    target.layouts.insert(
                        name.clone(),
                        SlideLayout {
                            master: name.clone(),
                            ..Default::default()
                        },
                    );
                    name
                });
            saved.layout = Some(name.clone());
        }
        saved.layer.background = page
            .layer
            .background
            .as_ref()
            .map(|v| paint(model, id, v))
            .transpose()?;
        pages.push((id, saved));
    }
    let mut bridge = original.clone();
    bridge.defaults = Default::default();
    bridge.layouts.extend(target.layouts.clone());
    bridge.masters.extend(target.masters.clone());
    source
        .preview_edit(|tx| {
            tx.set_slide_design(bridge)?;
            for (id, page) in pages {
                tx.set_page_design(id, page)?;
            }
            tx.set_slide_design(target)
        })
        .map_err(rejected)
}

/// The same slides with the design that an ODP file gets. Their boxes state their own look already.
pub(super) fn without_design(
    source: &Snapshot,
    materialized: Option<Snapshot>,
) -> Result<Option<Snapshot>> {
    let base = materialized.as_ref().unwrap_or(source);
    let model = base.model();
    if model.slide_design().themes.is_empty() || !styled(model)? {
        return Ok(materialized);
    }
    odp_design(base).map(Some)
}

fn rejected(error: eoc_model::ModelError) -> Error {
    match error {
        eoc_model::ModelError::InvalidLocation => Error::Unrepresentable,
        _ => Error::Model(error),
    }
}

fn is_text(model: &Model, id: ObjectId) -> Result<bool> {
    Ok(matches!(
        model.object(id)?,
        Object::Drawing(Drawing {
            shape: Shape::TextBox(_),
            ..
        })
    ))
}

/// East Asian text follows the line-edge rules without being told.
fn unstated(flow: &mut ParagraphFlow) {
    for rule in [&mut flow.kinsoku, &mut flow.overflow_punct] {
        *rule = rule.filter(|on| !on);
    }
}

/// The design that a text box needs in the target file. PPTX insets text that sets none and ODF
/// does not, so the box takes the insets along that the two would read differently.
fn carried(model: &Model, id: ObjectId, odp: bool) -> Result<Option<BoxDesign>> {
    let inherited = if odp && !model.slide_design().themes.is_empty() {
        inherited_frame(model, id)?
    } else {
        None
    };
    let mut design = inherited.or(model.box_design(id)?.cloned());
    if odp && let Some(local) = &mut design {
        let color = local.style_color.take();
        let p = &mut local.properties;
        // ODF has no shape styles, so the text states the color itself.
        if p.paragraph.theme_color.is_none() && p.paragraph.format.color_rgb.is_none() {
            p.paragraph.format.color_rgb = color;
        }
        unstated(&mut p.paragraph.flow);
        for paragraph in p.levels.values_mut().chain(local.paragraphs.values_mut()) {
            unstated(&mut paragraph.flow);
        }
        local
            .paragraphs
            .retain(|_, p| *p != BoxParagraph::default());
    }
    if odp || model.slide_design().defaults.text.margins != slides::TEXT_INSETS.map(Some) {
        let inherited = model.inherited_insets(id)?;
        let insets = model.effective_box(id)?.margins;
        // A deck with themes leaves its layouts and masters behind when it becomes ODP.
        let alone = odp && !model.slide_design().themes.is_empty();
        for side in 0..4 {
            let supplied = if odp { 0 } else { slides::TEXT_INSETS[side] };
            if alone || inherited[side].is_none() {
                design.get_or_insert_default().properties.margins[side] =
                    Some(insets[side]).filter(|inset| *inset != supplied);
            }
        }
    }
    Ok(design.filter(|design| *design != BoxDesign::default()))
}

fn carry(source: &Snapshot, target: Snapshot, odp: bool) -> Result<Snapshot> {
    let mut design = target.model().slide_design().clone();
    design.defaults.text.margins = if odp {
        [None; 4]
    } else {
        slides::TEXT_INSETS.map(Some)
    };
    design.own_fields = !odp;
    let mut boxes = Vec::new();
    for &id in source.model().order() {
        if is_text(source.model(), id)? {
            let local = carried(source.model(), id, odp)?;
            if target.model().box_design(id)? != local.as_ref() {
                boxes.push((id, local.unwrap_or_default()));
            }
        }
    }
    if boxes.is_empty() && design == *target.model().slide_design() {
        return Ok(target);
    }
    target
        .preview_edit(|tx| {
            tx.set_slide_design(design)?;
            for (id, local) in boxes {
                tx.set_box_design(id, local)?;
            }
            Ok(())
        })
        .map_err(rejected)
}

pub(super) fn build(snapshot: &Snapshot, target: FileFormat) -> Result<Parts> {
    match target {
        FileFormat::Pptx(class) => {
            let snapshot = carry(snapshot, snapshot.clone(), false)?;
            let model = snapshot.model();
            let design = model.slide_design();
            if !design.masters.is_empty() && design.themes.is_empty() && styled(model)? {
                let mut saved = design.clone();
                let key = String::from("ppt/theme/theme1.xml");
                saved.themes.insert(key.clone(), blank_theme()?.clone());
                for master in saved.masters.values_mut() {
                    master.theme = Some(key.clone());
                }
                let tmp = snapshot.preview_edit(|tx| tx.set_slide_design(saved))?;
                slides::convert::build(tmp.model(), class)
            } else {
                slides::convert::build(model, class)
            }
        }
        FileFormat::Odp(version) => {
            let model = snapshot.model();
            let mut plain = model.slide_design().themes.is_empty() || !styled(model)?;
            if plain && !model.slide_design().themes.is_empty() {
                for &id in model.order() {
                    plain &= !is_text(model, id)?;
                }
            }
            let base = if plain {
                snapshot.clone()
            } else {
                odp_design(snapshot)?
            };
            crate::odf::slides::convert::build(carry(snapshot, base, true)?.model(), version)
        }
        _ => Err(Error::Unsupported),
    }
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
    // The importer already listed each unknown effect with its source range.
    let unknown: Vec<_> = source
        .model()
        .slides()
        .iter()
        .copied()
        .filter(|&id| {
            source
                .model()
                .slide_transition(id)
                .is_ok_and(|t| t.effect == eoc_model::TransitionEffect::Unknown)
        })
        .collect();
    if edits.is_empty() && unknown.is_empty() {
        return Ok(None);
    }
    let materialized = source.preview_edit(|tx| {
        for id in unknown {
            tx.discard_unknown_transition(id)?;
        }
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

fn verify_review(old: &Model, new: &Model, pages: &BTreeMap<SlideId, SlideId>) -> Result<()> {
    use eoc_model::CommentTarget;
    let mut expected = Vec::new();
    let mut actual = Vec::new();
    for (model, output, remap) in [(old, &mut expected, true), (new, &mut actual, false)] {
        for (id, comment) in model.comments() {
            let CommentTarget::Slide {
                slide,
                x_emu,
                y_emu,
            } = comment.target
            else {
                return Err(Error::Unrepresentable);
            };
            let page = if remap {
                *pages.get(&slide).ok_or(Error::InvalidSlideIndex)?
            } else {
                slide
            };
            output.push((
                page,
                x_emu,
                y_emu,
                &comment.author,
                comment.created_unix_ms,
                &comment.text,
                model.comment_thread(id)?,
            ));
        }
        output.sort_unstable();
    }
    require(actual == expected)
}

fn paper(old: &SlidePaper, new: &SlidePaper) -> Result<()> {
    require(old.background == new.background && old.thumbnails == new.thumbnails)?;
    for (kind, field) in &old.fields {
        if field != &Default::default() {
            require(new.fields.get(kind) == Some(field))?;
        }
    }
    Ok(())
}

fn navigation(old: &Model, new: &Model, pages: &BTreeMap<SlideId, SlideId>) -> Result<()> {
    require(old.slide_size().is_none() || old.slide_size() == new.slide_size())?;
    let setup = old.slide_setup();
    require(
        setup.first_number == new.slide_setup().first_number
            && (setup.notes_size.is_none() || setup.notes_size == new.slide_setup().notes_size),
    )?;
    paper(old.handout_master(), new.handout_master())?;
    require(
        old.handout_master().size.is_none()
            || old.handout_master().size == new.handout_master().size,
    )?;
    paper(old.notes_master(), new.notes_master())?;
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
    require(
        old.show_setup()
            .equivalent(new.show_setup(), old.slides().len() as u32),
    )?;
    require(old.slide_sections().len() == new.slide_sections().len())?;
    for (a, b) in old.slide_sections().iter().zip(new.slide_sections()) {
        require(a.name == b.name && pages.get(&a.first) == Some(&b.first))?;
    }
    for (&source, &saved) in pages {
        require(
            old.slide_settings(source)? == new.slide_settings(saved)?
                && old.slide_notes(source)? == new.slide_notes(saved)?
                && old.slide_transition(source)? == new.slide_transition(saved)?
                && crate::odf::slides::transition::sound::same(
                    old.slide_sound(source)?,
                    new.slide_sound(saved)?,
                )
                && old.slide_hidden(source)? == new.slide_hidden(saved)?
                && old.slide_guides(source)? == new.slide_guides(saved)?,
        )?;
        let notes = old.notes_layout(source)?;
        let written = new.notes_layout(saved)?;
        paper(notes, written)?;
        require(
            notes
                .size
                .or(setup.notes_size)
                .is_none_or(|size| Some(size) == written.size.or(new.slide_setup().notes_size)),
        )?;
        require(
            old.slide_display(source)? == new.slide_display(saved)?
                && fields(old, source)? == fields(new, saved)?,
        )?;
        let old_bg = old.page_design(source)?.layer.background.as_ref();
        let new_bg = new.page_design(saved)?.layer.background.as_ref();
        if old_bg != new_bg {
            require(
                new.slide_theme(saved)?.is_none()
                    && old_bg.map(|v| paint(old, source, v)).transpose()?.as_ref() == new_bg,
            )?;
        }
        require(old.slide_background(source)? == new.slide_background(saved)?)?;
        if old_bg.is_some() {
            require(inherited_background(old, source)? == inherited_background(new, saved)?)?;
        }
    }
    Ok(())
}

fn fields(model: &Model, page: SlideId) -> Result<Vec<(SlideRect, ResolvedBox)>> {
    let fields = model.slide_fields(page)?.into_iter();
    Ok(fields
        .map(|(rect, content)| (rect, content.without_marks()))
        .collect())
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

fn clear_template(paragraph: &mut ResolvedParagraph, theme: &Theme) {
    let clear = |format: &mut Format| {
        if format.font_family.as_ref() == Some(&theme.minor) {
            format.font_family = None;
        }
        if format.color_rgb.as_ref() == theme.colors.get(&ThemeColor::Dark1) {
            format.color_rgb = None;
        }
    };
    clear(&mut paragraph.format);
    paragraph.formats.retain_mut(|run| {
        clear(&mut run.format);
        run.format != Format::default()
    });
    paragraph.formats.dedup_by(|next, previous| {
        if previous.bytes.end == next.bytes.start && previous.format == next.format {
            previous.bytes.end = next.bytes.end;
            true
        } else {
            false
        }
    });
}

impl Frames<'_> {
    fn text(&self, id: ObjectId, copy: ObjectId) -> Result<()> {
        let old = self.before;
        let new = self.after;
        let mut left = old.effective_box(id)?.without_marks();
        let mut right = new.effective_box(copy)?.without_marks();
        if self.odp {
            for paragraph in &mut left.paragraphs {
                unstated(&mut paragraph.flow);
            }
        }
        require(
            left.style.fill == right.style.fill
                && left.margins == right.margins
                && left.columns == right.columns
                && left.column_gap == right.column_gap
                && left.vertical == right.vertical
                && left.writing == right.writing
                && left.rtl_columns == right.rtl_columns
                && left.rotation == right.rotation
                && left.fit == right.fit
                && left.wrap == right.wrap
                && left.vertical_overflow == right.vertical_overflow
                && left.clip_horizontal == right.clip_horizontal,
        )?;
        if left.paragraphs != right.paragraphs {
            let a = old.slide_of(id)?.ok_or(Error::Unrepresentable)?;
            let b = new.slide_of(copy)?.ok_or(Error::Unrepresentable)?;
            // Unstyled ODP text has no explicit face or dark colour. The blank PPTX supplies both.
            if old.slide_theme(a)?.is_some() != new.slide_theme(b)?.is_some() {
                let theme = blank_theme()?;
                for p in left.paragraphs.iter_mut().chain(&mut right.paragraphs) {
                    clear_template(p, theme);
                }
            }
        }
        require(left.paragraphs == right.paragraphs)
    }

    fn drawing(&self, id: ObjectId, copy: ObjectId, a: &Drawing, b: &Drawing) -> Result<()> {
        let old = self.before;
        let new = self.after;
        let mut style = old.drawing_style(id)?.cloned().unwrap_or_default();
        let current = new.drawing_style(copy)?.cloned().unwrap_or_default();
        if matches!((&a.shape, &b.shape), (Shape::TextBox(_), Shape::TextBox(_))) {
            self.text(id, copy)?;
        }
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
                let sites = old.slide_object_settings(id)?.connection;
                let saved = new.slide_object_settings(copy)?.connection;
                let mut expected = old.connector_points(id)?;
                let actual = new.connector_points(copy)?;
                if self.odp {
                    require(sites == saved)?;
                } else {
                    // PresentationML names the nearest site for an end that ODF lets float.
                    let unplaced =
                        |s: &Option<ConnectionSite>| matches!(s, Some(ConnectionSite::Unplaced(_)));
                    require(!sites.iter().any(unplaced))?;
                    let resolved = old.resolved_connection(id)?;
                    for i in 0..2 {
                        require(resolved[i].is_none() || resolved[i] == saved[i])?;
                        if sites[i].is_none() {
                            expected[i] = actual[i];
                        }
                    }
                }
                require(same_points(expected, actual))?;
                if self.odp {
                    // ODF states both ends of a line, and no turn or flip of its frame.
                    style.angle = 0;
                    style.flip_x = false;
                    style.flip_y = false;
                }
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
                == new.slide_link(copy)?
                && old.show_action(id)? == new.show_action(copy)?,
        )?;
        let first = old.slide_object_settings(id)?;
        let second = new.slide_object_settings(copy)?;
        // OpenDocument has no shape without a place, so one is hidden there.
        let frameless = self.odp && old.box_design(id)?.is_some_and(|design| design.frameless);
        require(
            (first.hidden || frameless) == second.hidden
                && first.lock_position == second.lock_position
                && first.lock_size == second.lock_size
                && (first.name.is_empty() || first.name == second.name)
                && (self.odp
                    || first.child_space.is_none()
                    || first.child_space == second.child_space),
        )?;
        require(old.text_formats(id)? == new.text_formats(copy)?)?;
        let mut design = if is_text(old, id)? {
            carried(old, id, self.odp)?
        } else {
            old.box_design(id)?.cloned()
        };
        if self.odp
            && let Some(local) = &mut design
        {
            // ODF leaves unclipped overflow unstated. Frames::text compares the effective values.
            let p = &mut local.properties;
            p.vertical_overflow = p.vertical_overflow.filter(|v| *v != BoxOverflow::Visible);
            p.clip_horizontal = p.clip_horizontal.filter(|clip| *clip);
            local.frameless = false;
        }
        let design = design.filter(|d| *d != BoxDesign::default());
        require(design.as_ref() == new.box_design(copy)?)?;
        match (old.object(id)?, new.object(copy)?) {
            (Object::Drawing(a), Object::Drawing(b)) => self.drawing(id, copy, a, b),
            (Object::Chart(a), Object::Chart(b)) => {
                let mut expected = slides::structured::rebind(a, &self.objects)?;
                if self.odp {
                    // The colors of the theme are in the chart already.
                    expected = crate::chart::plain(&expected, None);
                }
                require(expected == *b)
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
    verify_review(old, new, &frames.pages)?;
    for (&source, &saved) in &frames.pages {
        let left = crate::slides::animation::tree::ordered(old, old.slide_animations(source)?)?;
        let right = crate::slides::animation::tree::ordered(new, new.slide_animations(saved)?)?;
        require(left.len() == right.len())?;
        for (a, b) in left.iter().zip(&right) {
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
