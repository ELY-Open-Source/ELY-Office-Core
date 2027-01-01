use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use eoc_model::{
    CellDirection, CellLook, EMU_PER_LOGICAL_PX, EMU_PER_PT, GridTracks, WorksheetGrid,
};
use roxmltree::Node;

use super::outline::{Outline, summary_after};
use super::{COLUMNS, Formats, ROWS, child, children, column, column_emu, flag, number, row_style};
use crate::sheet::{cells, rows};
use crate::{Error, MAX_EXPANDED_BYTES, Result, xml};

pub(super) fn height(text: &str) -> Result<u64> {
    let points = xml::finite_number(text)?;
    let emu = (points * EMU_PER_PT as f64).round();
    if points < 0. || emu > i64::MAX as f64 {
        return Err(Error::InvalidXml);
    }
    Ok(emu as u64)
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
    if let Some(size) = rows
        && size > 0
        && (size != 15 * EMU_PER_PT as u64 || flag(node, "customHeight")? == Some(true))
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

fn track(node: Node<'_, '_>, range: Range<u32>, tracks: &mut GridTracks, row: bool) -> Result<()> {
    let size = if row {
        node.attribute("ht").map(height)
    } else {
        node.attribute("width").map(width)
    }
    .transpose()?;
    if let Some(n) = size.filter(|&n| n > 0) {
        tracks.set_size(range.clone(), Some(n))?;
    }
    let hidden = flag(node, "hidden")?.unwrap_or(false) || size == Some(0);
    if hidden || tracks.is_hidden(range.start) {
        tracks.set_hidden(range, hidden)?;
    }
    Ok(())
}

#[derive(Clone, Copy, Eq, PartialEq, Default)]
struct Effects<'a> {
    code: Option<&'a str>,
    wrap: bool,
    bold: bool,
    unlocked: bool,
    direction: CellDirection,
    look: Option<&'a Arc<CellLook>>,
}

impl<'a> Effects<'a> {
    fn get(formats: &'a Formats<'_>, s: u32) -> Self {
        Self {
            code: formats.numbers.code(formats.numbers.id(s)),
            wrap: formats.wrapped.contains(&s),
            bold: formats.bold.contains(&s),
            unlocked: formats.unlocked.contains(&s),
            direction: formats.directions.get(&s).copied().unwrap_or_default(),
            look: formats.looks.get(s),
        }
    }

    fn apply(
        self,
        grid: &mut WorksheetGrid,
        rows: Range<u32>,
        cols: Range<u32>,
        budget: &mut usize,
    ) -> Result<()> {
        if rows.is_empty() || cols.is_empty() || self == Self::default() {
            return Ok(());
        }
        *budget = budget.checked_sub(1).ok_or(Error::Limit)?;
        if self.code.is_some() {
            grid.set_number_format(rows.clone(), cols.clone(), self.code)?;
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
        if let Some(look) = self.look {
            grid.set_look(rows.clone(), cols.clone(), Some(look.clone()))?;
        }
        if self.direction != CellDirection::default() {
            grid.set_direction(rows, cols, self.direction)?;
        }
        Ok(())
    }
}

type Runs<'a> = Vec<(Range<u32>, Effects<'a>)>;

fn push<'a>(runs: &mut Runs<'a>, range: Range<u32>, value: Effects<'a>) {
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
struct Styles<'a> {
    columns: Rc<Runs<'a>>,
    band: Rc<Runs<'a>>,
    first: u32,
    next: u32,
    budget: usize,
}

impl<'a> Styles<'a> {
    fn change(&mut self, grid: &mut WorksheetGrid, at: u32, band: Rc<Runs<'a>>) -> Result<()> {
        if Rc::ptr_eq(&self.band, &band) || self.band == band {
            return Ok(());
        }
        self.flush(grid, at)?;
        self.band = band;
        Ok(())
    }

    fn flush(&mut self, grid: &mut WorksheetGrid, end: u32) -> Result<()> {
        if self.first < end {
            for (range, value) in self.band.iter() {
                value.apply(grid, self.first..end, range.clone(), &mut self.budget)?;
            }
        }
        self.first = end;
        Ok(())
    }

    fn row(
        &mut self,
        grid: &mut WorksheetGrid,
        formats: &'a Formats<'_>,
        r: u32,
        node: Node<'_, '_>,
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
            value.code = value.code.and(inherited.code);
            if value != inherited {
                exceptions.push((c, value));
            }
        }
        if r > self.next {
            self.change(grid, self.next, self.columns.clone())?;
        }
        self.next = r + 1;
        if exceptions.is_empty() && style.is_none() {
            return self.change(grid, r, self.columns.clone());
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
        self.change(grid, r, Rc::new(runs))
    }

    fn finish(&mut self, grid: &mut WorksheetGrid) -> Result<()> {
        if self.next < ROWS {
            self.change(grid, self.next, self.columns.clone())?;
        }
        self.flush(grid, ROWS)
    }
}

pub(super) fn read(sheet: Node<'_, '_>, formats: Option<&Formats<'_>>) -> Result<WorksheetGrid> {
    let mut grid = WorksheetGrid::default();
    let zero = defaults(sheet, &mut grid)?;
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
            track(node, range.clone(), &mut grid.columns, false)?;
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
    let mut outline = Outline::default();
    let data = child(sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
    for item in rows(data) {
        let (r, row) = item?;
        track(row, r..r + 1, &mut grid.rows, true)?;
        outline.record(row, r..r + 1)?;
        if let Some(formats) = formats {
            styles.row(&mut grid, formats, r, row)?;
        }
    }
    outline.finish(&mut grid.rows, summary_after(sheet, true)?)?;
    styles.finish(&mut grid)?;
    Ok(grid)
}
