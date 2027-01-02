//! Which cells repeat each other. Excel 16.0.20625 counts them as COUNTIF does with "=" before a text.
use std::collections::BTreeMap;

use eoc_model::collation;

use super::{Value, scalar};
use crate::format::{Culture, Locale, number_text};
use crate::organize::wildcard;

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Key {
    Blank,
    /// The shown 15 digits.
    Number(String),
    Boolean(bool),
    Error(String),
    Text(String),
    /// Characters with a meaning of their own stand for other texts.
    Pattern(String),
}

fn number(value: f64) -> Key {
    Key::Number(number_text(value, Locale::EnUs).unwrap_or_else(|_| value.to_string()))
}

/// Counts the values of a range by what an equal value is.
pub(crate) struct Repeats {
    culture: Culture,
    counts: BTreeMap<Key, u64>,
    texts: Vec<String>,
}

impl Repeats {
    /// `empty` is the number of cells in the range without any value.
    pub fn new(culture: Culture, empty: u64) -> Self {
        Self {
            culture,
            counts: BTreeMap::from([(Key::Blank, empty)]),
            texts: Vec::new(),
        }
    }

    pub fn add(&mut self, value: &Value) {
        let key = match value {
            Value::Blank => Key::Blank,
            Value::Number(n) => number(*n),
            Value::Boolean(b) => Key::Boolean(*b),
            Value::Error(code) => Key::Error(code.to_uppercase()),
            Value::Text(text) => {
                self.texts.push(text.to_uppercase());
                match scalar::parse_in(text, self.culture) {
                    Ok(n) => number(n),
                    Err(_) => Key::Text(collation::key(text)),
                }
            }
        };
        *self.counts.entry(key).or_default() += 1;
    }

    fn sought(&self, value: &Value) -> Key {
        match value {
            Value::Blank => Key::Blank,
            Value::Number(n) => number(*n),
            Value::Boolean(b) => Key::Boolean(*b),
            Value::Error(code) => Key::Error(code.to_uppercase()),
            Value::Text(text) if text.is_empty() => Key::Blank,
            Value::Text(text) if scalar::error_rank(text).is_some() => {
                Key::Error(text.to_uppercase())
            }
            Value::Text(text) => match text.to_uppercase().as_str() {
                "TRUE" => Key::Boolean(true),
                "FALSE" => Key::Boolean(false),
                upper => match scalar::parse_in(text, self.culture) {
                    Ok(n) => number(n),
                    Err(_) if text.contains(['*', '?', '~']) => Key::Pattern(upper.to_owned()),
                    Err(_) => Key::Text(collation::key(text)),
                },
            },
        }
    }

    /// How many cells of the range equal the value of one of them.
    pub fn count(&mut self, value: &Value) -> u64 {
        let key = self.sought(value);
        if let Some(&count) = self.counts.get(&key) {
            return count;
        }
        let Key::Pattern(mask) = &key else {
            return 0;
        };
        let equal = self.texts.iter().filter(|text| wildcard(text, mask));
        let count = equal.count() as u64;
        self.counts.insert(key, count);
        count
    }
}
