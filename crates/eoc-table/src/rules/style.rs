use std::collections::BTreeSet;

use super::*;
use eoc_model::{
    ConditionalRule, RuleDrawing, RuleFill, RuleLook, RulePattern, ScaleStop, ScaleValue,
};

pub(super) struct Scale(Vec<(f64, [u8; 3])>);

fn interpolate(lo: f64, hi: f64, proportion: f64) -> f64 {
    if lo == hi || proportion <= 0. {
        lo
    } else if proportion >= 1. {
        hi
    } else {
        lo * (1. - proportion) + hi * proportion
    }
}

fn percentile(values: &[f64], p: u8) -> f64 {
    let position = (values.len() - 1) as f64 * f64::from(p) / 100.;
    interpolate(
        values[position.floor() as usize],
        values[position.ceil() as usize],
        position.fract(),
    )
}

impl Scale {
    fn color(&self, number: f64) -> [u8; 3] {
        if number <= self.0[0].0 {
            return self.0[0].1;
        }
        for pair in self.0.windows(2) {
            let (a, from) = pair[0];
            let (b, to) = pair[1];
            if number <= b && a < b {
                let t = if (b - a).is_finite() {
                    (number - a) / (b - a)
                } else {
                    (number * 0.5 - a * 0.5) / (b * 0.5 - a * 0.5)
                };
                // Excel cuts the change off. See bench/office/excel_color_scale.ps1.
                return std::array::from_fn(|i| {
                    let change = (f64::from(to[i]) - f64::from(from[i])) * t;
                    (f64::from(from[i]) + change.trunc()) as u8
                });
            }
        }
        self.0[self.0.len() - 1].1
    }
}

impl Evaluator<'_> {
    /// The occupied cells of every area that the rule covers.
    pub(super) fn points(&self, rule: &SheetRule) -> Result<BTreeSet<CellAddress>> {
        let sheet = table(self.snapshot.model(), rule.range.table)?;
        let regions = sheet
            .annotations()
            .rules
            .iter()
            .filter(|other| rule.shares_condition(other));
        let mut points = BTreeSet::new();
        for region in regions {
            points.extend(expression::occupied(
                self.snapshot,
                region.range,
                self.context.cell_limit,
                self.last_values,
            )?);
            if points.len() > self.context.cell_limit {
                return Err(RuleError::Limit);
            }
        }
        Ok(points)
    }

    fn scale(&self, rule: &SheetRule, stops: &[ScaleStop]) -> Result<Scale> {
        let sheet = table(self.snapshot.model(), rule.range.table)?;
        // Formulas refer to the first of the areas.
        let rules = &sheet.annotations().rules;
        let first = rules.iter().find(|other| rule.shares_condition(other));
        let rule = first.ok_or(RuleError::InvalidRule)?;
        let mut data = Vec::new();
        for at in self.points(rule)? {
            if let Value::Number(v) = self.value(at)? {
                data.push(v);
            }
        }
        if data.is_empty() {
            return Err(RuleError::InvalidRule);
        }
        data.sort_unstable_by(f64::total_cmp);
        let mut result = Vec::new();
        let mut index = 0;
        for stop in stops {
            let threshold = self.limit(rule, &data, &stop.value, &mut index)?;
            if !threshold.is_finite() || result.last().is_some_and(|&(last, _)| last > threshold) {
                return Err(RuleError::InvalidRule);
            }
            result.push((threshold, stop.color.rgb(self.snapshot.model())));
        }
        Ok(Scale(result))
    }

    /// The number that a limit of the rule stands for. `data` holds the sorted numbers of the range and
    /// `index` counts the formulas used so far.
    pub(super) fn limit(
        &self,
        rule: &SheetRule,
        data: &[f64],
        value: &ScaleValue,
        index: &mut usize,
    ) -> Result<f64> {
        let [min, max] = [data.first(), data.last()].map(|n| n.copied().unwrap_or_default());
        let at = CellAddress {
            table: rule.range.table,
            row: rule.range.first_row,
            column: rule.range.first_column,
        };
        Ok(match value {
            ScaleValue::Minimum => min,
            ScaleValue::Maximum => max,
            ScaleValue::Number(s) => s.parse::<f64>().map_err(|_| RuleError::InvalidRule)?,
            ScaleValue::Percent(p) => interpolate(min, max, f64::from(*p) / 100.),
            ScaleValue::Percentile(p) => percentile(data, *p),
            ScaleValue::Formula => {
                let Value::Number(n) = self.eval_rule(rule, at, *index, None)? else {
                    return Err(RuleError::InvalidRule);
                };
                *index += 1;
                n
            }
            // Only data bars have it, which know their own end.
            ScaleValue::Automatic => return Err(RuleError::InvalidRule),
        })
    }

    /// The rule's look for this cell, or None where it does not apply.
    fn effect(
        &mut self,
        key: (ObjectId, usize),
        rule: &SheetRule,
        options: &ConditionalRule,
        at: CellAddress,
    ) -> Result<Option<RuleLook>> {
        let applies = match &options.condition {
            Condition::Expression
            | Condition::Text(..)
            | Condition::Blanks(true)
            | Condition::Errors(_)
            | Condition::TimePeriod(_) => expression::logical(self.eval_rule(rule, at, 0, None)?),
            // Excel colors errors too, although the formula gives an error for them.
            Condition::Blanks(false) => {
                matches!(self.value(at)?, Value::Error(_))
                    || expression::logical(self.eval_rule(rule, at, 0, None)?)
            }
            condition @ (Condition::Average { .. }
            | Condition::Top { .. }
            | Condition::Duplicates { .. }) => {
                let value = self.value(at)?;
                if !self.rankings.contains_key(&key) {
                    let ranked = self.ranked(rule, condition)?;
                    self.rankings.insert(key, ranked);
                }
                self.rankings
                    .get_mut(&key)
                    .and_then(|ranked| ranked.of(at))
                    .is_some_and(|ranking| ranking.applies(&value))
            }
            Condition::CellIs(op) => self.compares(rule, at, *op, &self.value(at)?, None)?,
            Condition::ColorScale(stops) => {
                let Value::Number(n) = self.value(at)? else {
                    return Ok(None);
                };
                if !self.scales.contains_key(&key) {
                    let scale = self.scale(rule, stops)?;
                    self.scales.insert(key, scale);
                }
                let color = self.scales[&key].color(n);
                return Ok(Some(RuleLook {
                    fill: Some(RuleFill::Plain {
                        pattern: Some(RulePattern::Solid),
                        ink: None,
                        paper: Some(color),
                    }),
                    ..RuleLook::default()
                }));
            }
        };
        Ok(applies.then(|| options.style.shown(self.snapshot.model())))
    }

    /// Passes on what ends the whole operation. Any other error costs the rule its look.
    fn skip(&mut self, key: (ObjectId, usize), rule: &SheetRule, error: RuleError) -> Result<()> {
        let stops = match &error {
            RuleError::Model(ModelError::Cancelled | ModelError::Memory(_)) => true,
            RuleError::Eval(eval::EvalError::Pending(_)) => !self.last_values,
            _ => false,
        };
        if stops {
            return Err(error);
        }
        self.skipped.entry(key).or_insert_with(|| {
            let kind = rule.condition_kind();
            eprintln!(
                "stage=conditional_rule range={:?} kind={kind:?} code={error:?}",
                rule.range
            );
            SkippedRule {
                range: rule.range,
                kind,
                error,
            }
        });
        Ok(())
    }

    /// The look without bars and icons.
    pub fn style(&mut self, at: CellAddress) -> Result<RuleLook> {
        Ok(self.cell(at)?.0)
    }

    /// Rules without a result are left out and listed in `skipped`.
    pub fn cell(&mut self, at: CellAddress) -> Result<(RuleLook, CellMark)> {
        let sheet = table(self.snapshot.model(), at.table)?;
        if !sheet.is_anchor(at.row, at.column) {
            return Err(ModelError::InvalidCell(at).into());
        }
        let mut choices = Vec::new();
        for (index, rule) in sheet.annotations().rules.iter().enumerate() {
            if rule.kind != RuleKind::ConditionalFormat || !includes(rule.range, at) {
                continue;
            }
            let key = (at.table, index);
            let priority = match rule.settings.shown() {
                RuleSettings::Conditional(options) => options.priority,
                RuleSettings::Drawn(options) => options.priority,
                RuleSettings::Preserved { .. } | RuleSettings::Validation(_) => {
                    self.skip(key, rule, RuleError::Unsupported)?;
                    continue;
                }
            };
            // These would fail for every cell, and only after reading a whole range again.
            if self.skipped.get(&key).is_some_and(|skipped| {
                skipped.error == RuleError::Limit
                    || matches!(
                        skipped.kind,
                        ConditionKind::ColorScale
                            | ConditionKind::Average
                            | ConditionKind::TopBottom
                            | ConditionKind::Duplicates
                            | ConditionKind::DataBar
                            | ConditionKind::IconSet
                    )
            }) {
                continue;
            }
            choices.push((priority, key, rule));
        }
        choices.sort_by_key(|entry| entry.0);
        let mut result = RuleLook::default();
        let mut mark = CellMark::default();
        for (_, key, rule) in choices {
            let options = match rule.settings.shown() {
                RuleSettings::Conditional(options) => options,
                RuleSettings::Drawn(options) => {
                    if let Err(error) = self.draw(key, rule, &options.drawing, at, &mut mark) {
                        self.skip(key, rule, error)?;
                    }
                    continue;
                }
                RuleSettings::Preserved { .. } | RuleSettings::Validation(_) => continue,
            };
            match self.effect(key, rule, options, at) {
                Ok(Some(look)) => result = result.before(look),
                Ok(None) => continue,
                Err(error) => {
                    self.skip(key, rule, error)?;
                    continue;
                }
            }
            if options.stop_if_true {
                break;
            }
        }
        Ok((result, mark))
    }

    fn draw(
        &mut self,
        key: (ObjectId, usize),
        rule: &SheetRule,
        source: &RuleDrawing,
        at: CellAddress,
        mark: &mut CellMark,
    ) -> Result<()> {
        let value = self.value(at)?;
        if !self.drawings.contains_key(&key) {
            let drawing = self.drawing(rule, source)?;
            self.drawings.insert(key, drawing);
        }
        self.drawings[&key].add(&value, mark);
        Ok(())
    }
}
