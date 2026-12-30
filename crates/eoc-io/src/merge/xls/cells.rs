//! MS-XLS §§2.1.7.20.6, 2.4.90, 2.4.127, 2.5.133 and 2.5.217.
use std::collections::BTreeMap;
use std::ops::Range;

use eoc_model::{Cell, CellValue, Table, TableError};

use super::{
    Error, Globals, Records, Result, charge, check, dword, field, formula, grid, strings, word,
};
use crate::merge::Projection;

const DIMENSIONS: u16 = 0x0200;
const BLANK: u16 = 0x0201;
const MUL_BLANK: u16 = 0x00be;
const MERGE_CELLS: u16 = 0x00e5;
const NUMBER: u16 = 0x0203;
const BOOL_ERR: u16 = 0x0205;
const RK: u16 = 0x027e;
const MUL_RK: u16 = 0x00bd;
const FORMULA: u16 = 0x0006;
const STRING: u16 = 0x0207;
const LABEL_SST: u16 = 0x00fd;
const LABEL: u16 = 0x0204;
const UNCALCED: u16 = 0x005e;

pub(super) fn number(value: f64) -> Result<f64> {
    check(value.is_finite() && !value.is_subnormal() && value.to_bits() != (-0.0_f64).to_bits())?;
    Ok(value)
}

fn rk(raw: u32) -> Result<CellValue> {
    let n = if raw & 2 == 0 {
        f64::from_bits(u64::from(raw & !3) << 32)
    } else {
        f64::from((raw as i32) >> 2)
    };
    Ok(CellValue::Number(number(if raw & 1 == 0 {
        n
    } else {
        n / 100.0
    })?))
}

pub(super) fn boolean(n: u8) -> Result<bool> {
    check(n <= 1)?;
    Ok(n == 1)
}

pub(super) fn error(n: u8) -> Result<&'static str> {
    match n {
        0x00 => Ok("#NULL!"),
        0x07 => Ok("#DIV/0!"),
        0x0f => Ok("#VALUE!"),
        0x17 => Ok("#REF!"),
        0x1d => Ok("#NAME?"),
        0x24 => Ok("#NUM!"),
        0x2a => Ok("#N/A"),
        _ => Err(Error::InvalidPackage),
    }
}

fn cached<'a>(data: &'a [u8], records: &mut Records<'a>, complete: bool) -> Result<CellValue> {
    let length = usize::from(word(data, 20)?);
    check(length > 0 && 22 + length <= data.len())?;
    let value = field::<8>(data, 6)?;
    if value[6..] != [0xff, 0xff] {
        return Ok(CellValue::Number(number(f64::from_le_bytes(value))?));
    }
    match value[0] {
        0 => {
            if !complete && matches!(records.upcoming()?, 0x0221 | 0x0236 | 0x04bc) {
                records.read()?;
            }
            if records.upcoming()? != STRING {
                return Err(Error::Unrepresentable);
            }
            let (_, text) = records.read()?;
            Ok(CellValue::Text(strings::single(text, records)?))
        }
        1 => Ok(CellValue::Boolean(boolean(value[2])?)),
        2 => Ok(CellValue::Error(error(value[2])?.into())),
        3 => Ok(CellValue::Blank),
        _ => Err(Error::InvalidPackage),
    }
}

// Each touched BIFF row uses four words, even when the last cell is IV65536.
type Mask = BTreeMap<u32, [u64; 4]>;

fn mark(mask: &mut Mask, row: u32, left: u32, right: u32, remaining: &mut usize) -> Result<()> {
    let bits = match mask.entry(row) {
        std::collections::btree_map::Entry::Vacant(slot) => {
            charge(remaining, size_of::<(u32, [u64; 4])>())?;
            slot.insert([0; 4])
        }
        std::collections::btree_map::Entry::Occupied(slot) => slot.into_mut(),
    };
    for block in left / 64..=right / 64 {
        let start = left.saturating_sub(block * 64);
        let end = (right - block * 64).min(63);
        let span = (u64::MAX << start) & (u64::MAX >> (63 - end));
        let slot = &mut bits[block as usize];
        check(*slot & span == 0)?;
        *slot |= span;
    }
    Ok(())
}

struct Grid {
    table: Table,
    rows: Range<u32>,
    columns: Range<u32>,
    seen: Mask,
    covered: Mask,
    merges: Vec<[u32; 4]>,
    blank_codes: Vec<((u32, u32), String)>,
}

impl Grid {
    fn new(data: &[u8], complete: bool) -> Result<Self> {
        check(data.len() == 14)?;
        let rows = dword(data, 0)?..dword(data, 4)?;
        let columns = u32::from(word(data, 8)?)..u32::from(word(data, 10)?);
        check(
            rows.start < 65536 && columns.start < 256 && rows.end <= 65536 && columns.end <= 256,
        )?;
        if rows.end == 0 && columns.end == 0 {
            if !complete {
                return Err(Error::InvalidRange);
            }
        } else {
            check(!rows.is_empty() && !columns.is_empty())?;
        }
        let table = if complete {
            Table::new(crate::sheet::ROWS, crate::sheet::COLUMNS)?
        } else {
            Table::new(rows.end, columns.end)?
        };
        Ok(Self {
            table,
            rows,
            columns,
            seen: Mask::new(),
            covered: Mask::new(),
            merges: Vec::new(),
            blank_codes: Vec::new(),
        })
    }

    // MS-XLS §§2.4.168, 2.5.208, 2.5.231 and 2.5.54 allow sheet edges outside Dimensions.
    fn merge_cells(&mut self, data: &[u8], remaining: &mut usize) -> Result<()> {
        let count = usize::from(word(data, 0)?);
        check(count <= 1026 && data.len() == 2 + count * 8)?;
        for range in data[2..].as_chunks::<8>().0 {
            let top = u32::from(word(range, 0)?);
            let bottom = u32::from(word(range, 2)?);
            let left = u32::from(word(range, 4)?);
            let right = u32::from(word(range, 6)?);
            check(top <= bottom && left <= right)?;
            check(
                [top, bottom]
                    .into_iter()
                    .all(|r| matches!(r, 0 | 65535) || self.rows.contains(&r)),
            )?;
            check(
                [left, right]
                    .into_iter()
                    .all(|c| matches!(c, 0 | 255) || self.columns.contains(&c)),
            )?;
            for row in top..=bottom {
                mark(&mut self.covered, row, left, right, remaining)?;
            }
            if top != bottom || left != right {
                charge(remaining, size_of::<[u32; 4]>())?;
                self.merges.push([top, left, bottom, right]);
            }
        }
        Ok(())
    }

    fn finish(
        mut self,
        complete: bool,
        visible: &Projection,
        remaining: &mut usize,
    ) -> Result<Table> {
        if !complete {
            if self
                .merges
                .iter()
                .any(|&[r, c, bottom, right]| visible.intersects(r..bottom + 1, c..right + 1))
            {
                return Err(Error::Unrepresentable);
            }
            return Ok(self.table);
        }
        self.merges.sort_unstable();
        // Covered BLANK records describe invisible borders or fills, not additional anchors.
        for ((r, c), code) in self.blank_codes {
            let covered = self
                .covered
                .get(&r)
                .is_some_and(|bits| bits[c as usize / 64] & (1_u64 << (c % 64)) != 0);
            if !covered
                || self
                    .merges
                    .binary_search_by_key(&(r, c), |m| (m[0], m[1]))
                    .is_ok()
            {
                self.table.set_number_format(r, c, Some(code))?;
            }
        }
        *remaining += (self.seen.len() + self.covered.len()) * size_of::<(u32, [u64; 4])>();
        drop(self.seen);
        drop(self.covered);
        for [row, col, bottom, right] in self.merges.into_iter().rev() {
            if self.table.cell(row, col).is_none() {
                charge(remaining, size_of::<Cell>() + size_of::<CellValue>())?;
            }
            let mut anchor = self.table.cell(row, col).cloned().unwrap_or_default();
            anchor.row_span = bottom - row + 1;
            anchor.column_span = right - col + 1;
            let value = self.table.value(row, col);
            self.table
                .set_typed(row, col, anchor, value)
                .map_err(|error| {
                    if matches!(error, TableError::Overlap { .. }) {
                        Error::Unrepresentable
                    } else {
                        error.into()
                    }
                })?;
        }
        Ok(self.table)
    }
}

#[derive(Default)]
pub(super) struct Reader<'a> {
    complete: bool,
    grid: Option<Grid>,
    view: grid::View,
    visible: Projection,
    uncalculated: bool,
    formulas: bool,
    shared: formula::Shared<'a>,
    merge_group: bool,
}

impl<'a> Reader<'a> {
    pub(super) fn new(complete: bool, visible: Projection) -> Self {
        Self {
            complete,
            visible,
            ..Self::default()
        }
    }

    fn put(
        &mut self,
        row: u32,
        col: u32,
        xf: u16,
        value: CellValue,
        globals: &Globals<'_>,
        remaining: &mut usize,
    ) -> Result<()> {
        let grid = self.grid.as_mut().ok_or(Error::InvalidPackage)?;
        check(grid.rows.contains(&row) && grid.columns.contains(&col))?;
        mark(&mut grid.seen, row, col, col, remaining)?;
        let (row, col, code) = if self.complete {
            let ifmt = self.view.cell(row, col, xf, &globals.formats, remaining)?;
            (row, col, globals.number_code(ifmt))
        } else {
            let Some(r) = self.visible.rows.index(row) else {
                return Ok(());
            };
            let Some(c) = self.visible.columns.index(col) else {
                return Ok(());
            };
            (r, c, None)
        };
        if let Some(code) = code {
            if code.encode_utf16().count() >= 255 {
                return Err(Error::Unrepresentable);
            }
            charge(remaining, size_of::<std::sync::Arc<str>>() + code.len())?;
            if value == CellValue::Blank {
                charge(
                    remaining,
                    size_of::<Cell>() + size_of::<((u32, u32), String)>(),
                )?;
                grid.blank_codes.push(((row, col), code.to_owned()));
                return Ok(());
            }
        }
        let bytes = match &value {
            CellValue::Blank => return Ok(()),
            CellValue::Text(text) if !self.complete && text.is_empty() => return Ok(()),
            CellValue::Error(_) if !self.complete => return Err(Error::Unrepresentable),
            CellValue::Text(text) | CellValue::Formula(text) | CellValue::Error(text) => text.len(),
            CellValue::Number(n) => n.to_string().len(),
            CellValue::Boolean(_) => 5,
        };
        charge(
            remaining,
            size_of::<Cell>() + size_of::<CellValue>() + bytes,
        )?;
        grid.table.set_value(row, col, value)?;
        if let Some(code) = code {
            grid.table
                .set_number_format(row, col, Some(code.to_owned()))?;
        }
        Ok(())
    }

    fn series(
        &mut self,
        kind: u16,
        data: &[u8],
        globals: &Globals<'_>,
        remaining: &mut usize,
    ) -> Result<()> {
        let row = u32::from(word(data, 0)?);
        let first = u32::from(word(data, 2)?);
        let last = u32::from(word(data, data.len() - 2)?);
        check(first < last && last < 256)?;
        let width = if kind == MUL_RK { 6 } else { 2 };
        check(data.len() == 6 + (last - first + 1) as usize * width)?;
        for col in first..=last {
            let offset = 4 + (col - first) as usize * width;
            let value = if kind == MUL_RK {
                rk(dword(data, offset + 2)?)?
            } else {
                CellValue::Blank
            };
            self.put(row, col, word(data, offset)?, value, globals, remaining)?;
        }
        Ok(())
    }

    pub(super) fn record(
        &mut self,
        kind: u16,
        data: &'a [u8],
        records: &mut Records<'a>,
        globals: &Globals<'_>,
        remaining: &mut usize,
    ) -> Result<()> {
        let value = match kind {
            DIMENSIONS => {
                check(self.grid.is_none())?;
                self.grid = Some(Grid::new(data, self.complete)?);
                return Ok(());
            }
            UNCALCED => {
                check(data.len() == 2)?;
                self.uncalculated = true;
                return Ok(());
            }
            MERGE_CELLS => {
                check(!self.merge_group)?;
                self.merge_group = true;
                let grid = self.grid.as_mut().ok_or(Error::InvalidPackage)?;
                grid.merge_cells(data, remaining)?;
                while records.upcoming()? == MERGE_CELLS {
                    grid.merge_cells(records.read()?.1, remaining)?;
                }
                return Ok(());
            }
            MUL_BLANK | MUL_RK => return self.series(kind, data, globals, remaining),
            BLANK => {
                check(data.len() == 6)?;
                CellValue::Blank
            }
            LABEL_SST => {
                check(data.len() == 10)?;
                let id = dword(data, 6)? as usize;
                let text = globals
                    .shared
                    .as_ref()
                    .and_then(|sst| sst.get(id))
                    .ok_or(Error::InvalidPackage)?;
                CellValue::Text(text.clone())
            }
            LABEL => CellValue::Text(strings::single(
                data.get(6..).ok_or(Error::InvalidPackage)?,
                records,
            )?),
            BOOL_ERR => {
                check(data.len() == 8 && data[7] <= 1)?;
                if data[7] == 1 {
                    CellValue::Error(error(data[6])?.into())
                } else {
                    CellValue::Boolean(boolean(data[6])?)
                }
            }
            NUMBER => {
                check(data.len() == 14)?;
                CellValue::Number(number(f64::from_le_bytes(field(data, 6)?))?)
            }
            RK => {
                check(data.len() == 10)?;
                rk(dword(data, 6)?)?
            }
            FORMULA => {
                if !self.complete {
                    let row = u32::from(word(data, 0)?);
                    let col = u32::from(word(data, 2)?);
                    self.formulas |= self.visible.rows.index(row).is_some()
                        && self.visible.columns.index(col).is_some();
                }
                if self.complete {
                    let source = self.shared.cell(data, records, globals, remaining)?;
                    cached(data, records, true)?;
                    CellValue::Formula(source)
                } else {
                    cached(data, records, false)?
                }
            }
            STRING => return Err(Error::InvalidPackage),
            0x00d6 | 0x0202 | 0x0406 | 0x0206 | 0x0001..=0x0005 => return Err(Error::Unsupported),
            0x0221 | 0x0236 | 0x04bc if self.complete => return Err(Error::InvalidPackage),
            _ if self.complete => {
                return self
                    .view
                    .record(kind, data, Some(&globals.formats), remaining);
            }
            _ => return Ok(()),
        };
        self.put(
            u32::from(word(data, 0)?),
            u32::from(word(data, 2)?),
            word(data, 4)?,
            value,
            globals,
            remaining,
        )
    }

    pub(super) fn finish(self, remaining: &mut usize, flags: u16) -> Result<Table> {
        if !self.complete && self.uncalculated && self.formulas {
            return Err(Error::Unrepresentable);
        }
        self.shared.finish()?;
        let mut table = self.grid.ok_or(Error::InvalidPackage)?.finish(
            self.complete,
            &self.visible,
            remaining,
        )?;
        if self.complete {
            self.view.finish(&mut table, flags)?;
        }
        Ok(table)
    }
}
