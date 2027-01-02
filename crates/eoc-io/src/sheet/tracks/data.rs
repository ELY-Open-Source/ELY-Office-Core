use std::ops::Range;
use std::rc::Rc;

use eoc_model::{CellDirection, EMU_PER_LOGICAL_PX, EMU_PER_PT, GridTracks, WorksheetGrid};
use roxmltree::Node;

use super::outline::{Outline, summary_after};
use super::{COLUMNS, Formats, ROWS, child, children, column, column_emu, flag, number, row_style};
use crate::sheet::{cells, rows_from};
use crate::xml::blocks::Blocks;
use crate::{Error, MAX_EXPANDED_BYTES, Result, xml};

pub(super) fn height(text: &str) -> Result<u64> {
    let points = xml::finite_number(text)?;
    let emu = (points * EMU_PER_PT as f64).round();
    if points < 0. || emu > i64::MAX as f64 {
        return Err(Error::InvalidXml);
    }
    Ok(emu as u64)
}

/// The width of a column in a sheet that names none.
const STANDARD: &str = "9.140625";

/// How the file says that a column has the standard width.
pub(super) struct Standard {
    own: Option<String>,
    digits: u32,
}

impl Standard {
    pub fn new(sheet: Node<'_, '_>) -> Result<Self> {
        let node = child(sheet, "sheetFormatPr")?;
        let digits = node.and_then(|node| node.attribute("baseColWidth"));
        Ok(Self {
            own: node
                .and_then(|node| node.attribute("defaultColWidth"))
                .map(str::to_owned),
            digits: digits.map(number).transpose()?.unwrap_or(8),
        })
    }

    pub fn text(&self) -> &str {
        self.own.as_deref().unwrap_or(STANDARD)
    }

    /// Excel rounds the standard width up to eight pixels and writes it in digits of the default font,
    /// so the number depends on the font and the screen.
    fn is(&self, width: &str) -> Result<bool> {
        if let Some(own) = &self.own {
            return Ok(
                column_emu(xml::finite_number(own)?) == column_emu(xml::finite_number(width)?)
            );
        }
        let parts = xml::finite_number(width)? * 256.;
        let base = self.digits.min(COLUMNS);
        Ok((5..=40).any(|digit| {
            let pixels = (base * digit + 5).next_multiple_of(8);
            parts == f64::from(pixels * 256 / digit)
        }))
    }

    /// Whether Excel wrote the width only because the column has other settings.
    pub fn names(&self, column: Node<'_, '_>) -> Result<bool> {
        match column.attribute("width") {
            Some(width) if flag(column, "customWidth")? != Some(true) => self.is(width),
            _ => Ok(false),
        }
    }
}

fn width(text: &str) -> Result<u64> {
    let width = xml::finite_number(text)?;
    if width == 0. {
        Ok(0)
    } else {
        column_emu(width)
    }
}

fn defaults(sheet: Node<'_, '_>, grid: &mut WorksheetGrid) -> Result<bool> {
    let Some(node) = child(sheet, "sheetFormatPr")? else {
        return Ok(false);
    };
    let rows = node.attribute("defaultRowHeight").map(height).transpose()?;
    // Without customHeight the value only tells the height of the default font, which Excel measures.
    if let Some(size) = rows
        && size > 0
        && flag(node, "customHeight")? == Some(true)
    {
        grid.rows.set_default_size(Some(size))?;
    }
    let cols = match node.attribute("defaultColWidth") {
        Some(value) => Some(width(value)?),
        None => node
            .attribute("baseColWidth")
            .map(number)
            .transpose()?
            .map(|n| (u64::from(n) * 7 + 5) * EMU_PER_LOGICAL_PX as u64),
    };
    match cols {
        Some(0) => grid.columns.set_hidden(0..COLUMNS, true)?,
        Some(n) => grid.columns.set_default_size(Some(n))?,
        None => {}
    }
    Ok(flag(node, "zeroHeight")?.unwrap_or(false) || rows == Some(0))
}

/// Columns come with the standard width of their sheet.
fn track(
    node: Node<'_, '_>,
    range: Range<u32>,
    tracks: &mut GridTracks,
    standard: Option<&Standard>,
) -> Result<()> {
    let row = standard.is_none();
    let size = if row {
        node.attribute("ht").map(height)
    } else {
        node.attribute("width").map(width)
    }
    .transpose()?;
    let usual = standard.is_some_and(|_| size.is_some() && size == tracks.default_size())
        && flag(node, "customWidth")? != Some(true);
    let usual = usual || standard.map(|own| own.names(node)).transpose()? == Some(true);
    if let Some(n) = size.filter(|&n| n > 0 && !usual) {
        tracks.set_size(range.clone(), Some(n))?;
        if row && flag(node, "customHeight")? != Some(true) {
            tracks.set_fitted(range.clone())?;
        }
    }
    let hidden = flag(node, "hidden")?.unwrap_or(false) || size == Some(0);
    if hidden || tracks.is_hidden(range.start) {
        tracks.set_hidden(range, hidden)?;
    }
    Ok(())
}

#[derive(Clone, Copy, Eq, PartialEq, Default)]
struct Effects {
    code: Option<u32>,
    wrap: bool,
    bold: bool,
    unlocked: bool,
    concealed: bool,
    direction: Option<CellDirection>,
    look: Option<u32>,
}

impl Effects {
    fn get(formats: &Formats<'_>, s: u32) -> Self {
        Self {
            code: formats.numbers.key(s),
            wrap: formats.wrapped.contains(&s),
            bold: formats.bold.contains(&s),
            unlocked: formats.unlocked.contains(&s),
            concealed: formats.concealed.contains(&s),
            direction: formats.directions.get(&s).copied(),
            look: formats.looks.key(s),
        }
    }

    fn apply(
        self,
        grid: &mut WorksheetGrid,
        formats: &Formats<'_>,
        rows: Range<u32>,
        cols: Range<u32>,
        budget: &mut usize,
    ) -> Result<()> {
        if rows.is_empty() || cols.is_empty() || self == Self::default() {
            return Ok(());
        }
        *budget = budget.checked_sub(1).ok_or(Error::Limit)?;
        if let Some(id) = self.code {
            grid.set_number_format(rows.clone(), cols.clone(), formats.numbers.code(id))?;
        }
        if self.bold {
            grid.set_bold(rows.clone(), cols.clone(), true)?;
        }
        if self.wrap {
            grid.set_wrap(rows.clone(), cols.clone(), true)?;
        }
        if self.unlocked {
            grid.set_locked(rows.clone(), cols.clone(), false)?;
        }
        if self.concealed {
            grid.set_concealed(rows.clone(), cols.clone(), true)?;
        }
        if let Some(look) = self.look.and_then(|key| formats.looks.get(key)) {
            grid.set_look(rows.clone(), cols.clone(), Some(look.clone()))?;
        }
        if let Some(direction) = self.direction {
            grid.set_direction(rows, cols, direction)?;
        }
        Ok(())
    }
}

type Runs = Vec<(Range<u32>, Effects)>;

fn push(runs: &mut Runs, range: Range<u32>, value: Effects) {
    if range.is_empty() {
        return;
    }
    if let Some((last, old)) = runs.last_mut()
        && *old == value
        && last.end == range.start
    {
        last.end = range.end;
    } else {
        runs.push((range, value));
    }
}

/// Consecutive rows with the same formats form one band.
#[derive(Default)]
struct Styles {
    columns: Rc<Runs>,
    band: Rc<Runs>,
    first: u32,
    next: u32,
    budget: usize,
}

impl Styles {
    fn change(
        &mut self,
        grid: &mut WorksheetGrid,
        formats: &Formats<'_>,
        at: u32,
        band: Rc<Runs>,
    ) -> Result<()> {
        if Rc::ptr_eq(&self.band, &band) || self.band == band {
            return Ok(());
        }
        self.flush(grid, formats, at)?;
        self.band = band;
        Ok(())
    }

    fn flush(&mut self, grid: &mut WorksheetGrid, formats: &Formats<'_>, end: u32) -> Result<()> {
        if self.first < end {
            for (range, value) in self.band.iter() {
                let rows = self.first..end;
                value.apply(grid, formats, rows, range.clone(), &mut self.budget)?;
            }
        }
        self.first = end;
        Ok(())
    }

    fn row(
        &mut self,
        grid: &mut WorksheetGrid,
        formats: &Formats<'_>,
        r: u32,
        node: Node<'_, '_>,
        assign: &mut impl FnMut(u32, u32, &str) -> Result<()>,
    ) -> Result<()> {
        let style = row_style(node)?.map(|s| Effects::get(formats, s));
        let mut exceptions = Vec::<(u32, Effects)>::new();
        for cell in cells(node, r) {
            let (c, cell) = cell?;
            let mut value = Effects::get(
                formats,
                cell.attribute("s").map(number).transpose()?.unwrap_or(0),
            );
            let inherited = style.unwrap_or_else(|| {
                let at = self.columns.partition_point(|(range, _)| range.end <= c);
                self.columns[at].1
            });
            // The grid repeats the track's code. A cell with another code keeps it on the cell.
            let own = value.code;
            value.code = own.and(inherited.code);
            if own != value.code
                && let Some(code) = own.and_then(|id| formats.numbers.code(id))
            {
                assign(r, c, code)?;
            }
            if value != inherited {
                exceptions.push((c, value));
            }
        }
        if r > self.next {
            self.change(grid, formats, self.next, self.columns.clone())?;
        }
        self.next = r + 1;
        if exceptions.is_empty() && style.is_none() {
            return self.change(grid, formats, r, self.columns.clone());
        }
        let single = [(0..COLUMNS, style.unwrap_or_default())];
        let columns = if style.is_some() {
            &single[..]
        } else {
            &self.columns[..]
        };
        let mut exceptions = exceptions.into_iter().peekable();
        let mut runs = Runs::new();
        for (range, value) in columns {
            let mut from = range.start;
            while let Some(&(col, other)) = exceptions.peek()
                && col < range.end
            {
                push(&mut runs, from..col, *value);
                push(&mut runs, col..col + 1, other);
                from = col + 1;
                exceptions.next();
            }
            push(&mut runs, from..range.end, *value);
        }
        self.change(grid, formats, r, Rc::new(runs))
    }

    fn finish(&mut self, grid: &mut WorksheetGrid, formats: &Formats<'_>) -> Result<()> {
        if self.next < ROWS {
            self.change(grid, formats, self.next, self.columns.clone())?;
        }
        self.flush(grid, formats, ROWS)
    }
}

/// Rows accumulate over the blocks of one worksheet, in order.
pub(in crate::sheet) struct Reader {
    grid: WorksheetGrid,
    outline: Outline,
    styles: Styles,
}

impl Reader {
    /// Formats must hold the default and column styles of this sheet.
    pub fn new(sheet: Node<'_, '_>, formats: Option<&Formats<'_>>) -> Result<Self> {
        let mut grid = WorksheetGrid::default();
        let zero = defaults(sheet, &mut grid)?;
        let standard = Standard::new(sheet)?;
        if zero {
            grid.rows.set_hidden(0..ROWS, true)?;
        }
        let mut styles = Styles {
            budget: MAX_EXPANDED_BYTES / 96,
            ..Styles::default()
        };
        let mut outline = Outline::default();
        let mut runs = Runs::new();
        let mut end = 0;
        for list in children(sheet, "cols") {
            for node in children(list, "col") {
                let range = column(node)?;
                if range.start < end {
                    return Err(Error::InvalidXml);
                }
                track(node, range.clone(), &mut grid.columns, Some(&standard))?;
                outline.record(node, range.clone())?;
                if let Some(formats) = formats {
                    let s = node
                        .attribute("style")
                        .map(number)
                        .transpose()?
                        .unwrap_or(0);
                    push(&mut runs, end..range.start, Effects::get(formats, 0));
                    push(&mut runs, range.clone(), Effects::get(formats, s));
                }
                end = range.end;
            }
        }
        outline.finish(&mut grid.columns, summary_after(sheet, false)?)?;
        if let Some(formats) = formats {
            push(&mut runs, end..COLUMNS, Effects::get(formats, 0));
            styles.columns = Rc::new(runs);
            styles.band = styles.columns.clone();
        }
        Ok(Self {
            grid,
            outline: Outline::default(),
            styles,
        })
    }

    /// Reads one block. Assign receives number codes that the tracks do not supply.
    pub fn rows(
        &mut self,
        sheet: Node<'_, '_>,
        first: u32,
        formats: Option<&Formats<'_>>,
        mut assign: impl FnMut(u32, u32, &str) -> Result<()>,
    ) -> Result<u32> {
        let mut next = first;
        let data = child(sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
        for item in rows_from(data, first) {
            let (r, row) = item?;
            next = r + 1;
            track(row, r..r + 1, &mut self.grid.rows, None)?;
            self.outline.record(row, r..r + 1)?;
            if let Some(formats) = formats {
                self.styles
                    .row(&mut self.grid, formats, r, row, &mut assign)?;
            }
        }
        Ok(next)
    }

    pub fn finish(
        mut self,
        sheet: Node<'_, '_>,
        formats: Option<&Formats<'_>>,
    ) -> Result<WorksheetGrid> {
        self.outline
            .finish(&mut self.grid.rows, summary_after(sheet, true)?)?;
        if let Some(formats) = formats {
            self.styles.finish(&mut self.grid, formats)?;
        }
        Ok(self.grid)
    }
}

pub(super) fn geometry(body: &Blocks<'_>, sheet: Node<'_, '_>) -> Result<WorksheetGrid> {
    let mut reader = Reader::new(sheet, None)?;
    body.visit("", sheet, |rows, first, _| {
        reader.rows(rows, first, None, |_, _, _| Ok(()))
    })?;
    reader.finish(sheet, None)
}
