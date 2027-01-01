//! Tests filtered columns in blocks of 64 rows. Each distinct text is matched once.
use std::collections::HashMap;
use std::ops::Range;

use eoc_model::{
    AutoFilter, BLOCK_ROWS, CalculatedValue, CellAddress, CellKind, CellValue, FilterColumn,
    FilterCondition, FilterCriterion, FilterOperator, ObjectId, Snapshot, Table, block_window,
};

use super::super::Result;
use super::{accepts, matches_number, push};

const KINDS: [CellKind; 5] = [
    CellKind::Text,
    CellKind::Number,
    CellKind::Boolean,
    CellKind::Error,
    CellKind::Formula,
];

type Bound = (FilterOperator, Option<f64>);

enum Numbers {
    Listed(Vec<f64>),
    Bounds(Bound, Option<Bound>, bool),
}

struct Rule<'a> {
    column: u32,
    condition: &'a FilterCondition,
    numbers: Numbers,
    blank: bool,
    texts: HashMap<&'a str, bool>,
    tested: usize,
}

impl<'a> Rule<'a> {
    fn new(first_column: u32, rule: &'a FilterColumn) -> Self {
        let bound = |c: &FilterCriterion| (c.operator, c.value.parse().ok());
        let numbers = match &rule.condition {
            FilterCondition::Preserved => Numbers::Listed(Vec::new()),
            FilterCondition::Values { items, .. } => {
                Numbers::Listed(items.iter().filter_map(|s| s.parse().ok()).collect())
            }
            FilterCondition::Custom { first, second, and } => {
                Numbers::Bounds(bound(first), second.as_ref().map(bound), *and)
            }
        };
        Self {
            column: first_column + rule.column,
            condition: &rule.condition,
            numbers,
            blank: accepts(&CellValue::Blank, &rule.condition),
            texts: HashMap::new(),
            tested: 0,
        }
    }

    fn number(&mut self, value: f64) -> bool {
        self.tested += 1;
        match &self.numbers {
            Numbers::Listed(items) => items.contains(&value),
            Numbers::Bounds(first, second, and) => {
                let holds =
                    |&(operator, expected): &Bound| matches_number(value, operator, expected);
                match second {
                    None => holds(first),
                    Some(next) if *and => holds(first) && holds(next),
                    Some(next) => holds(first) || holds(next),
                }
            }
        }
    }

    fn other(&mut self, value: CellValue) -> bool {
        self.tested += 1;
        accepts(&value, self.condition)
    }

    fn text(&mut self, value: &'a str) -> bool {
        if let Some(&known) = self.texts.get(value) {
            return known;
        }
        let accepted = self.other(CellValue::Text(value.to_owned()));
        self.texts.insert(value, accepted);
        accepted
    }

    fn result(&mut self, value: &'a CalculatedValue) -> bool {
        match value {
            CalculatedValue::Blank => self.blank,
            CalculatedValue::Number(n) => self.number(*n),
            CalculatedValue::Text(text) => self.text(text),
            CalculatedValue::Boolean(b) => self.other(CellValue::Boolean(*b)),
            CalculatedValue::Error(code) => self.other(CellValue::Error(code.clone())),
        }
    }

    /// Accepted rows of one block, or the first row whose value is not confirmed.
    fn block(
        &mut self,
        source: &'a Snapshot,
        sheet: &'a Table,
        id: ObjectId,
        first: u32,
        active: u64,
    ) -> std::result::Result<u64, (u32, eoc_model::ModelError)> {
        let column = self.column;
        let [texts, numbers, booleans, errors, formulas] =
            KINDS.map(|kind| sheet.kind_rows(kind, first, column) & active);
        let mut accepted = 0;
        for (row, cell) in sheet.cells_at(first, column, texts) {
            accepted |= u64::from(self.text(&cell.text)) << (row - first);
        }
        for (row, value) in sheet.inputs_at(first, column, numbers | booleans | errors) {
            let pass = match value {
                CalculatedValue::Number(n) => self.number(n),
                CalculatedValue::Boolean(b) => self.other(CellValue::Boolean(b)),
                CalculatedValue::Error(code) => self.other(CellValue::Error(code)),
                CalculatedValue::Blank | CalculatedValue::Text(_) => false,
            };
            accepted |= u64::from(pass) << (row - first);
        }
        // A formula shows its result, and a blank cell may show a part of an array.
        let mut rest = active & !(texts | numbers | booleans | errors);
        while rest != 0 {
            let bit = rest.trailing_zeros();
            let row = first + bit;
            let at = CellAddress {
                table: id,
                row,
                column,
            };
            let pass = match source.checked_result(at).map_err(|error| (row, error))? {
                Some(value) => self.result(value),
                None if formulas >> bit & 1 == 1 => self.other(sheet.value(row, column)),
                None => self.blank,
            };
            accepted |= u64::from(pass) << bit;
            rest &= rest - 1;
        }
        Ok(accepted)
    }
}

/// Excluded rows from top to bottom, and how many values were matched against the criteria.
pub(super) fn excluded(
    source: &Snapshot,
    id: ObjectId,
    sheet: &Table,
    filter: &AutoFilter,
) -> Result<(Vec<Range<u32>>, usize)> {
    let rows = filter.rows.start + 1..filter.rows.end;
    let mut excluded = Vec::new();
    if rows.is_empty() {
        return Ok((excluded, 0));
    }
    let mut rules: Vec<_> = filter
        .criteria
        .iter()
        .map(|rule| Rule::new(filter.columns.start, rule))
        .collect();
    let blank = rules.iter().all(|rule| rule.blank);
    let spills: Vec<_> = source
        .spills()
        .filter(|(_, area)| {
            area.table == id && rules.iter().any(|r| area.columns().contains(&r.column))
        })
        .map(|(_, area)| area.rows())
        .collect();
    for block in rows.start / BLOCK_ROWS..=(rows.end - 1) / BLOCK_ROWS {
        let first = block * BLOCK_ROWS;
        let window = block_window(first, &rows);
        let spilled = spills
            .iter()
            .fold(0, |all, area| all | block_window(first, area));
        let filled = rules.iter().fold(spilled, |all, rule| {
            KINDS.iter().fold(all, |all, &kind| {
                all | sheet.kind_rows(kind, first, rule.column)
            })
        });
        let active = filled & window;
        let mut accepted = if blank { window } else { window & active };
        let mut failure = None;
        for rule in &mut rules {
            match rule.block(source, sheet, id, first, active) {
                Ok(passed) => accepted &= passed | !active,
                Err((row, error)) => {
                    if failure.as_ref().is_none_or(|(earlier, _)| row < *earlier) {
                        failure = Some((row, error));
                    }
                }
            }
        }
        if let Some((_, error)) = failure {
            return Err(error);
        }
        let mut rest = window & !accepted;
        while rest != 0 {
            let start = rest.trailing_zeros();
            let length = (rest >> start).trailing_ones();
            push(&mut excluded, first + start..first + start + length);
            rest &= u64::MAX.checked_shl(start + length).unwrap_or(0);
        }
    }
    Ok((excluded, rules.iter().map(|rule| rule.tested).sum()))
}
