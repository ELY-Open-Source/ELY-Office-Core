//! Calculated fields: a formula over the sums in each cell, as Excel 16.0.20625 evaluates it.
use eoc_model::{CalculatedValue as Value, CellAddress, ObjectId, PivotLayout, Snapshot};

use super::{Error, Result};
use crate::eval::{Context, evaluate};
use crate::formula::{Formula, parse};
use crate::print::letters;
use crate::workbook::new_workbook;

/// The row in which a formula finds field `n` in column `n` of an empty worksheet.
const ROW: u32 = 0;

pub(super) struct Calculated {
    width: usize,
    count: usize,
    /// The needed fields in the order in which they can be calculated.
    steps: Vec<(usize, Formula)>,
    workbook: Snapshot,
    sheet: ObjectId,
}

/// The next name, text, number or sign of a formula, and what follows it.
pub(super) fn token(rest: &str) -> Option<(&str, &str)> {
    let first = rest.chars().next()?;
    let length = if matches!(first, '"' | '\'') {
        // A doubled quote stands for one and does not end the text.
        let mut end = rest.len();
        let mut chars = rest.char_indices().skip(1).peekable();
        while let Some((at, c)) = chars.next() {
            if c == first {
                if chars.peek().is_some_and(|(_, next)| *next == first) {
                    chars.next();
                } else {
                    end = at + 1;
                    break;
                }
            }
        }
        end
    } else {
        let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '\\' | '?');
        let end = rest.find(|c| !word(c)).unwrap_or(rest.len());
        end.max(first.len_utf8())
    };
    Some(rest.split_at(length))
}

/// What a token names, when it is no text and no function.
pub(super) fn named(token: &str, after: &str) -> Option<String> {
    if token.starts_with('"') {
        None
    } else if let Some(inner) = token.strip_prefix('\'') {
        Some(inner.strip_suffix('\'')?.replace("''", "'"))
    } else {
        (!after.trim_start().starts_with('(')).then(|| token.to_owned())
    }
}

/// The formula after fields have left the source. Excel puts the error in place of their names.
pub(super) fn without(formula: &str, gone: &[&str]) -> String {
    let gone: Vec<_> = gone.iter().map(|name| name.to_uppercase()).collect();
    let (mut out, mut rest) = (String::new(), formula);
    while let Some((token, after)) = token(rest) {
        let lost = named(token, after).is_some_and(|name| gone.contains(&name.to_uppercase()));
        out.push_str(if lost { "#NAME?" } else { token });
        rest = after;
    }
    out
}

/// Writes the names of fields as cells, so that the formula can be evaluated like any other.
/// Also returns the fields that it names.
fn cells(formula: &str, names: &[&str]) -> (String, Vec<usize>) {
    let place = |name: &str| {
        let name = name.to_uppercase();
        names.iter().position(|own| own.to_uppercase() == name)
    };
    let cell = |place: usize| format!("${}${}", letters(place as u32), ROW + 1);
    let mut out = String::from("=");
    let mut used = Vec::new();
    let mut rest = formula;
    while let Some((token, after)) = token(rest) {
        match named(token, after).and_then(|name| place(&name)) {
            Some(place) => {
                used.push(place);
                out.push_str(&cell(place));
            }
            None => out.push_str(token),
        }
        rest = after;
    }
    (out, used)
}

/// The needed fields, each after those that it uses. In a circle one of them comes too early.
fn order(uses: &[Vec<usize>], needed: impl Iterator<Item = usize>) -> Vec<usize> {
    let mut seen = vec![false; uses.len()];
    let mut order = Vec::new();
    for first in needed {
        let mut open = Vec::new();
        if !std::mem::replace(&mut seen[first], true) {
            open.push((first, 0));
        }
        while let Some((field, next)) = open.last_mut() {
            if let Some(&used) = uses[*field].get(*next) {
                *next += 1;
                if !std::mem::replace(&mut seen[used], true) {
                    open.push((used, 0));
                }
            } else {
                order.push(*field);
                open.pop();
            }
        }
    }
    order
}

impl Calculated {
    /// None when no value is calculated.
    pub fn new(layout: &PivotLayout, names: &[String]) -> Result<Option<Self>> {
        let width = names.len();
        let place = |field: u32| (field as usize).checked_sub(width);
        let mut needed = layout.values.iter().filter_map(|v| place(v.field));
        if needed.clone().next().is_none() {
            return Ok(None);
        }
        let all: Vec<_> = names
            .iter()
            .map(String::as_str)
            .chain(layout.calculated.iter().map(|own| own.name.as_str()))
            .collect();
        let count = layout.calculated.len();
        if let Some(wrong) = needed.clone().find(|own| *own >= count) {
            return Err(Error::Formula((width + wrong) as u32));
        }
        let (texts, uses): (Vec<_>, Vec<_>) = layout
            .calculated
            .iter()
            .map(|own| {
                let (text, mut used) = cells(&own.formula, &all);
                used.retain(|field| *field >= width);
                used.iter_mut().for_each(|field| *field -= width);
                (text, used)
            })
            .unzip();
        let steps = order(&uses, needed.by_ref())
            .into_iter()
            .map(|own| {
                let formula = parse(&texts[own]);
                let formula = formula.map_err(|_| Error::Formula((width + own) as u32))?;
                Ok((own, formula))
            })
            .collect::<Result<_>>()?;
        let workbook = new_workbook()?.snapshot()?;
        let sheet = workbook.model().order()[0];
        Ok(Some(Self {
            width,
            count,
            steps,
            workbook,
            sheet,
        }))
    }

    /// The place of a calculated field in `values`. None for a field of the source.
    pub fn place(&self, field: u32) -> Option<usize> {
        (field as usize).checked_sub(self.width)
    }

    /// The values of all needed fields, given the sums of all source fields in the same cell.
    pub fn values(&self, sums: &[Value]) -> Vec<Value> {
        // A field that needs itself has no value.
        let mut values = vec![Value::Error("#REF!".into()); self.count];
        for (own, formula) in &self.steps {
            values[*own] = self.evaluated(formula, sums, &values);
        }
        let shown = values.into_iter().map(|value| match value {
            Value::Blank => Value::Number(0.),
            // Excel shows no texts among the values.
            Value::Text(_) => Value::Error("#VALUE!".into()),
            Value::Boolean(on) => Value::Number(f64::from(u8::from(on))),
            other => other,
        });
        shown.collect()
    }

    fn evaluated(&self, formula: &Formula, sums: &[Value], values: &[Value]) -> Value {
        let at = CellAddress {
            table: self.sheet,
            row: ROW + 1,
            column: 0,
        };
        let context = Context {
            now: 0.,
            seed: 0,
            cell_limit: 4_096,
        };
        let read = |cell: CellAddress| {
            if cell.row != ROW {
                return Ok(Value::Blank);
            }
            let found = match self.place(cell.column) {
                Some(own) => values.get(own),
                None => sums.get(cell.column as usize),
            };
            Ok(match found {
                None | Some(Value::Blank) => Value::Number(0.),
                Some(value) => value.clone(),
            })
        };
        let result = evaluate(
            formula,
            at,
            self.workbook.model(),
            &context,
            read,
            |_| None,
            |_| Ok(Vec::new()),
        );
        match result {
            Ok(output) => output.values.into_iter().next().unwrap_or(Value::Blank),
            Err(_) => Value::Error("#VALUE!".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{cells, order, without};

    #[test]
    fn a_field_that_has_left_is_an_error_in_the_formula() {
        for (formula, expected) in [
            ("Units*'Unit Cost'^2", "#NAME?*#NAME?^2"),
            (r#"MAX(units,Max)&"Units""#, r#"MAX(#NAME?,Max)&"Units""#),
            ("#NAME?*Price", "#NAME?*Price"),
        ] {
            let gone = ["Units", "Unit Cost"];
            assert_eq!(without(formula, &gone), expected);
        }
    }

    #[test]
    fn names_of_fields_become_cells_and_functions_and_texts_stay() {
        let names = ["Units", "Unit Cost", "Max", "It's"];
        for (formula, expected, used) in [
            ("units*'Unit Cost'^2", "=$A$1*$B$1^2", vec![0, 1]),
            ("MAX(Units,Max)+1E5", "=MAX($A$1,$C$1)+1E5", vec![0, 2]),
            (
                r#"IF(Units>0,"Units",'It''s')"#,
                r#"=IF($A$1>0,"Units",$D$1)"#,
                vec![0, 3],
            ),
            ("Other+TRUE", "=Other+TRUE", vec![]),
        ] {
            assert_eq!(cells(formula, &names), (expected.to_owned(), used));
        }
    }

    #[test]
    fn fields_come_after_those_they_use_once_each_and_a_long_chain_needs_no_stack() {
        assert_eq!(order(&[vec![1, 2], vec![2], vec![]], 0..1), [2, 1, 0]);
        assert_eq!(order(&[vec![1], vec![0], vec![2]], 0..1), [1, 0]);
        let chain: Vec<_> = (1..=100_000)
            .map(|next| [next, next].map(|n: usize| n % 100_000).to_vec())
            .collect();
        assert_eq!(order(&chain, 0..1).len(), 100_000);
    }
}
