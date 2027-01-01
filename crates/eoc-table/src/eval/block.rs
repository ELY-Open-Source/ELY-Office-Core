use super::{Binary, CellRange, Expr, Formula, Unary, Value, aggregate::Function, scalar};
use crate::format::Culture;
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

/// Whether every node works on single values. References are checked by the caller.
pub(crate) fn plain(code: &Formula) -> bool {
    if code.nodes().len() > NODES || code.legacy_array() || code.references().len() > INPUTS {
        return false;
    }
    reduction(code).is_some() || code.nodes().iter().all(scalar)
}

fn scalar(node: &Expression) -> bool {
    match &node.kind {
        Expr::Number | Expr::Boolean(_) | Expr::Error(_) | Expr::Group(_) | Expr::Reference(_) => {
            true
        }
        Expr::Unary { operator, .. } => {
            matches!(operator, Unary::Plus | Unary::Minus | Unary::Percent)
        }
        Expr::Binary { operator, .. } => matches!(
            operator,
            Binary::Add
                | Binary::Subtract
                | Binary::Multiply
                | Binary::Divide
                | Binary::Power
                | Binary::Equal
                | Binary::NotEqual
                | Binary::Less
                | Binary::LessEqual
                | Binary::Greater
                | Binary::GreaterEqual
        ),
        Expr::Call { name, arguments } => {
            matches!(arguments.len(), 2 | 3) && super::function_name(name) == "IF"
        }
        _ => false,
    }
}

/// Whether an evaluation may leave some references unread.
pub(crate) fn branches(code: &Formula) -> bool {
    reduction(code).is_none()
        && code
            .nodes()
            .iter()
            .any(|node| matches!(node.kind, Expr::Call { .. }))
}

pub(crate) fn supports(code: &Formula, inputs: &[CellRange], limit: usize) -> bool {
    if !plain(code) || code.references().len() != inputs.len() {
        return false;
    }
    let single = |area: &CellRange| area.column_count == 1 && area.row_count == 1;
    if let [area] = inputs
        && reduction(code).is_some()
    {
        let count = u64::from(area.row_count) * u64::from(area.column_count);
        return count <= limit.min(INPUTS) as u64;
    }
    inputs.len() <= limit && inputs.iter().all(single)
}

pub(crate) struct Scratch<'a> {
    code: &'a [Expression],
    reduction: Option<Function>,
    branches: bool,
    values: [Value; NODES],
}

impl Default for Scratch<'_> {
    fn default() -> Self {
        Self {
            code: &[],
            reduction: None,
            branches: false,
            values: std::array::from_fn(|_| Value::Blank),
        }
    }
}

impl<'a> Scratch<'a> {
    fn prepare(&mut self, code: &'a Formula) {
        if std::ptr::eq(code.nodes(), self.code) {
            return;
        }
        self.code = code.nodes();
        self.reduction = reduction(code);
        self.branches = branches(code);
        for (value, node) in self.values.iter_mut().zip(self.code) {
            *value = match &node.kind {
                Expr::Number => scalar::parse(&code.source()[node.bytes.clone()])
                    .map_or_else(|e| e, scalar::number),
                Expr::Error(error) => scalar::error(error),
                Expr::Boolean(b) => Value::Boolean(*b),
                _ => Value::Blank,
            };
        }
    }

    /// The result, and one bit for every reference that was read.
    pub(crate) fn apply(
        &mut self,
        code: &'a Formula,
        inputs: &[Value],
        culture: Culture,
    ) -> (Value, u16) {
        self.prepare(code);
        if let Some(function) = self.reduction {
            return (function.reduce(inputs), u16::MAX);
        }
        let mut read = u16::MAX;
        let result = if self.branches {
            read = 0;
            self.choose(code.root(), code.root(), inputs, culture, &mut read)
        } else {
            for id in 0..self.code.len() {
                let value = match &self.code[id].kind {
                    Expr::Number | Expr::Error(_) | Expr::Boolean(_) => continue,
                    Expr::Reference(index) => inputs[*index].clone(),
                    Expr::Group(index) => self.values[*index].clone(),
                    Expr::Unary { operator, operand } => {
                        scalar::unary(*operator, &self.values[*operand], culture)
                    }
                    Expr::Binary {
                        operator,
                        left,
                        right,
                    } => {
                        let (left, right) = (&self.values[*left], &self.values[*right]);
                        scalar::binary(*operator, left, right, id == code.root(), culture)
                    }
                    _ => unreachable!("non-scalar formula scheduled in a scalar block"),
                };
                self.values[id] = value;
            }
            self.values[code.root()].clone()
        };
        let result = match result {
            Value::Blank => Value::Number(0.0),
            value => value,
        };
        (result, read)
    }

    // Only the chosen branch is evaluated, so that it alone supplies errors and dependencies.
    fn choose(
        &self,
        id: usize,
        root: usize,
        inputs: &[Value],
        culture: Culture,
        read: &mut u16,
    ) -> Value {
        match &self.code[id].kind {
            Expr::Reference(index) => {
                *read |= 1 << index;
                inputs[*index].clone()
            }
            Expr::Group(inner) => self.choose(*inner, root, inputs, culture, read),
            Expr::Unary { operator, operand } => {
                let value = self.choose(*operand, root, inputs, culture, read);
                scalar::unary(*operator, &value, culture)
            }
            Expr::Binary {
                operator,
                left,
                right,
            } => {
                let left = self.choose(*left, root, inputs, culture, read);
                let right = self.choose(*right, root, inputs, culture, read);
                scalar::binary(*operator, &left, &right, id == root, culture)
            }
            Expr::Call { arguments, .. } => {
                let test = self.choose(arguments[0], root, inputs, culture, read);
                match scalar::logical(&test) {
                    Ok(true) => self.choose(arguments[1], root, inputs, culture, read),
                    Ok(false) => match arguments.get(2) {
                        Some(&other) => self.choose(other, root, inputs, culture, read),
                        None => Value::Boolean(false),
                    },
                    Err(error) => error,
                }
            }
            _ => self.values[id].clone(),
        }
    }
}

pub(crate) fn normalize(input: &mut Value) {
    if let Value::Number(n) = *input {
        *input = scalar::number(n);
    }
}
