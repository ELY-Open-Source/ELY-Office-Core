//! MS-XLS §§2.4.53, 2.4.87, 2.4.89, 2.4.189, 2.4.221, 2.4.346 and 2.4.353.
use std::collections::BTreeMap;
use std::ops::Range;

use eoc_model::{CellDirection, EMU_PER_TWIP, GridTracks, Table, WorksheetGrid};

use super::{Error, Result, charge, check, protection, word};

#[derive(Clone, Copy)]
pub(super) struct Format {
    pub ifmt: u16,
    style: bool,
    locked: bool,
    concealed: bool,
    wrapped: bool,
    direction: Option<CellDirection>,
    /// Turned by an angle that a cell of the grid cannot have.
    tilted: bool,
}

impl Format {
    pub(super) fn parse(data: &[u8]) -> Result<Self> {
        check(data.len() == 20 && data[8] >> 6 != 3)?;
        let direction = match data[7] {
            0 => match data[8] >> 6 {
                1 => Some(CellDirection::LeftToRight),
                2 => Some(CellDirection::RightToLeft),
                _ => None,
            },
            90 => Some(CellDirection::BottomToTop),
            180 | 255 => Some(CellDirection::TopToBottom),
            1..=179 => None,
            _ => return Err(Error::InvalidPackage),
        };
        Ok(Self {
            ifmt: word(data, 2)?,
            style: data[4] & 4 != 0,
            locked: data[4] & 1 != 0,
            concealed: data[4] & 2 != 0,
            wrapped: data[6] & 8 != 0,
            direction,
            tilted: !matches!(data[7], 0 | 90 | 180 | 255),
        })
    }
}

#[derive(Default)]
struct Outline(BTreeMap<u32, (u8, bool)>);

impl Outline {
    fn insert(&mut self, row: u32, level: u8, summary: bool, remaining: &mut usize) -> Result<()> {
        charge(remaining, size_of::<(u32, (u8, bool))>() + 32)?;
        check(self.0.insert(row, (level, summary)).is_none())
    }

    fn apply(&self, tracks: &mut GridTracks, following: bool) -> Result<()> {
        let highest = self.0.values().map(|&(level, _)| level).max().unwrap_or(0);
        for level in 1..=highest {
            let mut members = self
                .0
                .iter()
                .filter_map(|(&at, &(l, _))| (l >= level).then_some(at))
                .peekable();
            while let Some(start) = members.next() {
                let mut end = start + 1;
                while members.next_if_eq(&end).is_some() {
                    end += 1;
                }
                let summary = if following {
                    Some(end)
                } else {
                    start.checked_sub(1)
                };
                let collapsed = summary
                    .and_then(|at| self.0.get(&at))
                    .is_some_and(|&(n, flag)| flag && n + 1 == level);
                tracks.set_group(start..end, Some(collapsed))?;
                if collapsed {
                    tracks.set_hidden(start..end, false)?;
                }
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct View {
    grid: WorksheetGrid,
    row_xf: BTreeMap<u32, u16>,
    column_xf: BTreeMap<u32, u16>,
    rows: Outline,
    columns: Outline,
    default_height: bool,
    default_width: bool,
    frozen: Option<bool>,
    pane: bool,
}

fn twips(value: u16) -> u64 {
    u64::from(value) * EMU_PER_TWIP as u64
}

fn width(tracks: &mut GridTracks, range: Range<u32>, chars: f64, hidden: bool) -> Result<()> {
    let size = if chars == 0.0 {
        0
    } else {
        // The layout knows no default font of this format, so columns are whole pixels.
        let pixel = eoc_model::EMU_PER_LOGICAL_PX as u64;
        (crate::sheet::column_emu(chars)? + pixel / 2) / pixel * pixel
    };
    if size > 0 {
        tracks.set_size(range.clone(), Some(size))?;
    }
    tracks.set_hidden(range, hidden || size == 0)?;
    Ok(())
}

impl View {
    fn format(
        &mut self,
        rows: Range<u32>,
        cols: Range<u32>,
        xf: u16,
        formats: &[Format],
        remaining: &mut usize,
    ) -> Result<()> {
        // IXFCell zero is the explicit sentinel for no cell format.
        if xf == 0 {
            return Ok(());
        }
        let format = formats.get(usize::from(xf)).ok_or(Error::InvalidPackage)?;
        check(xf >= 15 && !format.style)?;
        if format.tilted {
            return Err(Error::Unrepresentable);
        }
        let (r, c) = (rows.start, cols.start);
        let range = rows.len() != 1 || cols.len() != 1;
        if range || self.grid.is_locked(r, c) != format.locked {
            charge(remaining, 24)?;
            self.grid
                .set_locked(rows.clone(), cols.clone(), format.locked)?;
        }
        if range || self.grid.is_concealed(r, c) != format.concealed {
            charge(remaining, 24)?;
            self.grid
                .set_concealed(rows.clone(), cols.clone(), format.concealed)?;
        }
        if range || self.grid.is_wrapped(r, c) != format.wrapped {
            charge(remaining, 24)?;
            self.grid
                .set_wrap(rows.clone(), cols.clone(), format.wrapped)?;
        }
        if range || self.grid.stated_direction(r, c) != format.direction {
            charge(remaining, 24)?;
            self.grid.set_direction(rows, cols, format.direction)?;
        }
        Ok(())
    }

    pub(super) fn cell(
        &mut self,
        row: u32,
        col: u32,
        xf: u16,
        formats: &[Format],
        remaining: &mut usize,
    ) -> Result<u16> {
        self.format(row..row + 1, col..col + 1, xf, formats, remaining)?;
        // MS-XLS §§2.1.7.20.6, 2.5.168 and 2.5.282. Only populated coordinates need a code.
        let selected = if xf == 0 {
            self.row_xf
                .get(&row)
                .or_else(|| self.column_xf.get(&col))
                .copied()
                .unwrap_or(15)
        } else {
            xf
        };
        Ok(formats
            .get(usize::from(selected))
            .map_or(0, |format| format.ifmt))
    }

    pub(super) fn record(
        &mut self,
        kind: u16,
        data: &[u8],
        formats: Option<&[Format]>,
        remaining: &mut usize,
    ) -> Result<()> {
        match kind {
            0x0012 | 0x0063 | 0x00dd => protection(data)?,
            0x0225 => {
                check(
                    !self.default_height && self.rows.0.is_empty() && matches!(data.len(), 2 | 4),
                )?;
                self.default_height = true;
                let hidden = data[0] & 2 != 0;
                let height = if data.len() == 4 { word(data, 2)? } else { 0 };
                check(height <= 8179 && (height > 0 || hidden))?;
                if height > 0 {
                    self.grid.rows.set_size(0..65536, Some(twips(height)))?;
                }
                self.grid.rows.set_hidden(0..65536, hidden)?;
            }
            0x0055 => {
                check(!self.default_width && self.columns.0.is_empty() && data.len() == 2)?;
                self.default_width = true;
                let chars = word(data, 0)?;
                check(chars <= 255)?;
                width(&mut self.grid.columns, 0..256, f64::from(chars), false)?;
            }
            0x0208 => {
                check(data.len() == 16)?;
                let row = u32::from(word(data, 0)?);
                let first = word(data, 2)?;
                let end = word(data, 4)?;
                let height = word(data, 6)?;
                check(first <= 255 && first <= end && end <= 256 && (2..=8192).contains(&height))?;
                let flags = data[12];
                self.rows
                    .insert(row, flags & 7, flags & 0x10 != 0, remaining)?;
                self.grid.rows.set_size(row..row + 1, Some(twips(height)))?;
                self.grid.rows.set_hidden(row..row + 1, flags & 0x20 != 0)?;
                if flags & 0x80 != 0
                    && let Some(formats) = formats
                {
                    let xf = word(data, 14)? & 0x0fff;
                    if xf != 0 {
                        charge(remaining, size_of::<(u32, u16)>() + 32)?;
                        self.row_xf.insert(row, xf);
                    }
                    self.format(row..row + 1, 0..256, xf, formats, remaining)?;
                }
            }
            0x007d => {
                check(data.len() == 12)?;
                let first = u32::from(word(data, 0)?);
                let last = u32::from(word(data, 2)?);
                check(first <= last && last <= 256)?;
                let flags = word(data, 8)?;
                let cols = first..(last + 1).min(256);
                for col in cols.clone() {
                    self.columns.insert(
                        col,
                        ((flags >> 8) & 7) as u8,
                        flags & 0x1000 != 0,
                        remaining,
                    )?;
                }
                if !cols.is_empty() {
                    let chars = f64::from(word(data, 4)?) / 256.0;
                    width(&mut self.grid.columns, cols.clone(), chars, flags & 1 != 0)?;
                    if let Some(formats) = formats {
                        let xf = word(data, 6)?;
                        if xf != 0 {
                            charge(remaining, cols.len() * (size_of::<(u32, u16)>() + 32))?;
                            self.column_xf.extend(cols.clone().map(|col| (col, xf)));
                        }
                        self.format(0..65536, cols, xf, formats, remaining)?;
                    }
                }
            }
            0x023e => {
                check(data.len() == 18)?;
                if self.frozen.is_some() {
                    return Err(Error::Unrepresentable);
                }
                self.frozen = Some(data[0] & 8 != 0);
                self.grid.rtl = data[0] & 0x40 != 0;
            }
            0x0041 => {
                check(!self.pane && data.len() == 10 && word(data, 6)? <= 255 && data[8] < 4)?;
                self.pane = true;
                let (x, y) = (word(data, 0)?, word(data, 2)?);
                if self.frozen.ok_or(Error::InvalidPackage)? {
                    check(x <= 255)?;
                    self.grid.freeze(u32::from(y), u32::from(x))?;
                } else {
                    check(x <= 32767 && y <= 32767)?;
                    self.grid.split(twips(x), twips(y))?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn resolved(mut self, flags: u16) -> Result<WorksheetGrid> {
        check(self.frozen != Some(true) || self.pane)?;
        self.rows.apply(&mut self.grid.rows, flags & 0x40 != 0)?;
        self.columns
            .apply(&mut self.grid.columns, flags & 0x80 != 0)?;
        Ok(self.grid)
    }

    pub(super) fn finish(self, table: &mut Table, flags: u16) -> Result<()> {
        let grid = self.resolved(flags)?;
        if grid != WorksheetGrid::default() {
            grid.validate(table.rows(), table.columns())?;
            *table.grid_mut() = grid;
        }
        Ok(())
    }
}

// A later summary row can collapse earlier records. Resolve tracks before consuming any cell cache.
pub(super) fn projection(
    input: &super::Records<'_>,
    remaining: &mut usize,
) -> Result<crate::merge::Projection> {
    let mut records = super::Records { rest: input.rest };
    let mut view = View::default();
    let mut flags = None;
    loop {
        match records.read()? {
            (super::EOF, _) => break,
            (super::BOF, data) => records.chart(data)?,
            (super::WS_BOOL, data) => {
                check(flags.is_none() && data.len() == 2)?;
                flags = Some(word(data, 0)?);
            }
            (kind @ (0x0225 | 0x0055 | 0x0208 | 0x007d), data) => {
                view.record(kind, data, None, remaining)?;
            }
            _ => {}
        }
    }
    let grid = view.resolved(flags.ok_or(Error::InvalidPackage)?)?;
    Ok(crate::merge::Projection::new(&grid))
}
