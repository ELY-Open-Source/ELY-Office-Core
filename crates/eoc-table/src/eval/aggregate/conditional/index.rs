//! Equality criteria share one ordered pass for all requested keys. Other predicates retain their exact argument.
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, btree_map::Entry};

use super::{
    Accumulator, Binary, Conditional, Criterion, Engine, EvalError, Result, Series, Value, scalar,
    size,
};
use crate::eval::{
    CellRange, MAX_WORK,
    aggregate::Function,
    scans::{Cost, payload},
};

#[derive(Default)]
pub(in crate::eval) struct Indexes {
    ranges: HashMap<Signature, Option<Groups>>,
}

#[derive(Eq, PartialEq, Hash)]
pub(super) struct Signature {
    locale: super::Locale,
    inputs: Vec<CellRange>,
    tests: Vec<(usize, Rule)>,
    result: Option<usize>,
    function: Function,
    sum_ifs: bool,
    average_ifs: bool,
}

#[derive(Eq, PartialEq, Hash)]
enum Rule {
    Number,
    Text,
    Boolean,
    Fixed(String),
}

// The comparison used by COUNTIF is intentionally different from exact lookup.
struct Numeric(f64);

impl PartialEq for Numeric {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Numeric {}

impl PartialOrd for Numeric {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Numeric {
    fn cmp(&self, other: &Self) -> Ordering {
        scalar::compare_numbers(self.0, other.0)
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Number(Numeric),
    Text(String),
    Boolean(bool),
}

impl Rule {
    fn for_test(test: &Criterion, input: &Value) -> Option<Self> {
        if test.op == Binary::Equal && !test.pattern {
            match test.expected {
                Value::Number(_) => Some(Self::Number),
                Value::Text(_) => Some(Self::Text),
                Value::Boolean(_) => Some(Self::Boolean),
                _ => None,
            }
        } else if let Value::Text(text) = input {
            Some(Self::Fixed(text.clone()))
        } else {
            None
        }
    }

    fn key(&self, value: &Value, numeric_blanks: bool, locale: super::Locale) -> Option<Key> {
        match (self, value) {
            (Self::Number, Value::Number(n)) => Some(Key::Number(Numeric(*n))),
            (Self::Number, Value::Text(text)) => {
                Some(Key::Number(Numeric(scalar::parse_in(text, locale).ok()?)))
            }
            (Self::Number, Value::Blank) if numeric_blanks => Some(Key::Number(Numeric(0.))),
            (Self::Number, Value::Boolean(b)) if numeric_blanks => {
                Some(Key::Number(Numeric(f64::from(u8::from(*b)))))
            }
            (Self::Text, Value::Text(s)) => Some(Key::Text(s.to_uppercase())),
            (Self::Text, Value::Error(s)) => Some(Key::Text(s.to_ascii_uppercase())),
            (Self::Text, Value::Blank) => Some(Key::Text(String::new())),
            (Self::Boolean, Value::Boolean(b)) => Some(Key::Boolean(*b)),
            _ => None,
        }
    }
}

impl Cost {
    fn add(&mut self, other: Self) {
        self.reads += other.reads;
        self.bytes += other.bytes;
        self.steps += other.steps;
    }
}

struct Column<'a> {
    cells: &'a [(u64, Value)],
    last: Option<u64>,
}

impl<'a> Column<'a> {
    fn read(&mut self, index: Option<u64>, cost: &mut Cost) -> &'a Value {
        let Some(at) = index else {
            return &Value::Blank;
        };
        while self.cells.first().is_some_and(|cell| cell.0 < at) {
            self.cells = &self.cells[1..];
        }
        let Some((_, value)) = self.cells.first().filter(|item| item.0 == at) else {
            return &Value::Blank;
        };
        if self.last.replace(at) != Some(at) {
            cost.reads += 1;
            cost.bytes += payload(value);
        }
        value
    }
}

#[derive(Default)]
struct Group {
    cost: Cost,
    result: Option<std::result::Result<Accumulator, (Value, Cost)>>,
}

struct Groups {
    base: Cost,
    children: BTreeMap<(usize, Key), usize>,
    nodes: Vec<Group>,
}

impl Groups {
    fn single(base: Cost, acc: Accumulator, cost: Cost) -> Self {
        Self {
            base,
            children: BTreeMap::new(),
            nodes: vec![Group {
                cost,
                result: Some(Ok(acc)),
            }],
        }
    }

    fn answer(&self, keys: Vec<Key>, function: Function) -> (Value, Cost) {
        let mut node = 0;
        let mut cost = self.nodes[0].cost;
        for key in keys {
            let Some(&found) = self.children.get(&(node, key)) else {
                return (Accumulator::new(function).finish(), cost);
            };
            node = found;
            cost.add(self.nodes[node].cost);
        }
        match &self.nodes[node].result {
            Some(Err(answer)) => answer.clone(),
            Some(Ok(acc)) => (acc.finish(), cost),
            None => (Accumulator::new(function).finish(), cost),
        }
    }
}

struct Builder<'a> {
    signature: &'a Signature,
    tests: &'a [Criterion],
    columns: Vec<Column<'a>>,
    trail: Vec<usize>,
    groups: Groups,
    available: usize,
    work: usize,
}

impl Builder<'_> {
    fn child(&mut self, parent: usize, key: Key) -> Option<usize> {
        match self.groups.children.entry((parent, key)) {
            Entry::Occupied(item) => Some(*item.get()),
            Entry::Vacant(item) => {
                let length = match &item.key().1 {
                    Key::Text(text) => text.len(),
                    _ => 0,
                };
                let bytes = 2 * (size_of::<(usize, Key, usize)>() + size_of::<Group>()) + length;
                self.available = self.available.checked_sub(bytes)?;
                self.groups.nodes.try_reserve(1).ok()?;
                let index = self.groups.nodes.len();
                self.groups.nodes.push(Group::default());
                item.insert(index);
                Some(index)
            }
        }
    }

    fn record(&mut self, position: Option<u64>, count: u64) -> Option<()> {
        let mut node = 0;
        self.trail.clear();
        self.trail.push(node);
        for (i, (column, rule)) in self.signature.tests.iter().enumerate() {
            let cost = &mut self.groups.nodes[node].cost;
            let value = self.columns[*column].read(position, cost);
            if matches!(rule, Rule::Fixed(_)) {
                let accepted = self.tests[i]
                    .test(value, self.signature.average_ifs, |steps| {
                        self.work = self.work.checked_sub(steps).ok_or(EvalError::Limit)?;
                        cost.steps += steps;
                        Ok(())
                    })
                    .ok()?;
                if !accepted {
                    return Some(());
                }
            } else {
                let Some(key) = rule.key(value, self.signature.average_ifs, self.signature.locale)
                else {
                    return Some(());
                };
                node = self.child(node, key)?;
                self.trail.push(node);
            }
        }
        let group = &mut self.groups.nodes[node];
        let Ok(acc) = group
            .result
            .get_or_insert_with(|| Ok(Accumulator::new(self.signature.function)))
        else {
            return Some(());
        };
        if let Some(index) = self.signature.result {
            let value = self.columns[index].read(position, &mut group.cost);
            let direct = self.signature.sum_ifs && matches!(value, Value::Boolean(_));
            if let Err(error) = acc.push(value, direct) {
                // A later row in another bucket must not change this key's first error or read budget.
                self.available = self.available.checked_sub(payload(&error))?;
                let mut cost = Cost::default();
                for &index in &self.trail {
                    cost.add(self.groups.nodes[index].cost);
                }
                self.groups.nodes[node].result = Some(Err((error, cost)));
            }
        } else {
            acc.count += count;
        }
        Some(())
    }
}

impl Signature {
    /// Every test keeps its exact argument, so one pass answers the whole signature.
    pub(super) fn fixed(&self) -> bool {
        self.tests
            .iter()
            .all(|(_, rule)| matches!(rule, Rule::Fixed(_)))
    }
}

impl Conditional {
    fn signature(&self, engine: &Engine<'_>) -> Option<(Signature, Vec<Criterion>, Vec<Key>)> {
        let mut inputs = Vec::with_capacity(self.inputs.len());
        for source in &self.inputs {
            let Series::Indexed { area, .. } = source else {
                return None;
            };
            inputs.push(*area);
        }
        let mut tests = Vec::with_capacity(self.tests.len());
        let mut parsed = Vec::new();
        let mut keys = Vec::new();
        for (index, values) in &self.tests {
            let value = values.get(0, 0)?;
            let test = Criterion::parse(value, false, engine).ok()?;
            let rule = Rule::for_test(&test, value)?;
            if !matches!(rule, Rule::Fixed(_)) {
                keys.push(rule.key(&test.expected, self.average_ifs, engine.locale)?);
            }
            parsed.push(test);
            tests.push((*index, rule));
        }
        Some((
            Signature {
                locale: engine.locale,
                inputs,
                tests,
                result: self.result,
                function: self.function,
                sum_ifs: self.sum_ifs,
                average_ifs: self.average_ifs,
            },
            parsed,
            keys,
        ))
    }

    fn build(
        &self,
        engine: &Engine<'_>,
        signature: &Signature,
        tests: &[Criterion],
        indices: &[u64],
        base: Cost,
        remaining: usize,
    ) -> Option<(Groups, usize)> {
        let mut columns = Vec::new();
        for series in &self.inputs {
            let Series::Indexed { data, .. } = series else {
                return None;
            };
            columns.push(Column {
                cells: &data.cells,
                last: None,
            });
        }
        let mut builder = Builder {
            signature,
            tests,
            columns,
            trail: Vec::new(),
            groups: Groups {
                base,
                children: BTreeMap::new(),
                nodes: vec![Group::default()],
            },
            available: remaining.checked_sub(size_of::<Group>())?,
            work: MAX_WORK,
        };
        if self.result.is_none() {
            let implicit = size(self.inputs[0].shape()) - indices.len() as u64;
            if implicit > 0 {
                builder.record(None, implicit)?;
            }
        }
        for (offset, &index) in indices.iter().enumerate() {
            engine.batch(offset).ok()?;
            builder.record(Some(index), 1)?;
        }
        Some((builder.groups, remaining - builder.available))
    }

    pub(super) fn indexed(&mut self, engine: &mut Engine<'_>) -> Result<Option<Value>> {
        let Some((signature, tests, keys)) = self.signature(engine) else {
            return Ok(None);
        };
        let Some(scans) = engine.scans.as_deref_mut() else {
            return Ok(None);
        };
        if let Some(cached) = scans.aggregates.ranges.get(&signature) {
            let Some(groups) = cached else {
                return Ok(None);
            };
            scans.stats.aggregate_hits += 1;
            let (answer, mut cost) = groups.answer(keys, self.function);
            cost.add(groups.base);
            cost.spend(engine)?;
            return Ok(Some(answer));
        }
        let fixed_bytes = signature
            .tests
            .iter()
            .map(|(_, rule)| match rule {
                Rule::Fixed(s) => s.len(),
                _ => 0,
            })
            .sum::<usize>();
        if !scans.reserve(
            512 + self.inputs.len() * size_of::<CellRange>()
                + self.tests.len() * size_of::<(usize, Rule)>()
                + fixed_bytes,
        ) {
            return Ok(None);
        }
        let columns = self.columns(scans, &signature, &tests);
        let remaining = scans.available();
        let before = engine.bytes;
        let indices = Series::positions(engine, self.sources())?;
        engine.charge(size_of::<Value>())?;
        let steps = indices
            .len()
            .max(1)
            .checked_mul(tests.len())
            .ok_or(EvalError::Limit)?;
        engine.steps(steps)?;
        let base = Cost {
            reads: 0,
            bytes: before - engine.bytes,
            steps,
        };
        let filtered = columns
            .filter(|_| remaining >= size_of::<Group>())
            .and_then(|columns| self.filter(engine, &columns, &tests));
        let built = match filtered {
            Some((acc, cost)) => Some((Groups::single(base, acc, cost), size_of::<Group>())),
            None => self.build(engine, &signature, &tests, &indices, base, remaining),
        };
        engine.checkpoint()?;
        let scans = engine.scans.as_deref_mut().ok_or(EvalError::Limit)?;
        if let Some((groups, bytes)) = built
            && scans.reserve(bytes)
        {
            let (answer, cost) = groups.answer(keys, self.function);
            scans.stats.aggregate_builds += 1;
            scans.aggregates.ranges.insert(signature, Some(groups));
            cost.spend(engine)?;
            return Ok(Some(answer));
        }
        scans.aggregates.ranges.insert(signature, None);
        self.calculate(engine, &indices, 0, 0).map(Some)
    }
}
