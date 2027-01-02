//! GROUPBY and PIVOTBY. A first round of calls finds the totals that decide the order, a second one fills the cells.
use super::{
    Engine, EvalError, Grid, Operand, Result, Shape, Value, call,
    helpers::{Callee, Step},
    locals::Item,
    scalar::{Scalar, error, numeric, text},
};
use crate::eval::lookup::Key;
use crate::eval::signature::Signature;
use crate::formula::Parameter::*;
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};

pub(in crate::eval) const SIGNATURES: &[Signature] = &[
    Signature::new(
        "GROUPBY",
        &[
            RowFields,
            TableValues,
            Calculation,
            FieldHeaders,
            TotalDepth,
            SortOrder,
            FilterArray,
            FieldRelationship,
        ],
        3,
    )
    .array(),
    Signature::new(
        "PIVOTBY",
        &[
            RowFields,
            ColumnFields,
            TableValues,
            Calculation,
            FieldHeaders,
            RowTotalDepth,
            RowSortOrder,
            ColumnTotalDepth,
            ColumnSortOrder,
            FilterArray,
            RelativeTo,
        ],
        4,
    )
    .array(),
];

/// The place of the function among the arguments.
pub(super) fn calculation(name: &str) -> Option<usize> {
    match name {
        "GROUPBY" => Some(2),
        "PIVOTBY" => Some(3),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Way {
    Single,
    Across,
    Down,
}

/// The functions of one table. Several stand side by side or below each other, each with a name to show.
#[derive(Clone)]
pub(super) struct Bundle {
    pub list: Vec<(String, Callee)>,
    pub way: Way,
}

/// One line of the result: the rows of the input that it covers and how many of its fields it shows.
#[derive(Clone)]
struct Line {
    rows: Vec<usize>,
    shown: usize,
}

/// How one side of the table is grouped, ordered and added up.
struct Side {
    fields: Vec<Vec<Value>>,
    keys: Vec<Vec<Key>>,
    levels: usize,
    depth: usize,
    first: bool,
    order: Vec<i64>,
    table: bool,
    /// Whether totals order the groups of the last field only.
    last: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Names {
    Hidden,
    Made,
    Given,
}

struct Call {
    function: usize,
    rows: Vec<usize>,
    whole: Vec<usize>,
    /// Whether the group is one of columns and how many fields it shows, where its total decides the order.
    group: (bool, usize),
}

pub(super) struct Table {
    bundle: Bundle,
    /// Whether a function also takes the values that the group is a part of.
    pairs: Vec<bool>,
    down: Side,
    across: Option<Side>,
    values: Vec<Vec<Value>>,
    /// The first row of the row fields, the values and the column fields.
    heads: [Vec<Value>; 3],
    names: Names,
    /// Without values only the labels are shown.
    absent: bool,
    relative: i64,
    rows: Vec<usize>,
    lines: Vec<Line>,
    columns: Vec<Line>,
    calls: Vec<Call>,
    results: Vec<Value>,
    ordered: bool,
    site: u64,
    pub bindings: usize,
    pub waiting: bool,
}

/// The total of some rows for a value, where this side shows so many fields.
type Totals = HashMap<(Vec<usize>, usize, usize), Key>;

fn invalid() -> Value {
    error("#VALUE!")
}

fn empty() -> Value {
    Value::Text(String::new())
}

/// Empty cells come last in both directions.
fn directed(wanted: i64, a: &Key, b: &Key) -> Ordering {
    if wanted < 0 && *a != Key::Blank && *b != Key::Blank {
        b.cmp(a)
    } else {
        a.cmp(b)
    }
}

fn field(wanted: i64) -> usize {
    wanted.unsigned_abs() as usize - 1
}

impl Side {
    /// The groups of some rows by one field or by all of them, in ascending order.
    fn groups(&self, rows: &[usize], level: Option<usize>) -> Vec<Vec<usize>> {
        let mut groups: BTreeMap<&[Key], Vec<usize>> = BTreeMap::new();
        for &row in rows {
            let key = match level {
                Some(level) => &self.keys[row][level..=level],
                None => &self.keys[row][..],
            };
            groups.entry(key).or_default().push(row);
        }
        groups.into_values().collect()
    }

    fn by_field(&self, groups: &mut [Vec<usize>], wanted: i64) {
        let level = field(wanted);
        groups.sort_by(|a, b| directed(wanted, &self.keys[a[0]][level], &self.keys[b[0]][level]));
    }

    fn by_total(&self, groups: &mut [Vec<usize>], wanted: i64, shown: usize, totals: &Totals) {
        let value = field(wanted) - self.levels;
        groups.sort_by(|a, b| {
            let key = |rows: &Vec<usize>| totals.get(&(rows.clone(), shown, value));
            match (key(a), key(b)) {
                (Some(a), Some(b)) => directed(wanted, a, b),
                _ => Ordering::Equal,
            }
        });
    }

    fn lines(&self, rows: &[usize], totals: &Totals) -> Vec<Line> {
        let mut lines = Vec::new();
        if self.levels == 0 {
            return vec![Line {
                rows: rows.to_vec(),
                shown: 0,
            }];
        }
        if self.table {
            let mut groups = self.groups(rows, None);
            for &wanted in self.order.iter().rev() {
                let level = field(wanted);
                if level < self.levels {
                    self.by_field(&mut groups, wanted);
                } else {
                    self.by_total(&mut groups, wanted, self.levels, totals);
                }
            }
            lines.extend(groups.into_iter().map(|rows| Line {
                rows,
                shown: self.levels,
            }));
        } else {
            self.nested(rows, 0, totals, &mut lines);
        }
        if self.depth > 0 {
            let total = Line {
                rows: rows.to_vec(),
                shown: 0,
            };
            let at = if self.first { 0 } else { lines.len() };
            lines.insert(at, total);
        }
        lines
    }

    fn nested(&self, rows: &[usize], level: usize, totals: &Totals, lines: &mut Vec<Line>) {
        let mut groups = self.groups(rows, Some(level));
        for &wanted in &self.order {
            if field(wanted) == level {
                self.by_field(&mut groups, wanted);
            } else if field(wanted) >= self.levels && self.follows(level) {
                self.by_total(&mut groups, wanted, level + 1, totals);
            }
        }
        for rows in groups {
            let line = Line {
                rows,
                shown: level + 1,
            };
            if line.shown == self.levels {
                lines.push(line);
                continue;
            }
            let total = self.depth > line.shown;
            if total && self.first {
                lines.push(line.clone());
            }
            self.nested(&line.rows, line.shown, totals, lines);
            if total && !self.first {
                lines.push(line);
            }
        }
    }

    fn follows(&self, level: usize) -> bool {
        !self.last || level + 1 == self.levels
    }

    /// Every group whose total may decide the order.
    fn ordering(&self, rows: &[usize], level: usize, wanted: &mut dyn FnMut(Line, usize)) {
        let values = self.order.iter().map(|&wanted| field(wanted));
        let values: Vec<usize> = values.filter(|&at| at >= self.levels).collect();
        if values.is_empty() {
            return;
        }
        for group in self.groups(rows, (!self.table).then_some(level)) {
            for &value in values.iter().filter(|_| self.table || self.follows(level)) {
                let line = Line {
                    rows: group.clone(),
                    shown: if self.table { self.levels } else { level + 1 },
                };
                wanted(line, value - self.levels);
            }
            if !self.table && level + 1 < self.levels {
                self.ordering(&group, level + 1, wanted);
            }
        }
    }

    /// What a line shows in each field.
    fn labels(&self, line: &Line) -> Vec<Value> {
        let mut labels = vec![empty(); self.levels];
        if let Some(label) = labels.first_mut()
            && line.shown == 0
        {
            let name = if self.depth > 1 {
                "Grand Total"
            } else {
                "Total"
            };
            *label = Value::Text(name.to_owned());
        }
        for (level, label) in labels.iter_mut().enumerate().take(line.shown) {
            *label = match &self.fields[line.rows[0]][level] {
                Value::Blank => Value::Number(0.0),
                value => value.clone(),
            };
        }
        labels
    }

    /// The rows of the group that holds a line, one level up.
    fn parent(&self, line: &Line, rows: &[usize]) -> Vec<usize> {
        let level = line.shown.saturating_sub(1);
        let first = &self.keys[line.rows[0]][..level];
        let inside = |row: &&usize| self.keys[**row][..level] == *first;
        rows.iter().filter(inside).copied().collect()
    }
}

/// A whole number between two limits, or nothing when it is left out.
fn whole(
    engine: &mut Engine<'_>,
    input: Option<Operand>,
    least: i64,
    most: i64,
) -> Result<Scalar<Option<i64>>> {
    let value = match input {
        None | Some(Operand::Missing) => return Ok(Ok(None)),
        Some(input) => engine.scalar(input)?,
    };
    Ok(numeric(&value, engine.culture).and_then(|number| {
        let inside = (least as f64..=most as f64).contains(&number);
        if number.fract() == 0.0 && inside {
            Ok(Some(number as i64))
        } else {
            Err(invalid())
        }
    }))
}

/// The rows of an argument, or its error. Nothing is left of an argument that was not given.
fn listed(engine: &mut Engine<'_>, input: Option<Operand>) -> Result<Scalar<Vec<Vec<Value>>>> {
    let grid = match input {
        None | Some(Operand::Missing) => return Ok(Ok(Vec::new())),
        Some(Operand::Scalar(failure @ Value::Error(_))) => return Ok(Err(failure)),
        Some(input) => engine.materialize(input)?,
    };
    let width = grid.shape.columns as usize;
    engine.charge(grid.shape.rows as usize * size_of::<Vec<Value>>())?;
    Ok(Ok(grid.values.chunks(width).map(<[_]>::to_vec).collect()))
}

/// The result of a check that an error value ends.
macro_rules! given {
    ($value:expr) => {
        match $value {
            Ok(value) => value,
            Err(value) => return Ok(Err(value)),
        }
    };
}

struct Options {
    depth: Option<Operand>,
    order: Option<Operand>,
    table: bool,
    last: bool,
    /// How many values may decide the order.
    values: usize,
}

impl Bundle {
    /// The functions of an argument, or nothing when it holds something else.
    pub(super) fn new(items: Vec<Item>, way: Way) -> Option<Self> {
        let named = |item| match item {
            Item::Function(name) => Some((name.clone(), Callee::Function(name))),
            Item::Lambda(closure) => Some(("CUSTOM".to_owned(), Callee::Lambda(closure))),
            _ => None,
        };
        let list: Vec<_> = items.into_iter().map(named).collect::<Option<_>>()?;
        let way = if list.len() == 1 { Way::Single } else { way };
        Some(Self { list, way })
    }

    /// What the functions show as an array.
    pub(super) fn grid(&self) -> Grid {
        let count = self.list.len() as u32;
        let (rows, columns) = match self.way {
            Way::Down => (count, 1),
            _ => (1, count),
        };
        Grid {
            shape: Shape { rows, columns },
            values: vec![error("#CALC!"); self.list.len()],
        }
    }
}

impl Engine<'_> {
    fn side(&mut self, fields: Vec<Vec<Value>>, options: Options) -> Result<Scalar<Side>> {
        let levels = fields.first().map_or(0, Vec::len);
        let given = |option: &Option<Operand>| {
            option
                .as_ref()
                .is_some_and(|option| !matches!(option, Operand::Missing))
        };
        // A side without fields has neither totals nor an order.
        if levels == 0 && (given(&options.depth) || given(&options.order)) {
            return Ok(Err(invalid()));
        }
        let order = given!(listed(self, options.order)?);
        if order.len() > 1 && order[0].len() > 1 {
            return Ok(Err(invalid()));
        }
        let wanted: Vec<Value> = order.into_iter().flatten().collect();
        // Only a single number may name a column of values.
        let most = if wanted.len() == 1 {
            levels + options.values
        } else {
            levels
        };
        let mut order: Vec<i64> = Vec::with_capacity(wanted.len());
        for value in wanted {
            match value {
                Value::Number(n)
                    if n.fract() == 0.0
                        && n != 0.0
                        && n.abs() <= most as f64
                        && !order.iter().any(|&wanted| field(wanted) == field(n as i64)) =>
                {
                    order.push(n as i64);
                }
                failure @ Value::Error(_) => return Ok(Err(failure)),
                _ => return Ok(Err(invalid())),
            }
        }
        let limit = if options.table { 1 } else { levels as i64 };
        let depth = given!(whole(self, options.depth, -limit, limit)?);
        let by_value = order.iter().any(|&wanted| field(wanted) >= levels);
        let depth = depth.unwrap_or(if by_value && levels > 1 && !options.table {
            2
        } else {
            1
        });
        let mut keys = Vec::with_capacity(fields.len());
        for row in &fields {
            self.steps(row.len())?;
            let row: Vec<Key> = row.iter().map(Key::of).collect();
            self.charge(row.iter().map(|key| size_of::<Key>() + key.bytes()).sum())?;
            keys.push(row);
        }
        Ok(Ok(Side {
            fields,
            keys,
            levels,
            depth: depth.unsigned_abs() as usize,
            first: depth < 0,
            order,
            table: options.table,
            last: options.last,
        }))
    }

    /// Check the arguments of GROUPBY or PIVOTBY and prepare the first calls, or give the error.
    pub(super) fn table(
        &mut self,
        name: &str,
        mut items: Vec<Item>,
        accepts: impl Fn(&Callee, usize) -> bool,
        site: u64,
        bindings: usize,
    ) -> Result<Scalar<Table>> {
        let pivot = name == "PIVOTBY";
        // The first error among the arguments comes before every other check, a text for a number also gives one.
        let numbers: &[usize] = if pivot { &[4, 5, 7, 10] } else { &[3, 4, 7] };
        for (at, item) in items.iter().enumerate() {
            if let Item::Data(Operand::Scalar(value)) = item
                && (matches!(value, Value::Error(_)) || numbers.contains(&at))
                && let Err(failure) = numeric(value, self.culture)
            {
                return Ok(Err(failure));
            }
        }
        let function = items.remove(if pivot { 3 } else { 2 });
        let read = |(index, item): (usize, Item)| item.read_by(name, index);
        let mut args = items.into_iter().enumerate().map(read);
        let mut row_fields = given!(listed(self, args.next())?);
        let mut column_fields = if pivot {
            given!(listed(self, args.next())?)
        } else {
            Vec::new()
        };
        let values = args.next();
        let absent = matches!(values, Some(Operand::Missing));
        let mut values = given!(listed(self, values)?);
        let count = row_fields.len().max(column_fields.len()).max(values.len());
        self.charge(3 * count * size_of::<Vec<Value>>())?;
        if absent {
            let cells = if column_fields.is_empty() {
                Vec::new()
            } else {
                vec![empty()]
            };
            values = vec![cells; count];
        }
        for fields in [&mut row_fields, &mut column_fields] {
            if fields.is_empty() {
                *fields = vec![Vec::new(); count];
            }
        }
        let bundle = match function {
            Item::Data(Operand::Scalar(failure @ Value::Error(_))) => return Ok(Err(failure)),
            // Without values there is nothing to calculate.
            _ if absent => Bundle {
                list: Vec::new(),
                way: Way::Single,
            },
            Item::Functions(bundle) => bundle,
            item => match Bundle::new(vec![item], Way::Single) {
                Some(bundle) => bundle,
                None => return Ok(Err(invalid())),
            },
        };
        let sizes = [row_fields.len(), column_fields.len(), values.len()];
        if count == 0 || sizes.iter().any(|&size| size != count) {
            return Ok(Err(invalid()));
        }
        let mut pairs = Vec::with_capacity(bundle.list.len());
        for (_, callee) in &bundle.list {
            let pair = match callee {
                // Like a LAMBDA with two parameters it also gets the values of the whole.
                Callee::Function(_) => accepts(callee, 2) && !accepts(callee, 1),
                Callee::Lambda(_) => accepts(callee, 2),
            };
            if !pair && !accepts(callee, 1) {
                return Ok(Err(invalid()));
            }
            pairs.push(pair);
        }
        let header = given!(whole(self, args.next(), 0, 3)?);
        // Left out, a text above a number makes the first row a header.
        let guessed = header.is_none()
            && values.len() > 1
            && matches!(
                (values[0].first(), values[1].first()),
                (Some(Value::Text(_)), Some(Value::Number(_)))
            );
        let header = header.unwrap_or(i64::from(guessed));
        let removed = header == 1 || header == 3;
        let mut heads = [Vec::new(), Vec::new(), Vec::new()];
        if removed {
            heads[0] = row_fields.remove(0);
            heads[1] = values.remove(0);
            if pivot {
                heads[2] = column_fields.remove(0);
            }
        }
        for value in values.iter_mut().flatten() {
            if *value == Value::Blank {
                *value = empty();
            }
        }
        let width = values.first().map_or(0, Vec::len);
        let shown = if bundle.way == Way::Single {
            width
        } else if width == 1 || width == bundle.list.len() {
            bundle.list.len()
        } else {
            return Ok(Err(invalid()));
        };
        let (row_depth, row_order) = (args.next(), args.next());
        let (column_depth, column_order) = if pivot {
            (args.next(), args.next())
        } else {
            (None, None)
        };
        let filter = given!(listed(self, args.next())?);
        let last = args.next();
        let relation = given!(whole(self, last, 0, if pivot { 4 } else { 1 })?).unwrap_or(0);
        let single = width == 1 && row_fields.first().is_some_and(|row| row.len() == 1);
        let sortable = if bundle.way == Way::Down { 1 } else { shown };
        let down = given!(self.side(
            row_fields,
            Options {
                depth: row_depth,
                order: row_order,
                table: !pivot && relation == 1,
                last: false,
                values: sortable,
            },
        )?);
        let across = if pivot {
            Some(given!(self.side(
                column_fields,
                Options {
                    depth: column_depth,
                    order: column_order,
                    table: false,
                    last: true,
                    // Columns follow the totals of the first value only.
                    values: sortable.min(1),
                },
            )?))
        } else {
            None
        };
        let rows = given!(self.kept(filter, values.len(), removed, single)?);
        let names = match header {
            2 => Names::Made,
            3 => Names::Given,
            _ if guessed && bundle.way == Way::Across => Names::Given,
            _ => Names::Hidden,
        };
        let mut table = Table {
            bundle,
            pairs,
            down,
            across,
            values,
            heads,
            names,
            absent,
            relative: if pivot { relation } else { 2 },
            rows,
            lines: Vec::new(),
            columns: Vec::new(),
            calls: Vec::new(),
            results: Vec::new(),
            ordered: false,
            site,
            bindings,
            waiting: false,
        };
        table.ask_totals();
        self.reserve(&table)?;
        Ok(Ok(table))
    }

    /// The rows that the filter keeps.
    fn kept(
        &mut self,
        filter: Vec<Vec<Value>>,
        count: usize,
        removed: bool,
        single: bool,
    ) -> Result<Scalar<Vec<usize>>> {
        self.charge(count * size_of::<usize>())?;
        if filter.iter().any(|row| row.len() != 1) {
            return Ok(Err(invalid()));
        }
        // The header of a filter with one may hold anything.
        let skipped = usize::from(removed && filter.len() == count + 1);
        let mut wanted = Vec::with_capacity(count);
        for value in filter.into_iter().flatten().skip(skipped) {
            wanted.push(match value {
                Value::Boolean(wanted) => wanted,
                Value::Number(n) => n != 0.0,
                Value::Blank => false,
                _ => return Ok(Err(invalid())),
            });
        }
        if wanted.is_empty() {
            wanted = vec![true; count];
        } else if wanted.len() == 1 && count != 1 && single && !removed {
            wanted = vec![wanted[0]; count];
        }
        if wanted.len() != count {
            return Ok(Err(invalid()));
        }
        let rows: Vec<usize> = (0..count).filter(|&row| wanted[row]).collect();
        Ok(if rows.is_empty() {
            Err(invalid())
        } else {
            Ok(rows)
        })
    }

    fn reserve(&mut self, table: &Table) -> Result<()> {
        if table.calls.len() > self.context.cell_limit {
            return Err(EvalError::Limit);
        }
        let rows: usize = table
            .calls
            .iter()
            .map(|call| call.rows.len() + call.whole.len())
            .sum();
        self.steps(rows)?;
        self.charge(table.calls.len() * size_of::<Call>() + rows * size_of::<usize>())
    }

    /// Take the result of the last call, and ask for the next one.
    pub(super) fn turn(&mut self, table: &mut Table, result: Option<Item>) -> Result<Step> {
        if let Some(result) = result {
            let value = match result {
                // An array or a reference is refused, even one with a single cell.
                Item::Data(Operand::Scalar(value)) => match value {
                    Value::Blank => Value::Number(0.0),
                    value => value,
                },
                Item::Data(Operand::Missing) => Value::Number(0.0),
                Item::Data(_) => invalid(),
                _ => error("#CALC!"),
            };
            if let Value::Text(text) | Value::Error(text) = &value {
                self.charge(text.len())?;
            }
            table.results.push(value);
        }
        if table.results.len() == table.calls.len() && !table.ordered {
            table.arrange();
            self.reserve(table)?;
        }
        let Some(call) = table.calls.get(table.results.len()) else {
            return Ok(Step::Done(Item::Data(table.show(self)?)));
        };
        let (function, count) = (call.function, call.rows.len());
        let pair = table.pairs[function.min(table.pairs.len() - 1)];
        let mut arguments = Vec::with_capacity(2);
        for rows in [&call.rows, &call.whole]
            .into_iter()
            .take(1 + usize::from(pair))
        {
            let mut grid = self.grid(Shape {
                rows: rows.len() as u32,
                columns: 1,
            })?;
            let width = table.values[0].len();
            let column = function.min(width - 1);
            grid.values
                .extend(rows.iter().map(|&row| table.values[row][column].clone()));
            arguments.push(Item::Data(Operand::Array(grid)));
        }
        self.steps(count)?;
        Ok(Step::Call(arguments))
    }
}

impl Table {
    pub(super) fn site(&self) -> u64 {
        call::position(self.site, self.results.len() as u64)
    }

    pub(super) fn callee(&self) -> &Callee {
        let at = self.calls[self.results.len()].function;
        &self.bundle.list[at.min(self.bundle.list.len() - 1)].1
    }

    /// Columns of values, or functions, for each group.
    fn width(&self) -> usize {
        match self.bundle.way {
            Way::Single => self.values[0].len(),
            _ => self.bundle.list.len(),
        }
    }

    fn ask_totals(&mut self) {
        if self.absent {
            return;
        }
        let mut calls = Vec::new();
        let all = Line {
            rows: self.rows.clone(),
            shown: 0,
        };
        let mut ask = |line: &Line, column: &Line, rows: &[usize], function: usize| {
            calls.push(Call {
                function,
                rows: rows.to_vec(),
                whole: self.whole(line, column),
                group: (column.shown > 0, line.shown.max(column.shown)),
            });
        };
        // Rows follow totals only where the table shows them.
        if self.across.as_ref().is_none_or(|across| across.depth > 0) {
            let mut ask = |line: Line, function| ask(&line, &all, &line.rows, function);
            self.down.ordering(&self.rows, 0, &mut ask);
        }
        if let Some(across) = &self.across {
            let mut ask = |column: Line, function| ask(&all, &column, &column.rows, function);
            across.ordering(&self.rows, 0, &mut ask);
        }
        self.calls = calls;
    }

    /// The rows that a share of the cell between a line and a column refers to.
    fn whole(&self, line: &Line, column: &Line) -> Vec<usize> {
        let within = |rows: &[usize], others: &[usize]| -> Vec<usize> {
            let shared = |row: &&usize| others.binary_search(row).is_ok();
            rows.iter().filter(shared).copied().collect()
        };
        match (self.relative, &self.across) {
            _ if !self.pairs.contains(&true) => Vec::new(),
            (0, _) => column.rows.clone(),
            (1, _) => line.rows.clone(),
            (3, Some(across)) => within(&line.rows, &across.parent(column, &self.rows)),
            (4, _) => within(&self.down.parent(line, &self.rows), &column.rows),
            _ => self.rows.clone(),
        }
    }

    /// Order the lines by the totals, and plan a call for each cell that holds rows.
    fn arrange(&mut self) {
        self.ordered = true;
        let calls = std::mem::take(&mut self.calls).into_iter();
        let results = std::mem::take(&mut self.results);
        let (mut totals, mut across_totals) = (Totals::new(), Totals::new());
        for (call, value) in calls.zip(results) {
            let (across, shown) = call.group;
            let side = if across {
                &mut across_totals
            } else {
                &mut totals
            };
            side.insert((call.rows, shown, call.function), Key::of(&value));
        }
        self.lines = self.down.lines(&self.rows, &totals);
        if self.absent && self.down.levels == 0 {
            self.lines.clear();
        }
        self.columns = match &self.across {
            Some(across) => across.lines(&self.rows, &across_totals),
            None => vec![Line {
                rows: self.rows.clone(),
                shown: 0,
            }],
        };
        let members: Vec<Vec<bool>> = self
            .columns
            .iter()
            .map(|column| {
                let mut member = vec![false; self.values.len()];
                for &row in &column.rows {
                    member[row] = true;
                }
                member
            })
            .collect();
        if self.absent {
            return;
        }
        for line in &self.lines {
            for (column, member) in self.columns.iter().zip(&members) {
                let rows = line.rows.iter().copied().filter(|&row| member[row]);
                let rows: Vec<usize> = rows.collect();
                if rows.is_empty() {
                    continue;
                }
                let whole = self.whole(line, column);
                for function in 0..self.width() {
                    self.calls.push(Call {
                        function,
                        rows: rows.clone(),
                        whole: whole.clone(),
                        group: (false, 0),
                    });
                }
            }
        }
    }

    /// The names of the values or what stands for them.
    fn value_names(&self) -> Vec<Value> {
        let count = if self.bundle.way == Way::Down {
            1
        } else {
            self.width()
        };
        (0..count).map(|at| self.value_name(at)).collect()
    }

    fn value_name(&self, function: usize) -> Value {
        let column = function.min(self.values[0].len().saturating_sub(1));
        match self.names {
            Names::Made => Value::Text(format!("Value {}", column + 1)),
            _ => self.heads[1].get(column).cloned().unwrap_or_else(empty),
        }
    }

    fn field_names(&self, title: &str, head: &[Value], levels: usize) -> Vec<Value> {
        match self.names {
            Names::Made => (1..=levels)
                .map(|at| Value::Text(format!("{title} Field {at}")))
                .collect(),
            _ => head.to_vec(),
        }
    }

    /// Lay out the names, the labels and the results.
    fn show(&mut self, engine: &mut Engine<'_>) -> Result<Operand> {
        let mut out: Vec<Vec<Value>> = Vec::new();
        let (levels, width) = (self.down.levels, self.width());
        let down = self.bundle.way == Way::Down;
        let named = self.names != Names::Hidden;
        // Below each other, the functions of a pivot table also name their columns of values.
        let valued = down && named && self.across.is_some() && self.values[0].len() > 1;
        let lead = vec![empty(); levels + usize::from(down) + usize::from(valued)];
        let step = if down { 1 } else { width };
        let titles = self.bundle.list.iter().map(|(name, _)| name);
        let titles: Vec<Value> = titles.cloned().map(Value::Text).collect();
        let mut row_names = self.field_names("Row", &self.heads[0], levels);
        row_names.resize(lead.len(), empty());
        if let Some(across) = &self.across {
            if named && across.levels > 0 {
                let names = self.field_names("Column", &self.heads[2], across.levels);
                let names: std::result::Result<Vec<String>, Value> = names
                    .iter()
                    .map(|name| text(name, engine.culture))
                    .collect();
                let mut cells = vec![empty(); self.columns.len() * step];
                let full = |column: &Line| column.shown == across.levels;
                let at = self.columns.iter().position(full).unwrap_or(0);
                if let Some(cell) = cells.get_mut(at * step) {
                    *cell =
                        names.map_or_else(|failure| failure, |names| Value::Text(names.join(", ")));
                }
                out.push([lead.clone(), cells].concat());
            }
            for level in 0..across.levels {
                let labels = self.columns.iter().flat_map(|column| {
                    let label = across.labels(column).swap_remove(level);
                    std::iter::repeat_n(label, step)
                });
                let start = if valued && level + 1 == across.levels {
                    row_names.clone()
                } else {
                    lead.clone()
                };
                out.push([start, labels.collect()].concat());
            }
        }
        if self.bundle.way == Way::Across {
            let mut cells = lead.clone();
            for _ in &self.columns {
                cells.extend(titles.iter().cloned());
            }
            out.push(cells);
        }
        if named && !valued {
            let mut cells = row_names;
            for _ in &self.columns {
                cells.extend(self.value_names());
            }
            out.push(cells);
        }
        engine.steps(self.columns.len().saturating_mul(self.columns.len()))?;
        let misplaced = self.misplaced();
        let mut results = std::mem::take(&mut self.results).into_iter();
        for line in &self.lines {
            let mut cells = Vec::with_capacity(self.columns.len() * width);
            for column in &self.columns {
                let filled = line
                    .rows
                    .iter()
                    .any(|row| column.rows.binary_search(row).is_ok());
                for _ in 0..width {
                    let value = filled.then(|| results.next()).flatten();
                    cells.push(value.unwrap_or_else(empty));
                }
            }
            let read: Vec<Value> = misplaced
                .iter()
                .map(|(_, source)| source.map_or_else(empty, |source| cells[source].clone()))
                .collect();
            for ((cell, _), value) in misplaced.iter().zip(read) {
                cells[*cell] = value;
            }
            let labels = self.down.labels(line);
            if down {
                for (function, title) in titles.iter().enumerate() {
                    let mut row = labels.clone();
                    row.push(title.clone());
                    if valued {
                        row.push(self.value_name(function));
                    }
                    row.extend(cells.iter().skip(function).step_by(width).cloned());
                    out.push(row);
                }
            } else {
                out.push([labels, cells].concat());
            }
        }
        let shape = Shape {
            rows: u32::try_from(out.len()).map_err(|_| EvalError::Limit)?,
            columns: out.first().map_or(0, Vec::len) as u32,
        };
        let mut grid = engine.grid(shape)?;
        grid.values.extend(out.into_iter().flatten());
        Ok(grid.result())
    }

    /// With several columns of values, Excel reads the totals of a row from the wrong place. A total column at
    /// place `p` of a group with `n` columns of totals and values shows the `p * width - (n - 1)`th total of this
    /// group, or of the next larger one. The places count as if every total came last. Gives each cell its source.
    fn misplaced(&self) -> Vec<(usize, Option<usize>)> {
        let width = self.width();
        let Some(across) = &self.across else {
            return Vec::new();
        };
        if across.levels == 0 || self.values[0].len() < 2 || self.bundle.way != Way::Single {
            return Vec::new();
        }
        let within = |column: &Line, other: &Line, level: usize| {
            let key = |line: &Line| &across.keys[line.rows[0]][..level];
            column.shown >= level && key(column) == key(other)
        };
        let mut sources = Vec::new();
        for (index, total) in self.columns.iter().enumerate() {
            if total.shown == across.levels {
                continue;
            }
            // The first column and the source of each group around the total, from the smallest one.
            let groups: Vec<(i64, usize)> = (0..=total.shown)
                .rev()
                .filter_map(|level| {
                    let (mut count, mut before, mut inside, mut above) = (0_i64, 0, 0, 0);
                    let mut own = None;
                    for (at, column) in self.columns.iter().enumerate() {
                        if !within(column, total, level) {
                            continue;
                        }
                        count += 1;
                        before += usize::from(at < index);
                        if column.shown == level {
                            own = Some(at);
                        }
                        if column.shown > total.shown {
                            inside += usize::from(within(column, total, total.shown));
                        } else if column.shown < total.shown {
                            above += usize::from(within(column, total, column.shown));
                        }
                    }
                    let place = if across.first {
                        before + inside - above
                    } else {
                        before
                    };
                    Some(((place * width) as i64 - (count - 1), own?))
                })
                .collect();
            for at in 0..width {
                let source = groups.iter().find_map(|(first, own)| {
                    let found = usize::try_from(first + at as i64).ok()?;
                    (found < width).then_some(own * width + found)
                });
                sources.push((index * width + at, source));
            }
        }
        sources
    }
}
