//! Tables of RTF. Every row names the right edges of its cells, and the cells follow as paragraphs.

use std::collections::HashMap;
use std::ops::Range;

use eoc_model::{BorderStyle, CellBorder, CellLayout, RowLayout, TableLayout, VerticalAlign};

use super::super::build::{Builder, Paragraph};
use super::super::cells::SheetCell;
use crate::legacy::rtf::tables::Tables;
use crate::{ConversionEffect, Error, Result};

/// Edges of different rows that are this close belong to one column.
const SNAP: i32 = 30;
const MAX_CELLS: usize = 16_384;
const MAX_EDGE: i32 = 100_000_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Merge {
    #[default]
    None,
    First,
    Next,
}

#[derive(Clone, Debug, Default)]
struct CellRule {
    edge: i32,
    across: Merge,
    down: Merge,
    layout: CellLayout,
}

#[derive(Clone, Debug, Default)]
struct RowRule {
    cells: Vec<CellRule>,
    /// The cell whose right edge has not been named yet.
    next: CellRule,
    /// The side of the cell to which the border words belong.
    side: Option<usize>,
    left: i32,
    header: bool,
    height: RowLayout,
}

enum Piece {
    Paragraph(Box<Paragraph>),
    Table(Grid),
}

/// The paragraphs of a cell and their bytes in the source.
type Content = (Vec<Piece>, Range<usize>);

struct Row {
    rule: RowRule,
    cells: Vec<Content>,
}

#[derive(Default)]
struct Grid {
    rows: Vec<Row>,
    cells: Vec<Content>,
    open: Vec<Piece>,
    /// Where the last cell ended.
    end: usize,
}

#[derive(Default)]
pub(super) struct Grids {
    /// Open tables from the outermost.
    open: Vec<Grid>,
    /// The latest row definition at each depth.
    rules: Vec<RowRule>,
}

/// A cell with its place among the columns of all rows.
struct Placed {
    first: usize,
    rows: u32,
    columns: u32,
    down: Merge,
    layout: CellLayout,
    content: Vec<Piece>,
    source: Range<usize>,
}

impl Placed {
    fn join(&mut self, mut content: Vec<Piece>) {
        if shows_something(&content) {
            self.content.append(&mut content);
        }
    }
}

impl Grids {
    pub(super) fn is_empty(&self) -> bool {
        self.open.is_empty()
    }

    fn rule(&mut self, depth: usize) -> &mut RowRule {
        if self.rules.len() < depth {
            self.rules.resize_with(depth, RowRule::default);
        }
        &mut self.rules[depth - 1]
    }

    /// A word of a row definition. False for every other word.
    pub(super) fn word(
        &mut self,
        depth: usize,
        word: &str,
        value: Option<i32>,
        tables: &Tables,
    ) -> bool {
        let rule = self.rule(depth);
        let color = || {
            let index = value.and_then(|n| u16::try_from(n).ok())?;
            tables.color(index).ok().flatten()
        };
        let cell = &mut rule.next;
        let border = rule.side.map(|side| &mut cell.layout.borders[side]);
        let blank = CellBorder {
            width_eighth_pt: 4,
            style: BorderStyle::Single,
            color: [0; 3],
        };
        match word {
            "trowd" => *rule = RowRule::default(),
            "cellx" => {
                if rule.cells.len() < MAX_CELLS {
                    let last = rule.cells.last().map_or(SNAP + 1, |cell| cell.edge);
                    let mut cell = std::mem::take(&mut rule.next);
                    cell.edge = value.unwrap_or(0).clamp(last, MAX_EDGE);
                    rule.cells.push(cell);
                }
                rule.side = None;
            }
            "trhdr" => rule.header = true,
            "trleft" => rule.left = value.unwrap_or(0).clamp(-31_680, 0),
            "trrh" => {
                let height = value.unwrap_or(0);
                rule.height = RowLayout {
                    height: Some(height.unsigned_abs()).filter(|n| (1..=31_680).contains(n)),
                    exact: height < 0,
                    ..rule.height
                };
            }
            "trkeep" => rule.height.keep_together = true,
            "clmgf" => cell.across = Merge::First,
            "clmrg" => cell.across = Merge::Next,
            "clvmgf" => cell.down = Merge::First,
            "clvmrg" => cell.down = Merge::Next,
            "clvertalt" => cell.layout.vertical = VerticalAlign::Top,
            "clvertalc" => cell.layout.vertical = VerticalAlign::Center,
            "clvertalb" => cell.layout.vertical = VerticalAlign::Bottom,
            "clcbpat" => cell.layout.fill = color(),
            "clbrdrt" => rule.side = Some(0),
            "clbrdrr" => rule.side = Some(1),
            "clbrdrb" => rule.side = Some(2),
            "clbrdrl" => rule.side = Some(3),
            "brdrt" | "brdrb" | "brdrl" | "brdrr" | "brdrbtw" | "brdrbar" | "box" | "chbrdr"
            | "trbrdrt" | "trbrdrb" | "trbrdrl" | "trbrdrr" | "trbrdrh" | "trbrdrv" => {
                rule.side = None;
            }
            "brdrnone" | "brdrnil" => {
                if let Some(border) = border {
                    *border = None;
                }
            }
            "brdrw" => {
                if let Some(border) = border {
                    // Twips to eighths of a point.
                    let width = value.unwrap_or(0).clamp(0, 120) as u16;
                    border.get_or_insert(blank).width_eighth_pt = (width * 2 / 5).clamp(2, 48);
                }
            }
            "brdrcf" => {
                if let Some(border) = border {
                    border.get_or_insert(blank).color = color().unwrap_or_default();
                }
            }
            _ => {
                let style = match word {
                    "brdrs" | "brdrth" | "brdrhair" => BorderStyle::Single,
                    "brdrdb" | "brdrtriple" => BorderStyle::Double,
                    "brdrdot" => BorderStyle::Dotted,
                    "brdrdash" | "brdrdashsm" | "brdrdashd" | "brdrdashdd" => BorderStyle::Dashed,
                    _ => return false,
                };
                if let Some(border) = border {
                    border.get_or_insert(blank).style = style;
                }
            }
        }
        true
    }

    /// Open and end tables until this many are open.
    pub(super) fn settle(&mut self, depth: usize, out: &mut Builder) -> Result<()> {
        while self.open.len() > depth {
            let Some(mut grid) = self.open.pop() else {
                break;
            };
            grid.end_row(RowRule::default());
            match self.open.last_mut() {
                Some(outer) => outer.open.push(Piece::Table(grid)),
                None => emit(grid, out)?,
            }
        }
        while self.open.len() < depth {
            out.spend(size_of::<Grid>())?;
            self.open.push(Grid::default());
        }
        Ok(())
    }

    pub(super) fn paragraph(
        &mut self,
        depth: usize,
        paragraph: Paragraph,
        out: &mut Builder,
    ) -> Result<()> {
        self.settle(depth, out)?;
        out.spend(size_of::<Piece>())?;
        let Some(grid) = self.open.last_mut() else {
            return Err(Error::Unrepresentable);
        };
        // The format asks for a paragraph after an inner table even when nothing follows it.
        let filler = paragraph.is_empty() && matches!(grid.open.last(), Some(Piece::Table(_)));
        if !filler {
            grid.open.push(Piece::Paragraph(paragraph.into()));
        }
        Ok(())
    }

    pub(super) fn end_cell(&mut self, depth: usize, end: usize, out: &mut Builder) -> Result<()> {
        self.settle(depth, out)?;
        out.spend(size_of::<Placed>())?;
        if let Some(grid) = self.open.last_mut()
            && grid.cells.len() < MAX_CELLS
        {
            let content = std::mem::take(&mut grid.open);
            grid.cells.push((content, grid.end.min(end)..end));
            grid.end = end;
        }
        Ok(())
    }

    pub(super) fn end_row(&mut self, depth: usize, out: &mut Builder) -> Result<()> {
        self.settle(depth, out)?;
        let rule = self.rule(depth).clone();
        out.spend(size_of::<Row>() + rule.cells.len() * size_of::<CellRule>())?;
        if let Some(grid) = self.open.last_mut() {
            grid.end_row(rule);
        }
        Ok(())
    }
}

impl Grid {
    /// Without a definition of its own a cell gets an inch.
    fn end_row(&mut self, mut rule: RowRule) {
        let mut cells = std::mem::take(&mut self.cells);
        let open = std::mem::take(&mut self.open);
        if !open.is_empty() {
            cells.push((open, self.end..self.end));
        }
        if cells.is_empty() {
            return;
        }
        while rule.cells.len() < cells.len() {
            let last = rule.cells.last().map_or(0, |cell| cell.edge);
            rule.cells.push(CellRule {
                edge: (last + 1440).min(MAX_EDGE),
                ..CellRule::default()
            });
        }
        self.rows.push(Row { rule, cells });
    }
}

fn shows_something(content: &[Piece]) -> bool {
    content.iter().any(|piece| match piece {
        Piece::Paragraph(paragraph) => !paragraph.is_empty(),
        Piece::Table(_) => true,
    })
}

/// The right edges of all columns, with those that only differ by rounding taken together.
fn columns(rows: &[Row]) -> Vec<i32> {
    let mut edges: Vec<i32> = rows
        .iter()
        .flat_map(|row| row.rule.cells.iter().map(|cell| cell.edge))
        .collect();
    edges.sort_unstable();
    edges.dedup_by(|next, kept| *next - *kept <= SNAP);
    edges
}

fn emit(grid: Grid, out: &mut Builder) -> Result<()> {
    let edges = columns(&grid.rows);
    if edges.is_empty() {
        return Ok(());
    }
    let left = grid.rows.first().map_or(0, |row| row.rule.left);
    let mut layout = TableLayout {
        widths: edges
            .iter()
            .scan(left, |last, &edge| {
                let width = edge - *last;
                *last = edge;
                Some(u32::try_from(width).unwrap_or(0).min(31_680))
            })
            .collect(),
        ..TableLayout::default()
    };
    layout.header_rows = grid.rows.iter().take_while(|row| row.rule.header).count() as u32;
    let mut rows: Vec<Vec<Placed>> = Vec::new();
    // The cell above that reaches down, by its first column.
    let mut tall: HashMap<usize, (usize, usize)> = HashMap::new();
    for (index, row) in grid.rows.into_iter().enumerate() {
        if row.rule.height != RowLayout::default() {
            layout.rows.insert(index as u32, row.rule.height);
        }
        let mut reached = HashMap::new();
        let mut placed = Vec::new();
        for cell in across(row, &edges) {
            if cell.down == Merge::Next
                && let Some(&(top, number)) = tall.get(&cell.first)
                && rows[top][number].columns == cell.columns
            {
                // The builder leaves the columns of the taller cell out of this row.
                let above: &mut Placed = &mut rows[top][number];
                above.rows += 1;
                reached.insert(cell.first, (top, number));
                above.join(cell.content);
                continue;
            }
            if cell.down == Merge::First {
                reached.insert(cell.first, (index, placed.len()));
            }
            placed.push(cell);
        }
        tall = reached;
        rows.push(placed);
    }
    if !out.open_table(layout) {
        let source = rows
            .iter()
            .flatten()
            .next()
            .map_or(0..0, |cell| cell.source.clone());
        out.lose("table", source, ConversionEffect::Flatten)?;
        for cell in rows.into_iter().flatten() {
            contents(cell.content, out)?;
        }
        return Ok(());
    }
    for row in rows {
        out.open_row()?;
        for cell in row {
            out.open_cell(
                cell.rows,
                cell.columns,
                cell.layout,
                cell.source,
                SheetCell::default(),
            )?;
            contents(cell.content, out)?;
        }
    }
    out.close_cell();
    out.close_table()?;
    Ok(())
}

/// The cells of a row at their columns, with those merged to the right joined.
fn across(row: Row, edges: &[i32]) -> Vec<Placed> {
    let mut placed: Vec<Placed> = Vec::new();
    let mut first = 0;
    let mut contents = row.cells.into_iter();
    for rule in row.rule.cells {
        let end = edges.partition_point(|&edge| edge <= rule.edge).max(first);
        let columns = (end - first) as u32;
        let (content, source) = contents.next().unwrap_or((Vec::new(), 0..0));
        match placed.last_mut() {
            Some(last) if columns == 0 || rule.across == Merge::Next => {
                last.columns += columns;
                last.join(content);
            }
            _ => placed.push(Placed {
                first,
                rows: 1,
                columns: columns.max(1),
                down: rule.down,
                layout: rule.layout,
                content,
                source,
            }),
        }
        first = end;
    }
    placed
}

fn contents(content: Vec<Piece>, out: &mut Builder) -> Result<()> {
    for piece in content {
        match piece {
            Piece::Paragraph(paragraph) => drop(out.paragraph(*paragraph)?),
            Piece::Table(grid) => emit(grid, out)?,
        }
    }
    Ok(())
}
