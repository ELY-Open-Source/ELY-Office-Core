use super::{Result, TreeError};
use eoc_model::{Equation, MathOperator};

// The longest UTF-16BE string that one PDF string object can hold, in UTF-8 bytes.
const MAX_BYTES: usize = 3 * (32_767 / 2 - 1);

fn literal(value: &str, alt: &mut String) -> Result<()> {
    if alt.len().saturating_add(value.len()) > MAX_BYTES {
        return Err(TreeError::Limit);
    }
    alt.push_str(value);
    Ok(())
}

// Unicode Technical Note #28 §§2–3. Keep an accessible linear alternative to the paths.
pub(super) fn linear(
    eq: &Equation,
    alt: &mut String,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<()> {
    if cancelled() {
        return Err(TreeError::Cancelled);
    }
    match eq {
        Equation::Atom(value) | Equation::Styled { text: value, .. } => literal(value, alt)?,
        Equation::Row(items) => {
            for child in items {
                linear(child, alt, cancelled)?;
            }
        }
        Equation::Fraction {
            numerator,
            denominator,
        } => {
            alt.push('(');
            linear(numerator, alt, cancelled)?;
            alt.push_str(")/(");
            linear(denominator, alt, cancelled)?;
            alt.push(')');
        }
        Equation::Power { base, exponent } => {
            scripts(base, None, Some(exponent), alt, cancelled)?;
        }
        Equation::Subscript { base, subscript } => {
            scripts(base, Some(subscript), None, alt, cancelled)?;
        }
        Equation::Scripts {
            base,
            subscript,
            superscript,
        } => {
            scripts(base, Some(subscript), Some(superscript), alt, cancelled)?;
        }
        Equation::Radical { degree, radicand } => {
            alt.push_str("√(");
            if let Some(value) = degree {
                linear(value, alt, cancelled)?;
                alt.push('&');
            }
            linear(radicand, alt, cancelled)?;
            alt.push(')');
        }
        Equation::Matrix(rows) => {
            alt.push_str("■(");
            for (i, row) in rows.iter().enumerate() {
                if i > 0 {
                    alt.push('@');
                }
                for (j, cell) in row.iter().enumerate() {
                    if j > 0 {
                        alt.push('&');
                    }
                    linear(cell, alt, cancelled)?;
                }
            }
            alt.push(')');
        }
        Equation::Nary {
            operator,
            lower,
            upper,
            body,
        } => {
            alt.push(match operator {
                MathOperator::Integral => '∫',
                MathOperator::Sum => '∑',
            });
            limits(lower.as_deref(), upper.as_deref(), alt, cancelled)?;
            alt.push_str(" (");
            linear(body, alt, cancelled)?;
            alt.push(')');
        }
        Equation::Delimiter { open, close, body } => {
            literal(open, alt)?;
            linear(body, alt, cancelled)?;
            literal(close, alt)?;
        }
    }
    Ok(())
}

fn scripts(
    base: &Equation,
    sub: Option<&Equation>,
    sup: Option<&Equation>,
    alt: &mut String,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<()> {
    alt.push('(');
    linear(base, alt, cancelled)?;
    alt.push(')');
    limits(sub, sup, alt, cancelled)
}

fn limits(
    sub: Option<&Equation>,
    sup: Option<&Equation>,
    alt: &mut String,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<()> {
    for (prefix, item) in [("_(", sub), ("^(", sup)] {
        if let Some(value) = item {
            alt.push_str(prefix);
            linear(value, alt, cancelled)?;
            alt.push(')');
        }
    }
    Ok(())
}
