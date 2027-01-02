use std::num::NonZeroU32;
use std::sync::Arc;

use crate::{Model, ModelError, Object, ObjectId, Transaction};

/// Font sizes in hundredths of a point that parts of an equation state for themselves. Every part has
/// a place, a part before those inside of it.
pub type EquationSizes = [Option<NonZeroU32>];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MathOperator {
    Integral,
    Sum,
}

/// Where an equation without text beside it stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EquationAlignment {
    Left,
    Right,
    Center,
    /// Centres all lines of an equation together and keeps their indents.
    #[default]
    Group,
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

    fn parts(&self) -> usize {
        let mut count = 0;
        let mut pending = vec![self];
        while let Some(part) = pending.pop() {
            count += 1;
            pending.extend(part.children());
        }
        count
    }

    /// The size that the first part states. In Word it decides about the line of the equation.
    pub fn first_size(&self, sizes: &EquationSizes) -> Option<NonZeroU32> {
        let (mut part, mut place) = (self, 0);
        while let Self::Row(items) = part {
            part = items.first()?;
            place += 1;
        }
        sizes.get(place).copied().flatten()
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

/// The sizes after an equation has changed. New parts only have one when all others agree.
pub(crate) fn kept_sizes(
    sizes: Option<&Arc<EquationSizes>>,
    old: &Object,
    new: &Object,
) -> Option<Arc<EquationSizes>> {
    let (sizes, Object::Equation(old), Object::Equation(new)) = (sizes?, old, new) else {
        return None;
    };
    let parts = new.parts();
    if parts == old.parts() {
        return Some(sizes.clone());
    }
    let mut stated = sizes.iter().flatten();
    let first = *stated.next()?;
    stated
        .all(|size| *size == first)
        .then(|| vec![Some(first); parts].into())
}

impl Model {
    /// Empty when no part states a size.
    pub fn equation_sizes(&self, id: ObjectId) -> Result<&EquationSizes, ModelError> {
        Ok(self.entry(id)?.equation_sizes.as_deref().unwrap_or(&[]))
    }

    /// Where an equation without text beside it stands between the indents of its paragraph, whose own
    /// alignment does not count.
    pub fn equation_alignment(&self, id: ObjectId) -> Result<EquationAlignment, ModelError> {
        let own = self.entry(id)?.equation_alignment;
        let usual = self.word_settings().equation_alignment;
        Ok(own.or(usual).unwrap_or_default())
    }

    pub fn set_equation_alignment(
        &mut self,
        id: ObjectId,
        alignment: Option<EquationAlignment>,
    ) -> Result<(), ModelError> {
        if !matches!(self.object(id)?, Object::Equation(_)) {
            return Err(ModelError::InvalidLocation);
        }
        self.objects
            .get_mut(&id)
            .ok_or(ModelError::MissingObject(id))?
            .equation_alignment = alignment;
        Ok(())
    }

    pub fn set_equation_sizes(
        &mut self,
        id: ObjectId,
        sizes: Vec<Option<NonZeroU32>>,
    ) -> Result<(), ModelError> {
        let Object::Equation(equation) = self.object(id)? else {
            return Err(ModelError::InvalidLocation);
        };
        if sizes.len() != equation.parts() {
            return Err(ModelError::InvalidEquation);
        }
        let stated = sizes.iter().any(Option::is_some);
        self.objects
            .get_mut(&id)
            .ok_or(ModelError::MissingObject(id))?
            .equation_sizes = stated.then(|| sizes.into());
        Ok(())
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
