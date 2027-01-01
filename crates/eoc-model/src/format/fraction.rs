use super::decimal::Decimal;
use super::number::{integer, percentages};
use super::parse::Token;
use super::{FormatError, Formatted, Locale, Result};

#[derive(Clone, Debug)]
pub(super) struct Fraction {
    first: usize,
    slash: usize,
    end: usize,
    mixed: bool,
    grouping: bool,
    fixed: bool,
    limit: u128,
}

const FIXED_TOP: u128 = i16::MAX as u128;
const DENOMINATOR_DIGITS: usize = 7;
const TOP: u128 = i32::MAX as u128;

impl Fraction {
    pub fn parse(tokens: &[Token]) -> Result<Self> {
        let invalid = FormatError::InvalidFormat;
        let slash = tokens
            .iter()
            .position(|t| *t == Token::Slash)
            .ok_or(invalid)?;
        let mut first = slash;
        while first > 0 && tokens[first - 1].digit() {
            first -= 1;
        }
        if first == slash {
            return Err(invalid);
        }
        let start = slash + 1;
        let (end, fixed, limit) = match tokens.get(start).ok_or(invalid)? {
            Token::Fixed(s) if s.len() <= 9 => {
                (start + 1, true, s.parse::<u128>().map_err(|_| invalid)?)
            }
            Token::Fixed(_) => return Err(FormatError::Limit),
            Token::Digit(_) => {
                let digits = tokens[start..].iter().take_while(|t| t.digit()).count();
                // Excel looks for no denominator above seven digits.
                let sought = digits.min(DENOMINATOR_DIGITS) as u32;
                (start + digits, false, 10_u128.pow(sought) - 1)
            }
            _ => return Err(invalid),
        };
        let mut mixed = false;
        let mut grouping = false;
        for token in &tokens[..first] {
            match token {
                Token::Digit(_) => mixed = true,
                Token::Comma if mixed => grouping = true,
                Token::Literal(_) | Token::Fill(_) | Token::Space(_) | Token::Percent => {}
                _ => return Err(invalid),
            }
        }
        if tokens[end..].iter().any(|t| {
            !matches!(
                t,
                Token::Literal(_) | Token::Fill(_) | Token::Space(_) | Token::Percent
            )
        }) {
            return Err(invalid);
        }
        Ok(Self {
            first,
            slash,
            end,
            mixed,
            grouping,
            fixed,
            limit,
        })
    }

    fn parts(&self, tokens: &[Token], value: f64) -> Result<(String, u128, u128)> {
        let (whole, digits) = Decimal::new(value, percentages(tokens))?.parts();
        // At most 15 significant digits and 9 denominator digits can influence the approximation.
        let (n, d) = if digits.is_empty() || digits.len() > 24 {
            (0, 1)
        } else {
            (
                digits.parse::<u128>().unwrap(),
                10_u128.pow(digits.len() as u32),
            )
        };
        let (numerator, denominator) = if self.fixed {
            ((n * self.limit + d / 2) / d, self.limit)
        } else {
            convergent(n, d, self.limit)
        };
        Ok((whole, numerator, denominator))
    }

    pub fn stored(&self, tokens: &[Token], value: f64) -> Result<f64> {
        let (whole, n, d) = self.parts(tokens, value)?;
        let shift = -percentages(tokens);
        let integer = format!("{whole}e{shift}")
            .parse::<f64>()
            .map_err(|_| FormatError::Overflow)?;
        let rounded = integer + (n as f64 / d as f64) * 10f64.powi(shift);
        if !rounded.is_finite() {
            return Err(FormatError::Overflow);
        }
        Ok(if rounded == 0.0 {
            0.0
        } else {
            rounded.copysign(value)
        })
    }

    pub fn write(
        &self,
        tokens: &[Token],
        value: f64,
        locale: Locale,
        out: &mut Formatted,
    ) -> Result<bool> {
        let (mut whole, mut numerator, mut denominator) = self.parts(tokens, value)?;
        if !self.mixed {
            let integer: u128 = whole.parse().map_err(|_| FormatError::Overflow)?;
            let top = integer
                .checked_mul(denominator)
                .and_then(|n| n.checked_add(numerator))
                .ok_or(FormatError::Overflow)?;
            if integer >= TOP || self.fixed && top > FIXED_TOP {
                return Err(FormatError::Overflow);
            }
            if top > TOP {
                numerator = u128::from(numerator * 2 >= denominator);
                denominator = 1;
            }
        }
        let nonzero = whole != "0" || numerator != 0;
        let places = &tokens[self.first..self.slash];
        let mut hide = false;
        if self.mixed {
            if numerator == denominator {
                whole = multiply_add(&whole, 1, 1);
                numerator = 0;
            }
            hide = numerator == 0 && !places.contains(&Token::Digit('0'));
            let left = &tokens[..self.first];
            if hide && whole == "0" && !left.contains(&Token::Digit('0')) {
                let mut zero = left.to_vec();
                *zero.iter_mut().rfind(|token| token.digit()).unwrap() = Token::Digit('0');
                integer(&zero, &whole, self.grouping, locale, out)?;
            } else {
                // Without a whole number, only a ? keeps the space before the numerator.
                let last = left.iter().rposition(Token::digit).unwrap_or(0);
                let joined = !hide
                    && whole == "0"
                    && places[0] != Token::Digit('?')
                    && !left.contains(&Token::Digit('0'));
                let left = if joined { &left[..=last] } else { left };
                integer(left, &whole, self.grouping, locale, out)?;
            }
        } else {
            for token in &tokens[..self.first] {
                out.literal(token)?;
            }
        }
        if hide {
            for token in &tokens[self.first..self.end] {
                match token {
                    Token::Digit('?') => out.space('0'),
                    Token::Fixed(text) => {
                        for digit in text.chars() {
                            out.space(digit);
                        }
                    }
                    Token::Slash => out.space('/'),
                    _ => {}
                }
            }
        } else {
            let top = if self.mixed {
                numerator.to_string()
            } else {
                multiply_add(&whole, denominator, numerator)
            };
            if top == "0" && !places.contains(&Token::Digit('0')) {
                out.text.push('0');
            } else {
                integer(places, &top, false, locale, out)?;
            }
            out.text.push('/');
            let bottom = &tokens[self.slash + 1..self.end];
            let digits = denominator.to_string();
            if self.fixed {
                out.append(&digits)?;
            } else if bottom.iter().all(|t| *t == Token::Digit('?')) {
                out.append(&digits)?;
                for _ in digits.len()..bottom.len() {
                    out.space('0');
                }
            } else {
                integer(bottom, &digits, false, locale, out)?;
            }
        }
        for token in &tokens[self.end..] {
            out.literal(token)?;
        }
        // A mixed fraction shows the sign even of a value that rounds to zero.
        Ok(self.mixed || nonzero)
    }
}

// Use whole continued-fraction convergents. Excel's 123.456 example yields 1/2, 26/57 and 57/125.
fn convergent(mut n: u128, mut d: u128, limit: u128) -> (u128, u128) {
    let (mut a, mut b) = ((0, 1), (1, 0));
    while d != 0 {
        let quotient = n / d;
        let next = (a.0 + quotient * b.0, a.1 + quotient * b.1);
        if next.1 > limit {
            break;
        }
        a = b;
        b = next;
        (n, d) = (d, n % d);
    }
    b
}

// An improper fraction can have more digits than any machine integer.
fn multiply_add(whole: &str, denominator: u128, mut carry: u128) -> String {
    let mut digits = Vec::with_capacity(whole.len() + 9);
    for digit in whole.bytes().rev() {
        carry += u128::from(digit - b'0') * denominator;
        digits.push((carry % 10) as u8 + b'0');
        carry /= 10;
    }
    while carry != 0 {
        digits.push((carry % 10) as u8 + b'0');
        carry /= 10;
    }
    digits.reverse();
    String::from_utf8(digits).unwrap()
}
