//! MS-XLS §§2.1.7.20.6, 2.4.90, 2.4.127, 2.5.133 and 2.5.217.
use eoc_model::{Cell, Table};

use super::{Error, Records, Result, charge, check, dword, field, strings, word};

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

fn number(value: f64) -> Result<String> {
    check(value.is_finite() && !value.is_subnormal())?;
    Ok(value.to_string())
}

fn rk(raw: u32) -> Result<String> {
    let n = if raw & 2 == 0 {
        f64::from_bits(u64::from(raw & !3) << 32)
    } else {
        f64::from((raw as i32) >> 2)
    };
    number(if raw & 1 == 0 { n } else { n / 100.0 })
}

fn boolean(n: u8) -> Result<String> {
    match n {
        0 => Ok("FALSE".into()),
        1 => Ok("TRUE".into()),
        _ => Err(Error::InvalidPackage),
    }
}

fn formula<'a>(data: &'a [u8], records: &mut Records<'a>) -> Result<String> {
    let length = usize::from(word(data, 20)?);
    // Bound the saved expression without parsing or evaluating any formula tokens.
    check(length > 0 && 22 + length <= data.len())?;
    let value = field::<8>(data, 6)?;
    if value[6..] != [0xff, 0xff] {
        return number(f64::from_le_bytes(value));
    }
    match value[0] {
        0 => {
            // Array, Table or ShrFmla may precede the cached String.
            if matches!(records.upcoming()?, 0x0221 | 0x0236 | 0x04bc) {
                records.read()?;
            }
            if records.upcoming()? != STRING {
                return Err(Error::Unrepresentable);
            }
            let (_, cached) = records.read()?;
            strings::single(cached, records)
        }
        1 => boolean(value[2]),
        2 => Err(Error::Unrepresentable),
        3 => Ok(String::new()),
        _ => Err(Error::InvalidPackage),
    }
}

struct Grid {
    table: Table,
    first_row: u32,
    first_col: u32,
    seen: Vec<u64>,
    covered: Vec<u64>,
    merged: bool,
}

fn mark(words: &mut [u64], bit: u32) -> Result<()> {
    let slot = &mut words[(bit / 64) as usize];
    let mask = 1u64 << (bit % 64);
    check(*slot & mask == 0)?;
    *slot |= mask;
    Ok(())
}

impl Grid {
    fn new(data: &[u8], remaining: &mut usize) -> Result<Self> {
        check(data.len() == 14)?;
        let first_row = dword(data, 0)?;
        let rows = dword(data, 4)?;
        let first_col = u32::from(word(data, 8)?);
        let columns = u32::from(word(data, 10)?);
        check(first_row < 65536 && first_col < 256 && rows <= 65536 && columns <= 256)?;
        if rows == 0 && columns == 0 {
            return Err(Error::InvalidRange);
        }
        check(first_row < rows && first_col < columns)?;
        // Even a full 65536 × 256 sheet needs at most 2 MiB to detect duplicate positions.
        let size = ((rows - first_row) * (columns - first_col)).div_ceil(64) as usize;
        charge(remaining, size * size_of::<u64>())?;
        let mut seen = Vec::new();
        seen.try_reserve_exact(size).map_err(|_| Error::Limit)?;
        seen.resize(size, 0);
        Ok(Self {
            table: Table::new(rows, columns)?,
            first_row,
            first_col,
            seen,
            covered: Vec::new(),
            merged: false,
        })
    }

    // MS-XLS §§2.4.168, 2.5.208, 2.5.231 and 2.5.54 allow sheet edges outside Dimensions.
    fn merge_cells(&mut self, data: &[u8], remaining: &mut usize) -> Result<()> {
        let count = usize::from(word(data, 0)?);
        check(count <= 1026 && data.len() == 2 + count * 8)?;
        let rows = self.first_row..self.table.rows();
        let columns = self.first_col..self.table.columns();
        for range in data[2..].as_chunks::<8>().0 {
            let top = u32::from(word(range, 0)?);
            let bottom = u32::from(word(range, 2)?);
            let left = u32::from(word(range, 4)?);
            let right = u32::from(word(range, 6)?);
            check(top <= bottom && left <= right)?;
            check(
                [top, bottom]
                    .into_iter()
                    .all(|r| matches!(r, 0 | 65535) || rows.contains(&r)),
            )?;
            check(
                [left, right]
                    .into_iter()
                    .all(|c| matches!(c, 0 | 255) || columns.contains(&c)),
            )?;
            let size = (bottom as usize + 1) * 4;
            if size > self.covered.len() {
                let additional = size - self.covered.len();
                charge(remaining, additional * size_of::<u64>())?;
                self.covered
                    .try_reserve(additional)
                    .map_err(|_| Error::Limit)?;
                self.covered.resize(size, 0);
            }
            for row in top..=bottom {
                for col in left..=right {
                    mark(&mut self.covered, row * 256 + col)?;
                }
            }
            self.merged |= top != bottom || left != right;
        }
        Ok(())
    }

    fn put(&mut self, row: u32, col: u32, text: String, remaining: &mut usize) -> Result<()> {
        check(
            (self.first_row..self.table.rows()).contains(&row)
                && (self.first_col..self.table.columns()).contains(&col),
        )?;
        let bit =
            (row - self.first_row) * (self.table.columns() - self.first_col) + col - self.first_col;
        mark(&mut self.seen, bit)?;
        if !text.is_empty() {
            charge(remaining, size_of::<Cell>() + text.len())?;
            self.table.set(
                row,
                col,
                Cell {
                    text,
                    ..Cell::default()
                },
            )?;
        }
        Ok(())
    }

    fn series(&mut self, kind: u16, data: &[u8], remaining: &mut usize) -> Result<()> {
        let row = u32::from(word(data, 0)?);
        let first = u32::from(word(data, 2)?);
        let last = u32::from(word(data, data.len() - 2)?);
        check(first < last && last < 256)?;
        let width = if kind == MUL_RK { 6 } else { 2 };
        check(data.len() == 6 + (last - first + 1) as usize * width)?;
        for col in first..=last {
            let value = if kind == MUL_RK {
                rk(dword(data, 6 + (col - first) as usize * width)?)?
            } else {
                String::new()
            };
            self.put(row, col, value, remaining)?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Reader {
    grid: Option<Grid>,
    uncalculated: bool,
    formulas: bool,
    merge_group: bool,
}

impl Reader {
    pub(super) fn record<'a>(
        &mut self,
        kind: u16,
        data: &'a [u8],
        records: &mut Records<'a>,
        shared: &[String],
        remaining: &mut usize,
    ) -> Result<()> {
        let text = match kind {
            DIMENSIONS => {
                check(self.grid.is_none())?;
                self.grid = Some(Grid::new(data, remaining)?);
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
            MUL_BLANK | MUL_RK => {
                return self
                    .grid
                    .as_mut()
                    .ok_or(Error::InvalidPackage)?
                    .series(kind, data, remaining);
            }
            BLANK => {
                check(data.len() == 6)?;
                String::new()
            }
            LABEL_SST => {
                check(data.len() == 10)?;
                shared
                    .get(dword(data, 6)? as usize)
                    .ok_or(Error::InvalidPackage)?
                    .clone()
            }
            LABEL => strings::single(data.get(6..).ok_or(Error::InvalidPackage)?, records)?,
            BOOL_ERR => {
                check(data.len() == 8 && data[7] <= 1)?;
                if data[7] != 0 {
                    return Err(Error::Unrepresentable);
                }
                boolean(data[6])?
            }
            NUMBER => {
                check(data.len() == 14)?;
                number(f64::from_le_bytes(field(data, 6)?))?
            }
            RK => {
                check(data.len() == 10)?;
                rk(dword(data, 6)?)?
            }
            FORMULA => {
                self.formulas = true;
                formula(data, records)?
            }
            STRING => return Err(Error::InvalidPackage),
            0x00d6 | 0x0202 | 0x0406 | 0x0206 | 0x0001..=0x0005 => return Err(Error::Unsupported),
            _ => return Ok(()),
        };
        let row = u32::from(word(data, 0)?);
        let col = u32::from(word(data, 2)?);
        self.grid
            .as_mut()
            .ok_or(Error::InvalidPackage)?
            .put(row, col, text, remaining)
    }

    pub(super) fn finish(self) -> Result<Table> {
        let grid = self.grid.ok_or(Error::InvalidPackage)?;
        if grid.merged || self.uncalculated && self.formulas {
            return Err(Error::Unrepresentable);
        }
        Ok(grid.table)
    }
}
