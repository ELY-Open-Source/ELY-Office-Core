use std::cmp::Ordering;
use std::collections::HashSet;
use std::sync::Arc;

use crate::{CalculatedValue, TableError};

const MAX_CELLS: usize = 16 * 1024 * 1024;
const MAX_TEXT: usize = 128 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct Number(u64);

impl Ord for Number {
    fn cmp(&self, other: &Self) -> Ordering {
        f64::from_bits(self.0).total_cmp(&f64::from_bits(other.0))
    }
}

impl PartialOrd for Number {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
enum Item {
    Number(Number),
    Text(Arc<str>),
    Boolean(bool),
    Error(Arc<str>),
    Blank,
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PivotItem(Item);

impl TryFrom<CalculatedValue> for PivotItem {
    type Error = TableError;

    fn try_from(value: CalculatedValue) -> Result<Self, TableError> {
        Ok(Self(match value {
            CalculatedValue::Number(n) => return Self::number(n),
            CalculatedValue::Text(s) if !s.contains('\0') => Item::Text(s.into()),
            CalculatedValue::Boolean(b) => Item::Boolean(b),
            CalculatedValue::Error(s) if !s.is_empty() && !s.contains('\0') => {
                Item::Error(s.into())
            }
            CalculatedValue::Blank => Item::Blank,
            _ => return Err(TableError::InvalidLayout),
        }))
    }
}

impl PivotItem {
    pub fn number(value: f64) -> Result<Self, TableError> {
        if !value.is_finite() {
            return Err(TableError::InvalidLayout);
        }
        Ok(Self(Item::Number(Number(if value == 0. {
            0
        } else {
            value.to_bits()
        }))))
    }

    pub fn as_number(&self) -> Option<f64> {
        if let Item::Number(n) = &self.0 {
            Some(f64::from_bits(n.0))
        } else {
            None
        }
    }

    pub fn is_blank(&self) -> bool {
        self.0 == Item::Blank
    }

    pub fn error(&self) -> Option<&str> {
        match &self.0 {
            Item::Error(code) => Some(code),
            _ => None,
        }
    }

    pub fn value(&self) -> CalculatedValue {
        match &self.0 {
            Item::Number(n) => CalculatedValue::Number(f64::from_bits(n.0)),
            Item::Text(s) => CalculatedValue::Text(s.to_string()),
            Item::Boolean(b) => CalculatedValue::Boolean(*b),
            Item::Error(s) => CalculatedValue::Error(s.to_string()),
            Item::Blank => CalculatedValue::Blank,
        }
    }
}

/// Row-major typed records. An absent records part differs from a present empty cache.
#[derive(Debug, Eq, PartialEq)]
pub struct PivotCache {
    fields: Vec<String>,
    records: Option<Vec<PivotItem>>,
}

fn check_fields(fields: &[String]) -> Result<(), TableError> {
    if fields.len() > 16_384 {
        return Err(TableError::ResourceLimit);
    }
    let mut names = HashSet::new();
    if fields.is_empty()
        || fields
            .iter()
            .any(|s| !super::valid_label(s) || !names.insert(s.to_lowercase()))
    {
        return Err(TableError::InvalidLayout);
    }
    Ok(())
}

struct Records {
    items: Vec<PivotItem>,
    strings: HashSet<Arc<str>>,
    remaining: usize,
}

impl Records {
    fn new(fields: &[String], rows: usize) -> Result<Self, TableError> {
        check_fields(fields)?;
        let cells = rows
            .checked_mul(fields.len())
            .filter(|&v| v <= MAX_CELLS)
            .ok_or(TableError::ResourceLimit)?;
        let mut items = Vec::new();
        items
            .try_reserve_exact(cells)
            .map_err(|_| TableError::ResourceLimit)?;
        Ok(Self {
            items,
            strings: HashSet::new(),
            remaining: MAX_TEXT,
        })
    }

    fn text(&mut self, s: String) -> Result<Arc<str>, TableError> {
        if let Some(stored) = self.strings.get(s.as_str()) {
            return Ok(Arc::clone(stored));
        }
        if s.contains('\0') {
            return Err(TableError::InvalidLayout);
        }
        self.remaining = self
            .remaining
            .checked_sub(s.len() + 64)
            .ok_or(TableError::ResourceLimit)?;
        let text: Arc<str> = s.into();
        self.strings.insert(Arc::clone(&text));
        Ok(text)
    }

    fn push(&mut self, value: CalculatedValue) -> Result<(), TableError> {
        if self.items.len() >= MAX_CELLS {
            return Err(TableError::ResourceLimit);
        }
        let value = match value {
            CalculatedValue::Text(s) => PivotItem(Item::Text(self.text(s)?)),
            CalculatedValue::Error(s) if !s.is_empty() => PivotItem(Item::Error(self.text(s)?)),
            other => PivotItem::try_from(other)?,
        };
        self.items.push(value);
        Ok(())
    }
}

impl PivotCache {
    pub fn new(
        fields: Vec<String>,
        records: impl IntoIterator<Item = Vec<CalculatedValue>>,
    ) -> Result<Self, TableError> {
        let rows = records.into_iter();
        let mut data = Records::new(&fields, rows.size_hint().0)?;
        for row in rows {
            if row.len() != fields.len() {
                return Err(TableError::InvalidLayout);
            }
            for value in row {
                data.push(value)?;
            }
        }
        Ok(Self {
            fields,
            records: Some(data.items),
        })
    }

    /// Streams a rectangular source without allocating a temporary vector per row.
    pub fn from_fn<E: From<TableError>>(
        fields: Vec<String>,
        rows: usize,
        mut read: impl FnMut(usize, u32) -> Result<CalculatedValue, E>,
    ) -> Result<Self, E> {
        let mut data = Records::new(&fields, rows)?;
        for row in 0..rows {
            for field in 0..fields.len() as u32 {
                data.push(read(row, field)?)?;
            }
        }
        Ok(Self {
            fields,
            records: Some(data.items),
        })
    }

    pub fn unavailable(fields: Vec<String>) -> Result<Self, TableError> {
        check_fields(&fields)?;
        Ok(Self {
            fields,
            records: None,
        })
    }

    pub(crate) fn bytes(&self) -> usize {
        let fields: usize = self.fields.iter().map(|s| size_of_val(s) + s.len()).sum();
        size_of::<Self>() + fields + self.records.as_deref().map_or(0, size_of_val)
    }

    pub fn available(&self) -> bool {
        self.records.is_some()
    }

    pub fn fields(&self) -> &[String] {
        &self.fields
    }

    pub fn position(&self, name: &str) -> Option<u32> {
        let name = name.to_lowercase();
        self.fields
            .iter()
            .position(|s| s.to_lowercase() == name)
            .map(|i| i as u32)
    }

    pub fn len(&self) -> usize {
        self.records
            .as_ref()
            .map_or(0, |items| items.len() / self.fields.len())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn record(&self, row: usize) -> Option<&[PivotItem]> {
        let n = self.fields.len();
        let start = row.checked_mul(n)?;
        self.records.as_ref()?.get(start..start.checked_add(n)?)
    }

    /// The values of one field, record by record.
    pub fn column(&self, field: u32) -> impl Iterator<Item = &PivotItem> + Clone {
        let items = self.records.as_deref().unwrap_or_default();
        items.iter().skip(field as usize).step_by(self.fields.len())
    }

    pub fn value(&self, row: usize, field: u32) -> Option<CalculatedValue> {
        self.record(row)?.get(field as usize).map(PivotItem::value)
    }
}
