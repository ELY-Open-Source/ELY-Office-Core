use super::*;
use eoc_model::{ConditionalRule, ScaleStop, ScaleValue};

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
                return std::array::from_fn(|i| {
                    interpolate(f64::from(from[i]), f64::from(to[i]), t).round() as u8
                });
            }
        }
        self.0[self.0.len() - 1].1
    }
}

impl Evaluator<'_> {
    fn scale(&self, rule: &SheetRule, stops: &[ScaleStop]) -> Result<Scale> {
        let mut data = Vec::new();
        let sheet = table(self.snapshot.model(), rule.range.table)?;
        let mut regions = sheet
            .annotations()
            .rules
            .iter()
            .filter(|other| rule.shares_condition(other))
            .peekable();
        let rule = *regions.peek().ok_or(RuleError::InvalidRule)?;
        let mut points = std::collections::BTreeSet::new();
        for region in regions {
            points.extend(expression::occupied(
                self.snapshot,
                region.range,
                self.context.cell_limit,
            )?);
            if points.len() > self.context.cell_limit {
                return Err(RuleError::Limit);
            }
        }
        for at in points {
            if let Value::Number(v) = expression::value(self.snapshot, at)? {
                data.push(v);
            }
        }
        if data.is_empty() {
            return Err(RuleError::InvalidRule);
        }
        data.sort_unstable_by(f64::total_cmp);
        let min = data[0];
        let max = data[data.len() - 1];
        let at = CellAddress {
            table: rule.range.table,
            row: rule.range.first_row,
            column: rule.range.first_column,
        };
        let mut result = Vec::new();
        let mut index = 0;
        for stop in stops {
            let threshold = match &stop.value {
                ScaleValue::Minimum => min,
                ScaleValue::Maximum => max,
                ScaleValue::Number(s) => s.parse::<f64>().map_err(|_| RuleError::InvalidRule)?,
                ScaleValue::Percent(p) => interpolate(min, max, f64::from(*p) / 100.),
                ScaleValue::Percentile(p) => percentile(&data, *p),
                ScaleValue::Formula => {
                    let Value::Number(n) = self.eval_rule(rule, at, index, None)? else {
                        return Err(RuleError::InvalidRule);
                    };
                    index += 1;
                    n
                }
            };
            if !threshold.is_finite() || result.last().is_some_and(|&(last, _)| last > threshold) {
                return Err(RuleError::InvalidRule);
            }
            result.push((threshold, stop.rgb));
        }
        Ok(Scale(result))
    }

    /// The rule's look for this cell, or None where it does not apply.
    fn effect(
        &mut self,
        key: (ObjectId, usize),
        rule: &SheetRule,
        options: &ConditionalRule,
        at: CellAddress,
    ) -> Result<Option<ConditionalStyle>> {
        let snapshot = self.snapshot;
        let applies = match &options.condition {
            Condition::Expression => expression::logical(self.eval_rule(rule, at, 0, None)?),
            Condition::CellIs(op) => {
                self.compares(rule, at, *op, &expression::value(snapshot, at)?, None)?
            }
            Condition::ColorScale(stops) => {
                let Value::Number(n) = expression::value(snapshot, at)? else {
                    return Ok(None);
                };
                if !self.scales.contains_key(&key) {
                    let scale = self.scale(rule, stops)?;
                    self.scales.insert(key, scale);
                }
                return Ok(Some(ConditionalStyle {
                    fill_rgb: Some(self.scales[&key].color(n)),
                    ..options.style.clone()
                }));
            }
        };
        Ok(applies.then(|| options.style.clone()))
    }

    /// Passes on what ends the whole operation. Any other error costs the rule its look.
    fn skip(&mut self, key: (ObjectId, usize), rule: &SheetRule, error: RuleError) -> Result<()> {
        let stops = match &error {
            RuleError::Model(ModelError::Cancelled | ModelError::Memory(_)) => true,
            RuleError::Eval(eval::EvalError::Pending(_)) => !self.pending,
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

    /// Rules without a result are left out and listed in `skipped`.
    pub fn style(&mut self, at: CellAddress) -> Result<ConditionalStyle> {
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
            let RuleSettings::Conditional(options) = &rule.settings else {
                self.skip(key, rule, RuleError::Unsupported)?;
                continue;
            };
            // These would fail for every cell, and only after reading a whole range again.
            if self.skipped.get(&key).is_some_and(|skipped| {
                skipped.error == RuleError::Limit || skipped.kind == ConditionKind::ColorScale
            }) {
                continue;
            }
            choices.push((options.priority, key, rule, options));
        }
        choices.sort_by_key(|entry| entry.0);
        let mut result = ConditionalStyle::default();
        for (_, key, rule, options) in choices {
            let mut current = match self.effect(key, rule, options, at) {
                Ok(Some(style)) => style,
                Ok(None) => continue,
                Err(error) => {
                    self.skip(key, rule, error)?;
                    continue;
                }
            };
            current.font.overlay(&result.font);
            current.fill_rgb = result.fill_rgb.or(current.fill_rgb);
            result = current;
            if options.stop_if_true {
                break;
            }
        }
        Ok(result)
    }
}
