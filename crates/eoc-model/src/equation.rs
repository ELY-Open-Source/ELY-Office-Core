use crate::{ModelError, Object, ObjectId, Transaction};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MathOperator {
    Integral,
    Sum,
}

/// Letters that do not slant as variables do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MathStyle {
    Upright,
    Bold,
    BoldItalic,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Equation {
    /// Its letters are variables and slant.
    Atom(String),
    Styled {
        style: MathStyle,
        text: String,
    },
    Row(Vec<Equation>),
    Fraction {
        numerator: Box<Equation>,
        denominator: Box<Equation>,
    },
    Power {
        base: Box<Equation>,
        exponent: Box<Equation>,
    },
    Radical {
        degree: Option<Box<Equation>>,
        radicand: Box<Equation>,
    },
    Subscript {
        base: Box<Equation>,
        subscript: Box<Equation>,
    },
    Scripts {
        base: Box<Equation>,
        subscript: Box<Equation>,
        superscript: Box<Equation>,
    },
    Matrix(Vec<Vec<Equation>>),
    Nary {
        operator: MathOperator,
        lower: Option<Box<Equation>>,
        upper: Option<Box<Equation>>,
        body: Box<Equation>,
    },
    Delimiter {
        open: String,
        close: String,
        body: Box<Equation>,
    },
}

impl Equation {
    pub fn children(&self) -> impl Iterator<Item = &Self> {
        let mut list: &[Equation] = &[];
        let mut rows: &[Vec<Equation>] = &[];
        let slots: [Option<&Equation>; 3] = match self {
            Self::Atom(_) | Self::Styled { .. } => [None; 3],
            Self::Row(values) => {
                list = values;
                [None; 3]
            }
            Self::Matrix(matrix) => {
                rows = matrix;
                [None; 3]
            }
            Self::Fraction {
                numerator,
                denominator,
            } => [Some(numerator), Some(denominator), None],
            Self::Power { base, exponent } => [Some(base), Some(exponent), None],
            Self::Radical { degree, radicand } => [degree.as_deref(), Some(radicand), None],
            Self::Subscript { base, subscript } => [Some(base), Some(subscript), None],
            Self::Scripts {
                base,
                subscript,
                superscript,
            } => [Some(base), Some(subscript), Some(superscript)],
            Self::Nary {
                lower, upper, body, ..
            } => [lower.as_deref(), upper.as_deref(), Some(body)],
            Self::Delimiter { body, .. } => [Some(body), None, None],
        };
        slots
            .into_iter()
            .flatten()
            .chain(list)
            .chain(rows.iter().flatten())
    }

    pub fn at(&self, path: &[usize]) -> Result<&Self, ModelError> {
        path.iter().try_fold(self, |node, &pos| {
            node.children().nth(pos).ok_or(ModelError::InvalidLocation)
        })
    }

    fn child_mut(&mut self, index: usize) -> Result<&mut Self, ModelError> {
        let children: [Option<&mut Equation>; 3] = match self {
            Self::Atom(_) | Self::Styled { .. } => return Err(ModelError::InvalidLocation),
            Self::Row(values) => return values.get_mut(index).ok_or(ModelError::InvalidLocation),
            Self::Matrix(rows) => {
                return rows
                    .iter_mut()
                    .flatten()
                    .nth(index)
                    .ok_or(ModelError::InvalidLocation);
            }
            Self::Fraction {
                numerator,
                denominator,
            } => [Some(numerator), Some(denominator), None],
            Self::Power { base, exponent } => [Some(base), Some(exponent), None],
            Self::Radical { degree, radicand } => [degree.as_deref_mut(), Some(radicand), None],
            Self::Subscript { base, subscript } => [Some(base), Some(subscript), None],
            Self::Scripts {
                base,
                subscript,
                superscript,
            } => [Some(base), Some(subscript), Some(superscript)],
            Self::Nary {
                lower, upper, body, ..
            } => [lower.as_deref_mut(), upper.as_deref_mut(), Some(body)],
            Self::Delimiter { body, .. } => [Some(body), None, None],
        };
        children
            .into_iter()
            .flatten()
            .nth(index)
            .ok_or(ModelError::InvalidLocation)
    }

    pub fn validate(&self) -> Result<(), ModelError> {
        fn visit(eq: &Equation, depth: usize, remaining: &mut usize) -> Result<(), ModelError> {
            if depth > 64 || *remaining == 0 {
                return Err(ModelError::ResourceLimit);
            }
            *remaining -= 1;
            match eq {
                Equation::Matrix(rows)
                    if rows.is_empty()
                        || rows[0].is_empty()
                        || rows.iter().any(|row| row.len() != rows[0].len()) =>
                {
                    return Err(ModelError::InvalidEquation);
                }
                Equation::Delimiter { open, close, .. } if open.is_empty() && close.is_empty() => {
                    return Err(ModelError::InvalidEquation);
                }
                _ => {}
            }
            for child in eq.children() {
                visit(child, depth + 1, remaining)?;
            }
            Ok(())
        }
        let mut remaining = 65536;
        visit(self, 1, &mut remaining)
    }
}

impl Transaction<'_> {
    pub fn replace_equation_part(
        &mut self,
        id: ObjectId,
        path: &[usize],
        value: Equation,
    ) -> Result<(), ModelError> {
        let Object::Equation(equation) = self.model().object(id)? else {
            return Err(ModelError::InvalidLocation);
        };
        let mut next = equation.clone();
        let mut slot = &mut next;
        for &position in path {
            slot = slot.child_mut(position)?;
        }
        *slot = value;
        self.replace(id, Object::Equation(next))
    }
}
