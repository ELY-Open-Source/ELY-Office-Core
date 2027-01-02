//! Complex numbers as text. The order of operations decides the last of their 15 digits, so each formula
//! is the one that Excel's answers show.
use super::{
    Scalar, Value, error, invalid, number, plain,
    wide::{Wide, atan, exp, ln, sin_cos},
};
use crate::eval::scalar::parse_in;
use crate::format::{Culture, plain_text};
use std::f64::consts::{FRAC_PI_2, LOG2_E, LOG10_E, PI};

/// Half of the circle number has 64 bits in Excel's sine. This is the part beyond a double.
const QUARTER_REST: f64 = 6.125_742_274_543_1e-17;
const MAX_ANGLE: f64 = 134_217_728.0;
/// Up to here, Excel takes a hyperbolic sine from its series.
const MAX_SERIES: f64 = 0.01;
/// Excel's factor for logarithms to base 2 is one bit too large.
const TO_BASE_2: f64 = LOG2_E.next_up();
/// Excel's power overflows with the exponent of an 80-bit number.
const MAX_EXPONENT: f64 = 11_356.5;

#[derive(Clone, Copy, Default)]
pub(super) struct Complex {
    real: f64,
    imaginary: f64,
    unit: Option<char>,
}

fn signed(source: &str, culture: Culture) -> Scalar<f64> {
    let source = source.trim();
    let (sign, digits) = match source.strip_prefix('-') {
        Some(rest) => (-1.0, rest),
        None => (1.0, source.strip_prefix('+').unwrap_or(source)),
    };
    let digits = digits.trim_start();
    if digits.starts_with(['+', '-']) {
        return Err(invalid());
    }
    Ok(sign * parse_in(digits, culture).map_err(|_| invalid())?)
}

/// Sine and cosine after the angle has lost its quarter turns. Excel gives up on larger angles.
fn circle(x: f64) -> Scalar<(f64, f64)> {
    if x.abs() >= MAX_ANGLE {
        return Err(invalid());
    }
    let turns = (x / FRAC_PI_2).round();
    let rest = (-turns).mul_add(FRAC_PI_2, x);
    let more = -turns * QUARTER_REST;
    let (sin, cos) = sin_cos(Wide::sum(rest, more));
    let (sin, cos) = (sin.value(), cos.value());
    Ok(match turns.rem_euclid(4.0) as u8 {
        0 => (sin, cos),
        1 => (cos, -sin),
        2 => (-sin, -cos),
        _ => (-cos, sin),
    })
}

/// Both hyperbolic functions from one power and its reciprocal.
fn hyperbola(x: f64) -> (f64, f64) {
    let power = exp(x.into()).value();
    let (half, rest) = (power / 2.0, 1.0 / power / 2.0);
    (half - rest, half + rest)
}

/// The same, where a small sine comes from the first terms of its series.
fn hyperbola_near(x: f64) -> (f64, f64) {
    let (sine, cosine) = hyperbola(x);
    if x.abs() > MAX_SERIES {
        return (sine, cosine);
    }
    let square = x * x;
    (x + square * x / 6.0 + square * square * x / 120.0, cosine)
}

/// The same from the power of the negative number.
fn hyperbola_turned(x: f64) -> (f64, f64) {
    let (sine, cosine) = hyperbola_near(-x);
    (-sine, cosine)
}

/// A part of a hyperbolic function whose power alone is too large. Excel adds the logarithms there, and has none
/// for a negative part.
fn grown(part: f64, x: f64) -> Scalar<f64> {
    if part <= 0.0 {
        return Err(invalid());
    }
    Ok(exp((ln(part / 2.0).value() + x.abs()).into()).value())
}

impl Complex {
    pub(super) fn read(value: &Value, culture: Culture) -> Scalar<Self> {
        let source = match value {
            Value::Text(source) => source.trim(),
            _ => {
                return Ok(Self {
                    real: plain(value, culture)?,
                    ..Self::default()
                });
            }
        };
        let Some(unit) = source.chars().last().filter(|c| matches!(c, 'i' | 'j')) else {
            return Ok(Self {
                real: signed(source, culture)?,
                ..Self::default()
            });
        };
        let body = &source[..source.len() - 1];
        // The sign of an exponent does not separate the parts.
        let split = body
            .match_indices(['+', '-'])
            .map(|(index, _)| index)
            .rfind(|&index| index > 0 && !body[..index].ends_with(['e', 'E']))
            .unwrap_or(0);
        let (real, imaginary) = body.split_at(split);
        Ok(Self {
            real: if real.trim().is_empty() {
                0.0
            } else {
                signed(real, culture)?
            },
            imaginary: match imaginary.trim() {
                "" | "+" => 1.0,
                "-" => -1.0,
                digits => signed(digits, culture)?,
            },
            unit: Some(unit),
        })
    }

    pub(super) fn show(self, culture: Culture) -> Scalar<Value> {
        if !self.real.is_finite() || !self.imaginary.is_finite() {
            return Err(invalid());
        }
        let shown = |part: f64| {
            let part = if part.is_subnormal() { 0.0 } else { part };
            plain_text(part, culture.locale, 21).map_err(|_| invalid())
        };
        let (real, imaginary) = (shown(self.real)?, shown(self.imaginary)?);
        if imaginary == "0" {
            return Ok(Value::Text(real));
        }
        let unit = self.unit.unwrap_or('i');
        let imaginary = match self.imaginary {
            1.0 => unit.to_string(),
            -1.0 => format!("-{unit}"),
            _ => format!("{imaginary}{unit}"),
        };
        Ok(Value::Text(if real == "0" {
            imaginary
        } else if imaginary.starts_with('-') {
            real + &imaginary
        } else {
            format!("{real}+{imaginary}")
        }))
    }

    fn with(self, real: f64, imaginary: f64) -> Self {
        Self {
            real,
            imaginary,
            ..self
        }
    }

    fn unit_with(self, other: Self) -> Option<Option<char>> {
        match (self.unit, other.unit) {
            (Some(a), Some(b)) if a != b => None,
            (a, b) => Some(a.or(b)),
        }
    }

    fn joined(self, other: Self, real: f64, imaginary: f64) -> Scalar<Self> {
        let unit = self.unit_with(other).ok_or_else(|| error("#VALUE!"))?;
        Ok(Self {
            real,
            imaginary,
            unit,
        })
    }

    pub(super) fn plus(self, other: Self) -> Scalar<Self> {
        let (a, b) = (self.real + other.real, self.imaginary + other.imaginary);
        self.joined(other, a, b)
    }

    pub(super) fn times(self, other: Self) -> Scalar<Self> {
        let (a, b, c, d) = (self.real, self.imaginary, other.real, other.imaginary);
        self.joined(other, a * c - b * d, a * d + b * c)
    }

    /// Smith's method, which divides by the larger part first.
    fn divided(self, other: Self) -> Scalar<Self> {
        let (a, b, c, d) = (self.real, self.imaginary, other.real, other.imaginary);
        if c == 0.0 && d == 0.0 {
            return Err(invalid());
        }
        let (real, imaginary) = if c.abs() >= d.abs() {
            let ratio = d / c;
            let size = c + d * ratio;
            ((a + b * ratio) / size, (b - a * ratio) / size)
        } else {
            let ratio = c / d;
            let size = c * ratio + d;
            ((a * ratio + b) / size, (b * ratio - a) / size)
        };
        self.joined(other, real, imaginary)
    }

    fn size(self) -> f64 {
        (self.real * self.real + self.imaginary * self.imaginary).sqrt()
    }

    fn angle(self) -> f64 {
        if self.real == 0.0 {
            return if self.imaginary < 0.0 {
                -FRAC_PI_2
            } else {
                FRAC_PI_2
            };
        }
        let angle = atan(self.imaginary / self.real);
        if self.real > 0.0 {
            angle
        } else if self.imaginary < 0.0 {
            angle - PI
        } else {
            angle + PI
        }
    }

    fn logarithm(self) -> Scalar<(f64, f64)> {
        let size = self.size();
        if size == 0.0 {
            return Err(invalid());
        }
        Ok((ln(size).value(), self.angle()))
    }

    fn root(self) -> Scalar<Self> {
        if self.size() == 0.0 {
            return Ok(self);
        }
        let (size, (sin, cos)) = (self.size().sqrt(), circle(self.angle() / 2.0)?);
        Ok(self.with(size * cos, size * sin))
    }

    fn power(self, exponent: f64) -> Scalar<Self> {
        let size = self.size();
        if size == 0.0 {
            return if exponent > 0.0 {
                Ok(self)
            } else {
                Err(invalid())
            };
        }
        let size = exp(ln(size) * exponent.into()).value();
        let (sin, cos) = circle(exponent * self.angle())?;
        Ok(self.with(size * cos, size * sin))
    }

    fn sine(self) -> Scalar<Self> {
        let ((s, c), (sh, ch)) = (circle(self.real)?, hyperbola(self.imaginary));
        Ok(self.with(s * ch, c * sh))
    }

    fn cosine(self) -> Scalar<Self> {
        let ((s, c), (sh, ch)) = (circle(self.real)?, hyperbola(self.imaginary));
        Ok(self.with(c * ch, -s * sh))
    }

    fn hyperbolic_sine(self) -> Scalar<Self> {
        let ((s, c), (sh, ch)) = (circle(self.imaginary)?, hyperbola_turned(self.real));
        if !ch.is_finite() {
            let (x, sign) = (self.real, self.real.signum());
            return Ok(self.with(sign * grown(c, x)?, grown(s, x)?));
        }
        Ok(self.with(sh * c, ch * s))
    }

    fn hyperbolic_cosine(self) -> Scalar<Self> {
        let ((s, c), (sh, ch)) = (circle(self.imaginary)?, hyperbola_turned(self.real));
        if !ch.is_finite() {
            let (x, sign) = (self.real, self.real.signum());
            return Ok(self.with(grown(c, x)?, sign * grown(s, x)?));
        }
        Ok(self.with(ch * c, sh * s))
    }

    /// Secant and cosecant over the cosines of the double angles. The hyperbolic part is divided first.
    fn reciprocal(self, cosine: bool) -> Scalar<Self> {
        let ((s, c), (sh, ch)) = (circle(self.real)?, hyperbola_near(self.imaginary));
        let double = hyperbola(2.0 * self.imaginary).1;
        if !double.is_finite() {
            let (sign, ch) = (self.imaginary.signum(), hyperbola_turned(self.imaginary).1);
            return Ok(if cosine {
                self.with(c / ch, s * sign / ch)
            } else {
                self.with(s / ch, -c * sign / ch)
            });
        }
        let size = if cosine {
            double + (2.0 * c * c - 1.0)
        } else {
            double - (1.0 - 2.0 * s * s)
        };
        if size == 0.0 {
            return Err(invalid());
        }
        Ok(if cosine {
            self.with(2.0 * (ch / size) * c, 2.0 * (sh / size) * s)
        } else {
            self.with(2.0 * (ch / size) * s, -2.0 * (sh / size) * c)
        })
    }

    fn hyperbolic_reciprocal(self, cosine: bool) -> Scalar<Self> {
        let ((s, c), (sh, ch)) = (circle(self.imaginary)?, hyperbola_turned(self.real));
        if !hyperbola(2.0 * self.real).1.is_finite() {
            let sign = self.real.signum();
            return Ok(if cosine {
                self.with(c / ch, -s * sign / ch)
            } else {
                // Excel turns the sign of such a small cosecant around.
                self.with(-c * sign / ch, s / ch)
            });
        }
        let size = if cosine { c * c } else { s * s } + sh * sh;
        if size == 0.0 {
            return Err(invalid());
        }
        Ok(if cosine {
            self.with(ch * c / size, -sh * s / size)
        } else {
            self.with(sh * c / size, -ch * s / size)
        })
    }

    /// Without an imaginary part, Excel takes the function of a real number. Its hyperbolic sine only does so for
    /// a number that was not written as a complex one.
    fn real(self, name: &str) -> Scalar<Option<Self>> {
        if self.imaginary != 0.0 {
            return Ok(None);
        }
        let quotient = |a: f64, b: f64| {
            if b == 0.0 { Err(invalid()) } else { Ok(a / b) }
        };
        let hyperbolic = |sign: f64| {
            let (up, down) = (exp(self.real.into()), exp((-self.real).into()));
            (up + down * Wide::from(sign)).value() / 2.0
        };
        let small = self.real.abs() < 700.0;
        let found = match name {
            "IMTAN" | "IMCOT" | "IMSEC" | "IMCSC" => {
                let (sin, cos) = circle(self.real)?;
                match name {
                    "IMTAN" => quotient(sin, cos)?,
                    "IMCOT" => quotient(cos, sin)?,
                    "IMSEC" => quotient(1.0, cos)?,
                    _ => quotient(1.0, sin)?,
                }
            }
            "IMSECH" if small => quotient(1.0, hyperbolic(1.0))?,
            "IMCSCH" if small => quotient(1.0, hyperbolic(-1.0))?,
            "IMSINH" if small && self.unit.is_none() => hyperbolic(-1.0),
            _ => return Ok(None),
        };
        Ok(Some(self.with(found, 0.0)))
    }

    /// The two parts of a tangent or cotangent over the sum or difference of the cosines of the double angles.
    fn quotient(self, tangent: bool) -> Scalar<Self> {
        let (sin, cos) = circle(self.real)?;
        let turned = 2.0 * cos * cos - 1.0;
        let turned = if tangent { turned } else { -turned };
        let (double, wide) = hyperbola_near(2.0 * self.imaginary);
        let size = wide + turned;
        if !size.is_finite() {
            let sign = self.imaginary.signum();
            return Ok(self.with(0.0, if tangent { sign } else { -sign }));
        }
        if size == 0.0 {
            return Err(invalid());
        }
        let imaginary = double / size;
        let imaginary = if tangent { imaginary } else { -imaginary };
        Ok(self.with(sin * cos / (size / 2.0), imaginary))
    }

    /// Excel stops the growth at the largest number.
    fn exponential(self) -> Scalar<Self> {
        if self.real > MAX_EXPONENT {
            return Err(invalid());
        }
        let size = exp(self.real.into()).value().min(f64::MAX);
        let (sin, cos) = circle(self.imaginary)?;
        Ok(self.with(size * cos, size * sin))
    }
}

pub(super) fn compose(args: &[Value], culture: Culture) -> Scalar<Value> {
    if let Some(error @ Value::Error(_)) = args.get(2) {
        return Err(error.clone());
    }
    let (real, imaginary) = (plain(&args[0], culture)?, plain(&args[1], culture)?);
    let unit = match args.get(2) {
        None | Some(Value::Blank) => 'i',
        Some(Value::Text(unit)) => match unit.as_str() {
            "" | "i" => 'i',
            "j" => 'j',
            _ => return Err(error("#VALUE!")),
        },
        Some(_) => return Err(error("#VALUE!")),
    };
    let value = Complex {
        real,
        imaginary,
        unit: Some(unit),
    };
    value.show(culture)
}

pub(super) fn apply(name: &str, args: &[Value], culture: Culture) -> Scalar<Value> {
    let value = Complex::read(&args[0], culture)?;
    if let Some(found) = value.real(name)? {
        return found.show(culture);
    }
    let found = match name {
        "IMABS" => return Ok(number(value.real.hypot(value.imaginary))),
        "IMAGINARY" => return Ok(number(value.imaginary)),
        "IMREAL" => return Ok(number(value.real)),
        "IMARGUMENT" if value.size() == 0.0 => return Err(error("#DIV/0!")),
        "IMARGUMENT" => return Ok(number(value.angle())),
        "IMCONJUGATE" => value.with(value.real, -value.imaginary),
        "IMCOS" => value.cosine()?,
        "IMCOSH" => value.hyperbolic_cosine()?,
        "IMCOT" => value.quotient(false)?,
        "IMCSC" | "IMSEC" => value.reciprocal(name == "IMSEC")?,
        "IMCSCH" | "IMSECH" => value.hyperbolic_reciprocal(name == "IMSECH")?,
        "IMDIV" | "IMSUB" => {
            let other = Complex::read(&args[1], culture)?;
            if value.unit_with(other).is_none() {
                return Err(invalid());
            }
            if name == "IMDIV" {
                value.divided(other)?
            } else {
                value.plus(other.with(-other.real, -other.imaginary))?
            }
        }
        "IMEXP" => value.exponential()?,
        "IMLN" => {
            let (size, angle) = value.logarithm()?;
            value.with(size, angle)
        }
        "IMLOG10" => {
            let (size, angle) = value.logarithm()?;
            value.with(size * LOG10_E, angle * LOG10_E)
        }
        "IMLOG2" => {
            let (size, angle) = value.logarithm()?;
            value.with(size * TO_BASE_2, angle * TO_BASE_2)
        }
        "IMPOWER" => {
            let exponent = plain(&args[1], culture)?;
            value.power(exponent)?
        }
        "IMSIN" => value.sine()?,
        "IMSINH" => value.hyperbolic_sine()?,
        "IMSQRT" => value.root()?,
        "IMTAN" => value.quotient(true)?,
        _ => return Err(error("#VALUE!")),
    };
    found.show(culture)
}
