//! What the filters of a report keep, for controls that show the choices of one field.
use eoc_model::{PivotCache, PivotField, PivotItem, PivotLayout};

use super::axis::{Axis, Field};
use super::{Error, Result};

/// The selections of a report without those of some fields. Ranges of dates are not part of it:
/// Excel 16 does not dim a slicer item because a timeline leaves its records out.
pub struct Keep<'a>(Vec<Axis<'a>>);

impl<'a> Keep<'a> {
    pub fn new(
        layout: &'a PivotLayout,
        cache: &'a PivotCache,
        skip: impl Fn(&PivotField) -> bool,
    ) -> Result<Self> {
        if !cache.available() {
            return Err(Error::CacheUnavailable);
        }
        layout
            .placed()
            .filter(|field| field.include.is_some() && !skip(field))
            .map(|field| Axis::new(std::slice::from_ref(field), cache, false, false))
            .collect::<Result<_>>()
            .map(Self)
    }

    pub fn passes(&self, record: &[PivotItem]) -> bool {
        self.0.iter().all(|axis| axis.includes(record))
    }
}

/// The keys a field shows for the values of a cache: labels of groups, or the values themselves.
pub struct Keys<'a>(Field<'a>);

impl<'a> Keys<'a> {
    pub fn new(field: &'a PivotField, cache: &'a PivotCache) -> Result<Self> {
        Ok(Self(Field::new(field, cache.column(field.field))?))
    }

    /// What a selection of the field names for this value of its source.
    pub fn key(&self, value: &PivotItem) -> Result<PivotItem> {
        self.0.key(value)
    }
}
