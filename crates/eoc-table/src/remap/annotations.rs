use std::collections::BTreeMap;

use eoc_model::{CellAddress, CellRange, Model, ModelError, ObjectId, SheetRule, Sparkline};

use super::{
    Axis, Change, Resize, Result, SheetAnnotations, Tables, error, first, intersection, pending,
    references::shifted, single, table,
};

type Output = BTreeMap<ObjectId, SheetAnnotations>;

fn outside(area: CellRange, cut: CellRange, out: &mut Vec<CellRange>) {
    let Some(overlap) = intersection(area, cut) else {
        out.push(area);
        return;
    };
    let bottom = overlap.first_row + overlap.row_count;
    let end = overlap.first_column + overlap.column_count;
    for part in [
        CellRange {
            row_count: overlap.first_row - area.first_row,
            ..area
        },
        CellRange {
            first_row: bottom,
            row_count: area.first_row + area.row_count - bottom,
            ..area
        },
        CellRange {
            first_column: area.first_column,
            column_count: overlap.first_column - area.first_column,
            ..overlap
        },
        CellRange {
            first_column: end,
            column_count: area.first_column + area.column_count - end,
            ..overlap
        },
    ] {
        if part.row_count > 0 && part.column_count > 0 {
            out.push(part);
        }
    }
}

fn follow(spark: Sparkline, after: CellAddress) -> Result<CellRange> {
    let Sparkline {
        source,
        anchor: before,
        absolute: [r0, c0, r1, c1],
        ..
    } = spark;
    let shift = |value: u32, old: u32, new: u32, absolute: bool| {
        if absolute {
            return Ok(value);
        }
        u32::try_from(i64::from(value) + i64::from(new) - i64::from(old))
            .map_err(|_| ModelError::InvalidRange(source))
    };
    let first_row = shift(source.first_row, before.row, after.row, r0)?;
    let first_column = shift(source.first_column, before.column, after.column, c0)?;
    let last_row = shift(
        source.first_row + source.row_count - 1,
        before.row,
        after.row,
        r1,
    )?;
    let last_column = shift(
        source.first_column + source.column_count - 1,
        before.column,
        after.column,
        c1,
    )?;
    if last_row < first_row || last_column < first_column {
        return Err(ModelError::InvalidRange(source));
    }
    Ok(CellRange {
        table: if source.table == before.table {
            after.table
        } else {
            source.table
        },
        first_row,
        first_column,
        row_count: last_row - first_row + 1,
        column_count: last_column - first_column + 1,
    })
}

impl Change<'_> {
    fn rule_part(
        self,
        model: &Model,
        output: &mut Output,
        rule: &SheetRule,
        before: CellAddress,
        range: CellRange,
    ) -> Result<()> {
        let mut formulas = Vec::new();
        for source in &rule.formulas {
            let mut text = if before == first(rule.range) {
                source.clone()
            } else {
                shifted(source, first(rule.range), before)?
            };
            if self.changes_targets() || before != first(range) {
                text = self.placed_formula(model, &text, before, first(range))?;
            }
            formulas.push(text);
        }
        output
            .entry(range.table)
            .or_default()
            .rules
            .push(SheetRule {
                origin: rule.origin,
                kind: rule.kind,
                settings: rule.settings.clone(),
                range,
                formulas,
            });
        Ok(())
    }

    fn rule(self, model: &Model, output: &mut Output, rule: &SheetRule) -> Result<()> {
        if let Self::Structure {
            sheet,
            axis,
            at,
            count,
            op,
            ..
        } = self
        {
            let Some(range) = self.reference(rule.range)? else {
                return Ok(());
            };
            let mut before = first(rule.range);
            if sheet == rule.range.table && op == Resize::Delete {
                let (start, size) = match axis {
                    Axis::Rows => (&mut before.row, rule.range.row_count),
                    Axis::Columns => (&mut before.column, rule.range.column_count),
                };
                if (at..at + count).contains(start) && *start + size > at + count {
                    *start = at + count;
                }
            }
            return self.rule_part(model, output, rule, before, range);
        }
        let (from, to, copy) = self.areas()?;
        if let Self::Rows { .. } = self
            && rule.range.first_row <= from.first_row
            && rule.range.first_row + rule.range.row_count >= from.first_row + from.row_count
        {
            output
                .entry(rule.range.table)
                .or_default()
                .rules
                .push(rule.clone());
            return Ok(());
        }
        let mut keep = Vec::new();
        outside(rule.range, to, &mut keep);
        if !copy && from != to {
            for part in std::mem::take(&mut keep) {
                outside(part, from, &mut keep);
            }
        }
        for part in keep {
            self.rule_part(model, output, rule, first(part), part)?;
        }
        self.pieces(rule.range, |old, new| {
            self.rule_part(model, output, rule, first(old), new)
        })
    }

    fn spark(self, output: &mut Output, spark: Sparkline) -> Result<()> {
        let at = single(spark.anchor);
        let mut add = |anchor: CellAddress, source: CellRange| {
            output
                .entry(anchor.table)
                .or_default()
                .sparklines
                .push(Sparkline {
                    anchor,
                    source,
                    ..spark
                });
        };
        if let Self::Structure { .. } = self {
            if let Some(new) = self.reference(at)? {
                add(first(new), self.require(spark.source)?);
            }
            return Ok(());
        }
        let (from, to, copy) = self.areas()?;
        if (copy || intersection(at, from).is_none()) && intersection(at, to).is_none() {
            add(spark.anchor, self.require(spark.source)?);
        }
        self.pieces(at, |_, new| {
            let anchor = first(new);
            let source = match self {
                Self::Transfer { copy: false, .. } => self.require(spark.source)?,
                Self::Rows { .. }
                    if spark.source.table == from.table
                        && spark.source.first_row <= from.first_row
                        && spark.source.first_row + spark.source.row_count
                            >= from.first_row + from.row_count =>
                {
                    spark.source
                }
                _ => follow(spark, anchor)?,
            };
            add(anchor, source);
            Ok(())
        })
    }

    pub(super) fn annotations(self, model: &Model, plans: &mut Tables) -> Result<()> {
        let mut output = Output::new();
        for &id in model.order() {
            if model.sheet(id).is_none() {
                continue;
            }
            let input = table(model, id)?.annotations();
            if input.is_empty() {
                continue;
            }
            output.entry(id).or_default();
            for rule in &input.rules {
                self.rule(model, &mut output, rule)?;
            }
            for &spark in &input.sparklines {
                self.spark(&mut output, spark)?;
            }
        }
        for (id, annotations) in output {
            let current = plans.get(&id).unwrap_or(table(model, id)?);
            if current.annotations() != &annotations {
                pending(model, plans, id)?
                    .set_annotations(annotations)
                    .map_err(error)?;
            }
        }
        Ok(())
    }
}
