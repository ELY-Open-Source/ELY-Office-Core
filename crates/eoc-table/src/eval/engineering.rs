//! Engineering functions. Limits and conversions follow Excel's own answers.
use super::{
    Engine, EvalError, Operand, Result, Shape, Value,
    scalar::{Scalar, error, number, numeric},
    signature::Signature,
    special::plain,
};
use crate::format::Culture;
use crate::formula::Parameter::*;
use complex::Complex;

mod complex;
mod curves;
mod digits;
mod wide;

pub(super) const SIGNATURES: &[Signature] = &[
    Signature::new("BESSELI", &[Number, BesselOrder], 2),
    Signature::new("BESSELJ", &[Number, BesselOrder], 2),
    Signature::new("BESSELK", &[Number, BesselOrder], 2),
    Signature::new("BESSELY", &[Number, BesselOrder], 2),
    Signature::new("BIN2DEC", &[Number], 1),
    Signature::new("BIN2HEX", &[Number, Digits], 1),
    Signature::new("BIN2OCT", &[Number, Digits], 1),
    Signature::new("BITAND", &[Number, Number], 2),
    Signature::new("BITLSHIFT", &[Number, Shift], 2),
    Signature::new("BITOR", &[Number, Number], 2),
    Signature::new("BITRSHIFT", &[Number, Shift], 2),
    Signature::new("BITXOR", &[Number, Number], 2),
    Signature::new("COMPLEX", &[RealPart, ImaginaryPart, ImaginaryUnit], 2),
    Signature::new("DEC2BIN", &[Number, Digits], 1),
    Signature::new("DEC2OCT", &[Number, Digits], 1),
    Signature::new("ERF", &[LowerLimit, UpperLimit], 1),
    Signature::new("ERF.PRECISE", &[Number], 1),
    Signature::new("ERFC", &[Number], 1),
    Signature::new("ERFC.PRECISE", &[Number], 1),
    Signature::new("HEX2BIN", &[Hex, Digits], 1),
    Signature::new("HEX2OCT", &[Hex, Digits], 1),
    Signature::new("IMABS", &[ComplexNumber], 1),
    Signature::new("IMAGINARY", &[ComplexNumber], 1),
    Signature::new("IMARGUMENT", &[ComplexNumber], 1),
    Signature::new("IMCONJUGATE", &[ComplexNumber], 1),
    Signature::new("IMCOS", &[ComplexNumber], 1),
    Signature::new("IMCOSH", &[ComplexNumber], 1),
    Signature::new("IMCOT", &[ComplexNumber], 1),
    Signature::new("IMCSC", &[ComplexNumber], 1),
    Signature::new("IMCSCH", &[ComplexNumber], 1),
    Signature::new("IMDIV", &[ComplexNumber, ComplexNumber], 2),
    Signature::new("IMEXP", &[ComplexNumber], 1),
    Signature::new("IMLN", &[ComplexNumber], 1),
    Signature::new("IMLOG10", &[ComplexNumber], 1),
    Signature::new("IMLOG2", &[ComplexNumber], 1),
    Signature::new("IMPOWER", &[ComplexNumber, Exponent], 2),
    Signature::new("IMPRODUCT", &[ComplexNumber], 1).repeating(1, 255),
    Signature::new("IMREAL", &[ComplexNumber], 1),
    Signature::new("IMSEC", &[ComplexNumber], 1),
    Signature::new("IMSECH", &[ComplexNumber], 1),
    Signature::new("IMSIN", &[ComplexNumber], 1),
    Signature::new("IMSINH", &[ComplexNumber], 1),
    Signature::new("IMSQRT", &[ComplexNumber], 1),
    Signature::new("IMSUB", &[ComplexNumber, ComplexNumber], 2),
    Signature::new("IMSUM", &[ComplexNumber], 1).repeating(1, 255),
    Signature::new("IMTAN", &[ComplexNumber], 1),
    Signature::new("OCT2BIN", &[Number, Digits], 1),
    Signature::new("OCT2DEC", &[Number], 1),
    Signature::new("OCT2HEX", &[Number, Digits], 1),
];

fn invalid() -> Value {
    error("#NUM!")
}

fn apply(name: &str, args: &[Value], culture: Culture) -> Scalar<Value> {
    let real = |index: usize| plain(&args[index], culture);
    Ok(match name {
        "BESSELI" | "BESSELJ" | "BESSELK" | "BESSELY" => {
            number(curves::bessel(name, real(0)?, real(1)?)?)
        }
        "ERF" if args.len() == 2 => {
            let (from, to) = (real(0)?, real(1)?);
            number(libm::erf(to) - libm::erf(from))
        }
        "ERF" | "ERF.PRECISE" => number(libm::erf(real(0)?)),
        "ERFC" | "ERFC.PRECISE" => number(libm::erfc(real(0)?)),
        "COMPLEX" => complex::compose(args, culture)?,
        _ if name.starts_with("IM") => complex::apply(name, args, culture)?,
        _ => digits::convert(name, args, culture)?,
    })
}

/// The steps one call may take in a loop over orders.
fn work(name: &str, args: &[Value], culture: Culture) -> usize {
    match args.get(1) {
        Some(order) if name.starts_with("BESSEL") => {
            let order = numeric(order, culture).unwrap_or(0.0);
            order.clamp(0.0, 1e12) as usize
        }
        _ => 0,
    }
}

impl Engine<'_> {
    /// IMSUM and IMPRODUCT. An empty cell counts as zero, and several areas are refused.
    fn complex_list(&mut self, product: bool, args: Vec<Operand>) -> Result<Operand> {
        let culture = self.culture;
        let mut total: Option<Complex> = None;
        for (index, arg) in args.into_iter().enumerate() {
            let mut blank = false;
            let values = match arg {
                Operand::Missing if index == 0 => return Ok(Operand::error("#N/A")),
                Operand::Missing => continue,
                Operand::Scalar(value) => vec![value],
                Operand::Array(grid) => grid.values,
                Operand::Areas(areas) => {
                    let [area] = areas.as_slice() else {
                        return Ok(Operand::error("#VALUE!"));
                    };
                    let mut values = Vec::new();
                    for cell in self.populated(*area)? {
                        self.charge(size_of::<Value>())?;
                        values.push(self.value(cell)?);
                    }
                    let shape = Shape::of(*area);
                    let cells = u64::from(shape.rows) * u64::from(shape.columns);
                    blank = (values.len() as u64) < cells;
                    values
                }
            };
            self.steps(values.len())?;
            let empty = blank.then_some(&Value::Blank);
            for value in values.iter().chain(empty) {
                let next = match Complex::read(value, culture) {
                    Ok(next) => next,
                    Err(value) => return Ok(Operand::Scalar(value)),
                };
                let joined = total.map_or(Ok(next), |total| {
                    if product {
                        total.times(next)
                    } else {
                        total.plus(next)
                    }
                });
                match joined {
                    Ok(joined) => total = Some(joined),
                    Err(value) => return Ok(Operand::Scalar(value)),
                }
            }
        }
        let total = total.unwrap_or_default();
        Ok(Operand::Scalar(
            total.show(culture).unwrap_or_else(|value| value),
        ))
    }
}

pub(super) fn evaluate(
    engine: &mut Engine<'_>,
    name: &str,
    mut args: Vec<Operand>,
    _: u64,
) -> Result<Operand> {
    if SIGNATURES
        .binary_search_by(|row| row.name.cmp(name))
        .is_err()
    {
        return Err(EvalError::Unsupported(name.into()));
    }
    let culture = engine.culture;
    match name {
        "IMPRODUCT" | "IMSUM" => return engine.complex_list(name == "IMPRODUCT", args),
        // Newer than the other functions here, these take logical values and omitted arguments.
        "BITAND" | "BITLSHIFT" | "BITOR" | "BITRSHIFT" | "BITXOR" => {
            return engine.map_scalars(args, |values| {
                digits::bits(name, values, culture).map_or_else(|e| e, number)
            });
        }
        _ => {}
    }
    // Only the number of places and the imaginary unit may be left out.
    let optional = name == "COMPLEX" && args.len() == 3 || name.contains('2') && args.len() == 2;
    if optional && matches!(args.last(), Some(Operand::Missing)) {
        args.pop();
    }
    let args = engine.toolpak_inputs(args)?;
    let mut steps = 0_usize;
    engine.map_scalars(args.clone(), |values| {
        steps = steps.saturating_add(work(name, values, culture));
        Value::Blank
    })?;
    engine.steps(steps)?;
    engine.map_scalars(args, |values| {
        apply(name, values, culture).unwrap_or_else(|value| value)
    })
}
