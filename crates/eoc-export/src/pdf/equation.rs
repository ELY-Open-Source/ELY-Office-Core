use super::{Page, PdfError, Result, Subsets, Tags, Writer, color, writer::MAX_STRING_BYTES};
use eoc_doc::{OutputPage, PrintedEquation};
use eoc_model::{Equation, MathOperator, Model, Object, ObjectId};
use std::collections::BTreeMap;

// Merge the two paint lists in logical document order, including across columns.
pub(super) fn order(
    out: &mut Writer<'_>,
    model: &Model,
    pages: &[&OutputPage],
) -> Result<BTreeMap<ObjectId, usize>> {
    let mut positions = BTreeMap::new();
    for page in pages
        .iter()
        .filter(|p| !p.equations.is_empty() && !p.lines.is_empty())
    {
        let objects = page
            .equations
            .iter()
            .map(|e| e.object)
            .chain(page.lines.iter().map(|l| l.object));
        for (index, id) in objects.enumerate() {
            if index.is_multiple_of(1024) {
                out.check()?;
            }
            positions.insert(id, 0);
        }
    }
    if !positions.is_empty() {
        for (index, object) in model.order().iter().enumerate() {
            if index.is_multiple_of(1024) {
                out.check()?;
            }
            if let Some(position) = positions.get_mut(object) {
                *position = index;
            }
        }
    }
    Ok(positions)
}

impl Page {
    pub(super) fn equation(
        &mut self,
        out: &mut Writer<'_>,
        tags: &mut Tags,
        subsets: &mut Subsets<'_>,
        source: &OutputPage,
        item: &PrintedEquation,
        model: &Model,
    ) -> Result<()> {
        let layout = &item.layout;
        if item.x < 0
            || item.y < 0
            || layout.width_emu() > source.width - item.x
            || layout.height_emu() > source.height - item.y
            || item.baseline != item.y + layout.baseline_emu()
        {
            return Err(PdfError::InvalidPage(source.physical));
        }
        let Object::Equation(eq) = model.object(item.object)? else {
            return Err(PdfError::Unsupported(item.object));
        };
        let mut alt = String::new();
        linear(eq, &mut alt, out)?;
        self.begin(out, tags, "Formula", &alt)?;
        self.content.push_str(&color(item.color));
        let origin = [item.x, self.height - item.y];
        layout.try_for_each_path(|ink| {
            out.check()?;
            subsets.formula_path(&ink, origin, &mut self.content)
        })?;
        self.content.push_str("EMC\n");
        Ok(())
    }
}

fn literal(value: &str, alt: &mut String) -> Result<()> {
    // At most three UTF-8 bytes can survive per UTF-16 code unit, excluding the BOM.
    if alt.len().saturating_add(value.len()) > 3 * (MAX_STRING_BYTES / 2 - 1) {
        return Err(PdfError::ResourceLimit);
    }
    alt.push_str(value);
    Ok(())
}

// Unicode Technical Note #28 §§2–3. Keep an accessible linear alternative to the paths.
fn linear(eq: &Equation, alt: &mut String, out: &mut Writer<'_>) -> Result<()> {
    out.check()?;
    match eq {
        Equation::Atom(value) => literal(value, alt)?,
        Equation::Row(items) => {
            for child in items {
                linear(child, alt, out)?;
            }
        }
        Equation::Fraction {
            numerator,
            denominator,
        } => {
            alt.push('(');
            linear(numerator, alt, out)?;
            alt.push_str(")/(");
            linear(denominator, alt, out)?;
            alt.push(')');
        }
        Equation::Power { base, exponent } => {
            scripts(base, None, Some(exponent), alt, out)?;
        }
        Equation::Subscript { base, subscript } => {
            scripts(base, Some(subscript), None, alt, out)?;
        }
        Equation::Scripts {
            base,
            subscript,
            superscript,
        } => {
            scripts(base, Some(subscript), Some(superscript), alt, out)?;
        }
        Equation::Radical { degree, radicand } => {
            alt.push_str("√(");
            if let Some(value) = degree {
                linear(value, alt, out)?;
                alt.push('&');
            }
            linear(radicand, alt, out)?;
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
                    linear(cell, alt, out)?;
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
            limits(lower.as_deref(), upper.as_deref(), alt, out)?;
            alt.push_str(" (");
            linear(body, alt, out)?;
            alt.push(')');
        }
        Equation::Delimiter { open, close, body } => {
            literal(open, alt)?;
            linear(body, alt, out)?;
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
    out: &mut Writer<'_>,
) -> Result<()> {
    alt.push('(');
    linear(base, alt, out)?;
    alt.push(')');
    limits(sub, sup, alt, out)
}

fn limits(
    sub: Option<&Equation>,
    sup: Option<&Equation>,
    alt: &mut String,
    out: &mut Writer<'_>,
) -> Result<()> {
    for (prefix, item) in [("_(", sub), ("^(", sup)] {
        if let Some(value) = item {
            alt.push_str(prefix);
            linear(value, alt, out)?;
            alt.push(')');
        }
    }
    Ok(())
}
