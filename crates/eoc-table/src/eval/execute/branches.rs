use super::{
    Engine, EvalError, Grid, Item, NodeId, Operand, Phase, Result, Shape, Task, Value, pop, scalar,
    split,
};
use crate::format::Locale;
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
}

pub(super) struct Cases {
    pub call: NodeId,
    pub index: usize,
    test: Option<Grid>,
    previous: Selection,
}

fn classify(name: &str, value: Value, count: usize, locale: Locale) -> Choice {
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
        "CHOOSE" => match scalar::numeric(&value, locale).map(|n| n as usize) {
            Ok(i) if (1..count).contains(&i) => Pick(i),
            Ok(_) => Keep(scalar::error("#VALUE!")),
            Err(e) => Keep(e),
        },
        _ => Keep(value),
    }
}

impl Selection {
    fn start() -> Self {
        Self {
            shape: Shape::ONE,
            cells: vec![Choice::Next],
        }
    }

    fn get(&self, row: u32, column: u32) -> Choice {
        self.shape
            .index(row, column)
            .and_then(|i| self.cells.get(i))
            .cloned()
            .unwrap_or_else(|| Choice::Keep(scalar::error("#N/A")))
    }

    fn schedule(
        mut self,
        args: &[NodeId],
        all: bool,
        values: &mut Vec<Item>,
        work: &mut Vec<Task>,
    ) -> Result<()> {
        if self.shape.single() {
            match self.cells.pop().ok_or(EvalError::Limit)? {
                Choice::Pick(i) => work.push(Task::Node(args[i], Phase::Enter)),
                Choice::Keep(value) => values.push(Item::Data(Operand::Scalar(value))),
                Choice::Next => return Err(EvalError::Limit),
            }
            return Ok(());
        }
        let mut used = vec![false; args.len()];
        if all {
            used[1..].fill(true);
        }
        for choice in &self.cells {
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
        for choice in &mut self.cells {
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
        let input = self.materialize(pop(values)?)?;
        match name {
            "SWITCH" => {
                work.push(Task::Compare(Cases {
                    call: id,
                    index: 1,
                    test: Some(input),
                    previous: Selection::start(),
                }));
                work.push(Task::Node(args[1], Phase::Enter));
                Ok(())
            }
            "IFS" => self.compare(
                Cases {
                    call: id,
                    index: 0,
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
                    .map(|v| classify(name, v, args.len(), self.locale))
                    .collect();
                Selection {
                    shape: input.shape,
                    cells,
                }
                .schedule(args, name == "CHOOSE", values, work)
            }
        }
    }

    pub(super) fn compare(
        &mut self,
        case: Cases,
        args: &[NodeId],
        input: Grid,
        values: &mut Vec<Item>,
        work: &mut Vec<Task>,
    ) -> Result<()> {
        use Choice::*;
        let next = case.index + 2;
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
                                self.locale,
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
        let previous = Selection { shape, cells };
        if more {
            work.push(Task::Compare(Cases {
                previous,
                index: next,
                ..case
            }));
            work.push(Task::Node(args[next], Phase::Enter));
            Ok(())
        } else {
            previous.schedule(args, false, values, work)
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
