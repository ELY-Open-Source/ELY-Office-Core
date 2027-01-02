mod color;
mod drawn;
mod look;
mod settings;
mod spark;
pub use color::*;
pub use drawn::*;
pub use look::*;
pub use settings::*;
pub use spark::*;

use std::collections::BTreeSet;
use std::sync::Arc;

use super::{Table, TableError};
use crate::{CellAddress, CellRange, Model, ModelError, Object, ObjectId};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuleKind {
    Validation,
    ConditionalFormat,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct AnnotationOrigin {
    pub sheet: ObjectId,
    pub index: u32,
}

/// References in a rule are relative to the top-left cell of its application range.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SheetRule {
    pub origin: Option<AnnotationOrigin>,
    pub kind: RuleKind,
    pub range: CellRange,
    pub formulas: Vec<String>,
    pub settings: RuleSettings,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Sparkline {
    pub origin: Option<AnnotationOrigin>,
    pub anchor: CellAddress,
    pub source: CellRange,
    /// Absolute row and column flags of the first and last source cells, in that order.
    pub absolute: [bool; 4],
    /// Shared by the sparklines of one group. None is the look of a new one.
    pub look: Option<Arc<SparkLook>>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SheetAnnotations {
    pub rules: Vec<SheetRule>,
    pub sparklines: Vec<Sparkline>,
}

impl SheetAnnotations {
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty() && self.sparklines.is_empty()
    }
}

impl Table {
    pub fn annotations(&self) -> &SheetAnnotations {
        static EMPTY: SheetAnnotations = SheetAnnotations {
            rules: Vec::new(),
            sparklines: Vec::new(),
        };
        self.annotations.as_deref().unwrap_or(&EMPTY)
    }

    pub fn set_annotations(&mut self, value: SheetAnnotations) -> Result<(), TableError> {
        for rule in &value.rules {
            if !rule.range.fits(self)
                || !rule.valid_settings()
                || rule.formulas.iter().any(|formula| {
                    formula
                        .strip_prefix('=')
                        .is_none_or(|body| body.trim().is_empty())
                })
            {
                return Err(TableError::InvalidLayout);
            }
        }
        let mut seen = BTreeSet::new();
        for spark in &value.sparklines {
            let CellAddress { row, column, table } = spark.anchor;
            if !self.is_anchor(row, column)
                || !seen.insert((row, column))
                || spark.source.row_count == 0
                || spark.source.column_count == 0
                || (spark.source.row_count != 1 && spark.source.column_count != 1)
                || (spark.source.table == table && !spark.source.fits(self))
            {
                return Err(TableError::InvalidCell { row, column });
            }
        }
        self.annotations = (!value.is_empty()).then(|| Arc::new(value));
        Ok(())
    }

    pub(crate) fn check_annotations(
        &self,
        model: &Model,
        owner: Option<ObjectId>,
    ) -> Result<(), ModelError> {
        for rule in &self.annotations().rules {
            if Some(rule.range.table) != owner || !rule.range.fits(self) {
                return Err(ModelError::InvalidRange(rule.range));
            }
        }
        for spark in &self.annotations().sparklines {
            if Some(spark.anchor.table) != owner
                || !self.is_anchor(spark.anchor.row, spark.anchor.column)
            {
                return Err(ModelError::InvalidCell(spark.anchor));
            }
            let source = if Some(spark.source.table) == owner {
                self
            } else if let Object::Table(source) = model.object(spark.source.table)? {
                source
            } else {
                return Err(ModelError::InvalidRange(spark.source));
            };
            if !spark.source.fits(source) {
                return Err(ModelError::InvalidRange(spark.source));
            }
        }
        Ok(())
    }

    pub(crate) fn rebind_annotations(&mut self, old: ObjectId, copy: ObjectId) {
        if let Some(value) = &mut self.annotations {
            let value = Arc::make_mut(value);
            for rule in &mut value.rules {
                rule.range.table = copy;
            }
            for spark in &mut value.sparklines {
                spark.anchor.table = copy;
                if spark.source.table == old {
                    spark.source.table = copy;
                }
            }
        }
    }
}

impl Model {
    pub(crate) fn check_sheet_sources(
        &self,
        target: ObjectId,
        replacement: Option<&Object>,
    ) -> Result<(), ModelError> {
        for &source in self.order() {
            if source == target {
                continue;
            }
            if let Object::Table(table) = self.object(source)? {
                for pivot in table.pivots() {
                    let range = pivot.layout.source;
                    if range.table == target
                        && !matches!(replacement, Some(Object::Table(next)) if range.fits(next))
                    {
                        return Err(ModelError::ObjectInUse { target, source });
                    }
                }
                for spark in &table.annotations().sparklines {
                    if spark.source.table == target
                        && !matches!(replacement, Some(Object::Table(next)) if spark.source.fits(next))
                    {
                        return Err(ModelError::ObjectInUse { target, source });
                    }
                }
                for range in table.plotted_ranges() {
                    if range.table == target
                        && !matches!(replacement, Some(Object::Table(next)) if range.fits(next))
                    {
                        return Err(ModelError::ObjectInUse { target, source });
                    }
                }
            }
        }
        Ok(())
    }
}
