mod branches;
pub(super) mod helpers;
mod locals;
pub(super) mod tables;

use super::{
    Engine, EvalError, Expr, Formula, Grid, ObjectId, Operand, Result, Shape, Value, call,
    reference::Load, scalar,
};
use crate::formula::NodeId;
use Item::Data;
use branches::{Cases, Selection};
use helpers::{Callee, Each, Step};
use locals::{Closure, Frame, Item, accepts, identifier, parameter, parameters};
use std::borrow::Cow;
use std::collections::HashSet;
use tables::{Table, Way};

struct Program<'a> {
    sheet: ObjectId,
    formula: Cow<'a, Formula>,
}

enum Phase {
    Enter,
    Apply,
    Check,
}

enum Task {
    Node(NodeId, Phase),
    Restore(Frame),
    EndName(Frame, String, bool),
    Bind(NodeId, usize),
    Invoke(NodeId),
    ApplyLambda(Closure, u64),
    Function(String),
    Bundle(usize, Way),
    Repeat(Turns),
    Select(Selection, usize),
    Compare(Cases),
    MultiLookup(Grid, Vec<usize>),
    Omit,
}

/// A function that calls another one again and again.
enum Turns {
    Parts(Box<Each>),
    Table(Box<Table>),
}

fn pop(values: &mut Vec<Item>) -> Result<Operand> {
    values.pop().map(Item::data).ok_or(EvalError::Limit)
}

fn split(values: &mut Vec<Item>, count: usize) -> Result<Vec<Operand>> {
    let start = values.len().checked_sub(count).ok_or(EvalError::Limit)?;
    Ok(values.drain(start..).map(Item::data).collect())
}

fn push(work: &mut Vec<Task>, ids: &[NodeId]) {
    work.extend(ids.iter().rev().map(|&id| Task::Node(id, Phase::Enter)));
}

fn args(code: &Formula, id: NodeId) -> Result<&[NodeId]> {
    match &code.nodes()[id].kind {
        Expr::Call { arguments, .. } | Expr::Invoke { arguments, .. } => Ok(arguments),
        _ => Err(EvalError::Limit),
    }
}

impl Engine<'_> {
    pub(super) fn run(&mut self, formula: &Formula) -> Result<Operand> {
        use Phase::*;
        use Task::*;
        let mut programs = vec![Program {
            sheet: self.at.table,
            formula: Cow::Borrowed(formula),
        }];
        let mut frame = Frame {
            program: 0,
            root: formula.root(),
            locals: None,
            seed: self.context.seed,
            depth: 0,
        };
        let mut bindings = Vec::new();
        let mut names = HashSet::new();
        let mut work = vec![Node(formula.root(), Enter)];
        let mut values = Vec::new();
        while let Some(task) = work.pop() {
            self.steps(1)?;
            let program = &programs[frame.program];
            let sheet = program.sheet;
            let code = &program.formula;
            let (id, phase) = match task {
                Restore(previous) => {
                    frame = previous;
                    continue;
                }
                EndName(previous, name, indirect) => {
                    names.remove(&(sheet, name));
                    frame = previous;
                    if indirect && !matches!(values.last(), Some(Data(Operand::Areas(_)))) {
                        pop(&mut values)?;
                        values.push(Data(Operand::error("#REF!")));
                    }
                    continue;
                }
                Bind(id, i) => {
                    let arguments = args(code, id)?;
                    let name = identifier(code, arguments[i]).ok_or(EvalError::Limit)?;
                    let value = values.pop().ok_or(EvalError::Limit)?;
                    self.bind(&mut frame, &mut bindings, name, value)?;
                    if i + 3 < arguments.len() {
                        work.push(Bind(id, i + 2));
                        work.push(Node(arguments[i + 3], Enter));
                    } else {
                        work.push(Node(arguments[i + 2], Enter));
                    }
                    continue;
                }
                Invoke(id) => {
                    let arguments = args(code, id)?;
                    let closure = match values.pop().ok_or(EvalError::Limit)? {
                        Item::Lambda(f) => f,
                        Data(Operand::Scalar(err @ Value::Error(_))) => {
                            values.push(Data(Operand::Scalar(err)));
                            continue;
                        }
                        _ => {
                            values.push(Data(Operand::error("#VALUE!")));
                            continue;
                        }
                    };
                    let definition = &programs[closure.frame.program].formula;
                    // An empty pair of brackets holds no argument.
                    let arguments: &[NodeId] = match arguments {
                        [only] if matches!(code.nodes()[*only].kind, Expr::Missing) => &[],
                        all => all,
                    };
                    let takes = args(definition, closure.lambda)?;
                    if !accepts(definition, takes, arguments.len()) {
                        values.push(Data(Operand::error("#VALUE!")));
                    } else if frame.depth >= 253 {
                        values.push(Data(Operand::error("#NUM!")));
                    } else {
                        let site = call::position(frame.seed, id as u64);
                        work.push(ApplyLambda(closure, site));
                        work.extend((arguments.len() + 1..takes.len()).map(|_| Omit));
                        push(&mut work, arguments);
                    }
                    continue;
                }
                Omit => {
                    values.push(Data(Operand::Missing));
                    continue;
                }
                Function(name) => {
                    values.push(Item::Function(name));
                    continue;
                }
                Bundle(count, way) => {
                    let start = values.len().checked_sub(count).ok_or(EvalError::Limit)?;
                    let items: Vec<Item> = values.drain(start..).collect();
                    values.push(match tables::Bundle::new(items, way) {
                        Some(bundle) => Item::Functions(bundle),
                        None => Data(Operand::error("#VALUE!")),
                    });
                    continue;
                }
                Repeat(mut turns) => {
                    let (waiting, first) = match &mut turns {
                        Turns::Parts(each) => (&mut each.waiting, each.bindings),
                        Turns::Table(table) => (&mut table.waiting, table.bindings),
                    };
                    let waited = std::mem::replace(waiting, true);
                    let result = if waited { values.pop() } else { None };
                    bindings.truncate(first);
                    let step = match &mut turns {
                        Turns::Parts(each) => self.step(each, result)?,
                        Turns::Table(table) => self.turn(table, result)?,
                    };
                    let mut arguments = match step {
                        Step::Done(result) => {
                            values.push(Data(result));
                            continue;
                        }
                        Step::Call(arguments) => arguments,
                    };
                    let (site, callee) = match &turns {
                        Turns::Parts(each) => (each.site(), &each.callee),
                        Turns::Table(table) => (table.site(), table.callee()),
                    };
                    match callee {
                        Callee::Function(name) => {
                            let result = match self.call(name, arguments, sheet, site)? {
                                Load::Done(result) => result,
                                Load::Name { .. } => Operand::error("#VALUE!"),
                            };
                            work.push(Repeat(turns));
                            values.push(Data(result));
                        }
                        Callee::Lambda(_) if frame.depth >= 253 => {
                            work.push(Repeat(turns));
                            values.push(Data(Operand::error("#NUM!")));
                        }
                        Callee::Lambda(closure) => {
                            let closure = *closure;
                            let definition = &programs[closure.frame.program].formula;
                            let count = args(definition, closure.lambda)?.len() - 1;
                            arguments.resize_with(count, || Operand::Missing);
                            work.push(Repeat(turns));
                            work.push(ApplyLambda(closure, site));
                            values.extend(arguments.into_iter().map(Data));
                        }
                    }
                    continue;
                }
                ApplyLambda(closure, site) => {
                    let definition = &programs[closure.frame.program].formula;
                    let (body, params) = args(definition, closure.lambda)?
                        .split_last()
                        .ok_or(EvalError::Limit)?;
                    let first = values
                        .len()
                        .checked_sub(params.len())
                        .ok_or(EvalError::Limit)?;
                    work.push(Restore(frame));
                    frame = Frame {
                        seed: site,
                        root: *body,
                        depth: frame.depth + 1,
                        ..closure.frame
                    };
                    for (&param, value) in params.iter().zip(values.drain(first..)) {
                        let (name, _) = parameter(definition, param).ok_or(EvalError::Limit)?;
                        self.bind(&mut frame, &mut bindings, name, value)?;
                    }
                    work.push(Node(*body, Enter));
                    continue;
                }
                Select(s, n) => {
                    let output = self.select(s, n, &mut values)?;
                    values.push(Data(output));
                    continue;
                }
                Compare(case) => {
                    let arguments = args(code, case.call)?;
                    let input = self.materialize(pop(&mut values)?)?;
                    self.compare(case, arguments, input, &mut values, &mut work)?;
                    continue;
                }
                MultiLookup(grid, missing) => {
                    let fallback = pop(&mut values)?;
                    values.push(Data(self.fill_lookup(grid, missing, fallback)?));
                    continue;
                }
                Node(id, phase) => (id, phase),
            };
            let node = &code.nodes()[id];
            // Parsed node positions survive changes in whitespace, function prefixes and A1 spelling.
            let site = call::position(frame.seed, id as u64);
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
                    if let Some(name) = identifier(code, id)
                        && let Some(value) = self.local(frame, &bindings, name)?
                    {
                        values.push(value);
                        continue;
                    }
                    self.resolve(&code.bound_reference(*index), sheet, false)?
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

                (Enter, Expr::Invoke { callee, .. }) => {
                    work.push(Invoke(id));
                    work.push(Node(*callee, Enter));
                    continue;
                }
                (Enter, Expr::Call { name, arguments }) => {
                    if let Some(value) = self.local(frame, &bindings, name)? {
                        values.push(value);
                        work.push(Invoke(id));
                        continue;
                    }
                    let standard = call::function(name);
                    match call::arity(&standard, arguments.len()) {
                        Ok(false) => {
                            values.push(Data(Operand::error("#VALUE!")));
                            continue;
                        }
                        Err(e) => {
                            let Some(loaded) = self.named_call(sheet, name)? else {
                                return Err(e);
                            };
                            work.push(Invoke(id));
                            loaded
                        }
                        Ok(true) => {
                            match standard.as_str() {
                                "LET" | "LAMBDA" => {
                                    let lambda = standard == "LAMBDA";
                                    if !parameters(code, arguments, lambda) {
                                        values.push(Data(Operand::error("#VALUE!")));
                                    } else if lambda {
                                        values.push(Item::Lambda(Closure { frame, lambda: id }));
                                    } else {
                                        work.push(Restore(frame));
                                        work.push(Bind(id, 0));
                                        work.push(Node(arguments[1], Enter));
                                    }
                                }
                                name if helpers::callback(name, arguments.len()).is_some() => {
                                    let at = helpers::callback(name, arguments.len())
                                        .ok_or(EvalError::Limit)?;
                                    work.push(Node(id, Apply));
                                    push(&mut work, &arguments[at + 1..]);
                                    let only = std::slice::from_ref(&arguments[at]);
                                    let callees = match &code.nodes()[arguments[at]].kind {
                                        Expr::Call { name, arguments }
                                            if !helpers::calls(&standard) =>
                                        {
                                            let way = match call::function(name).as_str() {
                                                "HSTACK" => Some(Way::Across),
                                                "VSTACK" => Some(Way::Down),
                                                _ => None,
                                            };
                                            match way {
                                                Some(way) => {
                                                    work.push(Bundle(arguments.len(), way));
                                                    &arguments[..]
                                                }
                                                None => only,
                                            }
                                        }
                                        _ => only,
                                    };
                                    for &callee in callees.iter().rev() {
                                        let named = match identifier(code, callee) {
                                            Some(name)
                                                if self
                                                    .local(frame, &bindings, name)?
                                                    .is_none()
                                                    && !self.defines(sheet, name) =>
                                            {
                                                Some(call::function(name))
                                            }
                                            _ => None,
                                        };
                                        work.push(
                                            match named.filter(|name| helpers::named(name)) {
                                                Some(name) => Function(name),
                                                None => Node(callee, Enter),
                                            },
                                        );
                                    }
                                    push(&mut work, &arguments[..at]);
                                }
                                "IF" | "IFERROR" | "IFNA" | "IFS" | "SWITCH" | "CHOOSE" => {
                                    work.push(Node(id, Check));
                                    work.push(Node(arguments[0], Enter));
                                }
                                "XLOOKUP" if arguments.len() >= 4 => {
                                    work.push(Node(id, Check));
                                    push(&mut work, &arguments[4..]);
                                    push(&mut work, &arguments[..3]);
                                }
                                "FILTER" if arguments.len() == 3 => {
                                    work.push(Node(id, Check));
                                    push(&mut work, &arguments[..2]);
                                }
                                _ => {
                                    work.push(Node(id, Apply));
                                    push(&mut work, arguments);
                                }
                            }
                            continue;
                        }
                    }
                }
                (Apply, Expr::Unary { operator, .. }) => {
                    Load::Done(self.unary(*operator, pop(&mut values)?)?)
                }
                (Apply, Expr::Binary { operator, .. }) => {
                    let right = pop(&mut values)?;
                    Load::Done(self.binary(
                        *operator,
                        pop(&mut values)?,
                        right,
                        id == frame.root,
                    )?)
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
                    if helpers::callback(&name, arguments.len()).is_some() {
                        let start = values
                            .len()
                            .checked_sub(arguments.len())
                            .ok_or(EvalError::Limit)?;
                        let items = values.drain(start..).collect();
                        let takes = |callee: &Callee, count| match callee {
                            Callee::Lambda(closure) => {
                                let definition = &programs[closure.frame.program].formula;
                                args(definition, closure.lambda)
                                    .is_ok_and(|args| accepts(definition, args, count))
                            }
                            Callee::Function(name) => {
                                matches!(call::arity(name, count), Ok(true))
                            }
                        };
                        let count = bindings.len();
                        let turns = if helpers::calls(&name) {
                            self.each(&name, items, takes, site, count)?
                                .map(|each| Turns::Parts(Box::new(each)))
                        } else {
                            self.table(&name, items, takes, site, count)?
                                .map(|table| Turns::Table(Box::new(table)))
                                .map_err(Operand::Scalar)
                        };
                        match turns {
                            Ok(turns) => work.push(Repeat(turns)),
                            Err(result) => values.push(Data(result)),
                        }
                        continue;
                    }
                    indirect = name == "INDIRECT";
                    self.call(&name, split(&mut values, arguments.len())?, sheet, site)?
                }

                (Check, Expr::Call { name, arguments }) => {
                    let name = call::function(name);
                    if name == "XLOOKUP" || name == "FILTER" {
                        let operands = split(&mut values, arguments.len() - 1)?;
                        let i = if name == "XLOOKUP" { 3 } else { 2 };
                        let omitted = matches!(code.nodes()[arguments[i]].kind, Expr::Missing);
                        let mut missing = Vec::new();
                        let found = if i == 3 {
                            self.xlookup(operands, (!omitted).then_some(&mut missing))?
                        } else {
                            self.filter(operands)?
                        };
                        if !missing.is_empty() {
                            let Some(Operand::Array(grid)) = found else {
                                return Err(EvalError::Limit);
                            };
                            work.push(MultiLookup(grid, missing));
                            work.push(Node(arguments[i], Enter));
                        } else if let Some(item) = found {
                            values.push(Data(item));
                        } else if omitted {
                            values.push(Data(Operand::error(if i == 3 {
                                "#N/A"
                            } else {
                                "#CALC!"
                            })));
                        } else {
                            work.push(Node(arguments[i], Enter));
                        }
                    } else {
                        self.branch(id, &name, arguments, &mut values, &mut work)?;
                    }
                    continue;
                }
                _ => return Err(EvalError::Limit),
            };
            match next {
                Load::Done(result) => values.push(Data(result)),
                Load::Name {
                    sheet,
                    name,
                    formula,
                } => {
                    if !names.insert((sheet, name.clone())) {
                        values.push(Data(Operand::error(if indirect {
                            "#REF!"
                        } else {
                            "#NAME?"
                        })));
                        continue;
                    }
                    self.charge(std::mem::size_of_val(formula.nodes()))?;
                    work.push(EndName(frame, name, indirect));
                    work.push(Node(formula.root(), Enter));
                    frame = Frame {
                        program: programs.len(),
                        root: formula.root(),
                        locals: None,
                        seed: site,
                        depth: frame.depth,
                    };
                    programs.push(Program {
                        sheet,
                        formula: Cow::Owned(formula),
                    });
                }
            }
        }
        if values.len() != 1 {
            return Err(EvalError::Limit);
        }
        pop(&mut values)
    }
}
