//! Worksheet validation and conditional formatting use the same snapshot and reference parser as cells.
pub(crate) mod carry;
mod expression;
mod icons;
mod marks;
mod ranking;
mod style;
mod trial;
mod validation;

use crate::{
    edit,
    eval::{self, Context},
    formula,
    workbook::{last_value, table},
};
use eoc_model::{
    CalculatedValue as Value, CellAddress, CellRange, CellValue, Condition, ConditionKind,
    ConditionalStyle, Model, ModelError, ObjectId, RuleKind, RuleOperator, RuleSettings, SheetRule,
    Snapshot, Transaction, ValidationKind,
};
use std::collections::BTreeMap;

pub(crate) use expression::value;
pub use icons::{Piece, icon};
pub use marks::{BarMark, CellMark};
pub use validation::{ValidationResult, enter, validate};

#[derive(Clone, Debug, PartialEq)]
pub enum RuleError {
    Model(ModelError),
    Eval(eval::EvalError),
    Formula(String),
    InvalidRule,
    Unsupported,
    Limit,
    InvalidInput(Box<ValidationResult>),
}

impl From<ModelError> for RuleError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

impl From<eval::EvalError> for RuleError {
    fn from(error: eval::EvalError) -> Self {
        match error {
            eval::EvalError::Limit => Self::Limit,
            eval::EvalError::Model(e) => Self::Model(e),
            e => Self::Eval(e),
        }
    }
}

type Result<T> = std::result::Result<T, RuleError>;
type Edit<T> = std::result::Result<T, ModelError>;

fn includes(range: CellRange, at: CellAddress) -> bool {
    range.table == at.table
        && (range.first_row..range.first_row + range.row_count).contains(&at.row)
        && (range.first_column..range.first_column + range.column_count).contains(&at.column)
}

fn intersects(a: CellRange, b: CellRange) -> bool {
    a.table == b.table
        && a.first_row < b.first_row + b.row_count
        && b.first_row < a.first_row + a.row_count
        && a.first_column < b.first_column + b.column_count
        && b.first_column < a.first_column + a.column_count
}

/// Whether a rule may hold this formula. Excel refuses tables, several sheets at once, lists of values,
/// several areas and, except for a list, a range as the result. In the limit of a scale, bar or icon it
/// also refuses a place that moves.
fn allowed(model: &Model, rule: &SheetRule, formula: &formula::Formula) -> bool {
    use formula::{Binary, ExpressionKind as Kind, Target};
    let limit = match &rule.settings {
        RuleSettings::Drawn(_) => true,
        RuleSettings::Conditional(own) => matches!(own.condition, Condition::ColorScale(_)),
        _ => false,
    };
    let at = CellAddress {
        table: rule.range.table,
        row: rule.range.first_row,
        column: rule.range.first_column,
    };
    let fixed = |point: formula::Endpoint| {
        (point.row.is_none() || point.absolute_row)
            && (point.column.is_none() || point.absolute_column)
    };
    let references = formula.references().iter().all(|reference| {
        let moves = match reference.target {
            Target::Cells { first, last } => !fixed(first) || !last.is_none_or(fixed),
            _ => false,
        };
        reference.end_sheet.is_none()
            && !matches!(reference.target, Target::Structured(_))
            && reference.structured_source(model, at).is_none()
            && !(limit && moves)
    });
    let mut root = formula.root();
    while let Kind::Group(inner) = formula.nodes()[root].kind {
        root = inner;
    }
    let list =
        matches!(&rule.settings, RuleSettings::Validation(own) if own.kind == ValidationKind::List);
    let several = match formula.nodes()[root].kind {
        Kind::Reference(index) => {
            matches!(
                formula.references()[index].target,
                Target::Cells { last: Some(_), .. }
            )
        }
        _ => false,
    };
    references
        && (list || !several)
        && formula.nodes().iter().all(|node| {
            let areas = [Binary::Union, Binary::Intersection];
            match &node.kind {
                Kind::Array { .. } => false,
                Kind::Binary { operator, .. } => !areas.contains(operator),
                _ => true,
            }
        })
}

fn check(model: &Model, current: Option<usize>, rule: &SheetRule) -> Edit<()> {
    let sheet = table(model, rule.range.table)?;
    if !rule.range.fits(sheet) || !rule.valid_settings() || rule.settings.is_bound() {
        return Err(ModelError::InvalidRange(rule.range));
    }
    // What a rule of a file already holds stays when something else of it changes.
    let known = |source: &String| {
        let old = current.and_then(|index| sheet.annotations().rules.get(index));
        old.is_some_and(|old| old.formulas.contains(source))
    };
    for source in &rule.formulas {
        let parsed = formula::parse(source).map_err(|_| ModelError::InvalidFormula)?;
        if !source.starts_with('=')
            || parsed.nodes().iter().any(
                |expr| matches!(&expr.kind,formula::ExpressionKind::Error(code) if code=="#REF!"),
            )
            || !known(source) && !allowed(model, rule, &parsed)
        {
            return Err(ModelError::InvalidFormula);
        }
    }
    for (index, other) in sheet.annotations().rules.iter().enumerate() {
        if Some(index) == current || rule.kind != other.kind {
            continue;
        }
        match (&rule.settings, &other.settings) {
            (RuleSettings::Validation(_), _) if intersects(rule.range, other.range) => {
                return Err(ModelError::InvalidRange(rule.range));
            }
            (RuleSettings::Conditional(a), RuleSettings::Conditional(b))
                if a.priority == b.priority
                    && (!rule.shares_condition(other)
                        || !current.is_some_and(|i| {
                            sheet.annotations().rules[i].shares_condition(other)
                        })) =>
            {
                return Err(ModelError::InvalidLocation);
            }
            (RuleSettings::Conditional(_) | RuleSettings::Drawn(_), fixed)
                if (fixed.is_fixed() || rule.settings.is_fixed())
                    && fixed.priority() == rule.settings.priority()
                    && !rule.shares_condition(other) =>
            {
                return Err(ModelError::InvalidLocation);
            }
            _ => {}
        }
    }
    Ok(())
}

/// Returns the rule index in this transaction's sheet.
pub fn insert(tx: &mut Transaction<'_>, rule: SheetRule) -> Edit<usize> {
    if rule.origin.is_some() {
        return Err(ModelError::InvalidLocation);
    }
    let id = rule.range.table;
    let sheet = table(tx.model(), id)?;
    check(tx.model(), None, &rule)?;
    let mut next = sheet.annotations().clone();
    let index = next.rules.len();
    next.rules.push(rule);
    edit::set_annotations(tx, id, next)?;
    Ok(index)
}

pub fn replace(
    tx: &mut Transaction<'_>,
    id: ObjectId,
    index: usize,
    mut rule: SheetRule,
) -> Edit<()> {
    let sheet = table(tx.model(), id)?;
    let existing = sheet
        .annotations()
        .rules
        .get(index)
        .ok_or(ModelError::InvalidLocation)?;
    if rule.range.table != id
        || existing.kind != rule.kind
        || existing.settings.is_fixed()
        || rule.origin.is_some() && rule.origin != existing.origin
    {
        return Err(ModelError::InvalidLocation);
    }
    rule.origin = existing.origin;
    check(tx.model(), Some(index), &rule)?;
    let mut next = sheet.annotations().clone();
    next.rules[index] = rule;
    edit::set_annotations(tx, id, next)
}

pub fn remove(tx: &mut Transaction<'_>, id: ObjectId, index: usize) -> Edit<()> {
    let mut next = table(tx.model(), id)?.annotations().clone();
    let old = next.rules.get(index).ok_or(ModelError::InvalidLocation)?;
    if old.settings.is_fixed() {
        return Err(ModelError::InvalidLocation);
    }
    next.rules.remove(index);
    edit::set_annotations(tx, id, next)
}

pub fn relocate(
    tx: &mut Transaction<'_>,
    id: ObjectId,
    index: usize,
    range: CellRange,
) -> Edit<()> {
    let mut rule = table(tx.model(), id)?
        .annotations()
        .rules
        .get(index)
        .ok_or(ModelError::InvalidLocation)?
        .clone();
    let offset = |a: u32, b: u32| i64::from(a) - i64::from(b);
    for text in &mut rule.formulas {
        *text = formula::shift(
            text,
            offset(range.first_row, rule.range.first_row),
            offset(range.first_column, rule.range.first_column),
        )
        .map_err(|_| ModelError::InvalidFormula)?;
    }
    rule.range = range;
    replace(tx, id, index, rule)
}

/// A conditional format that lost its look, in all or some cells, because it has no result there.
#[derive(Clone, Debug, PartialEq)]
pub struct SkippedRule {
    pub range: CellRange,
    pub kind: ConditionKind,
    /// The first reason met.
    pub error: RuleError,
}

/// One evaluator belongs to one immutable snapshot and calculation context.
pub struct Evaluator<'a> {
    snapshot: &'a Snapshot,
    context: &'a Context,
    scales: BTreeMap<(ObjectId, usize), style::Scale>,
    rankings: BTreeMap<(ObjectId, usize), ranking::Ranking>,
    drawings: BTreeMap<(ObjectId, usize), marks::Drawing>,
    skipped: BTreeMap<(ObjectId, usize), SkippedRule>,
    last_values: bool,
}

impl<'a> Evaluator<'a> {
    pub fn new(snapshot: &'a Snapshot, context: &'a Context) -> Self {
        Self {
            snapshot,
            context,
            scales: BTreeMap::new(),
            rankings: BTreeMap::new(),
            drawings: BTreeMap::new(),
            skipped: BTreeMap::new(),
            last_values: false,
        }
    }

    /// For a screen or page that shows a sheet before its formulas are calculated. Rules use the last
    /// values then and are skipped without one. Elsewhere a rule that waits for a formula is an error.
    pub fn with_last_values(mut self) -> Self {
        self.last_values = true;
        self
    }

    /// Rules without a result for a cell asked so far. The other rules still apply there.
    pub fn skipped(&self) -> impl Iterator<Item = &SkippedRule> {
        self.skipped.values()
    }
}

/// The look of one cell. Unlike the evaluator this fails when any rule has no result.
pub fn style(snapshot: &Snapshot, at: CellAddress, context: &Context) -> Result<ConditionalStyle> {
    let mut evaluator = Evaluator::new(snapshot, context);
    let style = evaluator.style(at)?;
    match evaluator.skipped.into_values().next() {
        Some(rule) => Err(rule.error),
        None => Ok(style),
    }
}
