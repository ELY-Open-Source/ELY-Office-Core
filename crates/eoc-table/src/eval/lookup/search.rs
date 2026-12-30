use std::cmp::Ordering;
use std::collections::HashMap;

use super::*;

mod index;
pub(in crate::eval) use index::Indexes;

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
struct Mode {
    // -1 accepts the closest smaller value, 1 the closest greater, 2 a wildcard.
    kind: i64,
    direction: i64,
    legacy: bool,
}

impl Mode {
    fn modern(engine: &mut Engine<'_>, mut args: Args) -> Checked<Self> {
        let kind = optional_number(engine, args.next(), 0)?;
        let direction = optional_number(engine, args.next(), 1)?;
        if !matches!(kind, -1..=2)
            || !matches!(direction, -2 | -1 | 1 | 2)
            || kind == 2 && direction.unsigned_abs() == 2
        {
            return Err(invalid().into());
        }
        Ok(Self {
            kind,
            direction,
            legacy: false,
        })
    }

    fn legacy(kind: i64) -> Self {
        Self {
            kind: if kind == 0 { 2 } else { -kind },
            direction: 1,
            legacy: true,
        }
    }

    fn binary(self) -> bool {
        self.direction.unsigned_abs() == 2
    }
}

#[derive(Clone)]
enum Hit {
    Position(u32),
    Missing,
    Error(Value),
}

fn wildcard_work(input: &str, pattern: &str) -> usize {
    let bytes = if pattern.contains('*') {
        input.len().saturating_mul(pattern.len())
    } else {
        input.len().saturating_add(pattern.len())
    };
    bytes.div_ceil(32)
}

struct Keys<'a> {
    source: &'a Operand,
    horizontal: bool,
    count: u32,
    area: Option<CellRange>,
    occupied: Option<Vec<CellAddress>>,
    cache: HashMap<u32, Key>,
    cursor: Option<index::Cursor>,
}

impl<'a> Keys<'a> {
    fn new(
        engine: &mut Engine<'_>,
        source: &'a Operand,
        horizontal: bool,
        binary: bool,
    ) -> Checked<Self> {
        let shape = rectangle(source)?;
        let count = if horizontal {
            shape.columns
        } else {
            shape.rows
        };
        let mut occupied = None;
        let mut cursor = None;
        let area = if let Operand::Areas(areas) = source {
            let mut range = areas[0];
            if horizontal {
                range.row_count = 1;
            } else {
                range.column_count = 1;
            }
            engine.dependency(range)?;
            if !binary {
                let sparse = use_sparse_index(engine, count);
                cursor = index::Cursor::new(engine, range, count, sparse)?;
                if sparse && cursor.is_none() {
                    occupied = Some(engine.populated(range)?);
                }
            }
            Some(range)
        } else {
            None
        };
        Ok(Self {
            source,
            horizontal,
            count,
            area,
            occupied,
            cache: HashMap::new(),
            cursor,
        })
    }

    fn position(&self, i: u32) -> u32 {
        if let (Some(area), Some(occupied)) = (self.area, &self.occupied) {
            let cell = occupied[i as usize];
            if self.horizontal {
                cell.column - area.first_column
            } else {
                cell.row - area.first_row
            }
        } else {
            i
        }
    }

    fn load(&mut self, engine: &mut Engine<'_>, index: u32) -> Checked<()> {
        engine.steps(1)?;
        if let std::collections::hash_map::Entry::Vacant(slot) = self.cache.entry(index) {
            engine.charge(size_of::<(u32, Key)>())?;
            let (r, c) = if self.horizontal {
                (0, index)
            } else {
                (index, 0)
            };
            let value = match self.area {
                Some(area) => engine.value(CellAddress {
                    table: area.table,
                    row: area.first_row + r,
                    column: area.first_column + c,
                })?,
                None => engine.selected(self.source, r, c)?,
            };
            slot.insert(Key::new(engine, &value)?);
        }
        Ok(())
    }

    fn binary(&mut self, engine: &mut Engine<'_>, needle: &Key, mode: Mode) -> Checked<Hit> {
        let descending = mode.direction < 0;
        let (mut lo, mut hi) = (0, self.count);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            self.load(engine, mid)?;
            let key = &self.cache[&mid];
            if let Key::Error(code) = key {
                return Ok(Hit::Error(scalar::error(code)));
            }
            match key.cmp(needle) {
                Ordering::Equal => return Ok(Hit::Position(mid)),
                cmp if cmp.is_lt() != descending => lo = mid + 1,
                _ => hi = mid,
            }
        }
        if mode.kind == 0 {
            return Ok(Hit::Missing);
        }
        let index = if (mode.kind > 0) != descending {
            Some(lo)
        } else {
            lo.checked_sub(1)
        };
        if let Some(i) = index.filter(|&i| i < self.count) {
            self.load(engine, i)?;
            if std::mem::discriminant(needle) == std::mem::discriminant(&self.cache[&i]) {
                return Ok(Hit::Position(i));
            }
        }
        Ok(Hit::Missing)
    }

    fn lookup(&mut self, engine: &mut Engine<'_>, value: &Value, mode: Mode) -> Checked<Hit> {
        if let Value::Error(_) = value {
            return Ok(Hit::Error(value.clone()));
        }
        let needle = Key::new(engine, value)?;
        if let Some(cursor) = &mut self.cursor {
            return Ok(cursor.lookup(engine, &needle, mode)?);
        }
        if mode.binary() {
            return self.binary(engine, &needle, mode);
        }
        let reverse = mode.direction < 0;
        let len = self
            .occupied
            .as_ref()
            .map_or(self.count, |v| v.len() as u32);
        let mut best = None;
        let mut cursor = if reverse { self.count } else { 0 };
        for i in 0..len {
            let index = self.position(if reverse { len - 1 - i } else { i });
            if needle == Key::Blank && cursor != index + u32::from(reverse) {
                return Ok(Hit::Position(cursor - u32::from(reverse)));
            }
            cursor = index + u32::from(!reverse);
            self.load(engine, index)?;
            let key = &self.cache[&index];
            if !mode.legacy
                && let Key::Error(code) = key
            {
                return Ok(Hit::Error(scalar::error(code)));
            }
            if std::mem::discriminant(key) != std::mem::discriminant(&needle) {
                continue;
            }
            if mode.kind == 2
                && let (Key::Text(input), Key::Text(pattern)) = (key, &needle)
                && pattern.contains(['*', '?', '~'])
            {
                engine.steps(wildcard_work(input, pattern))?;
                if crate::organize::wildcard(input, pattern) {
                    return Ok(Hit::Position(index));
                }
                continue;
            }
            let cmp = key.cmp(&needle);
            if cmp.is_eq() && (!mode.legacy || mode.kind == 2) {
                return Ok(Hit::Position(index));
            }
            if !matches!(mode.kind, -1 | 1) {
                continue;
            }
            let qualifies = if mode.kind > 0 {
                !cmp.is_lt()
            } else {
                !cmp.is_gt()
            };
            if !qualifies {
                if mode.legacy {
                    break;
                }
                continue;
            }
            if mode.legacy
                || best.is_none_or(|old| {
                    let other = &self.cache[&old];
                    if mode.kind > 0 {
                        key < other
                    } else {
                        key > other
                    }
                })
            {
                best = Some(index);
            }
        }
        let end = if reverse { 0 } else { self.count };
        if needle == Key::Blank && cursor != end {
            return Ok(Hit::Position(cursor - u32::from(reverse)));
        }
        Ok(best.map_or(Hit::Missing, Hit::Position))
    }
}

fn queries(engine: &mut Engine<'_>, input: Operand) -> Checked<Grid> {
    if matches!(input, Operand::Missing) {
        Ok(Grid::one(Value::Blank))
    } else {
        let query = engine.materialize(input)?;
        if let [e @ Value::Error(_)] = query.values.as_slice() {
            return Err(e.clone().into());
        }
        Ok(query)
    }
}

pub(super) fn find(engine: &mut Engine<'_>, name: &str, mut args: Args) -> Checked<Operand> {
    let wanted = queries(engine, next(&mut args)?)?;
    let data = next(&mut args)?;
    let shape = rectangle(&data)?;
    if name == "VLOOKUP" {
        let columns = engine.materialize(next(&mut args)?)?;
        let approximate = optional_bool(engine, args.next(), true)?;
        let mode = Mode::legacy(i64::from(approximate));
        let mut keys = Keys::new(engine, &data, false, false)?;
        let output = wanted.shape.join(columns.shape);
        let mut grid = engine.grid(output)?;
        for (r, c) in coordinates(output) {
            let value = match (wanted.get(r, c), columns.get(r, c)) {
                (Some(e @ Value::Error(_)), _) => e.clone(),
                (Some(query), Some(col)) => match integer(col, engine.locale) {
                    Err(e) => e,
                    Ok(col) if col < 1 => invalid(),
                    Ok(col) if col > i64::from(shape.columns) => scalar::error("#REF!"),
                    Ok(col) => match keys.lookup(engine, query, mode)? {
                        Hit::Position(index) => engine.selected(&data, index, col as u32 - 1)?,
                        Hit::Error(e) => e,
                        Hit::Missing => unavailable(),
                    },
                },
                _ => unavailable(),
            };
            store(engine, &mut grid, value)?;
        }
        return Ok(grid.result());
    }
    if shape.rows != 1 && shape.columns != 1 {
        return Err(if name == "MATCH" {
            unavailable()
        } else {
            invalid()
        }
        .into());
    }
    let mode = if name == "MATCH" {
        let kind = optional_number(engine, args.next(), 1)?;
        if !(-1..=1).contains(&kind) {
            return Err(unavailable().into());
        }
        Mode::legacy(kind)
    } else {
        Mode::modern(engine, args)?
    };
    let mut keys = Keys::new(engine, &data, shape.rows == 1, mode.binary())?;
    let mut out = engine.grid(wanted.shape)?;
    for value in &wanted.values {
        let result = match keys.lookup(engine, value, mode)? {
            Hit::Position(i) => Value::Number(f64::from(i + 1)),
            Hit::Error(e) => e,
            Hit::Missing => unavailable(),
        };
        store(engine, &mut out, result)?;
    }
    Ok(out.result())
}

// The caller retains the fallback expression, so the match and search modes follow the three inputs.
pub(super) fn xlookup(
    engine: &mut Engine<'_>,
    mut args: Args,
    mut missing: Option<&mut Vec<usize>>,
) -> Checked<Option<Operand>> {
    let wanted = queries(engine, next(&mut args)?)?;
    let data = next(&mut args)?;
    let result = next(&mut args)?;
    let keys_shape = rectangle(&data)?;
    let values_shape = result.shape();
    if keys_shape.rows != 1 && keys_shape.columns != 1
        || matches!(&result, Operand::Areas(areas) if areas.len() != 1)
    {
        return Err(invalid().into());
    }
    let horizontal = keys_shape.rows == 1 && (keys_shape.columns > 1 || values_shape.rows > 1);
    let aligned = if horizontal {
        values_shape.columns == keys_shape.columns
    } else {
        values_shape.rows == keys_shape.rows
    };
    if !aligned {
        return Err(invalid().into());
    }
    let mode = Mode::modern(engine, args)?;
    let mut keys = Keys::new(engine, &data, horizontal, mode.binary())?;
    let selected = if horizontal {
        Shape {
            rows: values_shape.rows,
            columns: 1,
        }
    } else {
        Shape {
            rows: 1,
            columns: values_shape.columns,
        }
    };
    if wanted.shape.single() {
        // Keep both the returned reference and a true lookup miss distinct from a matched #N/A.
        return Ok(match keys.lookup(engine, &wanted.values[0], mode)? {
            Hit::Position(i) => {
                let (r, c) = if horizontal { (0, i) } else { (i, 0) };
                Some(slice(engine, &result, r, c, selected)?)
            }
            Hit::Missing => None,
            Hit::Error(e) => Some(Operand::Scalar(e)),
        });
    }
    if selected.rows > 1 && wanted.shape.rows > 1
        || selected.columns > 1 && wanted.shape.columns > 1
    {
        return Err(scalar::error("#CALC!").into());
    }
    let mut grid = engine.grid(wanted.shape.join(selected))?;
    engine.charge(wanted.values.len() * size_of::<Hit>())?;
    let mut hits = Vec::with_capacity(wanted.values.len());
    for value in &wanted.values {
        hits.push(keys.lookup(engine, value, mode)?);
    }
    for (r, c) in coordinates(grid.shape) {
        let query_r = if wanted.shape.rows == 1 { 0 } else { r };
        let query_c = if wanted.shape.columns == 1 { 0 } else { c };
        let hit = &hits[query_r as usize * wanted.shape.columns as usize + query_c as usize];
        let value = match hit {
            Hit::Position(i) if horizontal => engine.selected(&result, r, *i)?,
            Hit::Position(i) => engine.selected(&result, *i, c)?,
            Hit::Missing => {
                if let Some(indices) = &mut missing {
                    // Only real misses may read the deferred fourth argument, including in a returned row.
                    engine.charge(size_of::<usize>())?;
                    indices.try_reserve(1).map_err(|_| EvalError::Limit)?;
                    indices.push(grid.values.len());
                    Value::Blank
                } else {
                    unavailable()
                }
            }
            Hit::Error(e) => e.clone(),
        };
        store(engine, &mut grid, value)?;
    }
    Ok(Some(grid.result()))
}
