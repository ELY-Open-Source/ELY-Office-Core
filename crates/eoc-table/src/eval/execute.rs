use std::borrow::Cow;
use std::collections::HashSet;

use super::{
    Engine, EvalError, Expr, Formula, Grid, ObjectId, Operand, Result, Shape, Value, call,
    reference::Load, scalar,
};
use crate::formula::NodeId;

struct Program<'a> {
    sheet: ObjectId,
    name: Option<String>,
    formula: Cow<'a, Formula>,
    seed: u64,
}

enum Phase {
    Enter,
    Apply,
    Check,
}

enum Task {
    Node(NodeId, Phase),
    EndName(bool),
    Select(Condition),
}

struct Condition {
    input: Grid,
    if_error: bool,
    take_true: bool,
    take_false: bool,
}

fn pop(values: &mut Vec<Operand>) -> Result<Operand> {
    values.pop().ok_or(EvalError::Limit)
}

fn split(values: &mut Vec<Operand>, count: usize) -> Result<Vec<Operand>> {
    let at = values.len().checked_sub(count).ok_or(EvalError::Limit)?;
    Ok(values.split_off(at))
}

fn push(work: &mut Vec<Task>, ids: &[NodeId]) {
    work.extend(ids.iter().rev().map(|&id| Task::Node(id, Phase::Enter)));
}

impl Engine<'_> {
    pub(super) fn run(&mut self, formula: &Formula) -> Result<Operand> {
        use Phase::*;
        use Task::*;
        let mut programs = vec![Program {
            sheet: self.at.table,
            name: None,
            formula: Cow::Borrowed(formula),
            seed: self.context.seed,
        }];
        let mut names = HashSet::new();
        let mut work = vec![Node(formula.root(), Enter)];
        let mut values = Vec::new();
        while let Some(task) = work.pop() {
            self.steps(1)?;
            let (id, phase) = match task {
                EndName(indirect) => {
                    let last = programs.pop().ok_or(EvalError::Limit)?;
                    names.remove(&(last.sheet, last.name.ok_or(EvalError::Limit)?));
                    if indirect && !matches!(values.last(), Some(Operand::Areas(_))) {
                        pop(&mut values)?;
                        values.push(Operand::error("#REF!"));
                    }
                    continue;
                }
                Select(test) => {
                    let result = self.choose(test, &mut values)?;
                    values.push(result);
                    continue;
                }
                Node(id, phase) => (id, phase),
            };
            let program = programs.last().ok_or(EvalError::Limit)?;
            let sheet = program.sheet;
            let code = &program.formula;
            let node = &code.nodes()[id];
            let site = call::position(program.seed, node.bytes.start as u64);
            let mut indirect = false;
            let next = match (phase, &node.kind) {
                (Enter, Expr::Number) => {
                    let raw = &code.source()[node.bytes.clone()];
                    let value = scalar::parse(raw).map_or_else(|e| e, scalar::number);
                    Load::Done(Operand::Scalar(value))
                }
                (Enter, Expr::Error(code)) => Load::Done(Operand::error(code)),
                (Enter, Expr::Text(text)) => {
                    self.charge(text.len())?;
                    Load::Done(Operand::Scalar(Value::Text(text.clone())))
                }
                (Enter, Expr::Boolean(b)) => Load::Done(Operand::Scalar(Value::Boolean(*b))),
                (Enter, Expr::Missing) => Load::Done(Operand::Missing),
                (Enter, Expr::Reference(index)) => {
                    self.resolve(&code.references()[*index], sheet, false)?
                }
                (Enter, Expr::Group(child)) => {
                    work.push(Node(*child, Enter));
                    continue;
                }
                (Enter, Expr::Unary { operand, .. }) => {
                    work.push(Node(id, Apply));
                    work.push(Node(*operand, Enter));
                    continue;
                }
                (Enter, Expr::Binary { left, right, .. }) => {
                    work.push(Node(id, Apply));
                    push(&mut work, &[*left, *right]);
                    continue;
                }
                (Enter, Expr::Array { items, .. }) => {
                    if items.len() > self.context.cell_limit {
                        return Err(EvalError::Limit);
                    }
                    work.push(Node(id, Apply));
                    push(&mut work, items);
                    continue;
                }
                (Enter, Expr::Call { name, arguments }) => {
                    let name = call::function(name);
                    if !call::arity(&name, arguments.len())? {
                        values.push(Operand::error("#VALUE!"));
                    } else if matches!(name.as_str(), "IF" | "IFERROR") {
                        work.push(Node(id, Check));
                        work.push(Node(arguments[0], Enter));
                    } else {
                        work.push(Node(id, Apply));
                        push(&mut work, arguments);
                    }
                    continue;
                }
                (Enter, Expr::Invoke { .. }) => {
                    return Err(EvalError::Unsupported("LAMBDA".into()));
                }
                (Apply, Expr::Unary { operator, .. }) => {
                    Load::Done(self.unary(*operator, pop(&mut values)?)?)
                }
                (Apply, Expr::Binary { operator, .. }) => {
                    let right = pop(&mut values)?;
                    Load::Done(self.binary(*operator, pop(&mut values)?, right)?)
                }
                (
                    Apply,
                    Expr::Array {
                        rows,
                        columns,
                        items,
                    },
                ) => {
                    let mut grid = self.grid(Shape {
                        rows: *rows as u32,
                        columns: *columns as u32,
                    })?;
                    grid.values.extend(
                        split(&mut values, items.len())?
                            .into_iter()
                            .map(Operand::into_scalar),
                    );
                    Load::Done(Operand::Array(grid))
                }
                (Apply, Expr::Call { name, arguments }) => {
                    let name = call::function(name);
                    indirect = name == "INDIRECT";
                    self.call(&name, split(&mut values, arguments.len())?, sheet, site)?
                }
                (Check, Expr::Call { name, arguments }) => {
                    self.branch(
                        call::function(name) == "IFERROR",
                        arguments,
                        &mut values,
                        &mut work,
                    )?;
                    continue;
                }
                _ => return Err(EvalError::Limit),
            };
            match next {
                Load::Done(result) => values.push(result),
                Load::Name {
                    sheet,
                    name,
                    formula,
                } => {
                    if !names.insert((sheet, name.clone())) {
                        values.push(Operand::error(if indirect { "#REF!" } else { "#NAME?" }));
                        continue;
                    }
                    self.charge(std::mem::size_of_val(formula.nodes()))?;
                    work.push(EndName(indirect));
                    work.push(Node(formula.root(), Enter));
                    programs.push(Program {
                        sheet,
                        name: Some(name),
                        formula: Cow::Owned(formula),
                        seed: site,
                    });
                }
            }
        }
        if values.len() != 1 {
            return Err(EvalError::Limit);
        }
        pop(&mut values)
    }

    fn branch(
        &mut self,
        if_error: bool,
        args: &[NodeId],
        values: &mut Vec<Operand>,
        work: &mut Vec<Task>,
    ) -> Result<()> {
        let mut input = self.materialize(pop(values)?)?;
        if !if_error {
            for value in &mut input.values {
                *value = scalar::logical(value).map_or_else(|error| error, Value::Boolean);
            }
        }
        let take_true = !if_error && input.values.contains(&Value::Boolean(true));
        let needs_false = if if_error {
            input.values.iter().any(|v| matches!(v, Value::Error(_)))
        } else {
            input.values.contains(&Value::Boolean(false))
        };
        let fallback = args
            .get(if if_error { 1 } else { 2 })
            .copied()
            .filter(|_| needs_false);
        if !input.shape.single() {
            work.push(Task::Select(Condition {
                input,
                if_error,
                take_true,
                take_false: fallback.is_some(),
            }));
        } else if !take_true && fallback.is_none() {
            values.push(input.result());
            return Ok(());
        }
        if let Some(other) = fallback {
            work.push(Task::Node(other, Phase::Enter));
        }
        if take_true {
            work.push(Task::Node(args[1], Phase::Enter));
        }
        Ok(())
    }

    fn choose(&mut self, test: Condition, values: &mut Vec<Operand>) -> Result<Operand> {
        let no = if test.take_false {
            pop(values)?
        } else {
            Operand::Scalar(Value::Boolean(false))
        };
        let yes = if test.take_true {
            pop(values)?
        } else {
            Operand::Missing
        };
        let shape = test.input.shape.join(yes.shape()).join(no.shape());
        let mut output = self.grid(shape)?;
        for row in 0..shape.rows {
            for col in 0..shape.columns {
                let value = match test.input.get(row, col) {
                    None => scalar::error("#N/A"),
                    Some(Value::Error(_)) if test.if_error => self.selected(&no, row, col)?,
                    Some(value) if test.if_error => value.clone(),
                    Some(Value::Boolean(true)) => self.selected(&yes, row, col)?,
                    Some(Value::Boolean(false)) => self.selected(&no, row, col)?,
                    Some(error) => error.clone(),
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
