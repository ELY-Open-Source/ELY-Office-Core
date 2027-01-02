use std::cmp::Ordering;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};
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

/// As in Excel, texts that differ only in capitals are one item. Letters that become several ones,
/// such as "ß", stay as they are.
#[derive(Clone, Debug)]
struct Text(Arc<str>);

/// A text in the form in which pivot items are compared.
pub fn folded(text: &str) -> String {
    Text(text.into()).letters().collect()
}

impl Text {
    fn letters(&self) -> impl Iterator<Item = char> {
        self.0.chars().map(|c| {
            if c.is_ascii() {
                return c.to_ascii_uppercase();
            }
            let mut upper = c.to_uppercase();
            match (upper.next(), upper.next()) {
                (Some(one), None) => one,
                _ => c,
            }
        })
    }
}

impl PartialEq for Text {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0 || self.letters().eq(other.letters())
    }
}

impl Eq for Text {}

impl Hash for Text {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.letters().for_each(|c| c.hash(state));
        state.write_u8(0xff);
    }
}

impl Ord for Text {
    fn cmp(&self, other: &Self) -> Ordering {
        if Arc::ptr_eq(&self.0, &other.0) {
            return Ordering::Equal;
        }
        self.letters().cmp(other.letters())
    }
}

impl PartialOrd for Text {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
enum Item {
    Number(Number),
    Text(Text),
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
            CalculatedValue::Text(s) if !s.contains('\0') => Item::Text(Text(s.into())),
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

    pub fn text(&self) -> Option<&str> {
        match &self.0 {
            Item::Text(text) => Some(&text.0),
            _ => None,
        }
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
            Item::Text(s) => CalculatedValue::Text(s.0.to_string()),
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
    /// The first spelling of each text in a field. All records of the field get it.
    spellings: Vec<HashSet<Text>>,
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
            spellings: vec![HashSet::new(); fields.len()],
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
            CalculatedValue::Text(s) => {
                let text = Text(self.text(s)?);
                let field = self.items.len() % self.spellings.len();
                let known = &mut self.spellings[field];
                let first = known.get(&text).cloned().unwrap_or_else(|| {
                    known.insert(text.clone());
                    text
                });
                PivotItem(Item::Text(first))
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn item(text: &str) -> PivotItem {
        PivotItem::try_from(CalculatedValue::Text(text.into())).unwrap()
    }

    /// Measured in Excel 16.0.20625, see bench/office/excel_pivot_texts.ps1.
    #[test]
    fn spellings_are_one_item_where_excel_has_one() {
        for (one, other, same) in [
            ("North", "NORTH", true),
            ("é", "É", true),
            ("σ", "ς", true),
            ("ı", "i", true),
            ("ａ", "Ａ", true),
            ("İ", "i", false),
            ("straße", "STRASSE", false),
            ("か", "カ", false),
            ("a", "Ａ", false),
            ("a", "a ", false),
            ("é", "e\u{301}", false),
            ("co-op", "coop", false),
        ] {
            let (one, other) = (item(one), item(other));
            assert_eq!(one == other, same, "{one:?} {other:?}");
            assert_eq!(one.cmp(&other).is_eq(), same, "{one:?} {other:?}");
            let both = HashSet::from([one, other]);
            assert_eq!(both.len(), if same { 1 } else { 2 });
        }
    }

    #[test]
    fn every_field_keeps_its_first_spelling() {
        let text = |s: &str| CalculatedValue::Text(s.into());
        let rows = [("North", "b"), ("NORTH", "B"), ("north", "north")];
        let rows = rows.map(|(a, b)| vec![text(a), text(b)]);
        let cache = PivotCache::new(vec!["One".into(), "Two".into()], rows).unwrap();
        let column = |field| -> Vec<_> { cache.column(field).map(PivotItem::value).collect() };
        assert_eq!(column(0), ["North"; 3].map(text));
        assert_eq!(column(1), ["b", "b", "north"].map(text));
    }
}
