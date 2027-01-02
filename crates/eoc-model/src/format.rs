//! Spreadsheet number formats. Codes are invariant, displayed separators are locale dependent.
mod calendar;
mod decimal;
mod entry;
mod fraction;
mod locale;
mod number;
mod page;
mod parse;

use crate::CalculatedValue;

pub use calendar::DateSystem;
pub use decimal::round_number;
pub use decimal::{general, number_text, parse_number, plain_text};
pub use entry::{Culture, text_number};
pub use locale::Locale;
pub use page::CodePage;
pub use parse::Token;
use parse::{Condition, Pattern, Section, SystemFormat};

type Result<T> = std::result::Result<T, FormatError>;
const MAX_BYTES: usize = 4 * 32_767;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FormatError {
    InvalidFormat,
    InvalidNumber,
    InvalidDate,
    InvalidWidth,
    UnsupportedLocale,
    UnsupportedFormat,
    NoMatchingSection,
    Overflow,
    Limit,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ValueKind {
    Blank,
    Text,
    Boolean,
    Number,
    Error,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FormatColor {
    Black,
    Blue,
    Cyan,
    Green,
    Magenta,
    Red,
    White,
    Yellow,
    Indexed(u8),
}

impl FormatColor {
    /// MS-XLS Icv default palette, numbered from 1 within a format code.
    pub fn default_rgb(self) -> Option<[u8; 3]> {
        const COLORS: [u32; 56] = [
            0x000000, 0xffffff, 0xff0000, 0x00ff00, 0x0000ff, 0xffff00, 0xff00ff, 0x00ffff,
            0x800000, 0x008000, 0x000080, 0x808000, 0x800080, 0x008080, 0xc0c0c0, 0x808080,
            0x9999ff, 0x993366, 0xffffcc, 0xccffff, 0x660066, 0xff8080, 0x0066cc, 0xccccff,
            0x000080, 0xff00ff, 0xffff00, 0x00ffff, 0x800080, 0x800000, 0x008080, 0x0000ff,
            0x00ccff, 0xccffff, 0xccffcc, 0xffff99, 0x99ccff, 0xff99cc, 0xcc99ff, 0xffcc99,
            0x3366ff, 0x33cccc, 0x99cc00, 0xffcc00, 0xff9900, 0xff6600, 0x666699, 0x969696,
            0x003366, 0x339966, 0x003300, 0x333300, 0x993300, 0x993366, 0x333399, 0x333333,
        ];
        let index = match self {
            Self::Black => 1,
            Self::White => 2,
            Self::Red => 3,
            Self::Green => 4,
            Self::Blue => 5,
            Self::Yellow => 6,
            Self::Magenta => 7,
            Self::Cyan => 8,
            Self::Indexed(index) => index,
        };
        let [_, r, g, b] = COLORS
            .get(usize::from(index.checked_sub(1)?))?
            .to_be_bytes();
        Some([r, g, b])
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Formatted {
    pub kind: ValueKind,
    pub text: String,
    pub color: Option<FormatColor>,
    /// Byte position for an unexpanded fill and the character to repeat.
    pub fill: Option<(usize, char)>,
    /// Each space reserves the advance of the indicated character, at a UTF-8 byte offset.
    pub padding: Vec<(usize, char)>,
}

impl Formatted {
    pub fn new(kind: ValueKind) -> Self {
        Self {
            kind,
            text: String::new(),
            color: None,
            fill: None,
            padding: Vec::new(),
        }
    }

    /// A number that a date format cannot show fills its cell with hash signs, as in Excel.
    pub fn hashed(error: FormatError) -> Result<Self> {
        if error != FormatError::InvalidDate {
            return Err(error);
        }
        Ok(Self {
            fill: Some((0, '#')),
            ..Self::new(ValueKind::Number)
        })
    }

    fn append(&mut self, s: &str) -> Result<()> {
        if self.text.len() > MAX_BYTES || s.len() > MAX_BYTES - self.text.len() {
            return Err(FormatError::Limit);
        }
        self.text.push_str(s);
        Ok(())
    }

    fn space(&mut self, ch: char) {
        self.padding.push((self.text.len(), ch));
        self.text.push(' ');
    }

    fn literal(&mut self, token: &Token) -> Result<()> {
        match token {
            Token::Literal(s) => self.append(s)?,
            Token::Space(ch) if self.text.len() < MAX_BYTES => self.space(*ch),
            Token::Fill(ch) => self.fill = Some((self.text.len(), *ch)),
            _ if self.text.len() == MAX_BYTES => return Err(FormatError::Limit),
            Token::Fixed(digits) => self.append(digits)?,
            Token::Percent => self.text.push('%'),
            Token::Slash => self.text.push('/'),
            Token::Point => self.text.push('.'),
            Token::Comma => self.text.push(','),
            _ => return Err(FormatError::InvalidFormat),
        }
        Ok(())
    }

    pub fn fit(&mut self, width: i64, mut measure: impl FnMut(&str) -> i64) -> Result<()> {
        if width < 0 {
            return Err(FormatError::InvalidWidth);
        }
        let Some((at, ch)) = self.fill.take() else {
            return Ok(());
        };
        let mut measured = |s: &str| {
            let w = measure(s);
            if w >= 0 {
                Ok(i128::from(w))
            } else {
                Err(FormatError::InvalidWidth)
            }
        };
        let mut available = i128::from(width);
        if !self.padding.is_empty() {
            let space = measured(" ")?;
            for &(_, exemplar) in &self.padding {
                available += space - measured(exemplar.encode_utf8(&mut [0; 4]))?;
            }
        }
        if measured(&self.text)? >= available {
            return Ok(());
        }
        let advance = measured(ch.encode_utf8(&mut [0; 4]))?;
        if advance == 0 {
            return Err(FormatError::InvalidWidth);
        }
        let capacity = (MAX_BYTES - self.text.len()) / ch.len_utf8();
        let (prefix, suffix) = self.text.split_at(at);
        let mut fits = |count: usize| -> Result<bool> {
            let mut sample = String::with_capacity(self.text.len() + count * ch.len_utf8());
            sample.push_str(prefix);
            sample.extend(std::iter::repeat_n(ch, count));
            sample.push_str(suffix);
            Ok(measured(&sample)? <= available)
        };
        let mut low = 0;
        let mut high = (available / advance + 1).min((capacity + 1) as i128) as usize;
        while fits(high)? {
            if high > capacity {
                return Err(FormatError::Limit);
            }
            low = high;
            high = (high * 2).min(capacity + 1);
        }
        while low + 1 < high {
            let mid = low.midpoint(high);
            if fits(mid)? {
                low = mid;
            } else {
                high = mid;
            }
        }
        let fill = ch.to_string().repeat(low);
        self.text.insert_str(at, &fill);
        for (byte, _) in &mut self.padding {
            if *byte >= at {
                *byte += fill.len();
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct NumberFormat {
    sections: Vec<Section>,
    numeric: usize,
}

impl NumberFormat {
    /// The date field M denotes month, m denotes minute after contextual resolution.
    pub fn tokens(&self, section: usize) -> Option<&[Token]> {
        self.sections.get(section).map(|s| s.tokens.as_slice())
    }

    pub fn color(&self, section: usize) -> Option<FormatColor> {
        self.sections.get(section)?.color
    }

    /// The displayed text depends on system settings or on ideographic digits.
    pub fn regional(&self) -> bool {
        self.sections
            .iter()
            .any(|s| s.system.is_some() || s.ideographs)
    }

    /// Only an explicit locale in the section is retained here.
    pub fn locale(&self, section: usize) -> Option<Locale> {
        self.sections.get(section)?.locale
    }

    pub fn has_conditions(&self) -> bool {
        self.sections[..self.numeric]
            .iter()
            .any(|s| s.condition.is_some())
    }

    /// Compile once per distinct format code, independently of the cell's type and locale.
    pub fn parse(code: &str) -> Result<Self> {
        let sections = parse::sections(if code.is_empty() { "General" } else { code })?;
        let numeric =
            if sections.len() == 4 || matches!(sections.last().unwrap().pattern, Pattern::Text) {
                sections.len() - 1
            } else {
                sections.len()
            };
        Ok(Self { sections, numeric })
    }

    fn select(&self, value: f64) -> Result<(&Section, bool)> {
        let sections = &self.sections[..self.numeric];
        if self.has_conditions() {
            // With a condition on the first of three sections alone, the second one takes the negative numbers.
            let implied = sections.len() == 3 && sections[0].condition.is_some();
            for (index, section) in sections.iter().enumerate() {
                let rule = section
                    .condition
                    .or((implied && index == 1).then_some(Condition::NEGATIVE));
                if let Some(rule) = rule.filter(|rule| rule.matches(value)) {
                    return Ok((section, value < 0.0 && !rule.negative_only()));
                }
            }
            let (_, section) = sections
                .iter()
                .enumerate()
                .find(|&(index, section)| section.condition.is_none() && !(implied && index == 1))
                .ok_or(FormatError::NoMatchingSection)?;
            let unsigned =
                sections.len() == 2 && sections[0].condition.is_some_and(Condition::leaves_no_sign);
            return Ok((section, value < 0.0 && !unsigned));
        }
        let negative = value < 0.0;
        let index = if value == 0.0 && sections.len() >= 3 {
            2
        } else {
            usize::from(negative && sections.len() >= 2)
        };
        Ok((&sections[index], negative && sections.len() == 1))
    }

    pub fn stored_value(&self, value: f64) -> Result<f64> {
        if !value.is_finite() {
            return Err(FormatError::Overflow);
        }
        if value == 0.0 {
            return Ok(0.0);
        }
        if self.numeric == 0 {
            return Ok(value);
        }
        let (section, _) = self.select(value)?;
        match &section.pattern {
            Pattern::Number(n) => n.stored(&section.tokens, value),
            Pattern::Fraction(f) => f.stored(&section.tokens, value),
            // Excel keeps the full time of a date, whatever unit its format shows.
            Pattern::Date(_) | Pattern::Text | Pattern::Literal | Pattern::General => Ok(value),
        }
    }

    pub fn render(
        &self,
        value: &CalculatedValue,
        locale: Locale,
        system: DateSystem,
    ) -> Result<Formatted> {
        match value {
            CalculatedValue::Blank => Ok(Formatted::new(ValueKind::Blank)),
            CalculatedValue::Boolean(b) => {
                let mut output = Formatted::new(ValueKind::Boolean);
                output.append(if *b { "TRUE" } else { "FALSE" })?;
                Ok(output)
            }
            CalculatedValue::Error(e) => {
                let mut output = Formatted::new(ValueKind::Error);
                output.append(e)?;
                Ok(output)
            }
            CalculatedValue::Text(text) => {
                let mut output = Formatted::new(ValueKind::Text);
                if let Some(section) = self.sections.get(self.numeric) {
                    output.color = section.color;
                    for token in &section.tokens {
                        match token {
                            Token::Text | Token::General => output.append(text)?,
                            _ => output.literal(token)?,
                        }
                    }
                } else {
                    output.append(text)?;
                }
                Ok(output)
            }
            CalculatedValue::Number(n) => self.number(*n, locale, system),
        }
    }

    fn number(&self, value: f64, locale: Locale, system: DateSystem) -> Result<Formatted> {
        if !value.is_finite() {
            return Err(FormatError::Overflow);
        }
        let mut output = Formatted::new(ValueKind::Number);
        if self.numeric == 0 {
            output.text = general(value, locale)?;
            return Ok(output);
        }
        let (section, sign) = self.select(value)?;
        if let Some(kind) = section.system {
            let code = match kind {
                SystemFormat::LongDate => locale.long_date(),
                SystemFormat::Time => locale.time(),
            };
            return Self::parse(code)?.number(value, locale, system);
        }
        // In Excel an identifier in the code selects names. Separators stay those of the workbook.
        let named = section.locale.unwrap_or(locale);
        // In OpenDocument the language of a number style sets its separators as well.
        let locale = match system {
            DateSystem::Odf { .. } => named,
            _ => locale,
        };
        if section.ideographs && named.ideographic() {
            return Err(FormatError::UnsupportedFormat);
        }
        output.color = section.color;
        let mut signed = sign && !matches!(section.pattern, Pattern::Date(_));
        let tokens = &section.tokens;
        match &section.pattern {
            Pattern::Literal | Pattern::General => {
                // A code of plain digits shows no sign for a value that rounds to zero.
                if tokens.iter().any(|token| matches!(token, Token::Fixed(_))) {
                    signed &= value.abs() >= 0.5;
                }
                for token in tokens {
                    if *token == Token::General {
                        output.append(&general(value.abs(), locale)?)?;
                    } else {
                        output.literal(token)?;
                    }
                }
            }
            Pattern::Number(number) => {
                signed &= number.write(tokens, value.abs(), locale, &mut output)?;
            }
            Pattern::Fraction(fraction) => {
                signed &= fraction.write(tokens, value.abs(), locale, &mut output)?;
            }
            Pattern::Date(date) => {
                let serial = if sign { value } else { value.abs() };
                date.write(tokens, serial, (locale, named), system, &mut output)?;
            }
            Pattern::Text => return Err(FormatError::InvalidFormat),
        }
        if signed {
            output.text.insert(0, '-');
            if let Some((at, _)) = &mut output.fill {
                *at += 1;
            }
            for (at, _) in &mut output.padding {
                *at += 1;
            }
        }
        Ok(output)
    }

    /// Resolve a fill by measuring whole shaped strings, in the same units as width.
    pub fn render_with_width(
        &self,
        value: &CalculatedValue,
        locale: Locale,
        system: DateSystem,
        width: i64,
        measure: impl FnMut(&str) -> i64,
    ) -> Result<Formatted> {
        let mut output = self.render(value, locale, system)?;
        output.fit(width, measure)?;
        Ok(output)
    }
}

/// Render a single value. Use NumberFormat::render to preserve type, spacing and color metadata.
pub fn display(
    value: &CalculatedValue,
    code: &str,
    locale: Locale,
    system: DateSystem,
) -> Result<String> {
    NumberFormat::parse(code)?
        .render(value, locale, system)
        .map(|formatted| formatted.text)
}
