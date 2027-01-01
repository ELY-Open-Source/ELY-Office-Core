use std::collections::btree_map::Entry;

use super::*;
use eoc_model::{
    DrawingStyle, Fill, MediaKind, Numbering, Object, ResolvedBox, Shape, SlideGeometry,
    SlideObjectLayer, TextFormat, VectorPath,
};
use eoc_render::{Rotation, SlideTextLine, layout_slide_text};
use eoc_text::{FontId, FontIssueKind};

pub(crate) struct Scene {
    pub background: Option<Fill>,
    pub fields: Vec<Field>,
    pub roots: Vec<Root>,
    pub items: Vec<Item>,
}

pub(crate) struct Field {
    pub bounds: SlideRect,
    pub content: ResolvedBox,
    pub lines: Vec<Row>,
}

pub(crate) enum Root {
    Drawing(ObjectId),
    Structured(usize),
}

pub(crate) struct Item {
    pub id: ObjectId,
    pub bounds: SlideRect,
    pub style: DrawingStyle,
    pub ink: Ink,
    pub link: Option<SlideId>,
}

pub(crate) enum Ink {
    Group,
    Rectangle,
    Ellipse,
    Path(VectorPath),
    Connector([[f64; 2]; 2]),
    Picture,
    Structured(Box<structured::Structured>),
    Text { lines: Vec<Row> },
}

pub(crate) struct Row {
    pub data: Line,
    pub rotation: i32,
    pub formats: Arc<[TextFormat]>,
    pub paragraph: usize,
    pub label: bool,
    pub numbering: Option<Arc<Numbering>>,
}

pub(crate) fn format_at(formats: &[TextFormat], at: usize) -> Option<&eoc_model::Format> {
    let i = formats.partition_point(|r| r.bytes.end <= at);
    formats
        .get(i)
        .filter(|r| r.bytes.contains(&at))
        .map(|r| &r.format)
}

fn fits_group(parent: &SlideGeometry, child: &SlideGeometry) -> Result<bool> {
    for point in child.corners_emu {
        if parent
            .local_fraction(point)?
            .into_iter()
            .any(|v| !(-1e-12..=1. + 1e-12).contains(&v))
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn fits_text(row: &Line, bounds: SlideRect, rotation: i32) -> bool {
    let turn = Rotation::new(rotation);
    let w = bounds.width_emu as f64;
    let h = bounds.height_emu as f64;
    let top = (row.baseline - row.line.ascent) as f64;
    let middle = top + row.line.thickness as f64 / 2.;
    for cluster in &row.line.clusters {
        if cluster.glyphs.is_empty() {
            continue;
        }
        let at = row.x as f64 + cluster.start as f64 + cluster.advance as f64 / 2.;
        let (x, y) = turn.apply(at, middle, w / 2., h / 2.);
        if !(0.0..=w).contains(&x) || !(0.0..=h).contains(&y) {
            return false;
        }
    }
    true
}

fn issues_for(
    fonts: &Fonts,
    paragraph_start: usize,
    row: &Row,
    issues: &mut Vec<FontIssue>,
    checked: &mut BTreeMap<(String, FontId), Option<FontIssueKind>>,
) -> Result<()> {
    for cluster in &row.data.line.clusters {
        let Some(name) =
            format_at(&row.formats, cluster.bytes.start).and_then(|f| f.font_family.as_ref())
        else {
            continue;
        };
        let key = (name.clone(), cluster.font);
        let kind = match checked.entry(key) {
            Entry::Occupied(entry) => *entry.get(),
            Entry::Vacant(entry) => {
                let candidates =
                    fonts.candidates(std::slice::from_ref(name), fonts.info(cluster.font)?.style);
                let found = if candidates.contains(&(cluster.font, Some(0))) {
                    None
                } else if candidates.first().is_some_and(|c| c.1 == Some(0)) {
                    Some(FontIssueKind::MissingGlyph)
                } else {
                    Some(FontIssueKind::MissingFont)
                };
                *entry.insert(found)
            }
        };
        if let Some(kind) = kind {
            let bytes = paragraph_start + cluster.bytes.start..paragraph_start + cluster.bytes.end;
            if let Some(last) = issues.last_mut()
                && last.bytes.end == bytes.start
                && last.used == cluster.font
                && last.kind == kind
                && last.requested.as_ref() == Some(name)
            {
                last.bytes.end = bytes.end;
            } else {
                issues.push(FontIssue {
                    bytes,
                    kind,
                    requested: Some(name.clone()),
                    used: cluster.font,
                });
            }
        }
    }
    Ok(())
}

/// Without an error for overflow, text that a finished page cannot show completely is accepted.
fn text(
    content: &ResolvedBox,
    bounds: &mut SlideRect,
    (unsupported, overflow): (Error, Option<Error>),
    fonts: &mut Fonts,
    issues: &mut Vec<FontIssue>,
    remaining: &mut usize,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<Vec<Row>> {
    if content.text().is_empty() {
        return Ok(Vec::new());
    }
    if content.width != bounds.width_emu || content.height != bounds.height_emu {
        return Err(unsupported);
    }
    charge(remaining, content.text().len())?;
    let mut counters = BTreeMap::new();
    let mut parts = Vec::new();
    for (i, p) in content.paragraphs.iter().enumerate() {
        if i.is_multiple_of(128) {
            checkpoint(cancelled)?;
        }
        if p.formats.iter().any(|r| r.format.hidden == Some(true)) {
            return Err(unsupported);
        }
        let label = if let Some(list) = &p.flow.numbering {
            let counts = counters.entry((&list.instance, &list.levels)).or_default();
            list.next_label(counts, remaining)?
        } else {
            String::new()
        };
        let value: Arc<str> = content.text()[p.bytes.clone()].into();
        charge(remaining, std::mem::size_of_val(p.formats.as_slice()))?;
        parts.push((
            value,
            Arc::<[TextFormat]>::from(p.formats.clone()),
            Arc::<str>::from(label),
            p.flow.numbering.clone().map(Arc::new),
        ));
    }
    let layout = layout_slide_text(fonts, content)?;
    if let Some(overflow) = overflow
        && layout.overflow.is_some()
    {
        return Err(overflow);
    }
    bounds.width_emu = layout.width;
    bounds.height_emu = layout.height;
    let mut checked = BTreeMap::new();
    let mut lines = Vec::new();
    let positioned = SlideTextLine::positioned(layout, content)?;
    for (i, row) in positioned.into_iter().enumerate() {
        if i.is_multiple_of(128) {
            checkpoint(cancelled)?;
        }
        let p = &content.paragraphs[row.paragraph];
        let paragraph = row.paragraph;
        let (text, formats, label, numbering) = &parts[paragraph];
        let line = row.line;
        if overflow.is_some() {
            layout::check_line(&line, remaining)?;
        }
        let x = row.x;
        let baseline = row.y.checked_add(line.ascent).ok_or(Error::Limit)?;
        if row.label {
            let color = p
                .flow
                .numbering
                .as_ref()
                .and_then(|n| n.levels[usize::from(n.level)].format.color_rgb)
                .or(p.format.color_rgb)
                .unwrap_or_default();
            lines.push(Row {
                data: Line {
                    line,
                    text: label.clone(),
                    x,
                    baseline,
                    color,
                },
                rotation: row.rotation,
                formats: Arc::default(),
                paragraph,
                label: true,
                numbering: numbering.clone(),
            });
            continue;
        }
        let row = Row {
            data: Line {
                line,
                text: text.clone(),
                x,
                baseline,
                color: [0; 3],
            },
            rotation: row.rotation,
            formats: formats.clone(),
            paragraph,
            label: false,
            numbering: numbering.clone(),
        };
        issues_for(fonts, p.bytes.start, &row, issues, &mut checked)?;
        lines.push(row);
    }
    if let Some(overflow) = overflow
        && lines
            .iter()
            .any(|r| !fits_text(&r.data, *bounds, r.rotation))
    {
        return Err(overflow);
    }
    Ok(lines)
}

/// `strict` refuses text that a finished page cannot show completely.
#[expect(clippy::too_many_arguments)]
pub(super) fn read(
    snapshot: &Snapshot,
    slide: SlideId,
    strict: bool,
    layers: &[SlideObjectLayer],
    fonts: &mut Fonts,
    issues: &mut Vec<FontIssue>,
    remaining: &mut usize,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<Scene> {
    let model = snapshot.model();
    let background = model.slide_background(slide)?;
    match &background {
        Some(Fill::Pattern { .. }) => return Err(Error::UnsupportedSlide(slide)),
        Some(Fill::Linear { stops, .. } | Fill::Radial { stops, .. }) => {
            charge(remaining, std::mem::size_of_val(stops.as_slice()))?;
        }
        _ => {}
    }
    let size = model.slide_size().ok_or(Error::MissingSize)?;
    let mut fields = Vec::new();
    for (mut bounds, content) in model.slide_fields(slide)? {
        checkpoint(cancelled)?;
        if content.text().is_empty() {
            continue;
        }
        let unsupported = Error::UnsupportedSlide(slide);
        charge(remaining, size_of::<Field>())?;
        match &content.style.fill {
            Some(Fill::Pattern { .. }) => return Err(unsupported),
            Some(Fill::Linear { stops, .. } | Fill::Radial { stops, .. }) => {
                charge(remaining, std::mem::size_of_val(stops.as_slice()))?;
            }
            _ => {}
        }
        let lines = text(
            &content,
            &mut bounds,
            (unsupported, strict.then_some(unsupported)),
            fonts,
            issues,
            remaining,
            cancelled,
        )?;
        if bounds.left_emu < 0
            || bounds.top_emu < 0
            || bounds
                .left_emu
                .checked_add_unsigned(bounds.width_emu)
                .is_none_or(|v| v > size.width_emu as i64)
            || bounds
                .top_emu
                .checked_add_unsigned(bounds.height_emu)
                .is_none_or(|v| v > size.height_emu as i64)
        {
            return Err(unsupported);
        }
        fields.push(Field {
            bounds,
            content,
            lines,
        });
    }
    let mut items = Vec::new();
    let mut roots = Vec::new();
    let mut groups = BTreeMap::new();
    let mut skip = None;
    for layer in layers {
        checkpoint(cancelled)?;
        let id = layer.id;
        if skip.is_some_and(|depth| depth < layer.depth) {
            continue;
        }
        skip = None;
        if matches!(model.object(id)?, Object::Table(_)) && model.slide_frame(id)?.is_none() {
            continue;
        }
        if !model.slide_object_visible(id)? {
            skip = Some(layer.depth);
            continue;
        }
        if matches!(model.object(id)?, Object::Table(_) | Object::Chart(_)) {
            let bounds = model.slide_frame(id)?.ok_or(Error::UnsupportedObject(id))?;
            if layer.parent.is_some()
                || bounds.left_emu < 0
                || bounds.top_emu < 0
                || bounds
                    .left_emu
                    .checked_add_unsigned(bounds.width_emu)
                    .is_none_or(|v| v > size.width_emu as i64)
                || bounds
                    .top_emu
                    .checked_add_unsigned(bounds.height_emu)
                    .is_none_or(|v| v > size.height_emu as i64)
            {
                return Err(Error::UnsupportedObject(id));
            }
            charge(remaining, size_of::<Item>())?;
            let data = structured::Structured::new(snapshot, id, fonts, issues, remaining)?;
            roots.push(Root::Structured(items.len()));
            items.push(Item {
                id,
                bounds,
                style: DrawingStyle::default(),
                ink: Ink::Structured(Box::new(data)),
                link: model.slide_link(id)?,
            });
            continue;
        }
        let Object::Drawing(original) = model.object(id)? else {
            return Err(Error::UnsupportedObject(id));
        };
        let geometry = model.slide_geometry(id)?;
        let Some(visible) = geometry.visible_bounds else {
            skip = Some(layer.depth);
            continue;
        };
        if let Some(parent) = layer.parent
            && !fits_group(
                groups
                    .get(&parent)
                    .ok_or(Error::UnsupportedObject(parent))?,
                &geometry,
            )?
        {
            return Err(Error::UnsupportedObject(id));
        }
        let right = visible
            .left_emu
            .checked_add_unsigned(visible.width_emu)
            .ok_or(Error::Limit)?;
        let bottom = visible
            .top_emu
            .checked_add_unsigned(visible.height_emu)
            .ok_or(Error::Limit)?;
        if right <= 0
            || bottom <= 0
            || visible.left_emu >= size.width_emu as i64
            || visible.top_emu >= size.height_emu as i64
        {
            skip = Some(layer.depth);
            continue;
        }
        if model
            .slide_media(id)?
            .is_some_and(|media| media.kind == MediaKind::Video)
            && !matches!(&original.shape, Shape::Picture(_))
        {
            return Err(Error::MissingPoster(id));
        }
        let (drawing, style) = model.project_drawing(id)?;
        if style.opacity == 0 {
            skip = Some(layer.depth);
            continue;
        }
        if let Some(clip) = &style.clip {
            charge(remaining, std::mem::size_of_val(clip.segments.as_slice()))?;
        }
        if let Some(Fill::Linear { stops, .. } | Fill::Radial { stops, .. }) = &style.fill {
            charge(remaining, std::mem::size_of_val(stops.as_slice()))?;
        }
        if layer.parent.is_none() {
            roots.push(Root::Drawing(id));
        }
        let link = model.slide_link(id)?;
        charge(remaining, size_of::<Item>())?;
        let mut item = Item {
            id,
            bounds: SlideRect::from(&drawing),
            style,
            ink: Ink::Rectangle,
            link,
        };
        match drawing.shape {
            Shape::Group(_) => {
                if !item.style.transform_only() {
                    return Err(Error::UnsupportedObject(id));
                }
                groups.insert(id, geometry);
                item.ink = Ink::Group;
            }
            Shape::Rectangle => {}
            Shape::Ellipse => item.ink = Ink::Ellipse,
            Shape::Connector { .. } => {
                item.style.angle = 0;
                item.style.flip_x = false;
                item.style.flip_y = false;
                item.ink = Ink::Connector(model.connector_points(id)?);
            }
            Shape::Path(path) => {
                charge(remaining, std::mem::size_of_val(path.segments.as_slice()))?;
                item.ink = Ink::Path(path);
            }
            Shape::Picture(_) => item.ink = Ink::Picture,
            Shape::TextBox(_) => {
                let mut content = model.presented_box(id)?;
                let frame = item.bounds;
                content.width = frame.width_emu;
                content.height = frame.height_emu;
                if item.style.fill.is_none() {
                    item.style.fill = content.style.fill.take();
                }
                let lines = text(
                    &content,
                    &mut item.bounds,
                    (
                        Error::UnsupportedObject(id),
                        strict.then_some(Error::TextOverflow(id)),
                    ),
                    fonts,
                    issues,
                    remaining,
                    cancelled,
                )?;
                item.ink = Ink::Text { lines };
                let (width, height) = (item.bounds.width_emu, item.bounds.height_emu);
                if (width, height) != (frame.width_emu, frame.height_emu) {
                    if layer.parent.is_some() {
                        return Err(Error::UnsupportedObject(id));
                    }
                    item.bounds = frame.resized(&item.style, width, height)?;
                }
                // A stroke or shadow may leave the page. The text frame may not.
                let area = geometry.bounds;
                let beyond = area.left_emu < 0
                    || area.top_emu < 0
                    || area
                        .left_emu
                        .checked_add_unsigned(area.width_emu)
                        .is_none_or(|v| v > size.width_emu as i64)
                    || area
                        .top_emu
                        .checked_add_unsigned(area.height_emu)
                        .is_none_or(|v| v > size.height_emu as i64)
                    || item
                        .bounds
                        .left_emu
                        .checked_add_unsigned(item.bounds.width_emu)
                        .is_none_or(|v| v > size.width_emu as i64)
                    || item
                        .bounds
                        .top_emu
                        .checked_add_unsigned(item.bounds.height_emu)
                        .is_none_or(|v| v > size.height_emu as i64);
                if strict && beyond {
                    return Err(Error::TextOverflow(id));
                }
            }
        }
        items.push(item);
    }
    Ok(Scene {
        background,
        fields,
        roots,
        items,
    })
}
