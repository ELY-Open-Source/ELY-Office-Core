//! MS-OI29500 §2.1.712, invariant numFmt grammar.
use std::str::Chars;

use super::calendar::Calendar;
use super::fraction::Fraction;
use super::number::Number;
use super::{FormatColor, FormatError, Locale, Result};
use FormatError::InvalidFormat;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Token {
    Literal(String),
    Fill(char),
    Space(char),
    Text,
    General,
    Digit(char),
    Point,
    Comma,
    Percent,
    Exponent(bool),
    Slash,
    Fixed(String),
    Date(char, u8),
    Elapsed(char, u8),
    Period { short: bool, lower: bool },
}

impl Token {
    pub fn digit(&self) -> bool {
        matches!(self, Self::Digit(_))
    }
}

#[derive(Clone, Debug)]
pub(super) enum Pattern {
    Literal,
    General,
    Text,
    Number(Number),
    Fraction(Fraction),
    Date(Calendar),
}

#[derive(Clone, Copy, Debug)]
enum Comparison {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Condition(Comparison, f64);

impl Condition {
    fn parse(s: &str) -> Result<Self> {
        let (op, rest) = [
            ("<>", Comparison::Ne),
            ("<=", Comparison::Le),
            (">=", Comparison::Ge),
            ("=", Comparison::Eq),
            ("<", Comparison::Lt),
            (">", Comparison::Gt),
        ]
        .into_iter()
        .find_map(|(prefix, op)| s.strip_prefix(prefix).map(|rest| (op, rest)))
        .ok_or(InvalidFormat)?;
        // A missing limit is zero.
        let value = match rest {
            "" => 0.0,
            rest => rest.parse::<f64>().map_err(|_| InvalidFormat)?,
        };
        if !value.is_finite() {
            return Err(InvalidFormat);
        }
        Ok(Self(op, value))
    }

    pub const NEGATIVE: Self = Self(Comparison::Lt, 0.0);

    /// Excel shows a number without its sign where only negative ones come.
    pub fn negative_only(self) -> bool {
        match self.0 {
            Comparison::Lt => self.1 <= 0.0,
            Comparison::Le | Comparison::Eq => self.1 < 0.0,
            _ => false,
        }
    }

    /// Whether the section for all other numbers shows no sign, as measured in Excel.
    pub fn leaves_no_sign(self) -> bool {
        !matches!(self.0, Comparison::Eq) && self.1 <= 0.0
    }

    pub fn matches(self, value: f64) -> bool {
        match self.0 {
            Comparison::Eq => value == self.1,
            Comparison::Ne => value != self.1,
            Comparison::Lt => value < self.1,
            Comparison::Le => value <= self.1,
            Comparison::Gt => value > self.1,
            Comparison::Ge => value >= self.1,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum SystemFormat {
    LongDate,
    Time,
}

#[derive(Clone, Debug)]
pub(super) struct Section {
    pub color: Option<FormatColor>,
    pub locale: Option<Locale>,
    pub condition: Option<Condition>,
    /// The date or time format of the system replaces the section.
    pub system: Option<SystemFormat>,
    /// East Asian locales write the digits of this section as ideographs.
    pub ideographs: bool,
    pub tokens: Vec<Token>,
    pub pattern: Pattern,
}

fn color(s: &str) -> Result<FormatColor> {
    use FormatColor::*;
    Ok(match s.to_ascii_lowercase().as_str() {
        "black" => Black,
        "blue" => Blue,
        "cyan" => Cyan,
        "green" => Green,
        "magenta" => Magenta,
        "red" => Red,
        "white" => White,
        "yellow" => Yellow,
        id if id.starts_with("color") => {
            let id: u8 = id[5..].trim_start().parse().map_err(|_| InvalidFormat)?;
            if !(1..=56).contains(&id) {
                return Err(InvalidFormat);
            }
            Indexed(id)
        }
        _ => return Err(FormatError::UnsupportedFormat),
    })
}

fn consume(chars: &mut Chars<'_>, expected: &str) -> bool {
    if chars
        .as_str()
        .get(..expected.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(expected))
    {
        chars.nth(expected.len() - 1);
        true
    } else {
        false
    }
}

fn until(chars: &mut Chars<'_>, end: char) -> Result<String> {
    let mut result = String::new();
    for ch in chars {
        if ch == end {
            return Ok(result);
        }
        result.push(ch);
    }
    Err(InvalidFormat)
}

impl Section {
    fn bracket(&mut self, s: &str, locale_seen: &mut bool) -> Result<()> {
        if let Some(id) = s.strip_prefix('$') {
            if *locale_seen || id.is_empty() {
                return Err(InvalidFormat);
            }
            *locale_seen = true;
            let symbol = if let Some((symbol, id)) = id.split_once('-') {
                match id.to_ascii_uppercase().as_str() {
                    "F800" => self.system = Some(SystemFormat::LongDate),
                    "F400" => self.system = Some(SystemFormat::Time),
                    _ => self.locale = Some(Locale::code(id)?),
                }
                symbol
            } else {
                id
            };
            if !symbol.is_empty() {
                self.tokens.push(Token::Literal(symbol.to_owned()));
            }
        } else if s.starts_with(['<', '>', '=']) {
            if self.condition.is_some() || !self.tokens.is_empty() {
                return Err(InvalidFormat);
            }
            self.condition = Some(Condition::parse(s)?);
        } else if let Some(unit) = s.chars().next().map(|ch| ch.to_ascii_lowercase())
            && matches!(unit, 'h' | 'm' | 's')
            && s.chars().all(|ch| ch.eq_ignore_ascii_case(&unit))
        {
            self.tokens.push(Token::Elapsed(unit, s.len() as u8));
        } else if matches!(
            s.to_ascii_uppercase().as_str(),
            "DBNUM1" | "DBNUM2" | "DBNUM3" | "DBNUM4"
        ) {
            self.ideographs = true;
        } else {
            if self.color.is_some() || self.condition.is_some() || !self.tokens.is_empty() {
                return Err(InvalidFormat);
            }
            self.color = Some(color(s)?);
        }
        Ok(())
    }

    fn parse(chars: &mut Chars<'_>) -> Result<(Self, bool)> {
        let mut section = Self {
            color: None,
            locale: None,
            condition: None,
            system: None,
            ideographs: false,
            tokens: Vec::new(),
            pattern: Pattern::Literal,
        };
        let mut fill = false;
        let mut locale = false;
        let mut next = false;
        let mut colon = false;
        while let Some(ch) = chars.next() {
            let token = match ch.to_ascii_lowercase() {
                ';' => {
                    next = true;
                    break;
                }
                '[' => {
                    section.bracket(&until(chars, ']')?, &mut locale)?;
                    continue;
                }
                ']' => return Err(InvalidFormat),
                '"' => Token::Literal(until(chars, '"')?),
                '\\' => Token::Literal(chars.next().ok_or(InvalidFormat)?.to_string()),
                '_' => Token::Space(chars.next().ok_or(InvalidFormat)?),
                '*' => {
                    // Only the first fill counts.
                    if fill {
                        chars.next().ok_or(InvalidFormat)?;
                        continue;
                    }
                    fill = true;
                    Token::Fill(chars.next().ok_or(InvalidFormat)?)
                }
                '@' => Token::Text,
                'g' if consume(chars, "eneral") => Token::General,
                'e' if consume(chars, "+") => Token::Exponent(true),
                'e' if consume(chars, "-") => Token::Exponent(false),
                '0' | '#' | '?' => Token::Digit(ch),
                '1'..='9' => {
                    let mut num = ch.to_string();
                    while let Some(digit) = chars.clone().next().filter(char::is_ascii_digit) {
                        num.push(digit);
                        chars.next();
                    }
                    Token::Fixed(num)
                }
                '.' => Token::Point,
                ',' => Token::Comma,
                '%' => Token::Percent,
                '/' => Token::Slash,
                // Only a lower case e or b names a year. N and an upper case E or B stay reserved.
                'n' => return Err(InvalidFormat),
                'e' | 'b' if ch.is_ascii_uppercase() => return Err(InvalidFormat),
                unit @ ('y' | 'm' | 'd' | 'h' | 's' | 'e' | 'b' | 'g') => {
                    let mut count = 1;
                    while chars
                        .clone()
                        .next()
                        .is_some_and(|c| c.eq_ignore_ascii_case(&unit))
                    {
                        chars.next();
                        count += 1;
                    }
                    Token::Date(unit, count)
                }
                'a' if consume(chars, "m/pm") => Token::Period {
                    short: false,
                    lower: ch == 'a',
                },
                'a' if consume(chars, "/p") => Token::Period {
                    short: true,
                    lower: ch == 'a',
                },
                _ => {
                    colon |= ch == ':';
                    Token::Literal(ch.to_string())
                }
            };
            section.tokens.push(token);
        }
        if section.tokens.is_empty() && (section.color.is_some() || section.condition.is_some()) {
            section.tokens.push(Token::General);
        }
        section.pattern = section.compile()?;
        if colon && matches!(section.pattern, Pattern::Number(_) | Pattern::Fraction(_)) {
            return Err(InvalidFormat);
        }
        Ok((section, next))
    }

    fn compile(&mut self) -> Result<Pattern> {
        let tokens = &mut self.tokens;
        let text = tokens.contains(&Token::Text);
        let general = tokens.contains(&Token::General);
        let digits = tokens.iter().any(Token::digit);
        let date = tokens.iter().any(|tok| {
            matches!(
                tok,
                Token::Date(..) | Token::Elapsed(..) | Token::Period { .. }
            )
        });
        if text || general {
            if digits
                || date
                || (text && general)
                || tokens
                    .iter()
                    .any(|t| matches!(t, Token::Fixed(_) | Token::Exponent(_)))
                || tokens.iter().filter(|&t| *t == Token::General).count() > 1
            {
                return Err(InvalidFormat);
            }
            return Ok(if text {
                Pattern::Text
            } else {
                Pattern::General
            });
        }
        if date {
            return Calendar::parse(tokens).map(Pattern::Date);
        }
        if digits || tokens.contains(&Token::Point) {
            if tokens.contains(&Token::Slash) {
                return Fraction::parse(tokens).map(Pattern::Fraction);
            }
            return Number::parse(tokens).map(Pattern::Number);
        }
        if tokens.iter().any(|t| matches!(t, Token::Exponent(_))) {
            return Err(InvalidFormat);
        }
        Ok(Pattern::Literal)
    }
}

pub(super) fn sections(code: &str) -> Result<Vec<Section>> {
    if code.len() >= 4 * 255 || code.encode_utf16().count() >= 255 {
        return Err(FormatError::Limit);
    }
    if code.contains('\0') {
        return Err(InvalidFormat);
    }
    let mut chars = code.chars();
    let mut sections = Vec::new();
    loop {
        let (section, next) = Section::parse(&mut chars)?;
        let index = sections.len();
        if (index == 3
            && (next
                || !matches!(
                    section.pattern,
                    Pattern::Text | Pattern::Literal | Pattern::General
                )))
            || (section.condition.is_some()
                && (index > 1 || matches!(section.pattern, Pattern::Text)))
            || (next && matches!(section.pattern, Pattern::Text))
        {
            return Err(InvalidFormat);
        }
        sections.push(section);
        if !next {
            break;
        }
    }
    if let [only] = sections.as_slice()
        && only.condition.is_some()
    {
        sections.push(Section::parse(&mut "General".chars())?.0);
    }
    Ok(sections)
}
