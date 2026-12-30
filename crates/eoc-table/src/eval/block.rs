use super::{Binary, CellRange, Expr, Formula, Unary, Value, aggregate::Function, scalar};
use crate::format::Locale;
use crate::formula::Expression;

const NODES: usize = 64;
pub(crate) const INPUTS: usize = 16;

fn reduction(code: &Formula) -> Option<Function> {
    let Expr::Call { name, arguments } = &code.nodes()[code.root()].kind else {
        return None;
    };
    let [id] = arguments[..] else {
        return None;
    };
    matches!(code.nodes()[id].kind, Expr::Reference(0))
        .then(|| Function::simple(name))
        .flatten()
}

pub(crate) fn supports(code: &Formula, inputs: &[CellRange], limit: usize) -> bool {
    if code.nodes().len() > NODES || code.legacy_array() || code.references().len() != inputs.len()
    {
        return false;
    }
    if let [area] = inputs
        && reduction(code).is_some()
    {
        let count = u64::from(area.row_count) * u64::from(area.column_count);
        return count <= limit.min(INPUTS) as u64;
    }
    inputs.len() <= limit.min(INPUTS)
        && inputs
            .iter()
            .all(|area| area.column_count == 1 && area.row_count == 1)
        && code.nodes().iter().all(|node| {
            matches!(
                &node.kind,
                Expr::Number
                    | Expr::Boolean(_)
                    | Expr::Error(_)
                    | Expr::Group(_)
                    | Expr::Reference(_)
                    | Expr::Unary {
                        operator: Unary::Plus | Unary::Minus | Unary::Percent,
                        ..
                    }
                    | Expr::Binary {
                        operator: Binary::Add
                            | Binary::Subtract
                            | Binary::Multiply
                            | Binary::Divide
                            | Binary::Power
                            | Binary::Equal
                            | Binary::NotEqual
                            | Binary::Less
                            | Binary::LessEqual
                            | Binary::Greater
                            | Binary::GreaterEqual,
                        ..
                    }
            )
        })
}

pub(crate) struct Scratch<'a> {
    code: &'a [Expression],
    values: [Value; NODES],
}

impl Default for Scratch<'_> {
    fn default() -> Self {
        Self {
            code: &[],
            values: std::array::from_fn(|_| Value::Blank),
        }
    }
}

impl<'a> Scratch<'a> {
    pub(crate) fn apply(&mut self, code: &'a Formula, inputs: &[Value], locale: Locale) -> Value {
        if let Some(function) = reduction(code) {
            return function.reduce(inputs);
        }
        let same = std::ptr::eq(code.nodes(), self.code);
        self.code = code.nodes();
        let values = &mut self.values;
        for (id, node) in self.code.iter().enumerate() {
            values[id] = match &node.kind {
                Expr::Number if same => continue,
                Expr::Number => scalar::parse(&code.source()[node.bytes.clone()])
                    .map_or_else(|e| e, scalar::number),
                Expr::Error(error) => scalar::error(error),
                Expr::Boolean(b) => Value::Boolean(*b),
                Expr::Reference(index) => inputs[*index].clone(),
                Expr::Group(index) => values[*index].clone(),
                Expr::Unary { operator, operand } => {
                    scalar::unary(*operator, &values[*operand], locale)
                }
                Expr::Binary {
                    operator,
                    left,
                    right,
                } => scalar::binary(
                    *operator,
                    &values[*left],
                    &values[*right],
                    id == code.root(),
                    locale,
                ),
                _ => unreachable!("non-scalar formula scheduled in a scalar block"),
            };
        }
        match &values[code.root()] {
            Value::Blank => Value::Number(0.0),
            result => result.clone(),
        }
    }
}

pub(crate) fn normalize(input: &mut Value) {
    if let Value::Number(n) = *input {
        *input = scalar::number(n);
    }
}
