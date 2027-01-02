//! Tests values against the condition of one column. Excel lists the texts that the cells show, so a
//! number counts by its displayed text.
use std::collections::{HashMap, HashSet};

use eoc_model::format::{DateSystem, Locale, NumberFormat, Token};
use eoc_model::{CalculatedValue, CellValue, FilterCondition, FilterCriterion, FilterOperator};

use super::{accepts, matches_number};

/// Whole numbers below this show all their digits in the General format.
const PLAIN: f64 = 1e11;

type Bound = (FilterOperator, Option<f64>);

enum Numbers {
    Listed(Vec<f64>),
    Bounds(Bound, Option<Bound>, bool),
}

struct Shown {
    format: Option<NumberFormat>,
    dated: bool,
    /// Results by the bits of a number.
    known: HashMap<u64, bool>,
}

pub(crate) struct Matcher<'a> {
    condition: &'a FilterCondition,
    system: DateSystem,
    numbers: Numbers,
    texts: HashSet<String>,
    formats: HashMap<String, Shown>,
}

fn dated(format: &NumberFormat) -> bool {
    let day = |token: &Token| matches!(token, Token::Date('y' | 'e' | 'b' | 'M' | 'd', _));
    format
        .tokens(0)
        .is_some_and(|tokens| tokens.iter().any(day))
}

/// Year, month, day, hour, minute and second, rounded to whole seconds.
fn fields(value: f64, system: DateSystem) -> Option<[u16; 6]> {
    let mut day = value.floor();
    let mut second = ((value - day) * 86_400.).round() as u32;
    if second == 86_400 {
        (day, second) = (day + 1., 0);
    }
    let (year, month, day) = system.date(day as i64).ok()?;
    Some([
        u16::try_from(year).ok()?,
        month.into(),
        day.into(),
        (second / 3_600) as u16,
        (second / 60 % 60) as u16,
        (second % 60) as u16,
    ])
}

/// The moment that a number shows in a date format.
pub(crate) fn moment(value: f64, code: Option<&str>, system: DateSystem) -> Option<[u16; 6]> {
    let format = NumberFormat::parse(code?).ok()?;
    dated(&format).then(|| fields(value, system)).flatten()
}

impl<'a> Matcher<'a> {
    pub(crate) fn new(condition: &'a FilterCondition, system: DateSystem) -> Self {
        let bound = |c: &FilterCriterion| (c.operator, c.value.parse().ok());
        let (numbers, texts) = match condition {
            FilterCondition::Preserved => (Numbers::Listed(Vec::new()), HashSet::new()),
            FilterCondition::Values { items, .. } | FilterCondition::Dates { items, .. } => (
                Numbers::Listed(items.iter().filter_map(|s| s.parse().ok()).collect()),
                items.iter().map(|item| item.to_uppercase()).collect(),
            ),
            FilterCondition::Custom { first, second, and } => (
                Numbers::Bounds(bound(first), second.as_ref().map(bound), *and),
                HashSet::new(),
            ),
        };
        Self {
            condition,
            system,
            numbers,
            texts,
            formats: HashMap::new(),
        }
    }

    pub(super) fn blank(&self) -> bool {
        accepts(&CellValue::Blank, self.condition)
    }

    fn shown(&mut self, value: f64, code: &str) -> bool {
        if !self.formats.contains_key(code) {
            let format = NumberFormat::parse(code).ok();
            let shown = Shown {
                dated: format.as_ref().is_some_and(dated),
                format,
                known: HashMap::new(),
            };
            self.formats.insert(code.to_owned(), shown);
        }
        let Some(shown) = self.formats.get_mut(code) else {
            return false;
        };
        if let Some(&known) = shown.known.get(&value.to_bits()) {
            return known;
        }
        let inside = match self.condition {
            FilterCondition::Dates { spans, .. } if shown.dated => fields(value, self.system)
                .is_some_and(|moment| spans.iter().any(|span| span.contains(moment))),
            _ => false,
        };
        let accepted = inside
            || shown.format.as_ref().is_some_and(|format| {
                let value = CalculatedValue::Number(value);
                format
                    .render(&value, Locale::default(), self.system)
                    .is_ok_and(|shown| self.texts.contains(&shown.text.to_uppercase()))
            });
        shown.known.insert(value.to_bits(), accepted);
        accepted
    }

    /// `code` looks up the number format of the cell, which only some numbers need.
    pub(super) fn number<'c>(
        &mut self,
        value: f64,
        code: impl FnOnce() -> Option<&'c str>,
    ) -> bool {
        let listed = match &self.numbers {
            Numbers::Bounds(first, second, and) => {
                let holds =
                    |&(operator, expected): &Bound| matches_number(value, operator, expected);
                return match second {
                    None => holds(first),
                    Some(next) if *and => holds(first) && holds(next),
                    Some(next) => holds(first) || holds(next),
                };
            }
            Numbers::Listed(listed) => listed,
        };
        // With another format only the displayed text counts: 2 shown as 2.00 is not the item 2.
        let code = code().unwrap_or("General");
        if code.eq_ignore_ascii_case("General") {
            if listed.contains(&value) {
                return true;
            }
            // The format rounds to eleven digits, so only a close number can show the same text.
            let close = |other: &f64| (other - value).abs() <= value.abs() * 1e-4;
            if value.fract() == 0. && value.abs() < PLAIN || !listed.iter().any(close) {
                return false;
            }
        }
        self.shown(value, code)
    }

    pub(super) fn other(&self, value: &CellValue) -> bool {
        accepts(value, self.condition)
    }

    pub(crate) fn accepts(&mut self, value: &CalculatedValue, code: Option<&str>) -> bool {
        match value {
            CalculatedValue::Blank => self.blank(),
            CalculatedValue::Number(number) => self.number(*number, || code),
            CalculatedValue::Text(text) => self.other(&CellValue::Text(text.clone())),
            CalculatedValue::Boolean(value) => self.other(&CellValue::Boolean(*value)),
            CalculatedValue::Error(code) => self.other(&CellValue::Error(code.clone())),
        }
    }
}
