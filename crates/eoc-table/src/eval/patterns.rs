//! REGEXTEST, REGEXEXTRACT and REGEXREPLACE, with the rules of PCRE2 that Excel's answers show.
use super::{
    Engine, EvalError, Grid, Operand, Result, Shape, Value,
    scalar::{Scalar, error, numeric, text},
    signature::Signature,
};
use crate::format::Culture;
use crate::formula::Parameter::*;
use machine::{Found, Matcher, Program, Stop};
use std::collections::HashMap;
use syntax::Fault;

mod machine;
mod syntax;

pub(super) const SIGNATURES: &[Signature] = &[
    Signature::new("REGEXEXTRACT", &[Text, Pattern, ReturnMode, TextCase], 2)
        .lifting(0b1111)
        .array(),
    Signature::new(
        "REGEXREPLACE",
        &[Text, Pattern, Replacement, Occurrence, TextCase],
        3,
    ),
    Signature::new("REGEXTEST", &[Text, Pattern, TextCase], 2),
];

enum Failure {
    Cell(Value),
    Eval(EvalError),
}

impl From<Value> for Failure {
    fn from(value: Value) -> Self {
        Self::Cell(value)
    }
}

impl From<EvalError> for Failure {
    fn from(error: EvalError) -> Self {
        Self::Eval(error)
    }
}

impl From<Stop> for Failure {
    fn from(stop: Stop) -> Self {
        match stop {
            Stop::Eval(error) => Self::Eval(error),
            Stop::Loop => Self::Cell(invalid()),
        }
    }
}

type Checked<T> = std::result::Result<T, Failure>;

fn invalid() -> Value {
    error("#VALUE!")
}

/// A number from 0 up to some limit, after its fraction is cut.
fn choice(value: Option<&Value>, most: f64, culture: Culture) -> Scalar<u8> {
    let Some(value) = value else {
        return Ok(0);
    };
    let value = numeric(value, culture)?.trunc();
    if (0.0..=most).contains(&value) {
        Ok(value as u8)
    } else {
        Err(invalid())
    }
}

struct Expression {
    program: Program,
    names: HashMap<String, usize>,
}

fn expression(source: &str, fold: bool) -> Checked<Expression> {
    let pattern = syntax::parse(source, fold);
    let program = pattern
        .as_ref()
        .map_err(|fault| *fault)
        .and_then(machine::compile);
    match (pattern, program) {
        (Ok(pattern), Ok(program)) => Ok(Expression {
            program,
            names: pattern.names,
        }),
        (Err(Fault::Unsupported), _) | (_, Err(Fault::Unsupported)) => {
            Err(EvalError::Unsupported("REGEX".into()).into())
        }
        _ => Err(invalid().into()),
    }
}

/// Every match from left to right, up to some number of them.
fn matches(matcher: &mut Matcher<'_, '_>, most: usize) -> std::result::Result<Vec<Found>, Stop> {
    let mut found = Vec::new();
    let (mut at, mut filled) = (0, false);
    while found.len() < most && at <= matcher.text.len() {
        let Some(next) = matcher.find(at, filled)? else {
            break;
        };
        let (start, end) = next.group(0).unwrap_or((at, at));
        // The place after an empty match takes another one only if it is not empty.
        filled = start == end;
        at = end;
        found.push(next);
    }
    Ok(found)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Case {
    Same,
    Upper,
    Lower,
}

enum Piece {
    Text(char),
    Group(usize),
    /// A new case for everything after it, or for one character only.
    Case(Case, bool),
}

/// The parts of a replacement: text, `$1`, `${name}`, `$&`, and escapes that change the case.
fn pieces(source: &str, expression: &Expression) -> Scalar<Vec<Piece>> {
    let mut pieces = Vec::new();
    let mut rest = source.chars().peekable();
    let group = |name: &str| {
        let number = match name.parse::<usize>() {
            Ok(number) => Some(number),
            Err(_) => expression.names.get(name).copied(),
        };
        number
            .filter(|number| *number <= expression.program.groups)
            .map(Piece::Group)
            .ok_or_else(invalid)
    };
    while let Some(c) = rest.next() {
        pieces.push(match c {
            '$' => match rest.next().ok_or_else(invalid)? {
                '$' => Piece::Text('$'),
                '&' => Piece::Group(0),
                '{' => {
                    let mut name = String::new();
                    loop {
                        match rest.next().ok_or_else(invalid)? {
                            '}' => break,
                            c => name.push(c),
                        }
                    }
                    group(&name)?
                }
                first if first.is_ascii_digit() => {
                    let mut name = first.to_string();
                    while let Some(digit) = rest.next_if(char::is_ascii_digit) {
                        name.push(digit);
                    }
                    group(&name)?
                }
                first if first.is_alphabetic() || first == '_' => {
                    let mut name = first.to_string();
                    while let Some(c) = rest.next_if(|c| c.is_alphanumeric() || *c == '_') {
                        name.push(c);
                    }
                    group(&name)?
                }
                _ => return Err(invalid()),
            },
            '\\' => match rest.next().ok_or_else(invalid)? {
                'n' => Piece::Text('\n'),
                'r' => Piece::Text('\r'),
                't' => Piece::Text('\t'),
                'f' => Piece::Text('\x0C'),
                'a' => Piece::Text('\x07'),
                'e' => Piece::Text('\x1B'),
                'U' => Piece::Case(Case::Upper, false),
                'L' => Piece::Case(Case::Lower, false),
                'u' => Piece::Case(Case::Upper, true),
                'l' => Piece::Case(Case::Lower, true),
                'E' => Piece::Case(Case::Same, false),
                digit if digit.is_ascii_digit() => group(&digit.to_string())?,
                c if c.is_ascii_alphanumeric() => return Err(invalid()),
                c => Piece::Text(c),
            },
            c => Piece::Text(c),
        });
    }
    Ok(pieces)
}

fn write(pieces: &[Piece], found: &Found, source: &[char], out: &mut String) {
    let (mut case, mut once) = (Case::Same, None);
    let mut put = |c: char, case: Case, once: &mut Option<Case>| match once.take().unwrap_or(case) {
        Case::Same => out.push(c),
        Case::Upper => out.extend(c.to_uppercase()),
        Case::Lower => out.extend(c.to_lowercase()),
    };
    for piece in pieces {
        match piece {
            Piece::Text(c) => put(*c, case, &mut once),
            Piece::Case(next, true) => once = Some(*next),
            Piece::Case(next, false) => case = *next,
            Piece::Group(number) => {
                let (start, end) = found.group(*number).unwrap_or((0, 0));
                for c in &source[start..end] {
                    put(*c, case, &mut once);
                }
            }
        }
    }
}

fn apply(engine: &mut Engine<'_>, name: &str, args: &[Value]) -> Checked<Operand> {
    let culture = engine.culture;
    let source = text(&args[0], culture)?;
    let pattern = text(&args[1], culture)?;
    engine.charge(source.len() * size_of::<char>() + pattern.len())?;
    engine.steps(source.len() + pattern.len())?;
    let letters: Vec<char> = source.chars().collect();
    let part = |(start, end): (usize, usize)| -> Value {
        Value::Text(letters[start..end].iter().collect())
    };
    let mut charge = |steps: usize| engine.steps(steps);
    match name {
        "REGEXTEST" => {
            let fold = choice(args.get(2), 1.0, culture)? == 1;
            let expression = expression(&pattern, fold)?;
            let mut matcher = Matcher::new(&expression.program, &letters, &mut charge);
            let found = matcher.find(0, false)?.is_some();
            Ok(Operand::Scalar(Value::Boolean(found)))
        }
        "REGEXREPLACE" => {
            let replacement = text(&args[2], culture)?;
            let occurrence = args
                .get(3)
                .map_or(Ok(0.0), |value| numeric(value, culture))?
                .trunc();
            let fold = choice(args.get(4), 1.0, culture)? == 1;
            let expression = expression(&pattern, fold)?;
            let mut matcher = Matcher::new(&expression.program, &letters, &mut charge);
            let most = if occurrence > 0.0 {
                occurrence as usize
            } else {
                usize::MAX
            };
            let found = matches(&mut matcher, most)?;
            // A negative number counts from the last match.
            let only = match occurrence {
                0.0 => None,
                n if n > 0.0 => Some(n as usize - 1),
                n => Some(found.len().wrapping_sub(n.abs() as usize)),
            };
            let (mut out, mut at) = (String::new(), 0);
            // A wrong replacement is an error only where it is used.
            let mut parts = None;
            for (index, next) in found.iter().enumerate() {
                if only.is_some_and(|only| only != index) {
                    continue;
                }
                let (start, end) = next.group(0).unwrap_or((at, at));
                out.extend(&letters[at..start]);
                if parts.is_none() {
                    parts = Some(pieces(&replacement, &expression)?);
                }
                if let Some(parts) = &parts {
                    write(parts, next, &letters, &mut out);
                }
                at = end;
            }
            out.extend(&letters[at..]);
            engine.charge(out.len())?;
            Ok(Operand::Scalar(Value::Text(out)))
        }
        _ => {
            let mode = choice(args.get(2), 2.0, culture)?;
            let fold = choice(args.get(3), 1.0, culture)? == 1;
            let expression = expression(&pattern, fold)?;
            if mode == 2 && expression.program.groups == 0 {
                return Err(invalid().into());
            }
            let mut matcher = Matcher::new(&expression.program, &letters, &mut charge);
            let found = matches(&mut matcher, if mode == 1 { usize::MAX } else { 1 })?;
            let Some(first) = found.first() else {
                return Err(error("#N/A").into());
            };
            let values: Vec<Value> = match mode {
                1 => found
                    .iter()
                    .filter_map(|next| next.group(0))
                    .map(part)
                    .collect(),
                2 => (1..=expression.program.groups)
                    .map(|number| first.group(number).map_or_else(|| error("#N/A"), part))
                    .collect(),
                _ => first.group(0).map(part).into_iter().collect(),
            };
            let shape = Shape {
                rows: 1,
                columns: u32::try_from(values.len()).map_err(|_| EvalError::Limit)?,
            };
            let mut out: Grid = engine.grid(shape)?;
            out.values.extend(values);
            Ok(out.result())
        }
    }
}

pub(super) fn evaluate(
    engine: &mut Engine<'_>,
    name: &str,
    args: Vec<Operand>,
    _: u64,
) -> Result<Operand> {
    let mut failed = None;
    if name == "REGEXEXTRACT" {
        let mut values = Vec::with_capacity(args.len());
        for arg in args {
            values.push(match arg {
                Operand::Missing => Value::Blank,
                other => engine.scalar(other)?,
            });
        }
        return match apply(engine, name, &values) {
            Ok(result) => Ok(result),
            Err(Failure::Cell(value)) => Ok(Operand::Scalar(value)),
            Err(Failure::Eval(error)) => Err(error),
        };
    }
    let mut grids = Vec::with_capacity(args.len());
    let mut shape = Shape::ONE;
    for arg in args {
        let grid = match arg {
            Operand::Missing => Grid::one(Value::Blank),
            other => engine.materialize(other)?,
        };
        shape = shape.join(grid.shape);
        grids.push(grid);
    }
    let mut out = engine.grid(shape)?;
    for row in 0..shape.rows {
        for column in 0..shape.columns {
            let values: Vec<Value> = grids
                .iter()
                .map(|grid| {
                    let value = grid.get(row, column).cloned();
                    value.unwrap_or_else(|| error("#N/A"))
                })
                .collect();
            let value = match apply(engine, name, &values) {
                Ok(result) => result.into_scalar(),
                Err(Failure::Cell(value)) => value,
                Err(Failure::Eval(error)) => {
                    failed = Some(error);
                    break;
                }
            };
            out.values.push(value);
        }
        if let Some(error) = failed.take() {
            return Err(error);
        }
    }
    Ok(out.result())
}
