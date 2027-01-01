use super::tables::Bundle;
use super::{Engine, EvalError, Expr, Formula, NodeId, Operand, Result, Value};
use crate::formula::{Target, parameter_name};

#[derive(Clone, Copy)]
pub(super) struct Frame {
    pub program: usize,
    pub root: NodeId,
    pub locals: Option<usize>,
    pub seed: u64,
    pub depth: u16,
}

#[derive(Clone, Copy)]
pub(super) struct Closure {
    pub frame: Frame,
    pub lambda: NodeId,
}

pub(super) enum Item {
    Data(Operand),
    Lambda(Closure),
    /// A function named where a LAMBDA is expected.
    Function(String),
    /// The functions that GROUPBY or PIVOTBY shows together.
    Functions(Bundle),
}

impl Item {
    pub fn data(self) -> Operand {
        match self {
            Self::Data(data) => data,
            _ => Operand::error("#CALC!"),
        }
    }
}

pub(super) struct Binding {
    previous: Option<usize>,
    name: String,
    value: Item,
}

fn plain(source: &str) -> &str {
    match source.split_once('.') {
        Some((prefix, name))
            if prefix.eq_ignore_ascii_case("_xlpm") || prefix.eq_ignore_ascii_case("_xleta") =>
        {
            name
        }
        _ => source,
    }
}

pub(super) fn identifier(code: &Formula, id: NodeId) -> Option<&str> {
    let Expr::Reference(index) = code.nodes()[id].kind else {
        return None;
    };
    let reference = &code.references()[index];
    let Target::Name(name) = &reference.target else {
        return None;
    };
    reference.qualifier.is_none().then(|| plain(name))
}

/// The name of a parameter of LAMBDA, and whether it may be left out.
pub(super) fn parameter(code: &Formula, id: NodeId) -> Option<(&str, bool)> {
    let Expr::Reference(index) = code.nodes()[id].kind else {
        return None;
    };
    match &code.references()[index].target {
        Target::Structured(place) => Some((place.bracketed()?, true)),
        _ => {
            let name = identifier(code, id)?;
            Some(match name.split_once('.') {
                Some((prefix, name)) if prefix.eq_ignore_ascii_case("_xlop") => (name, true),
                _ => (name, false),
            })
        }
    }
}

/// Whether a LAMBDA with these arguments takes some number of values.
pub(super) fn accepts(code: &Formula, args: &[NodeId], count: usize) -> bool {
    let params = &args[..args.len() - 1];
    let optional = |id: &&NodeId| parameter(code, **id).is_some_and(|(_, optional)| optional);
    let required = params.len() - params.iter().filter(optional).count();
    (required..=params.len()).contains(&count)
}

pub(super) fn parameters(code: &Formula, args: &[NodeId], lambda: bool) -> bool {
    let mut optional = false;
    let mut seen = std::collections::HashSet::new();
    for &arg in args[..args.len() - 1]
        .iter()
        .step_by(if lambda { 1 } else { 2 })
    {
        let found = if lambda {
            parameter(code, arg)
        } else {
            identifier(code, arg).map(|name| (name, false))
        };
        let Some((name, left_out)) = found else {
            return false;
        };
        if optional && !left_out {
            return false;
        }
        optional = left_out;
        if !parameter_name(name)
            || (lambda && name.contains('.'))
            || !seen.insert(name.to_uppercase())
        {
            return false;
        }
    }
    true
}

fn bytes(value: &Value) -> usize {
    match value {
        Value::Text(text) | Value::Error(text) => text.len(),
        _ => 0,
    }
}

impl Engine<'_> {
    pub(super) fn bind(
        &mut self,
        frame: &mut Frame,
        bindings: &mut Vec<Binding>,
        name: &str,
        value: Item,
    ) -> Result<()> {
        let name = name.to_uppercase();
        self.charge(name.len() + size_of::<Binding>())?;
        let previous = frame.locals;
        frame.locals = Some(bindings.len());
        bindings.push(Binding {
            previous,
            name,
            value,
        });
        Ok(())
    }

    pub(super) fn local(
        &mut self,
        frame: Frame,
        bindings: &[Binding],
        name: &str,
    ) -> Result<Option<Item>> {
        let mut current = frame.locals;
        if current.is_none() {
            return Ok(None);
        }
        let name = plain(name).to_uppercase();
        while let Some(index) = current {
            self.steps(1)?;
            let binding = &bindings[index];
            if binding.name == name {
                return Ok(Some(match &binding.value {
                    Item::Lambda(closure) => Item::Lambda(*closure),
                    Item::Function(name) => Item::Function(name.clone()),
                    Item::Functions(_) => Item::Data(Operand::error("#VALUE!")),
                    Item::Data(value) => {
                        self.charge(match value {
                            Operand::Scalar(v) => bytes(v),
                            Operand::Missing => 0,
                            Operand::Areas(areas) => std::mem::size_of_val(areas.as_slice()),
                            Operand::Array(grid) => grid
                                .values
                                .iter()
                                .try_fold(std::mem::size_of_val(grid.values.as_slice()), |n, v| {
                                    n.checked_add(bytes(v))
                                })
                                .ok_or(EvalError::Limit)?,
                        })?;
                        Item::Data(value.clone())
                    }
                }));
            }
            current = binding.previous;
        }
        Ok(None)
    }
}
