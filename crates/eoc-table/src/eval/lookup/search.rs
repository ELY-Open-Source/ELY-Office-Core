use std::cmp::Ordering;
use std::collections::HashMap;

use regex::Regex;

use super::*;

mod index;
pub(in crate::eval) use index::Indexes;

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
struct Mode {
    // -1 accepts the closest smaller value, 1 the closest greater, 2 a wildcard, 3 a regular expression.
    kind: i64,
    direction: i64,
    legacy: bool,
}

impl Mode {
    fn modern(kind: i64, direction: i64) -> Option<Self> {
        let mode = Self {
            kind,
            direction,
            legacy: false,
        };
        (matches!(kind, -1..=3)
            && matches!(direction, -2 | -1 | 1 | 2)
            && !(kind >= 2 && mode.binary()))
        .then_some(mode)
    }

    fn legacy(kind: i64) -> Self {
        Self {
            kind: if kind == 0 { 2 } else { -kind.signum() },
            direction: 1,
            legacy: true,
        }
    }

    fn binary(self) -> bool {
        self.direction.unsigned_abs() == 2
    }

    /// MATCH with type 1 and VLOOKUP with a sorted table halve the range, whatever its real order.
    fn halves(self) -> bool {
        self.legacy && self.kind == -1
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

/// The upper-case mask of a wildcard search. Collation keys cannot carry one.
fn mask(value: &Value, mode: Mode) -> Option<String> {
    match value {
        Value::Text(text) if mode.kind == 2 && text.contains(['*', '?', '~']) => {
            Some(text.to_uppercase())
        }
        _ => None,
    }
}

/// MATCH and VLOOKUP tell apart texts that only the collation holds equal, such as "ß" and "ss".
fn alike(left: &Value, right: &Value) -> bool {
    // Letters such as "ß" have no single capital and stay as they are.
    let capital = |c: char| {
        let mut upper = c.to_uppercase();
        match (upper.next(), upper.next()) {
            (Some(one), None) => one,
            _ => c,
        }
    };
    match (left, right) {
        (Value::Text(a), Value::Text(b)) => a.chars().map(capital).eq(b.chars().map(capital)),
        _ => true,
    }
}

fn expression(engine: &mut Engine<'_>, value: &Value) -> Checked<Option<Regex>> {
    let pattern = scalar::text(value, engine.culture)?;
    if pattern.is_empty() {
        return Ok(None);
    }
    engine.steps(pattern.len())?;
    match Regex::new(&pattern) {
        Ok(found) => Ok(Some(found)),
        // Look-around and back references are valid for Excel, so they must not pass for a wrong pattern.
        Err(error) if error.to_string().contains("not supported") => {
            Err(EvalError::Unsupported("XMATCH".into()).into())
        }
        Err(_) => Err(invalid().into()),
    }
}

struct Keys<'a> {
    source: &'a Operand,
    horizontal: bool,
    count: u32,
    area: Option<CellRange>,
    occupied: Option<Vec<CellAddress>>,
    cache: HashMap<u32, (Key, Value)>,
    cursor: Option<index::Cursor>,
}

impl<'a> Keys<'a> {
    fn new(
        engine: &mut Engine<'_>,
        source: &'a Operand,
        horizontal: bool,
        mode: Mode,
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
            if !mode.binary() {
                let sparse = use_sparse_index(engine, count);
                if mode.kind != 3 {
                    cursor = index::Cursor::new(engine, range, count, sparse)?;
                }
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

    fn len(&self) -> u32 {
        self.occupied
            .as_ref()
            .map_or(self.count, |cells| cells.len() as u32)
    }

    /// The first or last position without a cell, when only the occupied ones are visited.
    fn gap(&self, reverse: bool) -> Option<u32> {
        self.occupied.as_ref()?;
        let len = self.len();
        let mut next = if reverse { self.count } else { 0 };
        for i in 0..len {
            let index = self.position(if reverse { len - 1 - i } else { i });
            if next != index + u32::from(reverse) {
                break;
            }
            next = index + u32::from(!reverse);
        }
        if reverse {
            next.checked_sub(1)
        } else {
            (next < self.count).then_some(next)
        }
    }

    fn load(&mut self, engine: &mut Engine<'_>, index: u32) -> Checked<()> {
        engine.steps(1)?;
        if let std::collections::hash_map::Entry::Vacant(slot) = self.cache.entry(index) {
            engine.charge(size_of::<(u32, Key)>() + size_of::<Value>())?;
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
            slot.insert((Key::new(engine, &value)?, value));
        }
        Ok(())
    }

    /// XMATCH with search mode 2 or -2 trusts the order. Errors and blanks count as the largest values.
    fn binary(&mut self, engine: &mut Engine<'_>, needle: &Key, mode: Mode) -> Checked<Hit> {
        let descending = mode.direction < 0;
        let mut found = None;
        let (mut lo, mut hi) = (0_i64, i64::from(self.count) - 1);
        while lo <= hi {
            let mid = lo.midpoint(hi);
            self.load(engine, mid as u32)?;
            match self.cache[&(mid as u32)].0.cmp(needle) {
                Ordering::Equal => {
                    found = Some(mid as u32);
                    // The first of equal values in ascending order, the last in descending order.
                    if descending {
                        lo = mid + 1;
                    } else {
                        hi = mid - 1;
                    }
                }
                order if order.is_lt() != descending => lo = mid + 1,
                _ => hi = mid - 1,
            }
        }
        if found.is_some() || mode.kind == 0 {
            return Ok(found.map_or(Hit::Missing, Hit::Position));
        }
        let index = if (mode.kind > 0) != descending {
            lo
        } else {
            lo - 1
        };
        Ok(u32::try_from(index)
            .ok()
            .filter(|&i| i < self.count)
            .map_or(Hit::Missing, Hit::Position))
    }

    /// Halve the range, passing over cells of another type, and run on to the last of equal neighbours.
    fn halve(&mut self, engine: &mut Engine<'_>, needle: &Key) -> Checked<Hit> {
        let same = |key: &Key| std::mem::discriminant(key) == std::mem::discriminant(needle);
        let mut best = None;
        let (mut lo, mut hi) = (0_i64, i64::from(self.count) - 1);
        while lo <= hi {
            let mid = lo.midpoint(hi);
            let mut slot = match self.occupied {
                Some(_) => self.slot(mid as u32),
                None => mid as u32,
            };
            let mut probe = None;
            while slot < self.len() && i64::from(self.position(slot)) <= hi {
                let index = self.position(slot);
                self.load(engine, index)?;
                if same(&self.cache[&index].0) {
                    probe = Some(index);
                    break;
                }
                slot += 1;
            }
            let Some(index) = probe else {
                hi = mid - 1;
                continue;
            };
            match self.cache[&index].0.cmp(needle) {
                Ordering::Greater => hi = mid - 1,
                Ordering::Less => {
                    best = Some(index);
                    lo = i64::from(index) + 1;
                }
                Ordering::Equal => {
                    let mut last = index;
                    while slot + 1 < self.len() {
                        slot += 1;
                        let index = self.position(slot);
                        self.load(engine, index)?;
                        let key = &self.cache[&index].0;
                        if same(key) && key != needle {
                            break;
                        }
                        if key == needle {
                            last = index;
                        }
                    }
                    return Ok(Hit::Position(last));
                }
            }
        }
        Ok(best.map_or(Hit::Missing, Hit::Position))
    }

    fn slot(&self, index: u32) -> u32 {
        let (mut lo, mut hi) = (0, self.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.position(mid) < index {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }

    fn lookup(&mut self, engine: &mut Engine<'_>, value: &Value, mode: Mode) -> Checked<Hit> {
        if let Value::Error(_) = value {
            return Ok(Hit::Error(value.clone()));
        }
        let zero = Value::Number(0.0);
        let value = match value {
            Value::Blank if mode.legacy => &zero,
            other => other,
        };
        let pattern = if mode.kind == 3 {
            expression(engine, value)?
        } else {
            None
        };
        let mask = mask(value, mode);
        let needle = Key::new(engine, value)?;
        if let Some(cursor) = &mut self.cursor {
            return Ok(cursor.lookup(engine, value, &needle, mask, mode)?);
        }
        if mode.binary() {
            return self.binary(engine, &needle, mode);
        }
        if mode.halves() {
            return self.halve(engine, &needle);
        }
        let reverse = mode.direction < 0;
        // An empty expression matches every cell, even a blank one.
        if mode.kind == 3 && pattern.is_none() {
            let first = if reverse { self.count - 1 } else { 0 };
            return Ok(Hit::Position(first));
        }
        let gap = if mode.legacy { None } else { self.gap(reverse) };
        if needle == Key::Blank
            && let Some(gap) = gap
        {
            return Ok(Hit::Position(gap));
        }
        let len = self.len();
        let mut best = None;
        for i in 0..len {
            let index = self.position(if reverse { len - 1 - i } else { i });
            self.load(engine, index)?;
            let (key, cell) = &self.cache[&index];
            if let Key::Error(..) = key {
                continue;
            }
            if let Some(pattern) = &pattern {
                if *key != Key::Blank && pattern.is_match(&scalar::text(cell, engine.culture)?) {
                    return Ok(Hit::Position(index));
                }
                continue;
            }
            if let Some(mask) = &mask {
                if let Value::Text(input) = cell {
                    engine.steps(wildcard_work(input, mask))?;
                    if crate::organize::wildcard(&input.to_uppercase(), mask) {
                        return Ok(Hit::Position(index));
                    }
                }
                continue;
            }
            let order = key.cmp(&needle);
            if mode.legacy && mode.kind == 1 {
                // MATCH with type -1 reads on until the first smaller value of the same type.
                if std::mem::discriminant(key) == std::mem::discriminant(&needle) {
                    if order.is_eq() {
                        return Ok(Hit::Position(index));
                    }
                    if order.is_lt() {
                        break;
                    }
                    best = Some(index);
                }
                continue;
            }
            if order.is_eq() && (!mode.legacy || alike(cell, value)) {
                return Ok(Hit::Position(index));
            }
            let closer = |old: &u32| {
                let other = &self.cache[old].0;
                if mode.kind > 0 {
                    key < other
                } else {
                    key > other
                }
            };
            if (mode.kind == 1 && order.is_gt() || mode.kind == -1 && order.is_lt())
                && best.as_ref().is_none_or(closer)
            {
                best = Some(index);
            }
        }
        if mode.kind == 1 {
            best = best.or(gap);
        }
        Ok(best.map_or(Hit::Missing, Hit::Position))
    }
}

/// The searched vector, with one reader for each way of searching it.
struct Search<'a> {
    source: &'a Operand,
    horizontal: bool,
    readers: Vec<(bool, bool, Keys<'a>)>,
}

impl<'a> Search<'a> {
    fn new(source: &'a Operand, horizontal: bool) -> Self {
        Self {
            source,
            horizontal,
            readers: Vec::new(),
        }
    }

    fn find(&mut self, engine: &mut Engine<'_>, value: &Value, mode: Mode) -> Checked<Hit> {
        let kind = (mode.binary(), mode.kind == 3);
        let reader = match self.readers.iter().position(|r| (r.0, r.1) == kind) {
            Some(found) => found,
            None => {
                let keys = Keys::new(engine, self.source, self.horizontal, mode)?;
                self.readers.push((kind.0, kind.1, keys));
                self.readers.len() - 1
            }
        };
        self.readers[reader].2.lookup(engine, value, mode)
    }
}

fn queries(engine: &mut Engine<'_>, input: Operand) -> Result<Grid> {
    if matches!(input, Operand::Missing) {
        Ok(Grid::one(Value::Blank))
    } else {
        engine.materialize(input)
    }
}

/// An optional argument as a grid, so that an array gives one result for each element.
fn choice(engine: &mut Engine<'_>, input: Option<Operand>, default: f64) -> Result<Grid> {
    match input {
        None => Ok(Grid::one(Value::Number(default))),
        Some(input) => engine.materialize(input),
    }
}

/// The error of an operand that cannot be searched at all.
fn unusable(source: &Operand) -> Option<Value> {
    match source {
        Operand::Scalar(error @ Value::Error(_)) => Some(error.clone()),
        Operand::Missing => Some(invalid()),
        Operand::Areas(areas) if areas.len() != 1 => Some(invalid()),
        _ => None,
    }
}

pub(super) fn find(engine: &mut Engine<'_>, name: &str, mut args: Args) -> Checked<Operand> {
    let wanted = queries(engine, next(&mut args)?)?;
    let data = next(&mut args)?;
    let culture = engine.culture;
    // HLOOKUP is VLOOKUP with rows and columns exchanged.
    let across = name == "HLOOKUP";
    let table = across || name == "VLOOKUP";
    let modern = name == "XMATCH";
    let mut columns = if table {
        engine.materialize(next(&mut args)?)?
    } else {
        Grid::one(Value::Number(1.0))
    };
    let kinds = choice(engine, args.next(), if modern { 0.0 } else { 1.0 })?;
    let directions = match args.next() {
        Some(Operand::Missing) => Grid::one(Value::Number(1.0)),
        other => choice(engine, other, 1.0)?,
    };
    let failure = unusable(&data);
    let shape = data.shape();
    let line = shape.rows == 1 || shape.columns == 1;
    // Only the modern functions search a single value that is not a cell.
    let loose = matches!(data, Operand::Scalar(_)) && !modern;
    let mut search = Search::new(&data, across || !table && shape.rows == 1);
    // One wanted value fails as a whole, not once for each column. Several values share the first column.
    let whole = table && wanted.shape.single() && kinds.shape.single();
    if table && !whole {
        columns = Grid::one(columns.values.swap_remove(0));
    }
    let output = wanted
        .shape
        .join(columns.shape)
        .join(kinds.shape)
        .join(directions.shape);
    let mut grid = engine.grid(output)?;
    for (r, c) in coordinates(output) {
        let mut one = || -> Checked<Value> {
            let query = value_at(&wanted, r, c)?;
            if let Value::Error(_) = query {
                return Err(query.clone().into());
            }
            if let Some(error) = &failure {
                return Err(error.clone().into());
            }
            let column = integer(value_at(&columns, r, c)?, culture)?;
            let kind = value_at(&kinds, r, c)?;
            let mode = if table {
                Mode::legacy(i64::from(scalar::logical(kind)?))
            } else if modern {
                let kind = integer(kind, culture)?;
                let direction = integer(value_at(&directions, r, c)?, culture)?;
                Mode::modern(kind, direction)
                    .filter(|_| line)
                    .ok_or_else(invalid)?
            } else {
                Mode::legacy(sign(scalar::numeric(kind, culture)?))
            };
            if loose || !table && !line {
                return Err(unavailable().into());
            }
            match search.find(engine, query, mode)? {
                Hit::Position(at) if !table => Ok(Value::Number(f64::from(at + 1))),
                Hit::Position(_) if column < 1 => Err(invalid().into()),
                Hit::Position(_)
                    if column > i64::from(if across { shape.rows } else { shape.columns }) =>
                {
                    Err(scalar::error("#REF!").into())
                }
                Hit::Position(at) if across => Ok(engine.selected(&data, column as u32 - 1, at)?),
                Hit::Position(at) => Ok(engine.selected(&data, at, column as u32 - 1)?),
                Hit::Error(error) => Err(error.into()),
                Hit::Missing => Err(unavailable().into()),
            }
        };
        let value = match one() {
            Ok(value) => value,
            Err(Failure::Cell(error)) if !whole => error,
            Err(error) => return Err(error),
        };
        store(engine, &mut grid, value)?;
    }
    Ok(grid.result())
}

/// The value at a position of a result vector. A reference goes on behind its last cell.
fn beside(engine: &mut Engine<'_>, result: &Operand, at: u32, across: bool) -> Checked<Value> {
    let shape = result.shape();
    let across = if shape.single() {
        across
    } else {
        shape.rows == 1
    };
    let (row, column) = if across { (0, at) } else { (at, 0) };
    if let Operand::Areas(areas) = result {
        let area = areas[0];
        let cell = CellRange {
            first_row: area.first_row + row,
            first_column: area.first_column + column,
            row_count: 1,
            column_count: 1,
            ..area
        };
        if !cell.fits(engine.sheet_values(area.table)?) {
            return Err(unavailable().into());
        }
        return Ok(engine.selected(&Operand::area(cell), 0, 0)?);
    }
    if row >= shape.rows || column >= shape.columns {
        return Err(unavailable().into());
    }
    Ok(engine.selected(result, row, column)?)
}

/// LOOKUP halves a sorted vector. Without a second one it returns from the last line of the first.
pub(super) fn lookup(engine: &mut Engine<'_>, mut args: Args) -> Checked<Operand> {
    let wanted = queries(engine, next(&mut args)?)?;
    let data = next(&mut args)?;
    let result = args.next();
    let shape = data.shape();
    let across = shape.columns > shape.rows;
    let refused = unusable(&data)
        .or_else(|| result.as_ref().and_then(unusable))
        .or_else(|| {
            let shape = result.as_ref()?.shape();
            (shape.rows != 1 && shape.columns != 1).then(unavailable)
        });
    let mut search = refused.is_none().then(|| Search::new(&data, across));
    let mut grid = engine.grid(wanted.shape)?;
    for query in &wanted.values {
        let value = match (query, &mut search) {
            (Value::Error(_), _) => query.clone(),
            (_, None) => refused.clone().unwrap_or_else(unavailable),
            (query, Some(search)) => match search.find(engine, query, Mode::legacy(1))? {
                Hit::Missing => unavailable(),
                Hit::Error(error) => error,
                Hit::Position(at) => match &result {
                    Some(result) => match beside(engine, result, at, across) {
                        Err(Failure::Cell(error)) => error,
                        value => value?,
                    },
                    None if across => engine.selected(&data, shape.rows - 1, at)?,
                    None => engine.selected(&data, at, shape.columns - 1)?,
                },
            },
        };
        store(engine, &mut grid, value)?;
    }
    Ok(grid.result())
}

fn sign(kind: f64) -> i64 {
    if kind > 0.0 {
        1
    } else if kind < 0.0 {
        -1
    } else {
        0
    }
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
    let kinds = choice(engine, args.next(), 0.0)?;
    let directions = match args.next() {
        Some(Operand::Missing) => Grid::one(Value::Number(1.0)),
        other => choice(engine, other, 1.0)?,
    };
    let culture = engine.culture;
    let failure = unusable(&data).or_else(|| unusable(&result));
    let keys_shape = data.shape();
    let values_shape = result.shape();
    let horizontal = keys_shape.rows == 1 && (keys_shape.columns > 1 || values_shape.rows > 1);
    let aligned = (keys_shape.rows == 1 || keys_shape.columns == 1)
        && if horizontal {
            values_shape.columns == keys_shape.columns
        } else {
            values_shape.rows == keys_shape.rows
        };
    let mut search = Search::new(&data, horizontal);
    let mut find = |engine: &mut Engine<'_>, r, c| -> Checked<Hit> {
        let query = value_at(&wanted, r, c)?;
        if let Value::Error(_) = query {
            return Err(query.clone().into());
        }
        if let Some(error) = &failure {
            return Err(error.clone().into());
        }
        let kind = integer(value_at(&kinds, r, c)?, culture)?;
        let direction = integer(value_at(&directions, r, c)?, culture)?;
        let mode = Mode::modern(kind, direction)
            .filter(|_| aligned)
            .ok_or_else(invalid)?;
        search.find(engine, query, mode)
    };
    let shape = wanted.shape.join(kinds.shape).join(directions.shape);
    if shape.single() {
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
        // Keep both the returned reference and a true lookup miss distinct from a matched #N/A.
        return Ok(match find(engine, 0, 0)? {
            Hit::Position(i) => {
                let (r, c) = if horizontal { (0, i) } else { (i, 0) };
                Some(slice(engine, &result, r, c, selected)?)
            }
            Hit::Missing => None,
            Hit::Error(e) => Some(Operand::Scalar(e)),
        });
    }
    // One result for each wanted value: the first cell of a returned row or column.
    let mut grid = engine.grid(shape)?;
    let mut hits = Vec::with_capacity(grid.values.capacity());
    for (r, c) in coordinates(shape) {
        hits.push(match find(engine, r, c) {
            Err(Failure::Eval(error)) => return Err(error.into()),
            other => other,
        });
    }
    for hit in hits {
        let value = match hit {
            Ok(Hit::Position(i)) if horizontal => engine.selected(&result, 0, i)?,
            Ok(Hit::Position(i)) => engine.selected(&result, i, 0)?,
            Ok(Hit::Missing) => {
                if let Some(indices) = &mut missing {
                    // Only real misses may read the deferred fourth argument.
                    engine.charge(size_of::<usize>())?;
                    indices.try_reserve(1).map_err(|_| EvalError::Limit)?;
                    indices.push(grid.values.len());
                    Value::Blank
                } else {
                    unavailable()
                }
            }
            Ok(Hit::Error(error)) | Err(Failure::Cell(error)) => error,
            Err(error) => return Err(error),
        };
        store(engine, &mut grid, value)?;
    }
    Ok(Some(grid.result()))
}
