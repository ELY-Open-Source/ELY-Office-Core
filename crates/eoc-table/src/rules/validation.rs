use super::*;
use crate::format::{Locale, number_text};
use eoc_model::{Document, RulePrompt, ValidationKind, ValidationSeverity};
use formula::{ExpressionKind, Target};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ValidationResult {
    pub rule: Option<usize>,
    pub valid: bool,
    pub input: Option<RulePrompt>,
    pub error: Option<RulePrompt>,
    pub severity: Option<ValidationSeverity>,
    pub show_dropdown: bool,
    pub items: Vec<Value>,
}

fn text(value: &Value) -> Option<String> {
    match value {
        Value::Blank => Some(String::new()),
        Value::Text(s) => Some(s.clone()),
        Value::Boolean(b) => Some(if *b { "TRUE" } else { "FALSE" }.to_owned()),
        Value::Number(n) => number_text(*n, Locale::EnUs).ok(),
        Value::Error(_) => None,
    }
}

fn candidate(eval: &Evaluator<'_>, at: CellAddress, input: &CellValue) -> Result<Value> {
    Ok(match input {
        CellValue::Blank => Value::Blank,
        CellValue::Text(s) => Value::Text(s.clone()),
        CellValue::Error(code) => Value::Error(code.clone()),
        CellValue::Boolean(b) => Value::Boolean(*b),
        CellValue::Number(n) if n.is_finite() => Value::Number(*n),
        CellValue::Number(_) => return Err(ModelError::InvalidNumber(at).into()),
        CellValue::Formula(body) => {
            let output = trial::Trial::new(eval.snapshot, eval.context, at, None).evaluate(body)?;
            if output.dependencies.iter().any(|&r| includes(r, at)) {
                return Err(RuleError::Unsupported);
            }
            expression::single(output)?
        }
    })
}

impl Evaluator<'_> {
    fn items(
        &self,
        at: CellAddress,
        local: ObjectId,
        body: &str,
        proposed: &Value,
        depth: u8,
    ) -> Result<Vec<Value>> {
        if depth >= 64 {
            return Err(RuleError::Limit);
        }
        let parsed = formula::parse(body).map_err(|_| RuleError::InvalidRule)?;
        match &parsed.nodes()[parsed.root()].kind {
            ExpressionKind::Text(list) => {
                let mut values = Vec::new();
                for item in list.split(',') {
                    if values.len() >= self.context.cell_limit {
                        return Err(RuleError::Limit);
                    }
                    values.push(Value::Text(item.to_owned()));
                }
                return Ok(values);
            }
            ExpressionKind::Reference(i) => {
                let reference = &parsed.references()[*i];
                if reference.end_sheet.is_some() || reference.workbook.is_some() {
                    return Err(RuleError::Unsupported);
                }
                let model = self.snapshot.model();
                let id = match &reference.sheet {
                    Some(title) => model.sheet_by_name(title).ok_or(RuleError::InvalidRule)?,
                    None => local,
                };
                if let Target::Name(name) = &reference.target {
                    let entry = model
                        .resolve_name(id, name)?
                        .ok_or(RuleError::InvalidRule)?;
                    return self.items(at, id, &entry.formula, proposed, depth + 1);
                }
                if let Some(area) = reference.range(id) {
                    if area.row_count > 1 && area.column_count > 1 {
                        return Err(RuleError::InvalidRule);
                    }
                    let size = area.row_count.max(area.column_count) as usize;
                    if size > self.context.cell_limit {
                        return Err(RuleError::Limit);
                    }
                    let mut values = Vec::with_capacity(size);
                    let mut trial =
                        trial::Trial::new(self.snapshot, self.context, at, Some(proposed));
                    let mut budget = 256 * 1024 * 1024usize;
                    for row in area.first_row..area.first_row + area.row_count {
                        for column in area.first_column..area.first_column + area.column_count {
                            let key = CellAddress {
                                table: id,
                                row,
                                column,
                            };
                            let item = trial.get(key)?;
                            if let Value::Text(s) | Value::Error(s) = &item {
                                budget = budget.checked_sub(s.len()).ok_or(RuleError::Limit)?;
                            }
                            values.push(item);
                        }
                    }
                    return Ok(values);
                }
            }
            _ => {}
        }
        let result =
            expression::evaluate(self.snapshot, at, body, self.context, Some(proposed), false)?;
        if result.rows > 1 && result.columns > 1 {
            return Err(RuleError::InvalidRule);
        }
        Ok(result.values)
    }

    pub fn validate(&self, at: CellAddress, proposed: &CellValue) -> Result<ValidationResult> {
        let sheet = table(self.snapshot.model(), at.table)?;
        if !sheet.is_anchor(at.row, at.column) {
            return Err(ModelError::InvalidCell(at).into());
        }
        let mut matching = sheet
            .annotations()
            .rules
            .iter()
            .enumerate()
            .filter(|(_, rule)| rule.kind == RuleKind::Validation && includes(rule.range, at));
        let Some((index, rule)) = matching.next() else {
            return Ok(ValidationResult {
                valid: true,
                ..Default::default()
            });
        };
        if matching.next().is_some() {
            return Err(RuleError::InvalidRule);
        }
        let RuleSettings::Validation(settings) = &rule.settings else {
            return Err(RuleError::Unsupported);
        };
        let mut result = ValidationResult {
            rule: Some(index),
            input: settings.show_input.then(|| settings.input.clone()),
            show_dropdown: settings.show_dropdown && settings.kind == ValidationKind::List,
            ..Default::default()
        };
        if settings.kind == ValidationKind::Any {
            result.valid = true;
            return Ok(result);
        }
        let value = candidate(self, at, proposed)?;
        if settings.kind == ValidationKind::List {
            result.items =
                self.items(at, at.table, &expression::shifted(rule, at, 0)?, &value, 0)?;
        }
        result.valid = match settings.kind {
            ValidationKind::Any => true,
            _ if value == Value::Blank && settings.allow_blank => true,
            ValidationKind::List => {
                let sought = text(&value).map(|s| s.to_uppercase());
                result.items.iter().any(|v| {
                    v == &value && !matches!(v, Value::Error(_))
                        || sought
                            .as_ref()
                            .is_some_and(|s| text(v).is_some_and(|v| v.to_uppercase() == *s))
                })
            }
            ValidationKind::Custom => {
                expression::logical(self.eval_rule(rule, at, 0, Some(&value))?)
            }
            ValidationKind::TextLength => {
                if let Some(s) = text(&value) {
                    let n = Value::Number(s.chars().count() as f64);
                    self.compares(rule, at, settings.operator, &n, Some(&value))?
                } else {
                    false
                }
            }
            kind => {
                let numeric = matches!(value,Value::Number(n) if match kind{
                    ValidationKind::Whole=>n.fract()==0.,
                    ValidationKind::Time=>(0.0..=1.0).contains(&n),
                    _=>true,
                });
                numeric && self.compares(rule, at, settings.operator, &value, Some(&value))?
            }
        };
        if !result.valid && settings.show_error {
            result.error = Some(settings.error.clone());
            result.severity = Some(settings.severity);
        }
        Ok(result)
    }
}

pub fn validate(
    snapshot: &Snapshot,
    at: CellAddress,
    candidate: &CellValue,
    context: &Context,
) -> Result<ValidationResult> {
    Evaluator::new(snapshot, context).validate(at, candidate)
}

/// Only an explicitly accepted warning or information alert may bypass a visible error prompt.
pub fn enter(
    doc: &Document,
    snapshot: &Snapshot,
    at: CellAddress,
    value: CellValue,
    context: &Context,
    confirmed: bool,
) -> Result<Snapshot> {
    let base = doc.checked_snapshot(snapshot.version())?;
    base.model()
        .check_edit_target(eoc_model::EditTarget::Cell(at))?;
    let result = validate(&base, at, &value, context)?;
    if result
        .severity
        .is_some_and(|alert| alert == ValidationSeverity::Stop || !confirmed)
    {
        return Err(RuleError::InvalidInput(Box::new(result)));
    }
    Ok(doc.edit(base.version(), |tx| edit::set_value(tx, at, value))?)
}
