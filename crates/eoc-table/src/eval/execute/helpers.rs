//! MAP, REDUCE and the other functions that call a LAMBDA, or a function named in its place, for each part of
//! an array. The loop over the parts is a task of the evaluator, so calls may nest without recursion.
use super::{
    Engine, EvalError, Grid, Operand, Result, Shape, Value, call,
    locals::{Closure, Item},
    scalar::{error, number, numeric},
};
use crate::eval::signature::Signature;
use crate::formula::Parameter::*;
use eoc_model::{CellRange, WORKSHEET_COLUMNS, WORKSHEET_ROWS};

pub(in crate::eval) const SIGNATURES: &[Signature] = &[
    Signature::new("BYCOL", &[Range, Calculation], 2).array(),
    Signature::new("BYROW", &[Range, Calculation], 2).array(),
    Signature::new("ISOMITTED", &[Name], 1),
    Signature::new("MAKEARRAY", &[Rows, Columns, Calculation], 3).array(),
    Signature::new("MAP", &[Range, RangeOrCalculation], 2)
        .repeating(1, 254)
        .array(),
    Signature::new("REDUCE", &[StartValue, Range, Calculation], 3).array(),
    Signature::new("SCAN", &[StartValue, Range, Calculation], 3).array(),
];

/// Whether the last argument is called for each part of the others.
pub(super) fn calls(name: &str) -> bool {
    matches!(
        name,
        "BYCOL" | "BYROW" | "MAKEARRAY" | "MAP" | "REDUCE" | "SCAN"
    )
}

/// How many values one of these functions hands to the function it calls.
pub(super) fn handed(name: &str, count: usize) -> usize {
    match name {
        "MAP" => count - 1,
        "MAKEARRAY" | "REDUCE" | "SCAN" => 2,
        _ => 1,
    }
}

/// Where a function with some number of arguments expects another function.
pub(crate) fn callback(name: &str, count: usize) -> Option<usize> {
    if calls(name) {
        return count.checked_sub(1);
    }
    super::tables::calculation(name).filter(|&at| at < count)
}

/// Only ISOMITTED is an ordinary call. The others are tasks.
pub(in crate::eval) fn evaluate(
    _: &mut Engine<'_>,
    name: &str,
    args: Vec<Operand>,
    _: u64,
) -> Result<Operand> {
    match name {
        "ISOMITTED" => Ok(Operand::Scalar(Value::Boolean(matches!(
            args.as_slice(),
            [Operand::Missing]
        )))),
        _ => Err(EvalError::Unsupported(name.into())),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Map,
    Rows,
    Columns,
    Reduce,
    Scan,
    Make,
    /// MAKEARRAY with several sizes shows the first value of each array.
    Corners,
}

#[derive(Clone)]
pub(super) enum Callee {
    Lambda(Closure),
    Function(String),
}

pub(super) struct Each {
    kind: Kind,
    pub callee: Callee,
    inputs: Vec<Operand>,
    /// Functions that stand in the first array.
    given: Vec<Callee>,
    /// The parts to visit, row by row.
    parts: Shape,
    index: usize,
    /// The size of each array for `Corners`, or its error.
    sizes: Vec<std::result::Result<(), Value>>,
    total: Option<Item>,
    out: Option<Grid>,
    site: u64,
    /// Where the names bound by one call begin.
    pub bindings: usize,
    pub waiting: bool,
}

pub(super) enum Step {
    Done(Item),
    Call(Vec<Item>),
}

fn invalid() -> Operand {
    Operand::error("#VALUE!")
}

impl Engine<'_> {
    /// Check the arguments and prepare the loop, or give its result at once.
    pub(super) fn each(
        &mut self,
        name: &str,
        mut items: Vec<Item>,
        accepts: impl Fn(&Callee, usize) -> bool,
        site: u64,
        bindings: usize,
    ) -> Result<std::result::Result<Each, Operand>> {
        let mut kind = match name {
            "MAP" => Kind::Map,
            "BYROW" => Kind::Rows,
            "BYCOL" => Kind::Columns,
            "REDUCE" => Kind::Reduce,
            "SCAN" => Kind::Scan,
            _ => Kind::Make,
        };
        let callee = match items.pop() {
            Some(Item::Lambda(closure)) => Some(Callee::Lambda(closure)),
            Some(Item::Function(name)) => Some(Callee::Function(name)),
            _ => None,
        };
        let mut total = None;
        if matches!(kind, Kind::Reduce | Kind::Scan) {
            let first = items.remove(0);
            total = (!matches!(first, Item::Data(Operand::Missing))).then_some(first);
        }
        let mut given = Vec::new();
        if let Some(first) = items
            .first_mut()
            .filter(|item| !matches!(item, Item::Data(_)))
        {
            let single = match kind {
                Kind::Map => Operand::Scalar(number(0.0)),
                Kind::Rows | Kind::Columns => Operand::Array(Grid::one(error("#VALUE!"))),
                _ => invalid(),
            };
            let value = match std::mem::replace(first, Item::Data(Operand::Missing)) {
                Item::Functions(bundle) => {
                    let grid = bundle.grid();
                    if matches!(kind, Kind::Map | Kind::Reduce | Kind::Scan) {
                        given.extend(bundle.list.into_iter().map(|(_, callee)| callee));
                    }
                    Operand::Array(grid)
                }
                Item::Lambda(closure) if kind == Kind::Map => {
                    given.push(Callee::Lambda(closure));
                    single
                }
                Item::Function(name) if kind == Kind::Map => {
                    given.push(Callee::Function(name));
                    single
                }
                _ => single,
            };
            *first = Item::Data(value);
        }
        let read = |(index, item): (usize, Item)| item.read_by(name, index);
        let inputs: Vec<_> = items.into_iter().enumerate().map(read).collect();
        let mut sizes = Vec::new();
        let parts = if kind == Kind::Make {
            let shape = inputs
                .iter()
                .fold(Shape::ONE, |shape, input| shape.join(input.shape()));
            if shape.single() {
                match self.dimensions(&inputs, 0, 0)? {
                    Ok(shape)
                        if shape.rows > WORKSHEET_ROWS || shape.columns > WORKSHEET_COLUMNS =>
                    {
                        return Ok(Err(Operand::error("#SPILL!")));
                    }
                    Ok(shape) => shape,
                    Err(value) => return Ok(Err(Operand::Scalar(value))),
                }
            } else {
                kind = Kind::Corners;
                self.grid(shape)?;
                for row in 0..shape.rows {
                    for column in 0..shape.columns {
                        sizes.push(self.dimensions(&inputs, row, column)?.map(drop));
                    }
                }
                shape
            }
        } else {
            let mut shape = Shape::ONE;
            for (index, input) in inputs.iter().enumerate() {
                match input {
                    Operand::Scalar(Value::Error(_)) if index == 0 => {
                        return Ok(Err(input.clone()));
                    }
                    Operand::Missing => return Ok(Err(invalid())),
                    Operand::Scalar(_) if index > 0 => return Ok(Err(invalid())),
                    Operand::Areas(areas) if areas.len() != 1 => return Ok(Err(invalid())),
                    _ => shape = shape.join(input.shape()),
                }
            }
            match kind {
                Kind::Rows => Shape {
                    columns: 1,
                    ..shape
                },
                Kind::Columns => Shape { rows: 1, ..shape },
                _ => shape,
            }
        };
        let count = match kind {
            Kind::Map => inputs.len(),
            Kind::Rows | Kind::Columns => 1,
            _ => 2,
        };
        let Some(callee) = callee.filter(|callee| accepts(callee, count)) else {
            if kind != Kind::Corners {
                return Ok(Err(invalid()));
            }
            let mut out = self.grid(parts)?;
            let refused = sizes.into_iter().map(|size| match size {
                Ok(()) => error("#VALUE!"),
                Err(value) => value,
            });
            out.values.extend(refused);
            return Ok(Err(out.result()));
        };
        let out = if kind == Kind::Reduce {
            None
        } else {
            Some(self.grid(parts)?)
        };
        Ok(Ok(Each {
            kind,
            callee,
            inputs,
            given,
            parts,
            index: 0,
            sizes,
            total,
            out,
            site,
            bindings,
            waiting: false,
        }))
    }

    /// The size of the array that MAKEARRAY builds. Only whole numbers are taken.
    fn dimensions(
        &mut self,
        inputs: &[Operand],
        row: u32,
        column: u32,
    ) -> Result<std::result::Result<Shape, Value>> {
        let mut sizes = [1.0; 2];
        for (size, input) in sizes.iter_mut().zip(inputs) {
            if !matches!(input, Operand::Missing) {
                match numeric(&self.selected(input, row, column)?, self.culture) {
                    Ok(found) => *size = found,
                    Err(value) => return Ok(Err(value)),
                }
            }
        }
        let [rows, columns] = sizes;
        let known = rows.fract() == 0.0
            && columns.fract() == 0.0
            && (1.0..=f64::from(u32::MAX)).contains(&rows)
            && (1.0..=f64::from(u32::MAX)).contains(&columns);
        Ok(if known {
            Ok(Shape {
                rows: rows as u32,
                columns: columns as u32,
            })
        } else {
            Err(error("#VALUE!"))
        })
    }

    /// One part of an input, as a reference where the input is one. Rows and columns stay arrays.
    fn part(&mut self, input: &Operand, row: u32, column: u32, shape: Shape) -> Result<Operand> {
        match input {
            Operand::Areas(areas) => Ok(Operand::area(CellRange {
                first_row: areas[0].first_row + row,
                first_column: areas[0].first_column + column,
                row_count: shape.rows,
                column_count: shape.columns,
                ..areas[0]
            })),
            _ => {
                let mut out = self.grid(shape)?;
                for r in 0..shape.rows {
                    for c in 0..shape.columns {
                        let value = self.selected(input, row + r, column + c)?;
                        out.values.push(value);
                    }
                }
                Ok(Operand::Array(out))
            }
        }
    }

    /// Take the result of the last call, and ask for the next one.
    pub(super) fn step(&mut self, each: &mut Each, result: Option<Item>) -> Result<Step> {
        if let Some(result) = result {
            if let Some(stop) = self.collect(each, result)? {
                return Ok(Step::Done(stop));
            }
            each.index += 1;
        }
        let count = each.parts.rows as usize * each.parts.columns as usize;
        loop {
            self.steps(1)?;
            if each.index >= count {
                return Ok(Step::Done(match each.out.take() {
                    Some(grid) => Item::Data(Operand::Array(grid)),
                    None => each.total.take().unwrap_or(Item::Data(Operand::Missing)),
                }));
            }
            let row = (each.index / each.parts.columns as usize) as u32;
            let column = (each.index % each.parts.columns as usize) as u32;
            let mut arguments = Vec::with_capacity(each.inputs.len() + 1);
            let refused = match each.kind {
                Kind::Make => {
                    for place in [row, column] {
                        let place = number(f64::from(place) + 1.0);
                        arguments.push(Item::Data(Operand::Scalar(place)));
                    }
                    return Ok(Step::Call(arguments));
                }
                Kind::Corners => {
                    if each.sizes[each.index].is_ok() {
                        let first = || Item::Data(Operand::Scalar(number(1.0)));
                        return Ok(Step::Call(vec![first(), first()]));
                    }
                    each.sizes[each.index].clone().err()
                }
                // A place that one of the arrays lacks is not calculated.
                Kind::Map => each
                    .inputs
                    .iter()
                    .map(Operand::shape)
                    .any(|shape| row >= shape.rows || column >= shape.columns)
                    .then(|| error("#N/A")),
                _ => None,
            };
            if let Some(refused) = refused {
                self.collect(each, Item::Data(Operand::Scalar(refused)))?;
                each.index += 1;
                continue;
            }
            let lines = matches!(each.kind, Kind::Rows | Kind::Columns);
            for input in &each.inputs {
                let shape = match each.kind {
                    Kind::Rows => Shape {
                        rows: 1,
                        ..input.shape()
                    },
                    Kind::Columns => Shape {
                        columns: 1,
                        ..input.shape()
                    },
                    _ => Shape::ONE,
                };
                let part = self.part(input, row, column, shape)?;
                arguments.push(Item::Data(match part {
                    Operand::Array(mut grid) if shape.single() && !lines => {
                        Operand::Scalar(grid.values.remove(0))
                    }
                    part => part,
                }));
            }
            let function = match each.given.as_slice() {
                [only] => Some(only),
                given => given.get(each.index),
            };
            match function {
                Some(Callee::Lambda(closure)) => arguments[0] = Item::Lambda(*closure),
                Some(Callee::Function(name)) => arguments[0] = Item::Function(name.clone()),
                None => {}
            }
            if !matches!(each.kind, Kind::Reduce | Kind::Scan) {
                return Ok(Step::Call(arguments));
            }
            if let Some(total) = each.total.take() {
                arguments.insert(0, total);
                return Ok(Step::Call(arguments));
            }
            // Without a start value the first element takes its place.
            let first = arguments.pop().ok_or(EvalError::Limit)?;
            if let Some(stop) = self.collect(each, first)? {
                return Ok(Step::Done(stop));
            }
            let last = each.out.as_ref().and_then(|out| out.values.last());
            if matches!(last, Some(Value::Blank)) {
                // SCAN hands an empty first cell on like an argument that was left out.
                each.total = Some(Item::Data(Operand::Missing));
            }
            each.index += 1;
        }
    }

    /// Keep one result. An array has no place in a cell of the result and ends the loop.
    fn collect(&mut self, each: &mut Each, result: Item) -> Result<Option<Item>> {
        if each.kind == Kind::Reduce {
            each.total = Some(result);
            return Ok(None);
        }
        let mut result = match result {
            Item::Data(data) => data,
            function => {
                if let Some(out) = &mut each.out {
                    out.values.push(error("#CALC!"));
                }
                each.total = Some(function);
                return Ok(None);
            }
        };
        if !result.shape().single() || matches!(&result, Operand::Areas(areas) if areas.len() != 1)
        {
            if each.kind != Kind::Corners {
                return Ok(Some(Item::Data(Operand::error("#CALC!"))));
            }
            result = Operand::error("#CALC!");
        }
        let value = self.scalar(result)?;
        if let Value::Text(text) | Value::Error(text) = &value {
            self.charge(text.len())?;
        }
        if each.kind == Kind::Scan {
            each.total = Some(Item::Data(Operand::Scalar(value.clone())));
        }
        if let Some(out) = &mut each.out {
            out.values.push(value);
        }
        Ok(None)
    }
}

impl Each {
    pub(super) fn site(&self) -> u64 {
        call::position(self.site, self.index as u64)
    }
}
