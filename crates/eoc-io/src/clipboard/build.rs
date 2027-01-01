//! Builds a model from the paragraphs, tables and pictures that a fragment reader finds, within fixed limits.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::memory::{self, Category};
use eoc_model::{
    Cell, CellLayout, CellRange, Clip, ClipContent, ClipPart, Document, Drawing, Format, Model,
    Object, ObjectId, ParagraphFlow, ParagraphFormat, ParagraphProperties, Picture, PreferredWidth,
    ReferenceKind, Shape, SheetProtection, SheetVisibility, Table, TableLayout, TextFormat,
    TextReference, Worksheet,
};

use super::Imported;
use super::cells::{SheetCell, Spreadsheet};
use super::lists::Lists;

use crate::{
    ConversionDifference, ConversionEffect, ConversionSubject, Error, MAX_EXPANDED_BYTES, Result,
};

const MAX_LOSSES: usize = 65_536;
/// The widest worksheet, and more columns than any page can show.
const MAX_COLUMNS: u32 = 16_384;
const MAX_ROWS: u32 = 1_048_576;
/// The model nests tables this deep.
const MAX_TABLES: usize = 16;
/// Memory is reserved in steps, so that short pieces do not each ask the ledger.
const STEP: usize = 64 * 1024;

#[derive(Clone, Debug)]
pub(super) struct PlacedPicture {
    pub byte: usize,
    pub picture: Picture,
    pub width_emu: u64,
    pub height_emu: u64,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Paragraph {
    pub text: String,
    pub runs: Vec<TextFormat>,
    pub format: ParagraphFormat,
    pub flow: ParagraphFlow,
    pub links: Vec<TextReference>,
    pub pictures: Vec<PlacedPicture>,
    /// An item of a list. Its numbering is set once the whole list is known.
    pub listed: bool,
    /// Text without a block of its own, which continues the paragraph it is pasted into.
    pub loose: bool,
}

impl Paragraph {
    /// Joins a run with the same format as the one before it.
    pub(super) fn push(&mut self, text: &str, format: &Format) {
        let start = self.text.len();
        self.text.push_str(text);
        let end = self.text.len();
        if start == end || *format == Format::default() {
            return;
        }
        match self.runs.last_mut() {
            Some(last) if last.bytes.end == start && last.format == *format => last.bytes.end = end,
            _ => self.runs.push(TextFormat {
                bytes: start..end,
                format: format.clone(),
            }),
        }
    }

    /// Extends the last link when the same target goes on.
    pub(super) fn link(&mut self, bytes: Range<usize>, target: &str) {
        if bytes.is_empty() {
            return;
        }
        if let Some(last) = self.links.last_mut()
            && last.bytes.end == bytes.start
            && matches!(&last.kind, ReferenceKind::Hyperlink(known) if known == target)
        {
            last.bytes.end = bytes.end;
            return;
        }
        self.links.push(TextReference {
            bytes,
            kind: ReferenceKind::Hyperlink(target.to_owned()),
        });
    }

    pub(super) fn is_empty(&self) -> bool {
        self.text.is_empty() && self.pictures.is_empty()
    }
}

pub(super) struct PlacedCell {
    pub row: u32,
    pub column: u32,
    pub rows: u32,
    pub columns: u32,
    pub source: Range<usize>,
    pub layout: CellLayout,
    /// What a spreadsheet states beside the text.
    pub data: SheetCell,
    pub paragraphs: Vec<Paragraph>,
    nested: Vec<(u32, Table)>,
}

#[derive(Default)]
struct OpenTable {
    layout: TableLayout,
    cells: Vec<PlacedCell>,
    /// Rows begun so far.
    rows: u32,
    columns: u32,
    /// The first row in which each column is free again.
    free: Vec<u32>,
    /// Whether the last cell still takes content.
    in_cell: bool,
}

pub(super) struct Builder {
    part: &'static str,
    model: Model,
    order: Vec<ObjectId>,
    loose: BTreeSet<ObjectId>,
    losses: Vec<ConversionDifference>,
    tables: Vec<OpenTable>,
    spreadsheet: Option<Spreadsheet>,
    /// The only table of a spreadsheet so far. Anything else around it makes it a table of a text.
    cells: Option<OpenTable>,
    left: usize,
    reserved: usize,
}

impl Builder {
    pub(super) fn new(part: &'static str) -> Self {
        Self {
            part,
            model: Model::default(),
            order: Vec::new(),
            loose: BTreeSet::new(),
            losses: Vec::new(),
            tables: Vec::new(),
            spreadsheet: None,
            cells: None,
            left: MAX_EXPANDED_BYTES,
            reserved: 0,
        }
    }

    /// The fragment comes from a spreadsheet, so that a table alone becomes its cells.
    pub(super) fn expect_cells(&mut self, spreadsheet: Spreadsheet) {
        self.spreadsheet = Some(spreadsheet);
    }

    pub(super) fn spreadsheet(&mut self) -> Option<&mut Spreadsheet> {
        self.spreadsheet.as_mut()
    }

    /// Call before keeping this many bytes.
    pub(super) fn spend(&mut self, bytes: usize) -> Result<()> {
        self.left = self.left.checked_sub(bytes).ok_or(Error::Limit)?;
        if bytes > self.reserved {
            let step = bytes.max(STEP);
            memory::claim(Category::Model, step as u64)?;
            self.reserved += step;
        }
        self.reserved -= bytes;
        Ok(())
    }

    pub(super) fn lose(
        &mut self,
        name: &str,
        bytes: Range<usize>,
        effect: ConversionEffect,
    ) -> Result<()> {
        if self.losses.len() >= MAX_LOSSES {
            return Err(Error::Limit);
        }
        self.spend(size_of::<ConversionDifference>() + self.part.len() + name.len())?;
        self.losses.push(ConversionDifference {
            subject: ConversionSubject::Markup {
                part: self.part.into(),
                bytes,
                name: name.into(),
            },
            effect,
        });
        Ok(())
    }

    pub(super) fn in_table(&self) -> bool {
        !self.tables.is_empty()
    }

    pub(super) fn in_cell(&self) -> bool {
        self.tables.last().is_some_and(|table| table.in_cell)
    }

    /// Returns the object of a paragraph of the body, and nothing for one inside a table.
    pub(super) fn paragraph(&mut self, paragraph: Paragraph) -> Result<Option<ObjectId>> {
        self.spend(size_of::<Paragraph>())?;
        // As in browsers, text between the cells moves in front of its table.
        if let Some(table) = self.tables.iter_mut().rev().find(|table| table.in_cell)
            && let Some(cell) = table.cells.last_mut()
        {
            cell.paragraphs.push(paragraph);
            return Ok(None);
        }
        let Paragraph {
            text,
            runs,
            format,
            flow,
            links,
            pictures,
            listed: _,
            loose,
        } = paragraph;
        self.settle_cells()?;
        let id = self.model.insert(Object::Paragraph(text))?;
        self.order.push(id);
        if loose {
            self.loose.insert(id);
        }
        if !runs.is_empty() {
            self.model.record_text_formats(id, &runs)?;
        }
        if format != ParagraphFormat::default() {
            self.model.set_paragraph_format(id, format)?;
        }
        if flow != ParagraphFlow::default() || !links.is_empty() {
            self.model.set_paragraph_properties(
                id,
                ParagraphProperties {
                    flow,
                    references: links,
                    ..ParagraphProperties::default()
                },
            )?;
        }
        for placed in pictures {
            let picture = self.model.insert(Object::Drawing(Drawing {
                left_emu: 0,
                top_emu: 0,
                width_emu: placed.width_emu,
                height_emu: placed.height_emu,
                shape: Shape::Picture(placed.picture),
            }))?;
            self.model.set_picture_anchor(picture, id, placed.byte)?;
            self.order.push(picture);
        }
        Ok(Some(id))
    }

    /// False when the table would nest too deep. Its text then continues in the cell around it.
    pub(super) fn open_table(&mut self, layout: TableLayout) -> bool {
        if self.tables.len() >= MAX_TABLES || self.in_table() && !self.in_cell() {
            return false;
        }
        self.tables.push(OpenTable {
            layout,
            ..OpenTable::default()
        });
        true
    }

    pub(super) fn open_row(&mut self) -> Result<()> {
        self.close_cell();
        self.spend(size_of::<PlacedCell>())?;
        if let Some(table) = self.tables.last_mut() {
            if table.rows >= MAX_ROWS {
                return Err(Error::Limit);
            }
            table.rows += 1;
        }
        Ok(())
    }

    /// The row that is open now, as a heading that each page repeats, or with a height.
    pub(super) fn shape_row(&mut self, header: bool, height: Option<u32>) {
        let Some(table) = self.tables.last_mut() else {
            return;
        };
        if header && table.layout.header_rows + 1 == table.rows {
            table.layout.header_rows = table.rows;
        }
        if height.is_some() {
            let row = table.layout.rows.entry(table.rows - 1).or_default();
            row.height = height;
        }
    }

    /// Place a cell in the next free column. A row span of zero reaches the end of the table.
    pub(super) fn open_cell(
        &mut self,
        rows: u32,
        columns: u32,
        layout: CellLayout,
        source: Range<usize>,
        data: SheetCell,
    ) -> Result<()> {
        if self.tables.last().is_some_and(|table| table.rows == 0) {
            self.open_row()?;
        }
        self.close_cell();
        self.spend(size_of::<PlacedCell>())?;
        let table = self.tables.last_mut().ok_or(Error::Unrepresentable)?;
        let row = table.rows - 1;
        let first = table
            .free
            .iter()
            .position(|&free| free <= row)
            .unwrap_or(table.free.len()) as u32;
        let wanted = columns.max(1);
        // A cell ends where a taller one from an earlier row is in its way.
        let blocked = table.free[first as usize..]
            .iter()
            .take(wanted as usize)
            .position(|&free| free > row);
        let columns = blocked.map_or(wanted, |at| at as u32);
        let end = first
            .checked_add(columns)
            .filter(|&end| end <= MAX_COLUMNS)
            .ok_or(Error::Limit)?;
        if table.free.len() < end as usize {
            table.free.resize(end as usize, 0);
        }
        let below = match rows {
            0 => u32::MAX,
            rows => row.saturating_add(rows),
        };
        table.free[first as usize..end as usize].fill(below);
        table.columns = table.columns.max(end);
        table.cells.push(PlacedCell {
            row,
            column: first,
            rows: if data.unmerged { 1 } else { below - row },
            columns: if data.unmerged { 1 } else { columns },
            source: source.clone(),
            layout,
            data,
            paragraphs: Vec::new(),
            nested: Vec::new(),
        });
        table.in_cell = true;
        if columns < wanted {
            self.lose("colspan", source, ConversionEffect::Rewrite)?;
        }
        Ok(())
    }

    pub(super) fn close_cell(&mut self) {
        if let Some(table) = self.tables.last_mut() {
            table.in_cell = false;
        }
    }

    /// End the innermost table and put it into the body or into the cell around it.
    pub(super) fn close_table(&mut self) -> Result<Option<ObjectId>> {
        let Some(open) = self.tables.pop() else {
            return Ok(None);
        };
        if open.cells.is_empty() {
            return Ok(None);
        }
        if self.tables.is_empty()
            && self.spreadsheet.is_some()
            && self.cells.is_none()
            && self.order.is_empty()
            && open.cells.iter().all(|cell| cell.nested.is_empty())
        {
            self.cells = Some(open);
            return Ok(None);
        }
        let table = self.table(open)?;
        if let Some(outer) = self.tables.last_mut() {
            let cell = outer.cells.last_mut().filter(|_| outer.in_cell);
            let cell = cell.ok_or(Error::Unrepresentable)?;
            cell.nested.push((cell.paragraphs.len() as u32, table));
            return Ok(None);
        }
        self.settle_cells()?;
        let id = self.model.insert(Object::Table(table))?;
        self.order.push(id);
        Ok(Some(id))
    }

    /// Put a table that is not alone into the text.
    fn settle_cells(&mut self) -> Result<()> {
        if let Some(open) = self.cells.take() {
            let table = self.table(open)?;
            let id = self.model.insert(Object::Table(table))?;
            self.order.push(id);
        }
        Ok(())
    }

    fn table(&mut self, open: OpenTable) -> Result<Table> {
        let mut table = Table::new(open.rows, open.columns)?;
        let mut layout = open.layout;
        layout.header_rows = layout.header_rows.min(open.rows);
        layout.widths.resize(open.columns as usize, 0);
        for cell in open.cells.iter().filter(|cell| cell.columns == 1) {
            if let Some(PreferredWidth::Twips(twips)) = cell.layout.preferred_width
                && layout.widths[cell.column as usize] == 0
            {
                layout.widths[cell.column as usize] = twips;
            }
        }
        layout.rows.retain(|&row, _| row < open.rows);
        let mut cells = BTreeMap::new();
        for mut cell in open.cells {
            // Text formats ask for a paragraph behind an inner table, even when nothing follows it.
            if let Some((at, _)) = cell.nested.last()
                && *at as usize + 1 == cell.paragraphs.len()
                && cell.paragraphs.last().is_some_and(Paragraph::is_empty)
            {
                cell.paragraphs.pop();
            }
            let (text, format) = self.cell_text(&cell)?;
            // A cell has one format and one side for all its paragraphs.
            cell.layout.format = format;
            let side = cell.paragraphs.iter().find_map(|p| p.format.alignment);
            cell.layout.horizontal = side.or(cell.layout.horizontal);
            if !cell.nested.is_empty() {
                // A nested table stands between two paragraphs of its cell.
                let count = text.split('\n').count() as u32;
                for (at, _) in &mut cell.nested {
                    *at = (*at).min(count);
                }
            }
            cell.layout.nested = cell.nested;
            table.set(
                cell.row,
                cell.column,
                Cell {
                    text,
                    row_span: cell.rows.min(open.rows - cell.row),
                    column_span: cell.columns,
                    ..Cell::default()
                },
            )?;
            if cell.layout != CellLayout::default() {
                cells.insert((cell.row, cell.column), cell.layout);
            }
        }
        layout.cells = cells;
        table.set_document_layout(layout)?;
        Ok(table)
    }

    /// One text for all paragraphs of a cell. What only a paragraph can hold is reported.
    fn cell_text(&mut self, cell: &PlacedCell) -> Result<(String, Format)> {
        let length = cell.paragraphs.iter().map(|p| p.text.len() + 1).sum();
        self.spend(length)?;
        let mut text = String::with_capacity(length);
        let mut formats: Option<Format> = None;
        let mut mixed = false;
        for (index, paragraph) in cell.paragraphs.iter().enumerate() {
            if index > 0 {
                text.push('\n');
            }
            text.push_str(&paragraph.text);
            let mut end = 0;
            for run in &paragraph.runs {
                mixed |= run.bytes.start != end;
                end = run.bytes.end;
                match &formats {
                    Some(known) => mixed |= *known != run.format,
                    None => formats = Some(run.format.clone()),
                }
            }
            mixed |= end != paragraph.text.len() && (end != 0 || formats.is_some());
            formats = formats.or_else(|| (!paragraph.text.is_empty()).then(Format::default));
        }
        let source = || cell.source.clone();
        if mixed {
            self.lose("cell.format", source(), ConversionEffect::Flatten)?;
        }
        for (name, lost) in [
            (
                "cell.link",
                cell.paragraphs.iter().any(|p| !p.links.is_empty()),
            ),
            (
                "cell.picture",
                cell.paragraphs.iter().any(|p| !p.pictures.is_empty()),
            ),
            ("cell.list", cell.paragraphs.iter().any(|p| p.listed)),
        ] {
            if lost {
                self.lose(name, source(), ConversionEffect::Discard)?;
            }
        }
        // A mixture keeps the format of the first run, as a selection of the whole cell shows it.
        Ok((text, formats.unwrap_or_default()))
    }

    /// Close what is still open and number the lists. Returns nothing when nothing was found.
    pub(super) fn finish(mut self, lists: Lists) -> Result<Option<Imported>> {
        while self.in_table() {
            self.close_table()?;
        }
        if let (Some(open), Some(spreadsheet)) = (self.cells.take(), self.spreadsheet.take()) {
            return self.worksheet(open, spreadsheet).map(Some);
        }
        lists.apply(&mut self.model)?;
        if self.order.is_empty() {
            return Ok(None);
        }
        let text = |id: &&ObjectId| !matches!(self.model.object(**id), Ok(Object::Drawing(_)));
        let (first, last) = (
            self.order.iter().find(text).copied(),
            self.order.iter().rfind(text).copied(),
        );
        let parts = self.order.iter().map(|&id| {
            // Only the ends of a clip can continue a paragraph.
            let open = self.loose.contains(&id) && (Some(id) == first || Some(id) == last);
            let bytes = match self.model.object(id) {
                Ok(Object::Paragraph(text)) if open => Some(0..text.len()),
                _ => None,
            };
            ClipPart { object: id, bytes }
        });
        let content = ClipContent::Body(parts.collect());
        let source = Document::new(self.model)?.snapshot()?;
        Ok(Some(Imported {
            clip: Clip::new(source, content)?,
            differences: self.losses,
        }))
    }

    fn worksheet(mut self, mut open: OpenTable, mut spreadsheet: Spreadsheet) -> Result<Imported> {
        let mut table = Table::new(open.rows, open.columns)?;
        let mut rounded = None;
        for mut cell in std::mem::take(&mut open.cells) {
            cell.rows = cell.rows.min(open.rows - cell.row);
            let (text, format) = self.cell_text(&cell)?;
            self.spend(size_of::<Cell>() + text.len())?;
            let style = spreadsheet.style(&mut self.model, format)?;
            let source = cell.source.clone();
            let placed = spreadsheet.place(&mut table, cell, text, style)?;
            if placed.unformatted {
                self.lose(
                    "cell.number-format",
                    source.clone(),
                    ConversionEffect::Discard,
                )?;
            }
            if placed.covered {
                self.lose("cell.covered", source.clone(), ConversionEffect::Discard)?;
            }
            if placed.rounded {
                rounded = rounded.or(Some(source));
            }
        }
        if let Some(source) = rounded {
            // Digits that the format of a number hides are not in the fragment.
            self.lose("cell.value", source, ConversionEffect::Rewrite)?;
        }
        let id = self.model.insert(Object::Table(table))?;
        self.model.set_sheet(
            id,
            Worksheet {
                name: "Sheet1".into(),
                visibility: SheetVisibility::Visible,
                protection: SheetProtection::None,
            },
        )?;
        let range = CellRange {
            table: id,
            first_row: 0,
            first_column: 0,
            row_count: open.rows,
            column_count: open.columns,
        };
        let source = Document::new(self.model)?.snapshot()?;
        Ok(Imported {
            clip: Clip::new(source, ClipContent::Cells(range))?,
            differences: self.losses,
        })
    }
}
