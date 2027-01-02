//! Gives text boxes on slides the look that they take from themes, layouts and masters, which ODP
//! does not get.
use std::collections::BTreeMap;

use eoc_model::{
    Alignment, BoxDesign, BoxFit, BoxFont, BoxOverflow, BoxParagraph, BoxProperties, BoxVertical,
    BoxWriting, ListMark, Marker, Model, Numbering, Object, ObjectId, PlaceholderKind,
    SLIDE_TEXT_SIZE, Shape, Snapshot,
};

use super::presentation::{inherited_frame, styled};
use super::{ConversionDifference, ConversionEffect, ConversionSubject};
use crate::{OdfVersion, Result, odf};

/// Whether a change of the theme or the layout changes the box.
fn follows(design: &BoxDesign) -> bool {
    let themed = |font: &Option<BoxFont>| matches!(font, Some(BoxFont::Theme(_)));
    let linked = |p: &BoxParagraph| {
        p.theme_font.is_some()
            || p.theme_color.is_some()
            || themed(&p.east_asian)
            || themed(&p.complex)
    };
    design.placeholder.is_some()
        || linked(&design.properties.paragraph)
        || design.properties.levels.values().any(linked)
        || design.paragraphs.values().any(linked)
        || design.theme_runs.iter().any(|run| {
            run.font.is_some()
                || run.color.is_some()
                || themed(&run.east_asian)
                || themed(&run.complex)
        })
}

/// The roles that OpenDocument names.
fn role(kind: PlaceholderKind) -> PlaceholderKind {
    match kind {
        PlaceholderKind::CenterTitle => PlaceholderKind::Title,
        PlaceholderKind::Media | PlaceholderKind::ClipArt => PlaceholderKind::Object,
        other => other,
    }
}

/// The same for what the box states for all of its text.
fn hold_box(properties: &mut BoxProperties) -> Vec<&'static str> {
    use BoxWriting::{EastAsianVertical, WordArtVertical, WordArtVerticalRtl};
    let mut lost = Vec::new();
    if properties.rotation.take().is_some() {
        lost.push("text-rotation");
    }
    if matches!(
        properties.writing,
        Some(WordArtVertical | WordArtVerticalRtl)
    ) {
        properties.writing = Some(EastAsianVertical);
        lost.push("stacked-text");
    }
    let (writing, backward) = (properties.writing, properties.rtl_columns == Some(true));
    if writing.is_some() || backward {
        // One attribute of ODF holds the direction and the order of the columns.
        if writing.is_some() && backward {
            lost.push("column-order");
        }
        properties.writing = Some(writing.unwrap_or_default());
        if writing.is_some() {
            properties.vertical.get_or_insert_default();
        }
        properties.rtl_columns = Some(writing.is_none());
    }
    if properties.vertical == Some(BoxVertical::Distributed) {
        properties.vertical = Some(BoxVertical::Justified);
        lost.push("distributed-text");
    }
    let clipped = (properties.vertical_overflow, properties.clip_horizontal);
    if !matches!(
        clipped,
        (None, None) | (Some(BoxOverflow::Clip), Some(true))
    ) {
        properties.vertical_overflow = None;
        properties.clip_horizontal = None;
        lost.push("text-overflow");
    }
    // ODF says that text shrinks, and the program that shows it finds the scale.
    let shrunk = BoxFit::Shrink { minimum: 1_000 };
    if let Some(fit @ (BoxFit::Scaled { .. } | BoxFit::Shrink { .. })) = &mut properties.fit
        && *fit != shrunk
    {
        *fit = shrunk;
        lost.push("text-scale");
    }
    lost
}

/// A run of numbers, each one more than the last.
#[derive(Clone, Copy)]
struct Run {
    first: u32,
    last: u32,
    place: usize,
}

/// The current run of each list of a box.
#[derive(Default)]
struct Runs {
    current: BTreeMap<String, Run>,
    begun: usize,
}

impl Runs {
    /// Gives the paragraph to the run that it goes on with, or begins another at its number. Each run
    /// becomes a list of its own.
    fn join(&mut self, list: &mut Numbering, number: u32) {
        if list.levels[usize::from(list.level)].marker == Marker::Bullet {
            return;
        }
        let run = match self.current.get(&list.instance) {
            Some(run) if run.last.checked_add(1) == Some(number) => Run {
                last: number,
                ..*run
            },
            _ => {
                self.begun += 1;
                Run {
                    first: number,
                    last: number,
                    place: self.begun,
                }
            }
        };
        self.current.insert(list.instance.clone(), run);
        list.restart = Some(run.first);
        list.instance.push_str(&format!("-{}", run.place));
    }
}

/// A name of its own for each list of each box that is also an XML name.
fn identifier(place: usize, list: &str) -> String {
    let mut name = format!("list-{place}-");
    for c in list.chars() {
        if c.is_ascii_alphanumeric() {
            name.push(c);
        } else {
            name.push_str(&format!("_{:x}_", u32::from(c)));
        }
    }
    name
}

/// Leaves what ODP holds and returns the names of the other settings. `size` is that of the text in
/// hundredths of a point.
fn hold(paragraph: &mut BoxParagraph, size: u32, version: OdfVersion) -> Vec<&'static str> {
    let flow = &mut paragraph.flow;
    let mut lost = Vec::new();
    flow.suppress_numbering = false;
    for (lines, distance) in [
        (&mut flow.before_lines, &mut flow.before),
        (&mut flow.after_lines, &mut flow.after),
    ] {
        let Some(percent) = lines.take() else {
            continue;
        };
        // A line of a usual font is 1.2 times as high as its type size.
        let twips = u64::from(percent.max(0).unsigned_abs()) * u64::from(size) * 6 / 2_500;
        *distance = u32::try_from(twips).ok();
        if percent > 0 {
            lost.push("line-spacing-unit");
        }
    }
    if let Some(number) = &mut flow.numbering {
        let (mut levels, names) = odf::hold_levels(&number.levels);
        for level in &mut levels {
            // Without a place of its own a level begins at the edge, and ODF says so.
            level.indent.get_or_insert(0);
            level.first_line.get_or_insert(0);
        }
        let level = usize::from(number.level);
        if let Some(first) = number.restart.take()
            && levels[level].marker != Marker::Bullet
        {
            // PowerPoint reads the first number only from the style of the list.
            levels[level].start = first;
        }
        lost.extend(&names[level]);
        number.levels = levels.into();
    }
    lost.extend(odf::hold_flow(flow, version));
    if flow.bidi == Some(true) {
        paragraph.alignment.get_or_insert(Alignment::Start);
    }
    if paragraph.alignment == Some(Alignment::Distribute) {
        paragraph.alignment = Some(Alignment::Justify);
        lost.push("distributed-text");
    }
    lost
}

/// What a box without settings of its own inherits, if one frame holds all of it.
fn frame(model: &Model, id: ObjectId, version: OdfVersion) -> Result<Option<BoxDesign>> {
    let shown = model.effective_box(id)?.paragraphs;
    let listed = shown
        .iter()
        .any(|p| p.level != 0 || p.flow.numbering.is_some());
    let faces = shown.iter().any(|p| {
        let mut runs = p.formats.iter();
        runs.any(|run| run.format.font_family != p.format.font_family)
    });
    if model.box_design(id)?.is_some() || listed || faces {
        return Ok(None);
    }
    let design = inherited_frame(model, id)?.unwrap_or_default();
    let mut held = design.properties.paragraph.clone();
    let lost = hold(&mut held, SLIDE_TEXT_SIZE, version);
    Ok((lost.is_empty() && held == design.properties.paragraph).then_some(design))
}

pub(super) fn settle(
    source: &Snapshot,
    materialized: Option<Snapshot>,
    version: OdfVersion,
    differences: &mut Vec<ConversionDifference>,
) -> Result<Option<Snapshot>> {
    let base = materialized.as_ref().unwrap_or(source);
    let model = base.model();
    if model.slide_design().themes.is_empty() || !styled(model)? {
        return Ok(materialized);
    }
    let mut boxes = Vec::new();
    let mut frames = Vec::new();
    let mut themed = false;
    for &id in model.order() {
        let Object::Drawing(drawing) = model.object(id)? else {
            continue;
        };
        let Shape::TextBox(text) = &drawing.shape else {
            continue;
        };
        themed |= model.box_design(id)?.is_some_and(follows);
        if let Some(mut design) = frame(model, id, version)? {
            design.properties.margins = model.effective_box(id)?.margins.map(Some);
            frames.push((id, design));
            continue;
        }
        let mut content = model.standalone_box(id)?;
        if let Some(placeholder) = &mut content.design.placeholder {
            placeholder.kind = role(placeholder.kind);
        }
        let mut lost = hold_box(&mut content.design.properties);
        let mut runs = Runs::default();
        let shown = model.effective_box(id)?.paragraphs;
        for (&key, paragraph) in &mut content.design.paragraphs {
            let mark = shown.get(key as usize).map_or(ListMark::Next, |p| p.mark);
            if let Some(list) = &mut paragraph.flow.numbering {
                list.instance = identifier(boxes.len(), &list.instance);
                match mark {
                    ListMark::Next => {}
                    // ODF would show a mark without text.
                    ListMark::Nothing => paragraph.flow.numbering = None,
                    ListMark::Number(number) => runs.join(list, number),
                }
            }
            let runs = shown.get(key as usize).map_or(&[][..], |p| &p.formats);
            let size = runs
                .iter()
                .map(|run| &run.format)
                .chain([&paragraph.format])
                .find_map(|format| format.font_size_hundredths_pt);
            lost.extend(hold(
                paragraph,
                size.map_or(SLIDE_TEXT_SIZE, |n| n.get()),
                version,
            ));
        }
        lost.sort_unstable();
        lost.dedup();
        differences.extend(lost.into_iter().map(|setting| ConversionDifference {
            subject: ConversionSubject::Layout {
                object: Some(id),
                setting,
            },
            effect: ConversionEffect::Discard,
        }));
        let mut style = model.drawing_style(id)?.cloned().unwrap_or_default();
        style.fill.clone_from(&content.fill);
        boxes.push((id, text.len(), content, style));
    }
    if themed {
        differences.push(ConversionDifference {
            subject: ConversionSubject::Theme,
            effect: ConversionEffect::Flatten,
        });
    }
    if boxes.is_empty() && frames.is_empty() {
        return Ok(materialized);
    }
    let output = base.preview_edit(|tx| {
        for (id, design) in frames {
            tx.set_box_design(id, design)?;
        }
        for (id, len, content, style) in boxes {
            if len > 0 {
                tx.set_text_format(id, 0..len, Default::default())?;
            }
            tx.set_box_design(id, content.design)?;
            tx.record_text_formats(id, &content.formats)?;
            if tx.model().drawing_style(id)?.cloned().unwrap_or_default() != style {
                tx.set_drawing_style(id, style)?;
            }
        }
        Ok(())
    })?;
    Ok(Some(output))
}
