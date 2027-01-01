use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use eoc_model::{
    Alignment, CellAddress, CellDirection, CellLayout, EMU_PER_TWIP, EditTarget, LineSpacing,
    ObjectId, ParagraphFlow, PreferredWidth, Table, TableLayout, TextFormat, VerticalAlign,
};
use eoc_text::LineEnding;

use super::{
    CellBox, Content, Grid, Item, Measured, Pager, PaginationError, Result, Row, emu, plus,
};
use crate::paginate::spacing::line_pitch;

type Widths = BTreeMap<(u32, u32), u32>;
type Parent<'a> = (CellAddress, &'a [(usize, u32, u32)], usize);

pub(super) struct Input<'a> {
    table: &'a Table,
    cells: Vec<Vec<Entry<'a>>>,
    minimum: Widths,
    words: Widths,
    natural: Widths,
}

struct Entry<'a> {
    address: CellAddress,
    path: Vec<(usize, u32, u32)>,
    column: usize,
    stop: usize,
    end: usize,
    margins: [i64; 4],
    content: Content,
    nested: Vec<(u32, Input<'a>)>,
}

fn twips(width: i64) -> Result<u32> {
    u32::try_from((width.max(1) - 1) / EMU_PER_TWIP + 1).map_err(|_| PaginationError::ResourceLimit)
}

fn total(widths: &[u32]) -> Result<u32> {
    widths.iter().try_fold(0u32, |sum, &n| {
        sum.checked_add(n).ok_or(PaginationError::ResourceLimit)
    })
}

impl Input<'_> {
    fn widths(&self, available: u32, basis: u32) -> Result<Vec<u32>> {
        let layout = self.table.document_layout();
        let preference = layout.and_then(|l| l.preferred_width);
        let fixed = layout.is_some_and(|l| l.fixed);
        let width = match preference {
            Some(PreferredWidth::Percent(_) | PreferredWidth::MillionthsOfPercent(_)) => basis,
            Some(PreferredWidth::Auto | PreferredWidth::Nil) if !fixed => {
                total(&self.table.column_widths(1, &self.natural)?)?.min(available)
            }
            _ => available,
        };
        let line = self.table.column_widths(width, &self.words)?;
        if fixed || total(&line)? <= available {
            return Ok(line);
        }
        // A word wider than the text area still admits the line breaker's emergency grapheme breaks.
        Ok(self.table.column_widths(width, &self.minimum)?)
    }
}

impl Pager<'_> {
    fn intrinsic_widths(&mut self, content: &Content) -> Result<[u32; 3]> {
        if content.text.is_empty() {
            return Ok([1; 3]);
        }
        let mut p = self.paragraph(
            content,
            1,
            0,
            &ParagraphFlow::default(),
            Alignment::Start,
            None,
        )?;
        p.rtl = content.rtl;
        p.hanging = false;
        p.word_wrap = false;
        let (mut minimum, mut words, mut natural, mut line) = (1, 1, 1, 0);
        for measured in self.shape(content, 0, 0, &p)? {
            let row = &measured.line;
            let mut word = row.advance;
            for cluster in &row.clusters {
                let value = &content.text[cluster.bytes.clone()];
                if value == " " {
                    if cluster.start + cluster.advance == row.advance {
                        word -= cluster.advance;
                    }
                } else {
                    minimum = minimum.max(cluster.advance);
                }
            }
            words = words.max(word);
            line = plus(line, row.advance)?;
            if row.ending(&content.text) != LineEnding::Soft {
                natural = natural.max(line);
                line = 0;
            }
        }
        Ok([
            twips(minimum)?,
            twips(words.max(minimum))?,
            twips(natural.max(words))?,
        ])
    }

    pub(super) fn measure_table<'a>(
        &mut self,
        id: ObjectId,
        table: &'a Table,
        parent: Option<Parent<'_>>,
    ) -> Result<Input<'a>> {
        let rows = table.rows();
        let columns = table.columns();
        let count = u64::from(rows) * u64::from(columns);
        if count > (self.budget / (size_of::<Entry<'_>>() + size_of::<CellBox>())) as u64 {
            return Err(PaginationError::ResourceLimit);
        }
        self.charge(rows as usize * (size_of::<Row>() + size_of::<Vec<Entry<'_>>>()))?;
        let blank = TableLayout::default();
        let layout = table.document_layout().unwrap_or(&blank);
        if parent.is_some() && layout.floating.is_some() {
            return Err(PaginationError::Unsupported(id));
        }
        let mut input = Input {
            table,
            cells: Vec::with_capacity(rows as usize),
            minimum: Widths::new(),
            words: Widths::new(),
            natural: Widths::new(),
        };
        let mut strongest = BTreeMap::<(u32, u32), [(u32, u32); 3]>::new();
        let mut covered = vec![0; columns as usize];
        for row in 0..rows {
            let mut entries = Vec::new();
            for column in 0..columns {
                let start = column as usize;
                if covered[start] > row {
                    continue;
                }
                let (address, path) = if let Some((address, outer, index)) = parent {
                    let mut path = outer.to_vec();
                    path.push((index, row, column));
                    (address, path)
                } else {
                    (
                        CellAddress {
                            table: id,
                            row,
                            column,
                        },
                        Vec::new(),
                    )
                };
                let cell = table.cell(row, column);
                let end = row + cell.map_or(1, |c| c.row_span);
                let stop = column + cell.map_or(1, |c| c.column_span);
                covered[start..stop as usize].fill(end);
                let key = (row, column);
                let local = table.document_layout().and_then(|l| l.cells.get(&key));
                let default = CellLayout::default();
                let style = local.unwrap_or(&default);
                if matches!(
                    style.direction,
                    CellDirection::TopToBottom | CellDirection::BottomToTop
                ) {
                    return Err(PaginationError::Unsupported(id));
                }
                let margins = if self.model.has_word_settings() {
                    layout.word_cell_margins(row, column)
                } else {
                    layout.cell_margins(row, column)
                };
                let value = cell.map_or("", |c| c.text.as_str());
                self.charge(
                    size_of::<Entry<'_>>()
                        + size_of::<CellBox>()
                        + value.len()
                        + size_of_val(path.as_slice()),
                )?;
                let estimate = value
                    .chars()
                    .count()
                    .checked_mul(size_of::<eoc_text::Cluster>() + size_of::<eoc_text::Glyph>())
                    .ok_or(PaginationError::ResourceLimit)?;
                self.charge(estimate)?;
                let mut content = Content::plain(id, value);
                content.rtl = (style.direction == CellDirection::RightToLeft).then_some(true);
                if value.is_empty() || parent.is_some() {
                    let mut format = self.model.word_settings().default_format.clone();
                    format.overlay(&style.format);
                    if let Some(style) = cell.and_then(|c| c.style) {
                        format.overlay(&self.model.resolve_style(style)?);
                    }
                    if value.is_empty() {
                        content.mark_style =
                            Some(eoc_render::text_style(&self.options.default_style, &format));
                    } else {
                        content.styled(
                            &self.options.default_style,
                            vec![TextFormat {
                                bytes: 0..value.len(),
                                format,
                            }],
                        );
                    }
                } else {
                    content.styled(
                        &self.options.default_style,
                        self.model.layout_formats(EditTarget::Cell(address))?,
                    );
                }
                content.filter_hidden(self.options.show_hidden)?;
                self.character_grid(&mut content, &self.section)?;
                let mut widths = if layout.fixed {
                    [1; 3]
                } else {
                    self.intrinsic_widths(&content)?
                };
                let mut nested = Vec::new();
                if let Some(local) = local {
                    for (index, (before, child)) in local.nested.iter().enumerate() {
                        let measured =
                            self.measure_table(id, child, Some((address, &path, index)))?;
                        if !layout.fixed {
                            for (i, limits) in
                                [&measured.minimum, &measured.words, &measured.natural]
                                    .into_iter()
                                    .enumerate()
                            {
                                widths[i] = widths[i].max(total(&child.column_widths(1, limits)?)?);
                            }
                        }
                        nested.push((*before, measured));
                    }
                }
                if !layout.fixed {
                    let padding = margins[1]
                        .checked_add(margins[3])
                        .ok_or(PaginationError::ResourceLimit)?;
                    // Only the strongest constraint for an identical column span can affect a boundary.
                    let limits = strongest.entry((column, stop)).or_default();
                    for (limit, value) in limits.iter_mut().zip(widths) {
                        let width = value
                            .checked_add(padding)
                            .ok_or(PaginationError::ResourceLimit)?;
                        if width > limit.1 {
                            *limit = (row, width);
                        }
                    }
                }
                entries.push(Entry {
                    address,
                    path,
                    column: start,
                    stop: stop as usize,
                    end: end as usize,
                    margins: margins.map(emu),
                    content,
                    nested,
                });
            }
            input.cells.push(entries);
        }
        for ((column, _), constraints) in strongest {
            for (map, (row, width)) in [&mut input.minimum, &mut input.words, &mut input.natural]
                .into_iter()
                .zip(constraints)
            {
                if width > 1 {
                    map.insert((row, column), width);
                }
            }
        }
        Ok(input)
    }

    pub(super) fn table_grid(
        &mut self,
        input: Input<'_>,
        available: u32,
        basis: u32,
    ) -> Result<Grid> {
        let widths = input.widths(available, basis)?;
        let mut x = Vec::with_capacity(widths.len() + 1);
        x.push(0);
        let mut width = 0;
        for col in widths {
            width = plus(width, emu(col))?;
            x.push(width);
        }
        let blank = TableLayout::default();
        let layout = input.table.document_layout().unwrap_or(&blank);
        let mut header = layout.header_rows as usize;
        let pitch = if self
            .model
            .word_settings()
            .enabled("adjustLineHeightInTable")
        {
            line_pitch(&self.section)
        } else {
            None
        };
        let mut rows = Vec::with_capacity(input.cells.len());
        for (n, entries) in input.cells.into_iter().enumerate() {
            let rule = layout.rows.get(&(n as u32)).copied().unwrap_or_default();
            let mut row = Row {
                height: rule.height.map(emu).unwrap_or(1),
                exact: rule.exact && !self.options.show_full_content,
                keep: rule.keep_together,
                cells: Vec::with_capacity(entries.len()),
            };
            for entry in entries {
                let empty = CellLayout::default();
                let style = layout
                    .cells
                    .get(&(n as u32, entry.column as u32))
                    .unwrap_or(&empty);
                let [top, right, bottom, left] = entry.margins;
                let inner = x[entry.stop] - x[entry.column] - left - right;
                if inner <= 0 {
                    return Err(PaginationError::Overflow(entry.address.table));
                }
                let alignment = style.horizontal.unwrap_or(Alignment::Start);
                let spacing = match self.model.cell_line_spacing(style.line)? {
                    Some(LineSpacing::Exact(size)) if self.options.show_full_content => {
                        Some(LineSpacing::AtLeast(size))
                    }
                    spacing => spacing,
                };
                let mut content = entry.content;
                content.exact = matches!(spacing, Some(LineSpacing::Exact(_)));
                let (lines, height) =
                    self.fixed_lines(&content, inner, alignment, pitch, spacing)?;
                self.charge(lines.len() * size_of::<Measured>())?;
                let mut remaining = plus(height, top + bottom)?;
                let mut nested = entry.nested.into_iter().peekable();
                let mut items = VecDeque::with_capacity(lines.len() + nested.len());
                let mut paragraph = 0;
                let child_width = u32::try_from(inner / EMU_PER_TWIP)
                    .map_err(|_| PaginationError::ResourceLimit)?;
                let mut insert = |item: Input<'_>, items: &mut VecDeque<Item>| -> Result<()> {
                    let grid = self.table_grid(item, child_width, child_width)?;
                    if grid.width() > inner {
                        return Err(PaginationError::Overflow(entry.address.table));
                    }
                    remaining = plus(remaining, grid.remaining)?;
                    items.push_back(Item::Nested(Box::new(grid)));
                    Ok(())
                };
                for line in lines {
                    while let Some((_, child)) = nested.next_if(|(index, _)| *index == paragraph) {
                        insert(child, &mut items)?;
                    }
                    if content.text[line.line.bytes.clone()].ends_with('\n') {
                        paragraph += 1;
                    }
                    items.push_back(Item::Line(Arc::new(line)));
                }
                for (_, child) in nested {
                    insert(child, &mut items)?;
                }
                if entry.end == n + 1 && !row.exact {
                    row.height = row.height.max(remaining);
                }
                row.cells.push(CellBox {
                    address: entry.address,
                    path: entry.path,
                    columns: entry.column..entry.stop,
                    end: entry.end,
                    borders: style.borders,
                    fill: style.fill,
                    alignment,
                    left,
                    right,
                    before: top,
                    remaining,
                    continued: false,
                    content: Arc::new(content),
                    items,
                });
            }
            rows.push(row);
        }
        for n in 0..rows.len() {
            for c in 0..rows[n].cells.len() {
                let cell = &rows[n].cells[c];
                let end = cell.end;
                if end == n + 1 {
                    continue;
                }
                let height = rows[n..end].iter().try_fold(0, |h, r| plus(h, r.height))?;
                if height < cell.remaining
                    && let Some(target) = (n..end).rev().find(|&i| !rows[i].exact)
                {
                    let extra = cell.remaining - height;
                    rows[target].height = plus(rows[target].height, extra)?;
                }
            }
        }
        let mut y = vec![0];
        for r in &rows {
            y.push(plus(y[y.len() - 1], r.height)?);
        }
        for (n, row) in rows.iter_mut().enumerate() {
            for cell in &mut row.cells {
                let space = (y[cell.end] - y[n] - cell.remaining).max(0);
                let offset = match layout
                    .cells
                    .get(&(n as u32, cell.columns.start as u32))
                    .map_or(VerticalAlign::Top, |style| style.vertical)
                {
                    VerticalAlign::Top => 0,
                    VerticalAlign::Center => space / 2,
                    VerticalAlign::Bottom => space,
                };
                cell.before = plus(cell.before, offset)?;
                cell.remaining = plus(cell.remaining, offset)?;
            }
        }
        if header == rows.len() {
            header = 0;
        }
        let headers = Arc::from(&rows[..header]);
        let header_height = y[header];
        let remaining = y[y.len() - 1];
        // Store the prefix heights as a Fenwick tree for continuing vertical merges.
        for i in (1..y.len()).rev() {
            let before = y[i & (i - 1)];
            y[i] -= before;
        }
        Ok(Grid {
            x: x.into(),
            rows,
            heights: y,
            headers,
            header_height,
            first: 0,
            remaining,
        })
    }
}
