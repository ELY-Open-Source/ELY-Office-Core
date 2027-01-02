use super::{
    Engine, EvalError, Grid, Item, NodeId, Operand, Phase, Result, Shape, Task, Value, scalar,
    split,
};
use crate::format::Culture;
use crate::formula::Binary;

#[derive(Clone)]
enum Choice {
    Pick(usize),
    Keep(Value),
    Next,
}

pub(super) struct Selection {
    shape: Shape,
    cells: Vec<Choice>,
    /// The choice for positions that the tested array does not have.
    outside: Choice,
}

pub(super) struct Cases {
    pub call: NodeId,
    pub index: usize,
    /// From this argument on, unused arguments count toward the size of the result.
    wide: Option<usize>,
    test: Option<Grid>,
    previous: Selection,
}

/// SWITCH compares a blank as zero.
fn numbered(mut grid: Grid) -> Grid {
    for value in &mut grid.values {
        if *value == Value::Blank {
            *value = Value::Number(0.0);
        }
    }
    grid
}

fn unavailable() -> Choice {
    Choice::Keep(scalar::error("#N/A"))
}

fn classify(name: &str, value: Value, count: usize, culture: Culture) -> Choice {
    use Choice::*;
    match name {
        "IF" => match scalar::logical(&value) {
            Ok(true) => Pick(1),
            Ok(false) if count == 3 => Pick(2),
            Ok(false) => Keep(Value::Boolean(false)),
            Err(e) => Keep(e),
        },
        "IFERROR" if matches!(value, Value::Error(_)) => Pick(1),
        "IFNA" if matches!(&value,Value::Error(s) if s=="#N/A") => Pick(1),
        "CHOOSE" => match scalar::numeric(&value, culture).map(|n| n as usize) {
            Ok(i) if (1..count).contains(&i) => Pick(i),
            Ok(_) => Keep(scalar::error("#VALUE!")),
            Err(e) => Keep(e),
        },
        _ => Keep(value),
    }
}

impl Cases {
    /// SWITCH compares a value, IFS takes the first condition that holds.
    pub fn name(&self) -> &'static str {
        if self.test.is_some() { "SWITCH" } else { "IFS" }
    }
}

impl Selection {
    fn start() -> Self {
        Self {
            shape: Shape::ONE,
            cells: vec![Choice::Next],
            outside: unavailable(),
        }
    }

    fn get(&self, row: u32, column: u32) -> Choice {
        self.shape
            .index(row, column)
            .and_then(|i| self.cells.get(i))
            .unwrap_or(&self.outside)
            .clone()
    }

    fn schedule(
        mut self,
        args: &[NodeId],
        wide: Option<usize>,
        values: &mut Vec<Item>,
        work: &mut Vec<Task>,
    ) -> Result<()> {
        if self.shape.single() && wide.is_none() {
            match self.cells.pop().ok_or(EvalError::Limit)? {
                Choice::Pick(i) => work.push(Task::Node(args[i], Phase::Enter)),
                Choice::Keep(value) => values.push(Item::Data(Operand::Scalar(value))),
                Choice::Next => return Err(EvalError::Limit),
            }
            return Ok(());
        }
        let mut used = vec![false; args.len()];
        if let Some(first) = wide {
            used[first..].fill(true);
        }
        for choice in self.cells.iter().chain([&self.outside]) {
            if let Choice::Pick(i) = choice {
                used[*i] = true;
            }
        }
        let mut indices = vec![0; args.len()];
        let mut selected = Vec::new();
        for (i, &id) in args.iter().enumerate() {
            if used[i] {
                indices[i] = selected.len();
                selected.push(id);
            }
        }
        for choice in self.cells.iter_mut().chain([&mut self.outside]) {
            if let Choice::Pick(i) = choice {
                *i = indices[*i];
            }
        }
        work.push(Task::Select(self, selected.len()));
        super::push(work, &selected);
        Ok(())
    }
}

impl Engine<'_> {
    pub(super) fn branch(
        &mut self,
        id: NodeId,
        name: &str,
        args: &[NodeId],
        values: &mut Vec<Item>,
        work: &mut Vec<Task>,
    ) -> Result<()> {
        let item = values.pop().ok_or(EvalError::Limit)?;
        // A function is not an error.
        if matches!(name, "IFERROR" | "IFNA") && !matches!(item, Item::Data(_)) {
            values.push(item);
            return Ok(());
        }
        if matches!(&item, Item::Data(Operand::Array(grid)) if grid.shape.single()) {
            work.push(Task::Array);
        }
        let input = self.materialize(item.read_by(name, 0))?;
        match name {
            "SWITCH" => {
                if let [error @ Value::Error(_)] = input.values.as_slice() {
                    values.push(Item::Data(Operand::Scalar(error.clone())));
                    return Ok(());
                }
                work.push(Task::Compare(Cases {
                    call: id,
                    index: 1,
                    wide: (!input.shape.single()).then_some(1),
                    test: Some(numbered(input)),
                    previous: Selection::start(),
                }));
                work.push(Task::Node(args[1], Phase::Enter));
                Ok(())
            }
            "IFS" => self.compare(
                Cases {
                    call: id,
                    index: 0,
                    wide: None,
                    test: None,
                    previous: Selection::start(),
                },
                args,
                input,
                values,
                work,
            ),
            _ => {
                self.charge(input.values.len() * size_of::<Choice>())?;
                let cells = input
                    .values
                    .into_iter()
                    .map(|v| classify(name, v, args.len(), self.culture))
                    .collect();
                let wide = (!input.shape.single()).then_some(1);
                Selection {
                    shape: input.shape,
                    cells,
                    outside: if matches!(name, "IFERROR" | "IFNA") {
                        Choice::Pick(1)
                    } else {
                        unavailable()
                    },
                }
                .schedule(args, wide, values, work)
            }
        }
    }

    pub(super) fn compare(
        &mut self,
        mut case: Cases,
        args: &[NodeId],
        mut input: Grid,
        values: &mut Vec<Item>,
        work: &mut Vec<Task>,
    ) -> Result<()> {
        use Choice::*;
        let next = case.index + 2;
        if case.test.is_some() {
            input = numbered(input);
        }
        // SWITCH measures every argument once an array takes part, IFS only those from the array on.
        let switch = case.test.is_some();
        if !input.shape.single()
            || !switch
                && matches!(input.values.as_slice(), [Value::Text(_)])
                && scalar::logical(&input.values[0]).is_err()
        {
            case.wide.get_or_insert(if switch { 1 } else { case.index });
        }
        let mut shape = case.previous.shape.join(input.shape);
        if let Some(grid) = &case.test {
            shape = shape.join(grid.shape);
        }
        let count = (shape.rows as usize)
            .checked_mul(shape.columns as usize)
            .ok_or(EvalError::Limit)?;
        if count > self.context.cell_limit {
            return Err(EvalError::Limit);
        }
        self.charge(
            count
                .checked_mul(size_of::<Choice>())
                .ok_or(EvalError::Limit)?,
        )?;
        let mut cells = Vec::with_capacity(count);
        let mut more = false;
        for r in 0..shape.rows {
            for c in 0..shape.columns {
                self.batch(cells.len())?;
                let prior = case.previous.get(r, c);
                if !matches!(prior, Next) {
                    if let Keep(Value::Text(s) | Value::Error(s)) = &prior {
                        self.charge(s.len())?;
                    }
                    cells.push(prior);
                    continue;
                }
                let predicate = match (input.get(r, c), &case.test) {
                    (Some(b), Some(grid)) => grid.get(r, c).map_or_else(
                        || Err(scalar::error("#N/A")),
                        |a| {
                            scalar::logical(&scalar::binary(
                                Binary::Equal,
                                a,
                                b,
                                false,
                                self.culture,
                            ))
                        },
                    ),
                    (Some(v), None) => scalar::logical(v),
                    _ => Err(scalar::error("#N/A")),
                };
                cells.push(match predicate {
                    Ok(true) => Pick(case.index + 1),
                    Ok(false) if next + 1 < args.len() => {
                        more = true;
                        Next
                    }
                    Ok(false) if next < args.len() => Pick(next),
                    Ok(false) => Keep(scalar::error("#N/A")),
                    Err(e) => Keep(e),
                });
            }
        }
        let previous = Selection {
            shape,
            cells,
            outside: unavailable(),
        };
        if more {
            work.push(Task::Compare(Cases {
                previous,
                index: next,
                ..case
            }));
            work.push(Task::Node(args[next], Phase::Enter));
            Ok(())
        } else {
            previous.schedule(args, case.wide, values, work)
        }
    }

    pub(super) fn select(
        &mut self,
        selection: Selection,
        count: usize,
        values: &mut Vec<Item>,
    ) -> Result<Operand> {
        let items = split(values, count)?;
        let shape = items
            .iter()
            .fold(selection.shape, |shape, a| shape.join(a.shape()));
        let mut output = self.grid(shape)?;
        for r in 0..shape.rows {
            for c in 0..shape.columns {
                self.batch(output.values.len())?;
                let value = match selection.get(r, c) {
                    Choice::Keep(value) => value,
                    Choice::Pick(i) => self.selected(&items[i], r, c)?,
                    Choice::Next => return Err(EvalError::Limit),
                };
                if let Value::Text(s) | Value::Error(s) = &value {
                    self.charge(s.len())?;
                }
                output.values.push(value);
            }
        }
        Ok(output.result())
    }
}
