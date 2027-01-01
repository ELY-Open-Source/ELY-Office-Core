use super::decimal::Decimal;
use super::parse::Token;
use super::{FormatError, Formatted, Locale, Result};

#[derive(Clone, Debug)]
pub(super) struct Number {
    point: usize,
    exponent: usize,
    places: usize,
    width: usize,
    shift: i32,
    grouping: bool,
}

pub(super) fn percentages(tokens: &[Token]) -> i32 {
    2 * tokens.iter().filter(|&t| *t == Token::Percent).count() as i32
}

impl Number {
    pub fn parse(tokens: &[Token]) -> Result<Self> {
        let mut point = None;
        let mut exponent = None;
        let mut shift = percentages(tokens);
        let mut grouping = false;
        let mut digits = 0;
        let mut width = 0;
        let mut places = 0;
        for (i, token) in tokens.iter().enumerate() {
            match token {
                Token::Digit(_) => {
                    digits += 1;
                    if exponent.is_none() {
                        if point.is_none() {
                            width += 1;
                        } else {
                            places += 1;
                        }
                    }
                }
                // A second point is a literal between decimals.
                Token::Point if exponent.is_none() => point = point.or(Some(i)),
                Token::Exponent(_) if exponent.is_none() && width > 0 => {
                    exponent = Some(i);
                    digits = 0;
                }
                Token::Comma if digits > 0 => {
                    if tokens[i + 1..]
                        .iter()
                        .find(|&t| *t != Token::Comma)
                        .is_some_and(Token::digit)
                    {
                        if point.is_some() || exponent.is_some() {
                            return Err(FormatError::InvalidFormat);
                        }
                        grouping = true;
                    } else {
                        shift -= 3;
                    }
                }
                Token::Literal(_) | Token::Space(_) | Token::Fill(_) | Token::Percent => {}
                _ => return Err(FormatError::InvalidFormat),
            }
        }
        if digits == 0 && (point.is_none() || exponent.is_some()) {
            return Err(FormatError::InvalidFormat);
        }
        let exponent = exponent.unwrap_or(tokens.len());
        Ok(Self {
            point: point.unwrap_or(exponent),
            exponent,
            places,
            width,
            shift,
            grouping,
        })
    }

    fn rounded(&self, tokens: &[Token], value: f64) -> Result<(Decimal, Option<i32>)> {
        let mut number = Decimal::new(value, self.shift)?;
        let exponent = if self.exponent == tokens.len() {
            number.fixed(self.places);
            None
        } else {
            Some(number.scientific(self.width, self.places))
        };
        Ok((number, exponent))
    }

    pub fn stored(&self, tokens: &[Token], value: f64) -> Result<f64> {
        let (number, exponent) = self.rounded(tokens, value)?;
        number.value(exponent.unwrap_or(0) - self.shift, value)
    }

    pub fn write(
        &self,
        tokens: &[Token],
        value: f64,
        locale: Locale,
        out: &mut Formatted,
    ) -> Result<bool> {
        let (number, exponent) = self.rounded(tokens, value)?;
        let zero = number.value(0, 1.0)? == 0.0;
        let (whole, fraction) = number.parts();
        // Zero with an exponent fills every integer placeholder.
        let filled: Vec<Token>;
        let tokens = if zero && exponent.is_some() {
            filled = tokens
                .iter()
                .enumerate()
                .map(|(i, token)| match token {
                    Token::Digit(_) if i < self.point => Token::Digit('0'),
                    other => other.clone(),
                })
                .collect();
            &filled
        } else {
            tokens
        };
        integer(&tokens[..self.point], &whole, self.grouping, locale, out)?;
        if self.point < self.exponent {
            out.text.push(locale.decimal());
            decimals(&tokens[self.point + 1..self.exponent], &fraction, out)?;
        }
        if let Some(power) = exponent {
            out.text.push('E');
            if power < 0 {
                out.text.push('-');
            } else if tokens[self.exponent] == Token::Exponent(true) {
                out.text.push('+');
            }
            integer(
                &tokens[self.exponent + 1..],
                &power.unsigned_abs().to_string(),
                false,
                locale,
                out,
            )?;
        }
        Ok(!zero)
    }
}

// The first placeholder absorbs extra leading digits, even in masks such as 000-00-0000.
pub(super) fn integer(
    tokens: &[Token],
    whole: &str,
    grouping: bool,
    locale: Locale,
    out: &mut Formatted,
) -> Result<()> {
    let mut slots = 0;
    let mut mandatory = 0;
    for token in tokens.iter().rev() {
        if token.digit() {
            slots += 1;
            if *token == Token::Digit('0') {
                mandatory = slots;
            }
        }
    }
    let whole = whole.trim_start_matches('0');
    let total = whole.len().max(mandatory);
    let mut left = total;
    for token in tokens {
        if let Token::Digit(kind) = *token {
            if slots > left {
                if kind == '?' {
                    out.space('0');
                }
            } else {
                while left >= slots {
                    if grouping
                        && left != total
                        && left >= 3
                        && (left - 3).is_multiple_of(locale.secondary())
                    {
                        out.text.push(locale.group());
                    }
                    if left <= whole.len() {
                        out.text
                            .push(char::from(whole.as_bytes()[whole.len() - left]));
                    } else if kind == '?' {
                        out.space('0');
                    } else {
                        out.text.push('0');
                    }
                    left -= 1;
                }
            }
            slots -= 1;
        } else if *token != Token::Comma {
            out.literal(token)?;
        }
    }
    if left != 0 {
        out.append(whole)?;
    }
    Ok(())
}

fn decimals(tokens: &[Token], fraction: &str, out: &mut Formatted) -> Result<()> {
    let mut required = fraction.len();
    let mut count = 0;
    for token in tokens {
        if token.digit() {
            count += 1;
            if *token == Token::Digit('0') {
                required = count;
            }
        }
    }
    let mut offset = 0;
    for token in tokens {
        if let Token::Digit(kind) = *token {
            if let Some(digit) = fraction.as_bytes().get(offset) {
                out.text.push(char::from(*digit));
            } else if offset < required {
                out.text.push('0');
            } else if kind == '?' {
                out.space('0');
            }
            offset += 1;
        } else if *token != Token::Comma {
            out.literal(token)?;
        }
    }
    Ok(())
}
