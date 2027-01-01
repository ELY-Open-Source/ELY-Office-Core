use std::ops::Range;

use super::MAX_CELLS;
use crate::EditTarget;
use crate::model::{
    BoxDesign, BoxFit, BoxParagraph, BoxProperties, Cell, CellAddress, CellRange, Clip,
    ClipContent, ClipPart, Document, Drawing, Format, Model, ModelError, Object, ObjectId,
    ParagraphFlow, ParagraphFormat, Shape, SlideId, SlideRect, SlideSize, Snapshot, Table,
    TextFormat, Transaction,
};
use crate::table::grid::shown_text;
use crate::text::{Position, boundary};

type Result<T> = std::result::Result<T, ModelError>;

/// Whether the text lies in a cell or on a slide, where paragraphs are lines of one string.
pub(super) fn is_inner(model: &Model, target: EditTarget) -> Result<bool> {
    Ok(match target {
        EditTarget::Cell(_) => true,
        EditTarget::Object(id) => !matches!(model.object(id)?, Object::Paragraph(_)),
    })
}

fn table_error(error: crate::model::TableError) -> ModelError {
    match error {
        crate::model::TableError::ResourceLimit => ModelError::ResourceLimit,
        _ => ModelError::InvalidLocation,
    }
}

/// A clip with a source of its own. Every paragraph is whole but the first and the last.
fn own(model: Model) -> Result<Clip> {
    let source = Document::new(model)?.snapshot()?;
    let order = source.model().order();
    let edge = |index: usize| index == 0 || index + 1 == order.len();
    let parts = order.iter().enumerate().map(|(index, &object)| {
        let text = match source.model().object(object) {
            Ok(Object::Paragraph(text)) if edge(index) => Some(0..text.len()),
            _ => None,
        };
        ClipPart {
            object,
            bytes: text,
        }
    });
    let parts = parts.collect();
    Clip::new(source, ClipContent::Body(parts))
}

/// Adds the lines of a cell or a text box as paragraphs with their effective letters.
fn add_lines(to: &mut Model, model: &Model, target: EditTarget, bytes: Range<usize>) -> Result<()> {
    let text = target.text(model)?;
    let chosen = text.get(bytes.clone()).ok_or(ModelError::InvalidLocation)?;
    let formats = model.layout_formats(target)?;
    let mut start = bytes.start;
    for line in chosen.split('\n') {
        let id = to.insert(Object::Paragraph(line.to_owned()))?;
        for run in &formats {
            let from = run.bytes.start.max(start);
            let end = run.bytes.end.min(start + line.len());
            if from < end {
                to.set_text_format(id, from - start..end - start, run.format.clone())?;
            }
        }
        start += line.len() + 1;
    }
    Ok(())
}

pub(super) fn inner_text(model: &Model, target: EditTarget, bytes: Range<usize>) -> Result<Clip> {
    let mut own_model = Model::default();
    add_lines(&mut own_model, model, target, bytes)?;
    own(own_model)
}

/// A table with the shown text and the merges of a range, without workbook features.
fn text_table(source: &Snapshot, range: CellRange) -> Result<Table> {
    let Object::Table(from) = source.model().object(range.table)? else {
        return Err(ModelError::InvalidLocation);
    };
    if u64::from(range.row_count) * u64::from(range.column_count) > MAX_CELLS as u64 {
        return Err(ModelError::ResourceLimit);
    }
    let mut table = Table::new(range.row_count, range.column_count).map_err(table_error)?;
    for (row, column, cell, text) in cells(source, from, range)? {
        let cell = Cell {
            text,
            row_span: cell.row_span.min(range.row_count - row),
            column_span: cell.column_span.min(range.column_count - column),
            style: None,
        };
        table.set(row, column, cell).map_err(table_error)?;
    }
    Ok(table)
}

/// The stored cells of a range with their place in it and the text they show.
fn cells<'a>(
    source: &Snapshot,
    table: &'a Table,
    range: CellRange,
) -> Result<Vec<(u32, u32, &'a Cell, String)>> {
    let rows = range.first_row..range.first_row + range.row_count;
    let columns = range.first_column..range.first_column + range.column_count;
    let found = table.cells_in(rows, columns).map(|((row, column), cell)| {
        let at = CellAddress {
            table: range.table,
            row,
            column,
        };
        let text = if source.model().sheet(range.table).is_some() {
            shown_text(source, at)?
        } else {
            cell.text.clone()
        };
        Ok((
            row - range.first_row,
            column - range.first_column,
            cell,
            text,
        ))
    });
    found.collect()
}

fn whole(model: &Model, table: ObjectId) -> Result<CellRange> {
    let Object::Table(content) = model.object(table)? else {
        return Err(ModelError::InvalidLocation);
    };
    Ok(CellRange {
        table,
        first_row: 0,
        first_column: 0,
        row_count: content.rows(),
        column_count: content.columns(),
    })
}

/// Cells and slide objects as paragraphs, tables and pictures.
pub(super) fn as_body(clip: &Clip) -> Result<Clip> {
    let source = clip.source();
    let model = source.model();
    let mut body = Model::default();
    match clip.content() {
        ClipContent::Cells(range) => {
            body.insert(Object::Table(text_table(source, *range)?))?;
        }
        ClipContent::Objects { objects, .. } => {
            for &id in objects {
                match model.object(id)? {
                    Object::Table(_) => {
                        let table = text_table(source, whole(model, id)?)?;
                        body.insert(Object::Table(table))?;
                    }
                    Object::Drawing(drawing) => match &drawing.shape {
                        Shape::TextBox(text) => {
                            let bytes = 0..text.len();
                            add_lines(&mut body, model, EditTarget::Object(id), bytes)?;
                        }
                        Shape::Picture(_) => {
                            let inline = Drawing {
                                left_emu: 0,
                                top_emu: 0,
                                ..drawing.clone()
                            };
                            body.insert(Object::Drawing(inline))?;
                        }
                        _ => return Err(ModelError::InvalidLocation),
                    },
                    _ => return Err(ModelError::InvalidLocation),
                }
            }
        }
        ClipContent::Body(_) | ClipContent::Slides(_) => return Err(ModelError::InvalidLocation),
    }
    own(body)
}

fn rows_of(clip: &Clip) -> Result<Vec<Vec<String>>> {
    let source = clip.source();
    let model = source.model();
    let table = |range: CellRange| -> Result<Vec<Vec<String>>> {
        let Object::Table(from) = model.object(range.table)? else {
            return Err(ModelError::InvalidLocation);
        };
        if u64::from(range.row_count) * u64::from(range.column_count) > MAX_CELLS as u64 {
            return Err(ModelError::ResourceLimit);
        }
        let empty = vec![String::new(); range.column_count as usize];
        let mut rows = vec![empty; range.row_count as usize];
        for (row, column, _, text) in cells(source, from, range)? {
            rows[row as usize][column as usize] = text;
        }
        Ok(rows)
    };
    let mut rows = Vec::new();
    let mut add = |id: ObjectId, bytes: Option<&Range<usize>>| -> Result<()> {
        if matches!(model.object(id)?, Object::Table(_)) {
            rows.extend(table(whole(model, id)?)?);
        } else if let Ok(text) = EditTarget::Object(id).text(model) {
            let text = bytes.map_or(Some(text), |bytes| text.get(bytes.clone()));
            let text = text.ok_or(ModelError::InvalidLocation)?;
            let lines = text.split('\n');
            rows.extend(lines.map(|line| line.split('\t').map(str::to_owned).collect()));
        }
        Ok(())
    };
    match clip.content() {
        ClipContent::Body(parts) => {
            for part in parts {
                add(part.object, part.bytes.as_ref())?;
            }
        }
        ClipContent::Cells(range) => rows = table(*range)?,
        ClipContent::Objects { objects, .. } => {
            for &id in objects {
                add(id, None)?;
            }
        }
        ClipContent::Slides(slides) => {
            for &slide in slides {
                for layer in model.slide_layers(slide)? {
                    add(layer.id, None)?;
                }
            }
        }
    }
    Ok(rows)
}

pub(super) fn plain_text(clip: &Clip) -> Result<String> {
    let quote = matches!(clip.content(), ClipContent::Cells(_));
    let rows = rows_of(clip)?.into_iter().map(|row| {
        let cells = row.into_iter().map(|text| {
            // Spreadsheets read a quoted cell back as one, whatever it contains.
            if quote && text.contains(['\t', '\n', '"']) {
                format!("\"{}\"", text.replace('"', "\"\""))
            } else {
                text
            }
        });
        cells.collect::<Vec<_>>().join("\t")
    });
    Ok(rows.collect::<Vec<_>>().join("\n"))
}

/// Lines become rows and tabs separate cells.
pub(super) fn as_cells(clip: &Clip) -> Result<Clip> {
    let rows = rows_of(clip)?;
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    if rows.is_empty() || rows.len() * columns > MAX_CELLS {
        return Err(ModelError::InvalidLocation);
    }
    let (height, width) = (rows.len() as u32, columns as u32);
    let mut table = Table::new(height, width).map_err(table_error)?;
    for (row, cells) in (0..).zip(rows) {
        for (column, text) in (0..).zip(cells) {
            if !text.is_empty() {
                let cell = Cell {
                    text,
                    ..Cell::default()
                };
                table.set(row, column, cell).map_err(table_error)?;
            }
        }
    }
    let mut model = Model::default();
    let id = model.insert(Object::Table(table))?;
    let source = Document::new(model)?.snapshot()?;
    let range = whole(source.model(), id)?;
    Clip::new(source, ClipContent::Cells(range))
}

pub(super) fn pictures(clip: &Clip) -> Result<Vec<&[u8]>> {
    let model = clip.source().model();
    let ids: Vec<_> = match clip.content() {
        ClipContent::Body(parts) => parts.iter().map(|part| part.object).collect(),
        ClipContent::Objects { objects, .. } => objects.clone(),
        ClipContent::Cells(_) | ClipContent::Slides(_) => Vec::new(),
    };
    let mut found = Vec::new();
    for id in ids {
        if let Object::Drawing(drawing) = model.object(id)?
            && let Shape::Picture(picture) = &drawing.shape
        {
            found.push(picture.data.bytes());
        }
    }
    Ok(found)
}

/// What stands out in the source. Fonts and sizes are those of the slide's design.
fn emphasis(format: &Format) -> Format {
    Format {
        bold: format.bold.filter(|&bold| bold),
        italic: format.italic.filter(|&italic| italic),
        script: format.script,
        color_rgb: format.color_rgb,
        highlight_rgb: format.highlight_rgb,
        underline: format.underline,
        strike: format.strike,
        caps: format.caps,
        small_caps: format.small_caps,
        baseline: format.baseline,
        ..Format::default()
    }
}

struct Lines {
    text: String,
    formats: Vec<TextFormat>,
    paragraphs: Vec<(u32, BoxParagraph)>,
}

fn lines(clip: &Clip, parts: &[ClipPart]) -> Result<Lines> {
    let model = clip.source().model();
    let mut all = Lines {
        text: String::new(),
        formats: Vec::new(),
        paragraphs: Vec::new(),
    };
    let mut count = 0;
    for part in parts {
        if !matches!(model.object(part.object)?, Object::Paragraph(_)) {
            continue;
        }
        let text = clip.text(part).ok_or(ModelError::InvalidLocation)?;
        if count > 0 {
            all.text.push('\n');
        }
        let (from, to) = (part.bytes.as_ref().map_or(0, |b| b.start), all.text.len());
        all.text.push_str(text);
        for run in model.layout_formats(EditTarget::Object(part.object))? {
            let start = run.bytes.start.max(from);
            let end = run.bytes.end.min(from + text.len());
            let format = emphasis(&run.format);
            if start < end && format != Format::default() {
                all.formats.push(TextFormat {
                    bytes: start - from + to..end - from + to,
                    format,
                });
            }
        }
        let ParagraphFormat { alignment, .. } = model.paragraph_format(part.object)?;
        let (_, flow) = model.resolved_paragraph(part.object)?;
        if alignment.is_some() || flow.numbering.is_some() {
            let paragraph = BoxParagraph {
                alignment,
                flow: ParagraphFlow {
                    numbering: flow.numbering,
                    ..ParagraphFlow::default()
                },
                ..BoxParagraph::default()
            };
            all.paragraphs.push((count, paragraph));
        }
        count += 1;
    }
    Ok(all)
}

/// A frame of this size in the middle of the slide, made smaller if it does not fit.
fn centered(slide: SlideSize, width: u64, height: u64) -> SlideRect {
    let shrink = (slide.width_emu as f64 / width.max(1) as f64)
        .min(slide.height_emu as f64 / height.max(1) as f64)
        .min(1.);
    let side = |length: u64| ((length as f64 * shrink) as u64).max(1);
    let (width_emu, height_emu) = (side(width), side(height));
    SlideRect {
        left_emu: (slide.width_emu - width_emu) as i64 / 2,
        top_emu: (slide.height_emu - height_emu) as i64 / 2,
        width_emu,
        height_emu,
    }
}

type OnSlide = (Vec<ObjectId>, Option<(ObjectId, usize)>);

/// Text goes into the selected text box or a new one. Tables and pictures become slide objects.
pub(super) fn body_on_slide(
    tx: &mut Transaction<'_>,
    clip: &Clip,
    slide: SlideId,
    caret: Option<(EditTarget, Range<usize>)>,
) -> Result<OnSlide> {
    let ClipContent::Body(parts) = clip.content() else {
        return Err(ModelError::InvalidLocation);
    };
    let source = clip.source();
    let size = tx.model().slide_size().ok_or(ModelError::InvalidLocation)?;
    let lines = lines(clip, parts)?;
    let mut objects = Vec::new();
    let mut end = None;
    if !lines.text.is_empty() {
        let (target, bytes) = match caret {
            Some((target, bytes)) => (target, bytes),
            None => {
                let frame = centered(size, size.width_emu / 3 * 2, size.height_emu / 4);
                let drawing = Drawing {
                    left_emu: frame.left_emu,
                    top_emu: frame.top_emu,
                    width_emu: frame.width_emu,
                    height_emu: frame.height_emu,
                    shape: Shape::TextBox(String::new()),
                };
                let id = tx.insert_on_slide(slide, drawing)?;
                objects.push(id);
                (EditTarget::Object(id), 0..0)
            }
        };
        let at = bytes.start;
        tx.replace_utf8(target, &[(bytes, &lines.text)])?;
        if let EditTarget::Object(id) = target {
            let whole = target.text(tx.model())?.to_owned();
            // A combining mark can join the pasted text with the letter beside it.
            let stop = |byte| boundary(&whole, Position::Utf8(byte)).is_some();
            for run in lines.formats {
                let bytes = run.bytes.start + at..run.bytes.end + at;
                if stop(bytes.start) && stop(bytes.end) {
                    tx.set_text_format(id, bytes, run.format)?;
                }
            }
            if objects.contains(&id) {
                let design = BoxDesign {
                    properties: BoxProperties {
                        fit: Some(BoxFit::ResizeShape),
                        ..BoxProperties::default()
                    },
                    paragraphs: lines.paragraphs.into_iter().collect(),
                    ..BoxDesign::default()
                };
                tx.set_box_design(id, design)?;
            }
            end = Some((id, at + lines.text.len()));
        }
    }
    for part in parts {
        match source.model().object(part.object)? {
            Object::Table(_) => {
                let table = text_table(source, whole(source.model(), part.object)?)?;
                let height = size.height_emu / 12 * u64::from(table.rows().min(10));
                let frame = centered(size, size.width_emu / 3 * 2, height);
                objects.push(tx.insert_slide_structure(slide, frame, Object::Table(table))?);
            }
            Object::Drawing(drawing) => {
                let Shape::Picture(_) = &drawing.shape else {
                    return Err(ModelError::InvalidLocation);
                };
                let frame = centered(size, drawing.width_emu, drawing.height_emu);
                let drawing = Drawing {
                    left_emu: frame.left_emu,
                    top_emu: frame.top_emu,
                    width_emu: frame.width_emu,
                    height_emu: frame.height_emu,
                    shape: drawing.shape.clone(),
                };
                objects.push(tx.insert_on_slide(slide, drawing)?);
            }
            Object::Paragraph(_) => {}
            Object::Equation(_) | Object::Chart(_) => return Err(ModelError::InvalidLocation),
        }
    }
    if objects.is_empty() && end.is_none() {
        return Err(ModelError::InvalidLocation);
    }
    Ok((objects, end))
}
