use std::collections::{BTreeMap, VecDeque};
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    Alignment, CellAddress, CellDirection, CellLayout, EMU_PER_TWIP, EditTarget, LineSpacing,
    Object, ObjectId, ParagraphFlow, PreferredWidth, Table, TableLayout, TextFormat,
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
    /// Whether it stands in a cell of a fixed table.
    held: bool,
    /// Whether its fixed layout does not count.
    loose: bool,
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

/// The margins of every column and a little room for text, which Word always keeps.
fn narrowest(count: usize, rows: &[Vec<Entry<'_>>]) -> Result<Vec<u32>> {
    let mut needed = vec![0; count];
    for cell in rows.iter().flatten().filter(|c| c.stop == c.column + 1) {
        let margins = twips(plus(cell.margins[1], cell.margins[3])?.max(1))?;
        let needed = &mut needed[cell.column];
        *needed = margins.saturating_add(place::NARROWEST).max(*needed);
    }
    Ok(needed)
}

/// What a column lacks there comes from the widest one.
fn widen(widths: &mut [u32], rows: &[Vec<Entry<'_>>]) -> Result<()> {
    let needed = narrowest(widths.len(), rows)?;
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

/// Shares `room` among columns by what each of them wants.
fn share(widths: &mut [u32], wants: &[u32], room: u32) {
    let wanted: u64 = wants.iter().map(|&n| u64::from(n)).sum();
    let (mut seen, mut given) = (0, 0);
    for (width, &want) in widths.iter_mut().zip(wants).filter(|_| wanted > 0) {
        seen += u64::from(want);
        let until = seen * u64::from(room) / wanted;
        *width = width.saturating_add((until - given) as u32);
        given = until;
    }
}

impl<'a> Input<'a> {
    pub fn table(&self) -> &'a Table {
        self.table
    }

    fn divide(&self, available: u32, limits: &Widths) -> Result<Vec<u32>> {
        Ok(if self.loose {
            self.table.automatic_widths(available, limits)?
        } else {
            self.table.column_widths(available, limits)?
        })
    }

    /// Total width for each of the three limits.
    fn totals(&self) -> Result<[u32; 3]> {
        let mut widths = [1; 3];
        for (width, limits) in widths
            .iter_mut()
            .zip([&self.minimum, &self.words, &self.natural])
        {
            *width = total(&self.divide(1, limits)?)?;
        }
        Ok(widths)
    }

    /// Widths that cells state for single columns. Nothing when a percentage has no table width to
    /// refer to, or when a cell over several columns says something else than these.
    fn stated(&self, basis: Option<u32>) -> Option<BTreeMap<u32, u32>> {
        let mut found = BTreeMap::new();
        let mut wide = Vec::new();
        for (&(row, column), cell) in self.table.document_layout().iter().flat_map(|l| &l.cells) {
            let width = match cell.preferred_width {
                None | Some(PreferredWidth::Auto | PreferredWidth::Nil) => continue,
                Some(PreferredWidth::Twips(width)) => width,
                Some(share) => share.resolve(basis?)?,
            };
            let span = self.table.cell(row, column).map_or(1, |c| c.column_span);
            if width > 0 && span > 1 {
                wide.push((column..column + span, width));
            } else if width > 0 {
                let known = found.entry(column).or_insert(0);
                *known = width.max(*known);
            }
        }
        for (columns, width) in wide {
            let parts = columns.clone().map(|column| found.get(&column).copied());
            let sum = parts.sum::<Option<u32>>()?;
            if sum.abs_diff(width) > columns.len() as u32 {
                return None;
            }
        }
        Some(found)
    }

    /// The columns of an automatic table as Word 16 finds them. It does not look at the stored grid.
    /// Every column has its longest word. Then those with a width of their own grow up to it, then
    /// the others up to their content. In a table with a width of its own the rest goes to the
    /// columns without one, or to all of them, as much as each of them already has.
    fn word_widths(
        &self,
        stated: &BTreeMap<u32, u32>,
        room: u32,
        whole: bool,
    ) -> Result<Option<Vec<u32>>> {
        let mut widths = self.table.least_widths(&self.words)?;
        let natural = self.table.least_widths(&self.natural)?;
        let Some(mut room) = room.checked_sub(total(&widths)?) else {
            return Ok(None);
        };
        let names = |column: usize| stated.get(&(column as u32)).copied();
        for first in [true, false] {
            let wants = widths.iter().enumerate().map(|(column, &width)| {
                let goal = match names(column) {
                    Some(wish) if first => wish,
                    None if !first => natural[column],
                    _ => 0,
                };
                goal.saturating_sub(width)
            });
            let wants: Vec<_> = wants.collect();
            let given = total(&wants)?.min(room);
            share(&mut widths, &wants, given);
            room -= given;
        }
        if whole {
            let all = stated.len() == widths.len();
            let parts = widths.iter().enumerate();
            let parts =
                parts.map(|(column, &n)| if all || names(column).is_none() { n } else { 0 });
            let parts: Vec<_> = parts.collect();
            share(&mut widths, &parts, room);
        }
        Ok(Some(widths))
    }

    /// The columns of a table with a fixed layout and a width of its own. Word enlarges what they
    /// state to that width, or takes from each what it has beyond its margins.
    fn fixed_widths(&self, width: u32) -> Result<Option<Vec<u32>>> {
        let Some(mut widths) = self.table.stated_widths(width)? else {
            return Ok(None);
        };
        let sum = total(&widths)?;
        if let Some(more) = width.checked_sub(sum) {
            let parts = widths.clone();
            share(&mut widths, &parts, more);
            return Ok(Some(widths));
        }
        let mut least = narrowest(widths.len(), &self.cells)?;
        for (least, &width) in least.iter_mut().zip(&widths) {
            *least = width.min(*least);
        }
        let Some(room) = width.checked_sub(total(&least)?) else {
            return Ok(None);
        };
        let wants: Vec<_> = widths.iter().zip(&least).map(|(a, b)| a - b).collect();
        share(&mut least, &wants, room);
        Ok(Some(least))
    }

    fn widths(&self, available: u32, basis: u32, word: bool) -> Result<Vec<u32>> {
        let layout = self.table.document_layout();
        let preference = layout.and_then(|l| l.preferred_width);
        let fixed = !self.loose && layout.is_some_and(|l| l.fixed);
        let own = preference
            .and_then(|width| width.resolve(basis))
            .filter(|&width| width > 0);
        let even = layout.is_none_or(|l| l.rows.values().all(|row| row.before + row.after == 0));
        let found = match own {
            Some(width) if word && fixed => self.fixed_widths(width)?,
            _ if word && !fixed && even => match self.stated(own) {
                // Cells that all state their width are measured below, where they may be too wide.
                Some(stated) if own.is_some() || stated.len() < self.table.columns() as usize => {
                    self.word_widths(&stated, own.unwrap_or(available), own.is_some())?
                }
                _ => None,
            },
            _ => None,
        };
        if let Some(widths) = found {
            return Ok(widths);
        }
        let width = match preference {
            Some(PreferredWidth::Percent(_) | PreferredWidth::MillionthsOfPercent(_)) => basis,
            Some(PreferredWidth::Auto | PreferredWidth::Nil) if !fixed => {
                total(&self.divide(1, &self.natural)?)?.min(available)
            }
            _ => available,
        };
        let line = self.divide(width, &self.words)?;
        if fixed || total(&line)? <= available {
            return Ok(line);
        }
        // A word wider than the text area still admits the line breaker's emergency grapheme breaks.
        self.divide(width, &self.minimum)
    }

    /// In a cell of a fixed table Word keeps the widths that cells state, also beyond that cell.
    fn room(&self, inner: u32) -> Result<u32> {
        let all = self.stated(None).map(|found| found.len()) == Some(self.table.columns() as usize);
        if !(self.held && all) {
            return Ok(inner);
        }
        Ok(total(&self.table.least_widths(&self.natural)?)?.max(inner))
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
        if self.words() {
            return self.word_widths(content, flow, label, [first, start, end], p);
        }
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

    /// The same as Word 16 counts it: a label, its tab and the first word are one piece, which begins at
    /// the indent of the first line. Every other word begins at the indent of the other lines.
    fn word_widths(
        &mut self,
        content: &Content,
        flow: &ParagraphFlow,
        label: Option<&ListLabel>,
        [first, start, end]: [i64; 3],
        broken: eoc_text::Paragraph,
    ) -> Result<[u32; 3]> {
        // Only in a line that is not broken is a tab as wide as it will be.
        let mut open =
            self.paragraph(content, emu(100_000), first, flow, Alignment::Start, label)?;
        open.rtl = broken.rtl;
        open.hanging = false;
        open.inline_boxes.clone_from(&broken.inline_boxes);
        let prefix = broken.label_bytes;
        let space = |bytes: &Range<usize>| &content.text[bytes.clone()] == " ";
        let rows = self.shape(content, 0, 0, &open)?;
        let (mut natural, mut line, mut indent) = (1, 0, first);
        for row in rows.iter().map(|measured| &measured.line) {
            line = plus(line, row.advance)?;
            if row.ending(&content.text) != LineEnding::Soft {
                natural = natural.max(plus(line, indent)?);
                (indent, line) = (start, 0);
            }
        }
        let head = &rows.front().ok_or(PaginationError::InvalidGeometry)?.line;
        let pieces = self.shape(content, 0, 0, &broken)?;
        let (mut minimum, mut words, mut begun) = (1, 1, false);
        for (index, row) in pieces.iter().map(|measured| &measured.line).enumerate() {
            for cluster in row.clusters.iter().filter(|c| !space(&c.bytes)) {
                if cluster.bytes.start >= prefix {
                    minimum = minimum.max(cluster.advance);
                }
            }
            if row.bytes.end <= prefix && index + 1 < pieces.len() {
                continue;
            }
            let clusters = if begun { &row.clusters } else { &head.clusters };
            let (mut seen, mut width) = (0, 0);
            for cluster in clusters.iter().filter(|c| c.bytes.end <= row.bytes.end) {
                seen = plus(seen, cluster.advance)?;
                if !space(&cluster.bytes) {
                    width = seen;
                }
            }
            words = words.max(plus(width, if begun { start } else { first })?);
            begun = true;
        }
        let words = plus(words, end)?;
        let least = plus(minimum, plus(first.max(start), end)?)?.min(words);
        Ok([
            twips(least)?,
            twips(words)?,
            twips(plus(natural, end)?.max(words))?,
        ])
    }

    /// In a cell of an automatic table, Word 16 also treats a fixed table as automatic, except when
    /// its own width is not a part of something else.
    fn loosens(&self, id: ObjectId, layout: &TableLayout) -> bool {
        if !self.words()
            || !layout.fixed
            || matches!(layout.preferred_width, Some(PreferredWidth::Twips(1..)))
        {
            return false;
        }
        let Some(cell) = self.model.cell_of(id) else {
            return false;
        };
        match self.model.object(cell.table) {
            Ok(Object::Table(outer)) => outer
                .document_layout()
                .is_none_or(|outer| !outer.fixed || self.loosens(cell.table, outer)),
            _ => false,
        }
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
            held: false,
            loose: self.loosens(id, layout),
        };
        let fixed = layout.fixed && !input.loose;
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
                    let mut widths = if fixed {
                        [1; 3]
                    } else {
                        self.intrinsic_widths(&content, &ParagraphFlow::default(), None, [0; 3])?
                    };
                    let mut nested = Vec::new();
                    if let Some(local) = local {
                        for (index, (before, child)) in local.nested.iter().enumerate() {
                            let mut measured = self.measure_table(
                                id,
                                child,
                                Some((address, &path, index)),
                                context,
                            )?;
                            measured.held = fixed;
                            if !fixed {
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
                    let mut blocks = self.story(story, style, context)?;
                    for block in &mut blocks {
                        if let Block::Table(child) = block {
                            child.held = fixed;
                        }
                    }
                    let mut widths = [1; 3];
                    for block in blocks.iter().filter(|_| !fixed) {
                        let found = match block {
                            Block::Text(text) => self.intrinsic_widths(
                                &text.content,
                                &text.flow,
                                text.label.as_ref(),
                                text.indents(),
                            )?,
                            Block::Table(child) => {
                                let lines = (self.edge_lines(child.table) / EMU_PER_TWIP) as u32;
                                child.totals()?.map(|width| width.saturating_add(lines))
                            }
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
                if !fixed {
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
        // Half of the lines at both edges stands in the cell, beside the table.
        let width = ((inner - self.edge_lines(table)) / EMU_PER_TWIP).max(1);
        let width = u32::try_from(width).map_err(|_| PaginationError::ResourceLimit)?;
        let room = if self.words() {
            input.room(width)?
        } else {
            width
        };
        let grid = self.table_grid(input, room, width)?;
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
                held: false,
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
        let mut widths = input.widths(available, basis, self.words())?;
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
