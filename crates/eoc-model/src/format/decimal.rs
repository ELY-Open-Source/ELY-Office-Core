use super::{FormatError, Locale, Result};

const SIGNIFICANT: i32 = 15;

/// Parse a numeric entry, never an XML value, a text cell, or a stored formula result.
pub fn parse_number(source: &str, locale: Locale) -> Result<f64> {
    let invalid = FormatError::InvalidNumber;
    let source = source.trim();
    if source.len() > super::MAX_BYTES {
        return Err(FormatError::Limit);
    }
    let (negative, body) = if let Some(body) = source.strip_prefix('-') {
        (true, body)
    } else {
        (false, source.strip_prefix('+').unwrap_or(source))
    };
    let (body, scale) = match body.strip_suffix('%') {
        Some(body) => (body.trim_end(), -2),
        None => (body, 0),
    };
    let (mantissa, power) = match body.split_once(['e', 'E']) {
        None => (body, 0),
        Some((mantissa, exponent)) => {
            let digits = exponent.strip_prefix(['-', '+']).unwrap_or(exponent);
            if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
                return Err(invalid);
            }
            let power = digits
                .bytes()
                .fold(0_i32, |n, b| (n * 10 + i32::from(b - b'0')).min(1_000_000));
            (
                mantissa,
                if exponent.starts_with('-') {
                    -power
                } else {
                    power
                },
            )
        }
    };
    let (whole, fraction) = mantissa
        .split_once(locale.decimal())
        .unwrap_or((mantissa, ""));
    if (whole.is_empty() && fraction.is_empty()) || !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid);
    }
    let mut digits = String::with_capacity(mantissa.len());
    if !whole.is_empty() {
        let mut groups = whole.split(locale.group()).peekable();
        let mut first = true;
        while let Some(group) = groups.next() {
            if group.is_empty() || !group.bytes().all(|c| c.is_ascii_digit()) {
                return Err(invalid);
            }
            let valid = match (first, groups.peek().is_none()) {
                (true, true) => true,
                (true, false) => group.len() <= locale.secondary(),
                // Excel accepts longer groups after a separator, but never shorter ones.
                (false, true) => group.len() >= 3,
                (false, false) => group.len() >= locale.secondary(),
            };
            if !valid {
                return Err(invalid);
            }
            digits.push_str(group);
            first = false;
        }
    }
    digits.push_str(fraction);
    let significant = digits.trim_start_matches('0');
    if significant.is_empty() {
        return Ok(0.0);
    }
    // Excel numeric entry discards all digits after the fifteenth significant digit.
    let count = significant.len().min(SIGNIFICANT as usize);
    let power = power + scale + (significant.len() - count) as i32 - fraction.len() as i32;
    let raw = format!("{}e{power}", &significant[..count]);
    let number: f64 = raw.parse().map_err(|_| invalid)?;
    if !number.is_finite() {
        return Err(FormatError::Overflow);
    }
    if number < f64::MIN_POSITIVE {
        return Ok(0.0);
    }
    Ok(if negative { -number } else { number })
}

pub fn round_number(value: f64, places: i32) -> Result<f64> {
    let mut decimal = Decimal::new(value, 0)?;
    decimal.round(decimal.point.saturating_add(places));
    decimal.value(0, value)
}

// Decimal placement keeps percentages, thousands scaling and ties out of binary arithmetic.
pub(super) struct Decimal {
    digits: String,
    point: i32,
}

impl Decimal {
    pub fn new(value: f64, shift: i32) -> Result<Self> {
        if !value.is_finite() {
            return Err(FormatError::Overflow);
        }
        if value == 0.0 {
            return Ok(Self {
                digits: String::new(),
                point: 1,
            });
        }
        // Excel rounds the exact binary value, not its shortest decimal form.
        let text = format!("{:.*e}", SIGNIFICANT as usize - 1, value.abs());
        let (digits, exponent) = text.split_once('e').unwrap();
        let point = exponent.parse::<i32>().unwrap() + shift + 1;
        let digits = digits.replace('.', "");
        Ok(Self {
            digits: digits.trim_end_matches('0').to_owned(),
            point,
        })
    }

    fn round(&mut self, keep: i32) {
        if self.digits.is_empty() || keep >= self.digits.len() as i32 {
            return;
        }
        if keep < 0 {
            self.digits.clear();
            self.point = 1;
            return;
        }
        let up = self.digits.as_bytes()[keep as usize] >= b'5';
        self.digits.truncate(keep as usize);
        if up {
            while self.digits.ends_with('9') {
                self.digits.pop();
            }
            if let Some(last) = self.digits.pop() {
                self.digits.push(char::from(last as u8 + 1));
            } else {
                self.digits.push('1');
                self.point += 1;
            }
        }
        self.digits
            .truncate(self.digits.trim_end_matches('0').len());
        if self.digits.is_empty() {
            self.point = 1;
        }
    }

    pub fn value(&self, exponent: i32, sign: f64) -> Result<f64> {
        if self.digits.is_empty() {
            return Ok(0.0);
        }
        let power = self.point - self.digits.len() as i32 + exponent;
        let rounded = format!("{}e{power}", self.digits)
            .parse::<f64>()
            .map_err(|_| FormatError::Overflow)?;
        if !rounded.is_finite() {
            return Err(FormatError::Overflow);
        }
        Ok(if rounded == 0.0 {
            0.0
        } else {
            rounded.copysign(sign)
        })
    }

    pub fn fixed(&mut self, places: usize) {
        self.round(self.point + places as i32);
    }

    pub fn scientific(&mut self, width: usize, places: usize) -> i32 {
        let width = width.max(1) as i32;
        let mut power = (self.point - 1).div_euclid(width) * width;
        self.point -= power;
        self.fixed(places);
        if self.point > width {
            self.point -= width;
            power += width;
        }
        power
    }

    pub fn parts(&self) -> (String, String) {
        if self.digits.is_empty() {
            return (String::from("0"), String::new());
        }
        if self.point <= 0 {
            let mut fraction = "0".repeat((-self.point) as usize);
            fraction.push_str(&self.digits);
            return (String::from("0"), fraction);
        }
        let point = self.point as usize;
        let (whole, fraction) = self.digits.split_at(point.min(self.digits.len()));
        let mut whole = whole.to_owned();
        whole.extend(std::iter::repeat_n('0', point - whole.len()));
        (whole, fraction.to_owned())
    }
}

fn exponential(mut decimal: Decimal, places: usize) -> (Decimal, Option<i32>) {
    let power = decimal.scientific(1, places);
    (decimal, Some(power))
}

fn assemble((decimal, power): (Decimal, Option<i32>), value: f64, locale: Locale) -> String {
    let (mut text, fraction) = decimal.parts();
    if value < 0.0 && !decimal.digits.is_empty() {
        text.insert(0, '-');
    }
    if !fraction.is_empty() {
        text.push(locale.decimal());
        text.push_str(&fraction);
    }
    if let Some(power) = power {
        text.push_str(&format!("E{power:+03}"));
    }
    text
}

/// The General format: at most 11 characters besides the sign, whatever the column width.
pub fn general(value: f64, locale: Locale) -> Result<String> {
    const WIDTH: i32 = 11;
    let mut decimal = Decimal::new(value, 0)?;
    let places = decimal.digits.len() as i32 - decimal.point;
    let small = decimal.point < -3 && places > WIDTH - 2 || decimal.point < 2 - WIDTH;
    if !small {
        let whole = decimal.point.max(1);
        decimal.fixed((WIDTH - 1 - whole).max(0) as usize);
    }
    if small || decimal.point > WIDTH {
        // A third exponent digit takes the place of one decimal.
        let long = !(-98..=100).contains(&decimal.point);
        let exact = Decimal::new(value, 0)?;
        return Ok(assemble(
            exponential(exact, 5 - usize::from(long)),
            value,
            locale,
        ));
    }
    Ok(assemble((decimal, None), value, locale))
}

/// The text of a number inside a formula: 15 digits, with an exponent once zeros would need more than 20 places.
pub fn number_text(value: f64, locale: Locale) -> Result<String> {
    plain_text(value, locale, 20)
}

/// The same with room for another number of characters. Complex numbers have one more.
pub fn plain_text(value: f64, locale: Locale, width: i32) -> Result<String> {
    let decimal = Decimal::new(value, 0)?;
    let places = decimal.digits.len() as i32 - decimal.point;
    let parts = if decimal.point > width || places > width - 2 {
        exponential(decimal, 14)
    } else {
        (decimal, None)
    };
    Ok(assemble(parts, value, locale))
}
