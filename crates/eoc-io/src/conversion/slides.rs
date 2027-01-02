//! Slide text without the themes, masters and layouts of PowerPoint. ODP has other masters, so each
//! box states what it got from them, and what ODF cannot say becomes the nearest thing it can.
use std::collections::BTreeSet;
use std::sync::Arc;

use eoc_model::{
    Alignment, BoxDesign, BoxFit, BoxOverflow, BoxParagraph, BoxProperties, BoxVertical,
    BoxWriting, CellAddress, CellDirection, CellText, Drawing, DrawingStyle, EMU_PER_TWIP, Fill,
    Format, FormatProperty, Marker, Model, ModelError, Object, ObjectId, PageDesign,
    PaperPlaceholder, Placeholder, PlaceholderKind, ResolvedParagraph, Shape, SlideAnimation,
    SlideDesign, SlideId, SlideLayout, SlideMaster, SlideObjectSettings, SlidePaint, SlidePaper,
    Snapshot, Table, TextFormat, Transaction,
};

use super::{ConversionDifference, ConversionEffect, ConversionSubject, presentation};
use crate::{Error, FileFormat, OdfVersion, Result, held, odf};

#[derive(Default)]
struct Losses {
    settings: BTreeSet<(Option<ObjectId>, &'static str)>,
    formats: BTreeSet<(ObjectId, FormatProperty)>,
}

/// What one box states after the change.
struct Flat {
    id: ObjectId,
    text: Option<String>,
    design: BoxDesign,
    formats: Vec<TextFormat>,
}

fn kind(kind: PlaceholderKind) -> Option<Placeholder> {
    use PlaceholderKind::*;
    let kind = match kind {
        CenterTitle => Title,
        Media | ClipArt => Object,
        // ODP takes these from the master page. Here they are text of the slide.
        Header | Footer | Date | SlideNumber => return None,
        kind => kind,
    };
    Some(Placeholder { kind, index: None })
}

fn hold_format(format: &Format, target: FileFormat, id: ObjectId, losses: &mut Losses) -> Format {
    let mut format = format.clone();
    for property in held::hold(&mut format, target) {
        losses.formats.insert((id, property));
    }
    format
}

fn hold_paragraph(
    source: &ResolvedParagraph,
    last: &ResolvedParagraph,
    format: Format,
    lose: &mut dyn FnMut(&'static str),
) -> BoxParagraph {
    let mut flow = source.flow.clone();
    if std::mem::take(&mut flow.suppress_numbering) {
        flow.numbering = None;
    }
    let size = format
        .font_size_hundredths_pt
        .map_or(eoc_model::SLIDE_TEXT_SIZE, std::num::NonZeroU32::get);
    for (lines, space) in [
        (&mut flow.before_lines, &mut flow.before),
        (&mut flow.after_lines, &mut flow.after),
    ] {
        // Hundredths of a line, which is a fifth higher than the text.
        if let Some(count) = lines.take()
            && count > 0
        {
            let twips = u64::from(size) * 6 * u64::from(count.unsigned_abs()) / (5 * 5 * 100);
            *space = Some(u32::try_from(twips).unwrap_or(u32::MAX));
            lose("line-spacing-unit");
        }
    }
    // The space behind a paragraph stands at the last of its lines.
    flow.after = last.flow.after;
    let mut alignment = source.alignment;
    if flow.bidi.take() == Some(true) {
        alignment = match alignment {
            Alignment::Start => Alignment::End,
            Alignment::End => Alignment::Start,
            other => other,
        };
        lose("right-to-left");
    }
    if alignment == Alignment::Distribute {
        alignment = Alignment::Justify;
        lose("distributed-text");
    }
    for (rule, name) in [
        (&mut flow.kinsoku, "east-asian-breaks"),
        (&mut flow.overflow_punct, "hanging-punctuation"),
        (&mut flow.word_wrap, "word-wrap"),
    ] {
        if rule.take() == Some(false) {
            lose(name);
        }
    }
    if let Some(list) = &mut flow.numbering {
        let level = usize::from(list.level);
        let (mut levels, lost) = odf::hold_levels(&list.levels);
        for level in &mut levels {
            level.indent = level.indent.or(Some(0));
            level.first_line = level.first_line.or(Some(0));
        }
        if levels[..] != list.levels[..] {
            list.levels = levels.into();
        }
        if list.levels[level].marker == Marker::Bullet {
            list.restart = None;
        }
        lost[level].iter().for_each(|name| lose(name));
        let named = list
            .instance
            .starts_with(|c: char| c == '_' || c.is_alphabetic())
            && list
                .instance
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_'));
        if !named {
            let plain: String = list
                .instance
                .chars()
                .map(|c| if c.is_alphanumeric() { c } else { '_' })
                .collect();
            list.instance = format!("L{plain}");
        }
    }
    BoxParagraph {
        format,
        alignment: (alignment != Alignment::Start).then_some(alignment),
        flow,
        ..BoxParagraph::default()
    }
}

fn hold_box(source: &eoc_model::ResolvedBox, lose: &mut dyn FnMut(&'static str)) -> BoxProperties {
    let mut next = BoxProperties::default();
    for (own, inset) in next.margins.iter_mut().zip(source.margins) {
        *own = Some(inset).filter(|&inset| inset != 0);
    }
    if source.columns > 1 {
        next.columns = Some(source.columns);
        next.column_gap = Some(source.column_gap).filter(|&gap| gap != 0);
    }
    next.vertical = match source.vertical {
        BoxVertical::Top => None,
        BoxVertical::Distributed => {
            lose("vertical-alignment");
            Some(BoxVertical::Justified)
        }
        other => Some(other),
    };
    let writing = match source.writing {
        BoxWriting::WordArtVertical | BoxWriting::WordArtVerticalRtl => {
            lose("text-direction");
            BoxWriting::EastAsianVertical
        }
        other => other,
    };
    let rtl = source.rtl_columns && writing == BoxWriting::Horizontal;
    if rtl != source.rtl_columns {
        lose("right-to-left");
    }
    if rtl || writing != BoxWriting::Horizontal {
        next.writing = Some(writing);
        next.rtl_columns = Some(rtl);
    }
    if source.rotation != 0 {
        lose("text-rotation");
    }
    next.fit = match source.fit {
        BoxFit::None => None,
        BoxFit::ResizeShape => Some(BoxFit::ResizeShape),
        BoxFit::Shrink { minimum: 1_000 } => Some(source.fit),
        BoxFit::Shrink { .. } | BoxFit::Scaled { .. } => {
            lose("text-scale");
            Some(BoxFit::Shrink { minimum: 1_000 })
        }
    };
    next.wrap = (!source.wrap).then_some(false);
    match (source.vertical_overflow, source.clip_horizontal) {
        (BoxOverflow::Visible, false) => {}
        (BoxOverflow::Clip, true) => {
            next.vertical_overflow = Some(BoxOverflow::Clip);
            next.clip_horizontal = Some(true);
        }
        _ => lose("text-overflow"),
    }
    next
}

fn flat(model: &Model, id: ObjectId, target: FileFormat, losses: &mut Losses) -> Result<Flat> {
    if model.box_design(id)?.is_none()
        && let Ok(design) = presentation::carried(model, id, true)
    {
        return Ok(Flat {
            id,
            text: None,
            design: design.unwrap_or_default(),
            formats: model.text_formats(id)?.to_vec(),
        });
    }
    let own = model.box_design(id)?.cloned().unwrap_or_default();
    let role = own.placeholder;
    let placeholder = role.and_then(|role| kind(role.kind));
    let content = if role.is_some() && placeholder.is_none() {
        losses.settings.insert((Some(id), "slide-field"));
        model.presented_box(id)?
    } else {
        model.effective_box(id)?
    };
    let text = model.effective_box(id)?.text() != content.text();
    let design = BoxDesign {
        placeholder,
        edit_prompt: own.edit_prompt,
        frameless: own.frameless,
        properties: hold_box(&content, &mut |name| {
            losses.settings.insert((Some(id), name));
        }),
        soft_breaks: if text {
            BTreeSet::new()
        } else {
            own.soft_breaks.clone()
        },
        ..BoxDesign::default()
    };
    let mut flat = Flat {
        id,
        text: text.then(|| content.text().to_owned()),
        design,
        formats: Vec::new(),
    };
    let mut index = 0;
    while index < content.paragraphs.len() {
        let mut end = index + 1;
        while flat.design.soft_breaks.contains(&(end as u32)) && end < content.paragraphs.len() {
            end += 1;
        }
        let first = &content.paragraphs[index];
        let format = hold_format(&first.format, target, id, losses);
        for part in &content.paragraphs[index..end] {
            for run in &part.formats {
                let own = hold_format(&run.format, target, id, losses);
                let own = own.beyond(&format);
                if own != Format::default() && !run.bytes.is_empty() {
                    let start = part.bytes.start;
                    flat.formats.push(TextFormat {
                        bytes: start + run.bytes.start..start + run.bytes.end,
                        format: own,
                    });
                }
            }
        }
        let paragraph = hold_paragraph(first, &content.paragraphs[end - 1], format, &mut |name| {
            losses.settings.insert((Some(id), name));
        });
        if paragraph != BoxParagraph::default() {
            flat.design.paragraphs.insert(index as u32, paragraph);
        }
        index = end;
    }
    Ok(flat)
}

/// What all parts of a cell have in common, and its first paragraph. `runs` gets the rest.
fn cell_text(
    source: &eoc_model::ResolvedBox,
    target: FileFormat,
    id: ObjectId,
    runs: &mut Vec<TextFormat>,
    losses: &mut Losses,
) -> (Format, BoxParagraph) {
    for paragraph in &source.paragraphs {
        let whole = TextFormat {
            bytes: 0..paragraph.bytes.len(),
            format: paragraph.format.clone(),
        };
        let parts = match &paragraph.formats[..] {
            [] => std::slice::from_ref(&whole),
            parts => parts,
        };
        let start = paragraph.bytes.start;
        runs.extend(parts.iter().map(|run| TextFormat {
            bytes: start + run.bytes.start..start + run.bytes.end,
            format: hold_format(&run.format, target, id, losses),
        }));
    }
    let filled: Vec<_> = runs.iter().filter(|run| !run.bytes.is_empty()).collect();
    let mut shared = filled
        .first()
        .copied()
        .or(runs.first())
        .map(|run| run.format.clone())
        .unwrap_or_default();
    for run in filled {
        let other = shared.beyond(&run.format);
        shared = shared.beyond(&other);
    }
    runs.retain_mut(|run| {
        run.format = run.format.beyond(&shared);
        !run.bytes.is_empty() && run.format != Format::default()
    });
    runs.dedup_by(|next, last| {
        let joined = last.bytes.end == next.bytes.start && last.format == next.format;
        if joined {
            last.bytes.end = next.bytes.end;
        }
        joined
    });
    let format = shared;
    let mut lose = |name| {
        losses.settings.insert((Some(id), name));
    };
    let mut paragraphs = source
        .paragraphs
        .iter()
        .map(|p| hold_paragraph(p, p, format.clone(), &mut lose))
        .collect::<Vec<_>>()
        .into_iter();
    let first = paragraphs.next().unwrap_or_default();
    let flow = &first.flow;
    let moved = [flow.start, flow.end, flow.first_line];
    if moved.into_iter().flatten().any(|n| n != 0)
        || [flow.before, flow.after]
            .into_iter()
            .flatten()
            .any(|n| n != 0)
        || flow.numbering.is_some()
        || !flow.tabs.is_empty()
        || paragraphs.any(|p| p.alignment != first.alignment || p.flow != first.flow)
    {
        lose("cell-paragraphs");
    }
    (format, first)
}

/// PowerPoint states the sizes of a table as a sheet does, ODF as text documents do. The cells state
/// what they have from the style of the table and from the theme.
fn hold_table(
    model: &Model,
    id: ObjectId,
    target: FileFormat,
    losses: &mut Losses,
) -> Result<Option<Table>> {
    let Object::Table(table) = model.object(id)? else {
        return Ok(None);
    };
    let Some(grid) = table.grid() else {
        return Ok(None);
    };
    let twips = |size: Option<u64>| {
        let size = size.unwrap_or_default() as i64;
        ((size + EMU_PER_TWIP / 2) / EMU_PER_TWIP).max(1) as u32
    };
    let mut layout = table.document_layout().cloned().unwrap_or_default();
    layout.fixed = true;
    layout.right_to_left = grid.rtl;
    layout.widths = (0..table.columns())
        .map(|column| twips(grid.columns.size(column)))
        .collect();
    for row in 0..table.rows() {
        if let Some(size) = grid.rows.size(row) {
            let own = layout.rows.entry(row).or_default();
            own.height = Some(twips(Some(size)));
            // PowerPoint reads no least height. Its rows grow in any case.
            own.exact = true;
        }
    }
    let mut next = Table::new(table.rows(), table.columns()).map_err(|_| Error::Unrepresentable)?;
    for ((row, column), cell) in table.cells() {
        next.set(row, column, cell.clone())
            .map_err(|_| Error::Unrepresentable)?;
        let at = CellAddress {
            table: id,
            row,
            column,
        };
        let size = [grid.columns.size(column), grid.rows.size(row)].map(Option::unwrap_or_default);
        let text = model.slide_cell(at, cell.text.clone(), size)?;
        let mut runs = Vec::new();
        let (format, paragraph) = cell_text(&text, target, id, &mut runs, losses);
        let margins = layout.slide_cell_margins(row, column);
        let own = layout.cells.entry((row, column)).or_default();
        own.format = format;
        own.horizontal = paragraph.alignment;
        own.line = paragraph.flow.line;
        own.margins = margins.map(Some);
        own.runs = (!runs.is_empty()).then(|| {
            Arc::new(CellText {
                text: cell.text.clone(),
                design: BoxDesign::default(),
                formats: runs,
            })
        });
    }
    for cell in layout.cells.values_mut() {
        cell.flow = None;
        cell.borders = cell
            .borders
            .map(|line| line.filter(|line| line.width_eighth_pt > 0));
        if cell.fill.is_some() && cell.transparency > 0 {
            cell.fill = cell.fill.filter(|_| cell.transparency < 255);
            if cell.fill.is_some() {
                losses.settings.insert((Some(id), "cell-transparency"));
            }
        }
        cell.transparency = 0;
        if cell.direction == CellDirection::BottomToTop
            && matches!(target, FileFormat::Odp(OdfVersion::V1_2 | OdfVersion::V1_3))
        {
            cell.direction = CellDirection::TopToBottom;
            losses.settings.insert((Some(id), "vertical-text"));
        }
    }
    next.set_document_layout(layout)
        .map_err(|_| Error::Unrepresentable)?;
    Ok(Some(next))
}

/// Connectors with an end at a site that ODF does not number. It then finds one by itself.
fn connectors(model: &Model, losses: &mut Losses) -> Result<Vec<(ObjectId, SlideObjectSettings)>> {
    let mut found = Vec::new();
    for &id in model.order() {
        let Object::Drawing(Drawing {
            shape: Shape::Connector { start, end },
            ..
        }) = model.object(id)?
        else {
            continue;
        };
        let mut settings = model.slide_object_settings(id)?.clone();
        for (site, target) in settings.connection.iter_mut().zip([start, end]) {
            let Object::Drawing(target) = model.object(*target)? else {
                *site = None;
                continue;
            };
            if site.is_some_and(|site| !odf::slides::numbered(site, target)) {
                *site = None;
                losses.settings.insert((Some(id), "connection-site"));
            }
        }
        if settings != *model.slide_object_settings(id)? {
            found.push((id, settings));
        }
    }
    Ok(found)
}

/// Connectors with a turn in the file. They follow their ends and ODP has no turn for them.
fn turned(model: &Model) -> Result<Vec<(ObjectId, DrawingStyle)>> {
    let mut found = Vec::new();
    for &id in model.order() {
        if let Object::Drawing(drawing) = model.object(id)?
            && matches!(drawing.shape, Shape::Connector { .. })
            && let Some(style) = model.drawing_style(id)?
            && (style.angle != 0 || style.flip_x || style.flip_y)
        {
            found.push((
                id,
                DrawingStyle {
                    angle: 0,
                    flip_x: false,
                    flip_y: false,
                    ..style.clone()
                },
            ));
        }
    }
    Ok(found)
}

/// A background that ODP can hold.
fn plain(paint: SlidePaint, losses: &mut Losses) -> SlidePaint {
    match paint {
        SlidePaint::None | SlidePaint::Fill(Fill::Solid([_, _, _, 255])) => paint,
        _ => {
            losses.settings.insert((None, "background"));
            SlidePaint::Fill(Fill::Solid([255; 4]))
        }
    }
}

type Masters = (SlideDesign, Vec<(SlideId, PageDesign)>);

/// Gives the slides masters that hold nothing but the background that the slides inherit.
fn masters(model: &Model, losses: &mut Losses) -> Result<Masters> {
    let original = model.slide_design();
    let mut design = SlideDesign::default();
    let mut known: Vec<(Option<String>, SlidePaint, String)> = Vec::new();
    let mut pages = Vec::new();
    for &id in model.slides() {
        let page = model.page_design(id)?;
        let mut saved = PageDesign::default();
        if let Some(background) = presentation::inherited_background(model, id)? {
            let background = plain(background, losses);
            let old = known
                .iter()
                .find(|(layout, paint, _)| *layout == page.layout && *paint == background);
            let name = match old {
                Some((_, _, name)) => name.clone(),
                None => {
                    let mut next = known.len() + 1;
                    let name = loop {
                        let name = format!("EOCMaster{next}");
                        if !original.masters.contains_key(&name)
                            && !original.layouts.contains_key(&name)
                            && !design.masters.contains_key(&name)
                        {
                            break name;
                        }
                        next += 1;
                    };
                    let mut master = SlideMaster::default();
                    master.layer.background = Some(background.clone());
                    design.masters.insert(name.clone(), master);
                    design.layouts.insert(
                        name.clone(),
                        SlideLayout {
                            master: name.clone(),
                            ..SlideLayout::default()
                        },
                    );
                    known.push((page.layout.clone(), background, name.clone()));
                    name
                }
            };
            saved.layout = Some(name);
        }
        if let Some(own) = &page.layer.background {
            saved.layer.background = Some(plain(presentation::paint(model, id, own)?, losses));
        }
        pages.push((id, saved));
    }
    Ok((design, pages))
}

/// What a presentation says apart from the look of its text and that ODP cannot repeat.
#[derive(Default)]
struct Show {
    tables: Vec<(ObjectId, Table)>,
    connectors: Vec<(ObjectId, SlideObjectSettings)>,
    turned: Vec<(ObjectId, DrawingStyle)>,
    animations: Vec<(SlideId, Vec<SlideAnimation>)>,
    sections: bool,
    /// The notes master, the handout master and the notes pages.
    papers: Option<[SlidePaper; 2]>,
    notes: Vec<(SlideId, SlidePaper)>,
}

/// ODP has the places of the slide and the text on a notes page, and nothing else of it.
fn hold_paper(paper: &SlidePaper, lose: &mut dyn FnMut(&'static str)) -> SlidePaper {
    let mut next = paper.clone();
    if next.background.take().is_some() {
        lose("notes-background");
    }
    next.thumbnails.clear();
    next.fields.retain(|kind, field| {
        let plain = PaperPlaceholder {
            frame: field.frame,
            ..PaperPlaceholder::default()
        };
        let held = matches!(kind, PlaceholderKind::SlideImage | PlaceholderKind::Body);
        if !held || *field != plain {
            lose("notes-fields");
        }
        *field = plain;
        held
    });
    next
}

fn papers(model: &Model, show: &mut Show, losses: &mut Losses) -> Result<()> {
    let mut lose = |name| {
        losses.settings.insert((None, name));
    };
    let notes = hold_paper(model.notes_master(), &mut lose);
    for &slide in model.slides() {
        let own = model.notes_layout(slide)?;
        let next = hold_paper(own, &mut lose);
        if next != *own && own != model.notes_master() {
            show.notes.push((slide, next));
        }
    }
    let handout = SlidePaper::default();
    if *model.handout_master() != handout {
        lose("handout");
    }
    if notes != *model.notes_master() || handout != *model.handout_master() {
        show.papers = Some([notes, handout]);
    }
    Ok(())
}

fn show(model: &Model, target: FileFormat, losses: &mut Losses) -> Result<Show> {
    let mut show = Show::default();
    for &id in model.order() {
        if model.slide_frame(id)?.is_some() {
            let table = hold_table(model, id, target, losses)?;
            show.tables.extend(table.map(|table| (id, table)));
        }
    }
    papers(model, &mut show, losses)?;
    show.connectors = connectors(model, losses)?;
    show.turned = turned(model)?;
    for &slide in model.slides() {
        let old = model.slide_animations(slide)?;
        let mut next = old.to_vec();
        // PowerPoint refuses an ODP file with an acceleration.
        for item in next.iter_mut().filter(|item| item.accelerate != 0.) {
            item.accelerate = 0.;
            let loss = (Some(item.target), "animation-acceleration");
            losses.settings.insert(loss);
        }
        if next != old {
            show.animations.push((slide, next));
        }
    }
    show.sections = !model.slide_sections().is_empty();
    if show.sections {
        losses.settings.insert((None, "slide-sections"));
    }
    Ok(show)
}

impl Show {
    fn apply(self, tx: &mut Transaction<'_>) -> std::result::Result<(), ModelError> {
        for (id, table) in self.tables {
            tx.replace(id, Object::Table(table))?;
        }
        for (id, settings) in self.connectors {
            tx.set_slide_object_settings(id, settings)?;
        }
        for (id, style) in self.turned {
            tx.set_drawing_style(id, style)?;
        }
        if let Some([notes, handout]) = self.papers {
            tx.record_paper_masters(notes, handout)?;
        }
        for (slide, layout) in self.notes {
            tx.record_notes_layout(slide, layout)?;
        }
        for (slide, animations) in self.animations {
            tx.set_slide_animations(slide, animations)?;
        }
        if self.sections {
            tx.set_slide_sections(Vec::new())?;
        }
        Ok(())
    }
}

impl Flat {
    fn apply(self, tx: &mut Transaction<'_>) -> std::result::Result<(), ModelError> {
        let id = self.id;
        if let Some(text) = self.text
            && let Object::Drawing(mut drawing) = tx.model().object(id)?.clone()
        {
            tx.set_box_design(id, BoxDesign::default())?;
            drawing.shape = Shape::TextBox(text);
            tx.replace(id, Object::Drawing(drawing))?;
        }
        let len = eoc_model::EditTarget::Object(id).text(tx.model())?.len();
        if len > 0 && !tx.model().text_formats(id)?.is_empty() {
            tx.set_text_format(id, 0..len, Format::default())?;
        }
        tx.set_box_design(id, self.design)?;
        if self.formats.is_empty() {
            return Ok(());
        }
        tx.record_text_formats(id, &self.formats)
    }
}

pub(super) fn settle(
    source: &Snapshot,
    materialized: Option<Snapshot>,
    target: FileFormat,
    differences: &mut Vec<ConversionDifference>,
) -> Result<Option<Snapshot>> {
    let base = materialized.as_ref().unwrap_or(source);
    let model = base.model();
    let flatten = !model.slide_design().themes.is_empty() && presentation::styled(model)?;
    let mut losses = Losses::default();
    let mut boxes = Vec::new();
    if flatten {
        for &id in model.order() {
            if presentation::is_text(model, id)? {
                boxes.push(flat(model, id, target, &mut losses)?);
            }
        }
    }
    let show = show(model, target, &mut losses)?;
    let design = if flatten {
        differences.push(ConversionDifference {
            subject: ConversionSubject::Theme,
            effect: ConversionEffect::Flatten,
        });
        Some(masters(model, &mut losses)?)
    } else {
        None
    };
    let output = base.preview_edit(|tx| {
        show.apply(tx)?;
        for flat in boxes {
            flat.apply(tx)?;
        }
        let Some((design, pages)) = design else {
            return Ok(());
        };
        // Each slide goes to its new master while the old ones are still there.
        let mut bridge = tx.model().slide_design().clone();
        bridge.defaults = eoc_model::SlideLayer::default();
        bridge.layouts.extend(design.layouts.clone());
        bridge.masters.extend(design.masters.clone());
        tx.set_slide_design(bridge)?;
        for (id, page) in pages {
            tx.set_page_design(id, page)?;
        }
        tx.set_slide_design(design)
    })?;
    if output.content_id() == base.content_id() {
        return Ok(materialized);
    }
    let settings = losses.settings.into_iter();
    differences.extend(settings.map(|(object, setting)| ConversionDifference {
        subject: ConversionSubject::Layout { object, setting },
        effect: ConversionEffect::Flatten,
    }));
    let formats = losses.formats.into_iter();
    differences.extend(formats.map(|(id, property)| ConversionDifference {
        subject: ConversionSubject::TextProperty {
            object: Some(id),
            property,
        },
        effect: ConversionEffect::Discard,
    }));
    Ok(Some(output))
}

#[cfg(test)]
mod tests;
