use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use eoc_model::{
    Alignment, CellAddress, CellDirection, CellLayout, EMU_PER_TWIP, EditTarget, LineSpacing,
    ObjectId, ParagraphFlow, PreferredWidth, Table, TableLayout, TextFormat,
};
use eoc_text::LineEnding;

use super::{
    CellBox, CellLine, CellText, Content, Grid, Item, Measured, Pager, PaginationError, Result,
    Row, emu, place, plus,
    story::Block,
    turned::{self, Turned},
};
use crate::ListLabel;
use crate::paginate::{Turn, body::Body, spacing::line_pitch};

type Widths = BTreeMap<(u32, u32), u32>;
type Parent<'a> = (CellAddress, &'a [(usize, u32, u32)], usize);

pub(super) struct Input<'a> {
    table: &'a Table,
    cells: Vec<Vec<Entry<'a>>>,
    minimum: Widths,
    words: Widths,
    natural: Widths,
}

pub(super) struct Entry<'a> {
    address: CellAddress,
    path: Vec<(usize, u32, u32)>,
    column: usize,
    stop: usize,
    end: usize,
    margins: [i64; 4],
    filling: Filling<'a>,
}

pub(super) enum Filling<'a> {
    /// Text of the cell itself, with each nested table before the paragraph it is counted from.
    Plain(Box<Content>, Vec<(u32, Input<'a>)>),
    Story(Vec<Block<'a>>),
    Turned(Box<Turned>),
}

fn twips(width: i64) -> Result<u32> {
    u32::try_from((width.max(1) - 1) / EMU_PER_TWIP + 1).map_err(|_| PaginationError::ResourceLimit)
}

fn total(widths: &[u32]) -> Result<u32> {
    widths.iter().try_fold(0u32, |sum, &n| {
        sum.checked_add(n).ok_or(PaginationError::ResourceLimit)
    })
}

/// Word keeps a little room for text in every column and takes it from the widest one.
fn widen(widths: &mut [u32], rows: &[Vec<Entry<'_>>]) -> Result<()> {
    let mut needed = vec![0; widths.len()];
    for cell in rows.iter().flatten().filter(|c| c.stop == c.column + 1) {
        let margins = twips(plus(cell.margins[1], cell.margins[3])?.max(1))?;
        let needed = &mut needed[cell.column];
        *needed = margins.saturating_add(place::NARROWEST).max(*needed);
    }
    for column in 0..widths.len() {
        let Some(more) = needed[column]
            .checked_sub(widths[column])
            .filter(|&n| n > 0)
        else {
            continue;
        };
        widths[column] = needed[column];
        let widest = (0..widths.len()).max_by_key(|&other| widths[other]);
        if let Some(widest) = widest.filter(|&other| {
            other != column && widths[other] - needed[other].min(widths[other]) >= more
        }) {
            widths[widest] -= more;
        }
    }
    Ok(())
}

impl<'a> Input<'a> {
    pub fn table(&self) -> &'a Table {
        self.table
    }

    /// Total width for each of the three limits.
    fn totals(&self) -> Result<[u32; 3]> {
        let mut widths = [1; 3];
        for (width, limits) in widths
            .iter_mut()
            .zip([&self.minimum, &self.words, &self.natural])
        {
            *width = total(&self.table.column_widths(1, limits)?)?;
        }
        Ok(widths)
    }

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

impl<'m> Pager<'m> {
    fn intrinsic_widths(
        &mut self,
        content: &Content,
        flow: &ParagraphFlow,
        label: Option<&ListLabel>,
        [first, start, end]: [i64; 3],
    ) -> Result<[u32; 3]> {
        let widest = plus(first.max(start), end)?;
        if content.text.is_empty() {
            return Ok([twips(widest)?; 3]);
        }
        let mut p = self.paragraph(content, 1, 0, flow, Alignment::Start, label)?;
        p.rtl = content.rtl;
        p.hanging = false;
        p.word_wrap = false;
        p.inline_boxes
            .extend(content.inline.iter().map(|&(_, item)| item));
        let mut indent = first;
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
                natural = natural.max(plus(line, indent)?);
                indent = start;
                line = 0;
            }
        }
        Ok([
            twips(plus(minimum, widest)?)?,
            twips(plus(words.max(minimum), widest)?)?,
            twips(plus(natural, end)?.max(plus(words, widest)?))?,
        ])
    }

    pub(super) fn measure_table(
        &mut self,
        id: ObjectId,
        table: &'m Table,
        parent: Option<Parent<'_>>,
        context: &Body,
    ) -> Result<Input<'m>> {
        let rows = table.rows();
        let columns = table.columns();
        let count = u64::from(rows) * u64::from(columns);
        if count > (self.budget / (size_of::<Entry<'_>>() + size_of::<CellBox>())) as u64 {
            return Err(PaginationError::ResourceLimit);
        }
        self.charge(rows as usize * (size_of::<Row>() + size_of::<Vec<Entry<'_>>>()))?;
        let blank = TableLayout::default();
        let layout = table.document_layout().unwrap_or(&blank);
        let inner = parent.is_some() || self.model.cell_of(id).is_some();
        if inner && layout.floating.is_some() {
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
            for column in table.cell_columns(row) {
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
                let margins = if self.model.has_word_settings() {
                    place::margins(layout, self.model.word_settings(), (row, column))
                } else {
                    layout.cell_margins(row, column)
                };
                let story = table.story(row, column);
                let (filling, widths) = if story.is_empty() {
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
                        let mut format = self.model.default_format().clone();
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
                        self.intrinsic_widths(&content, &ParagraphFlow::default(), None, [0; 3])?
                    };
                    let mut nested = Vec::new();
                    if let Some(local) = local {
                        for (index, (before, child)) in local.nested.iter().enumerate() {
                            let measured = self.measure_table(
                                id,
                                child,
                                Some((address, &path, index)),
                                context,
                            )?;
                            if !layout.fixed {
                                for (i, limits) in
                                    [&measured.minimum, &measured.words, &measured.natural]
                                        .into_iter()
                                        .enumerate()
                                {
                                    widths[i] =
                                        widths[i].max(total(&child.column_widths(1, limits)?)?);
                                }
                            }
                            nested.push((*before, measured));
                        }
                    }
                    (Filling::Plain(Box::new(content), nested), widths)
                } else {
                    self.charge(size_of::<Entry<'_>>() + size_of::<CellBox>())?;
                    let blocks = self.story(story, style, context)?;
                    let mut widths = [1; 3];
                    for block in blocks.iter().filter(|_| !layout.fixed) {
                        let found = match block {
                            Block::Text(text) => self.intrinsic_widths(
                                &text.content,
                                &text.flow,
                                text.label.as_ref(),
                                text.indents(),
                            )?,
                            Block::Table(child) => child.totals()?,
                        };
                        for (width, value) in widths.iter_mut().zip(found) {
                            *width = (*width).max(value);
                        }
                    }
                    (Filling::Story(blocks), widths)
                };
                let (filling, widths) = if turned::turn(style.direction) == Turn::None {
                    (filling, widths)
                } else {
                    let cell = self.measure_turned(filling, style, address)?;
                    let width = twips(cell.natural)?;
                    (Filling::Turned(Box::new(cell)), [width; 3])
                };
                if !layout.fixed {
                    let padding = margins[1]
                        .checked_add(margins[3])
                        .ok_or(PaginationError::ResourceLimit)?;
                    let mut widths = widths;
                    if let Some(PreferredWidth::Twips(wish @ 1..)) = style.preferred_width
                        && self.words()
                    {
                        // Word breaks lines at the width of the cell, but not inside a word.
                        widths[2] = widths[1].max(wish.saturating_sub(padding));
                    }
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
                    filling,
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

    pub(super) fn child_grid(&mut self, input: Input<'m>, inner: i64) -> Result<(Grid, i64)> {
        let table = input.table;
        let width =
            u32::try_from(inner / EMU_PER_TWIP).map_err(|_| PaginationError::ResourceLimit)?;
        let grid = self.table_grid(input, width, width)?;
        let start = self.table_left(table, grid.width(), 0..inner, true)?;
        Ok((grid, start))
    }

    pub(super) fn cell_spacing(&self, style: &CellLayout) -> Result<Option<LineSpacing>> {
        Ok(match self.model.cell_line_spacing(style.line)? {
            Some(LineSpacing::Exact(size)) if self.options.show_full_content => {
                Some(LineSpacing::AtLeast(size))
            }
            spacing => spacing,
        })
    }

    fn plain_items(
        &mut self,
        (mut content, nested): (Content, Vec<(u32, Input<'m>)>),
        style: &CellLayout,
        inner: i64,
        pitch: Option<i64>,
    ) -> Result<(VecDeque<Item>, i64)> {
        let align = style.horizontal.unwrap_or(Alignment::Start);
        let spacing = self.cell_spacing(style)?;
        content.exact = matches!(spacing, Some(LineSpacing::Exact(_)));
        let (lines, mut height) = self.fixed_lines(&content, inner, align, pitch, spacing)?;
        self.charge(lines.len() * size_of::<Measured>())?;
        let text = Arc::new(CellText {
            content,
            align,
            unfinished: Vec::new(),
        });
        let mut nested = nested.into_iter().peekable();
        let mut items = VecDeque::with_capacity(lines.len() + nested.len());
        let mut paragraph = 0;
        let mut insert = |child: Input<'m>, items: &mut VecDeque<Item>| -> Result<()> {
            let (grid, start) = self.child_grid(child, inner)?;
            height = plus(height, grid.remaining)?;
            items.push_back(Item::Nested {
                before: 0,
                start,
                grid: Box::new(grid),
            });
            Ok(())
        };
        for line in lines {
            while let Some((_, child)) = nested.next_if(|(index, _)| *index == paragraph) {
                insert(child, &mut items)?;
            }
            if text.content.text[line.line.bytes.clone()].ends_with('\n') {
                paragraph += 1;
            }
            items.push_back(Item::Line(CellLine {
                text: Arc::clone(&text),
                measured: Arc::new(line),
                before: 0,
                indent: [0; 2],
            }));
        }
        for (_, child) in nested {
            insert(child, &mut items)?;
        }
        Ok((items, height))
    }

    pub(super) fn table_grid(
        &mut self,
        input: Input<'m>,
        available: u32,
        basis: u32,
    ) -> Result<Grid> {
        let layout = input.table.document_layout();
        let right_to_left = layout.is_some_and(|layout| layout.right_to_left);
        let mut widths = input.widths(available, basis)?;
        if self.words() {
            widen(&mut widths, &input.cells)?;
        }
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
        let count = input.cells.len();
        let gaps = if self.words() {
            place::gaps(input.table, layout)
        } else {
            vec![0; count + 1]
        };
        let closing = gaps[count];
        let mut rows = Vec::with_capacity(count);
        for (n, entries) in input.cells.into_iter().enumerate() {
            let rule = layout.rows.get(&(n as u32)).copied().unwrap_or_default();
            let fixed = rule.exact && !self.options.show_full_content;
            // Word gives every cell of a row its largest margins. They come on top of a minimum
            // height like the line above. An exact height contains both, but no lower margin.
            let largest = |side: usize| {
                let cells = entries.iter().filter(|_| self.words());
                cells.map(|cell| cell.margins[side]).max().unwrap_or(0)
            };
            let (upper, lower) = (largest(0), largest(2));
            let above = if fixed { 0 } else { gaps[n] + upper };
            let below = if n + 1 == count { closing } else { 0 };
            let stated = rule.height.map(|height| emu(height) + above + lower);
            let mut row = Row {
                height: stated.unwrap_or(1 + gaps[n]) + below,
                exact: fixed,
                keep: rule.keep_together,
                least: rule.height.map_or(0, |height| emu(height) + upper + lower),
                gap: gaps[n],
                cells: Vec::with_capacity(entries.len()),
            };
            for entry in entries {
                let empty = CellLayout::default();
                let style = layout
                    .cells
                    .get(&(n as u32, entry.column as u32))
                    .unwrap_or(&empty);
                let [top, right, bottom, left] = entry.margins;
                let top = plus(top.max(upper), gaps[n])?;
                let margin = if entry.end == n + 1 {
                    bottom.max(lower)
                } else {
                    bottom
                };
                let closing = if entry.end == count { closing } else { 0 };
                let bottom = plus(margin, closing)?;
                let inner = x[entry.stop] - x[entry.column] - left - right;
                let inner = inner.max(emu(place::NARROWEST));
                let mut turned = None;
                let (items, needed) = match entry.filling {
                    Filling::Turned(mut cell) => {
                        (cell.below, cell.closing) = (margin, closing);
                        let least = cell.least;
                        turned = Some(cell);
                        (VecDeque::new(), least)
                    }
                    Filling::Story(blocks) => {
                        self.story_items(blocks, entry.address, inner, pitch)?
                    }
                    Filling::Plain(content, nested) => {
                        self.plain_items((*content, nested), style, inner, pitch)?
                    }
                };
                let remaining = plus(needed, top + bottom)?;
                if entry.end == n + 1 && !row.exact {
                    row.height = row.height.max(remaining);
                }
                row.cells.push(CellBox {
                    address: entry.address,
                    path: entry.path,
                    columns: entry.column..entry.stop,
                    end: entry.end,
                    borders: style.borders,
                    ends: place::ends(layout, style, (n, entry.end, count)),
                    align: style.vertical,
                    fill: style.fill,
                    left,
                    right,
                    before: top,
                    remaining,
                    continued: false,
                    items,
                    turned,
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
            closing,
            word: self.words(),
            follows: false,
            right_to_left,
        })
    }
}
