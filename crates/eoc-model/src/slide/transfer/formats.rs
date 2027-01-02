use std::sync::Arc;

use super::{Copy, Look, Result, SlideLossKind, Target};
use crate::slide::design::keep_shown;
use crate::{
    BoxDesign, BoxFit, BoxFont, BoxParagraph, BoxProperties, Drawing, Entry, Fill, Format, Model,
    ModelError, Object, ObjectId, ResolvedBox, Shape, SlideId, SlidePaint, SlideRect, TextFormat,
};

pub(super) fn overlay(base: &mut BoxParagraph, top: &BoxParagraph) {
    if top.theme_font.is_some() {
        base.format.font_family = None;
    } else if top.format.font_family.is_some() {
        base.theme_font = None;
    }
    if top.theme_color.is_some() {
        base.format.color_rgb = None;
    } else if top.format.color_rgb.is_some() {
        base.theme_color = None;
    }
    base.format.overlay(&top.format);
    base.theme_font = top.theme_font.or(base.theme_font);
    base.theme_color = top.theme_color.or(base.theme_color);
    for (own, new) in [
        (&mut base.east_asian, &top.east_asian),
        (&mut base.complex, &top.complex),
    ] {
        if new.is_some() {
            own.clone_from(new);
        }
    }
    base.alignment = top.alignment.or(base.alignment);
    base.level = top.level.or(base.level);
    let mut flow = top.flow.clone();
    flow.inherit(&base.flow);
    base.flow = flow;
}

fn named(font: &mut Option<BoxFont>) {
    if matches!(font, Some(BoxFont::Theme(_))) {
        *font = None;
    }
}

fn level(properties: &BoxProperties, paragraph: Option<&BoxParagraph>) -> u8 {
    let depth = |p: &BoxParagraph| p.level.or(p.flow.numbering.as_ref().map(|n| n.level));
    paragraph
        .and_then(depth)
        .or_else(|| depth(&properties.paragraph))
        .unwrap_or(0)
}

// Without a theme, only direct values and one format per paragraph can be stored.
fn flattened(design: &BoxDesign, text: &str) -> Result<BoxDesign> {
    let mut result = design.clone();
    result.paragraphs.clear();
    for index in 0..=text.matches('\n').count() {
        let key = u32::try_from(index).map_err(|_| ModelError::ResourceLimit)?;
        if design.soft_breaks.contains(&key) {
            continue;
        }
        let own = design.paragraphs.get(&key);
        let mut value = design.properties.paragraph.clone();
        if let Some(p) = design
            .properties
            .levels
            .get(&level(&design.properties, own))
        {
            overlay(&mut value, p);
        }
        if let Some(p) = own {
            overlay(&mut value, p);
        }
        value.theme_font = None;
        value.theme_color = None;
        named(&mut value.east_asian);
        named(&mut value.complex);
        if value.flow.numbering.is_none() {
            value.level = None;
        }
        if value != BoxParagraph::default() {
            result.paragraphs.insert(key, value);
        }
    }
    result.properties.paragraph = BoxParagraph::default();
    result.properties.levels.clear();
    if !matches!(result.properties.fill, Some(SlidePaint::Fill(_))) {
        result.properties.fill = None;
    }
    for run in &mut result.theme_runs {
        run.font = None;
        run.color = None;
        named(&mut run.east_asian);
        named(&mut run.complex);
    }
    result
        .theme_runs
        .retain(|run| run.east_asian.is_some() || run.complex.is_some());
    plain_box(&mut result.properties);
    Ok(result)
}

fn plain_box(properties: &mut BoxProperties) {
    if matches!(properties.fit, Some(BoxFit::Scaled { .. })) {
        properties.fit = Some(BoxFit::Shrink { minimum: 1_000 });
    }
    properties.rotation = properties.rotation.filter(|&angle| angle != 0);
    if properties.columns.is_none_or(|n| n < 2) {
        properties.column_gap = None;
    }
}

fn explicit(
    value: &ResolvedBox,
    design: Option<&BoxDesign>,
    themed: bool,
) -> Result<(BoxDesign, Vec<TextFormat>)> {
    // Every property is named here, so a new one cannot be left out unnoticed.
    let mut result = BoxDesign {
        properties: BoxProperties {
            paragraph: BoxParagraph::default(),
            levels: Default::default(),
            fill: None,
            margins: value.margins.map(Some),
            columns: Some(value.columns),
            column_gap: Some(value.column_gap),
            vertical: Some(value.vertical),
            writing: Some(value.writing),
            rtl_columns: Some(value.rtl_columns),
            rotation: Some(value.rotation),
            fit: Some(value.fit),
            wrap: Some(value.wrap),
            vertical_overflow: Some(value.vertical_overflow),
            clip_horizontal: Some(value.clip_horizontal),
        },
        soft_breaks: design.map_or_else(Default::default, |d| d.soft_breaks.clone()),
        ..Default::default()
    };
    if !themed {
        plain_box(&mut result.properties);
    }
    let mut runs: Vec<TextFormat> = Vec::new();
    let mut current: Option<(u32, Format)> = None;
    for (index, paragraph) in value.paragraphs.iter().enumerate() {
        let key = u32::try_from(index).map_err(|_| ModelError::ResourceLimit)?;
        if result.soft_breaks.contains(&key) {
            // The last line of a paragraph holds the space after it.
            let (first, _) = current.as_ref().ok_or(ModelError::InvalidLocation)?;
            let flow = &mut result
                .paragraphs
                .get_mut(first)
                .ok_or(ModelError::InvalidLocation)?
                .flow;
            flow.after = paragraph.flow.after;
            flow.after_lines = paragraph.flow.after_lines;
            flow.after_auto = paragraph.flow.after_auto;
        } else {
            let stored = BoxParagraph {
                format: paragraph.format.clone(),
                alignment: Some(paragraph.alignment),
                level: (themed || paragraph.flow.numbering.is_some()).then_some(paragraph.level),
                flow: paragraph.flow.clone(),
                ..Default::default()
            };
            current = Some((key, stored.format.clone()));
            result.paragraphs.insert(key, stored);
        }
        let (_, base) = current.as_ref().ok_or(ModelError::InvalidLocation)?;
        let shown = paragraph.formats.iter().map(|run| TextFormat {
            bytes: paragraph.bytes.start + run.bytes.start..paragraph.bytes.start + run.bytes.end,
            format: run.format.clone(),
        });
        keep_shown(
            &mut result,
            value.text(),
            &shown.collect::<Vec<_>>(),
            [true; 2],
        );
        for run in &paragraph.formats {
            if run.format != *base {
                let start = paragraph.bytes.start;
                crate::formatting::append(
                    &mut runs,
                    start + run.bytes.start..start + run.bytes.end,
                    &run.format,
                );
            }
        }
    }
    Ok((result, runs))
}

fn same_look(a: &ResolvedBox, b: &ResolvedBox) -> bool {
    a.style.fill == b.style.fill
        && a.margins == b.margins
        && a.columns == b.columns
        && a.column_gap == b.column_gap
        && a.vertical == b.vertical
        && a.writing == b.writing
        && a.rtl_columns == b.rtl_columns
        && a.rotation == b.rotation
        && a.fit == b.fit
        && a.wrap == b.wrap
        && a.vertical_overflow == b.vertical_overflow
        && a.clip_horizontal == b.clip_horizontal
        && a.paragraphs == b.paragraphs
}

fn paint(entry: &mut Entry, fill: Option<&Fill>) {
    let mut style = entry.drawing_style.as_deref().cloned().unwrap_or_default();
    if style.fill.as_ref() != fill {
        style.fill = fill.cloned();
        entry.drawing_style = (style != crate::DrawingStyle::default()).then(|| Arc::new(style));
    }
}

impl Copy<'_> {
    pub(super) fn format(
        &mut self,
        model: &Model,
        entry: &mut Entry,
        page: SlideId,
        old: ObjectId,
        target: &Target,
    ) -> Result<()> {
        let Object::Drawing(Drawing {
            shape: Shape::TextBox(text),
            ..
        }) = entry.object.as_ref()
        else {
            return Ok(());
        };
        if matches!(target.look, Look::Bound) {
            return Ok(());
        }
        let text = text.clone();
        let themed = !model.slide_design().themes.is_empty();
        let mut design = match target.look {
            Look::Explicit => {
                let value = self.source.effective_box(old)?;
                let (design, runs) = explicit(&value, entry.box_design.as_deref(), themed)?;
                entry.formats = (!runs.is_empty()).then(|| runs.into());
                paint(entry, value.style.fill.as_ref());
                design
            }
            _ => {
                let own = entry.box_design.as_deref().cloned().unwrap_or_default();
                if themed { own } else { flattened(&own, &text)? }
            }
        };
        let original = entry.box_design.as_deref();
        let slot = original.and_then(|d| d.placeholder);
        let prompt = original.is_some_and(|d| d.edit_prompt);
        let inherits = original.is_some_and(|d| d.inherit_frame);
        design.placeholder = None;
        design.inherit_frame = false;
        design.frameless = original.is_some_and(|d| d.frameless);
        design.edit_prompt = false;
        if let Some(slot) = slot {
            let key = self.bound(page, slot)?;
            design.placeholder = target.placeholders.get(&key).copied();
            if let Some(binding) = design.placeholder {
                design.edit_prompt = prompt;
                if inherits
                    && matches!(target.look, Look::Local)
                    && let Some(frame) = model.placeholder_frame(target.page, binding)?
                {
                    move_to(entry, frame)?;
                    design.inherit_frame = true;
                    design.frameless = false;
                }
            } else {
                self.lose(page, Some(old), SlideLossKind::Placeholder(key));
                if prompt {
                    // The prompt belonged to the placeholder and is not slide content.
                    let Object::Drawing(drawing) = Arc::make_mut(&mut entry.object) else {
                        return Err(ModelError::InternalError);
                    };
                    drawing.shape = Shape::TextBox(String::new());
                    entry.formats = None;
                    design.paragraphs.clear();
                    design.soft_breaks.clear();
                    design.theme_runs.clear();
                }
            }
        }
        self.overflow(model, &mut design.properties, page, old);
        entry.box_design = (design != BoxDesign::default()).then(|| Arc::new(design));
        Ok(())
    }

    /// Writes values that the destination would otherwise replace with its own defaults.
    pub(super) fn keep_look(&mut self, model: &mut Model, old: ObjectId) -> Result<()> {
        let new = self.ids[&old];
        if !matches!(
            model.object(new)?,
            Object::Drawing(Drawing {
                shape: Shape::TextBox(_),
                ..
            })
        ) || model.effective_box(new)?.text() != self.source.effective_box(old)?.text()
        {
            return Ok(());
        }
        let expected = self.source.effective_box(old)?.without_marks();
        if same_look(&expected, &model.effective_box(new)?.without_marks()) {
            return Ok(());
        }
        let themed = !model.slide_design().themes.is_empty();
        let mut entry = model.entry(new)?.clone();
        let current = entry.box_design.as_deref().cloned().unwrap_or_default();
        let (mut design, runs) = explicit(&expected, Some(&current), themed)?;
        design.placeholder = current.placeholder;
        design.inherit_frame = current.inherit_frame;
        design.frameless = current.frameless;
        design.edit_prompt = current.edit_prompt;
        entry.formats = (!runs.is_empty()).then(|| runs.into());
        let page = self
            .source
            .slide_of(old)?
            .ok_or(ModelError::InvalidLocation)?;
        self.overflow(model, &mut design.properties, page, old);
        entry.box_design = Some(Arc::new(design));
        paint(&mut entry, expected.style.fill.as_ref());
        model.objects.insert(new, entry);
        Ok(())
    }
}

fn move_to(entry: &mut Entry, frame: SlideRect) -> Result<()> {
    let Object::Drawing(drawing) = Arc::make_mut(&mut entry.object) else {
        return Err(ModelError::InternalError);
    };
    drawing.left_emu = frame.left_emu;
    drawing.top_emu = frame.top_emu;
    drawing.width_emu = frame.width_emu;
    drawing.height_emu = frame.height_emu;
    Ok(())
}
