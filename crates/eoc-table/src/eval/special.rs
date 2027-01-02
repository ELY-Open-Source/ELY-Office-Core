use super::{
    Engine, EvalError, Operand, Result, Shape, Value,
    scalar::{Scalar, error, number, numeric, text},
};
use crate::format::{Culture, DateSystem};

mod calendar;
mod finance;
mod units;

impl Engine<'_> {
    pub(super) fn special(&mut self, name: &str, args: Vec<Operand>) -> Result<Operand> {
        let culture = self.culture;
        match name {
            "NPV" | "IRR" | "XIRR" | "XNPV" => self.cash_flows(name, args),
            "EDATE" | "CONVERT" | "DELTA" | "GESTEP" | "HEX2DEC" | "DEC2HEX" => {
                self.toolpak(name, args)
            }
            "DATE" | "DATEDIF" => {
                let Some(calendar) =
                    calendar::Calendar::new(self.model.calculation_settings().date_system)
                else {
                    return Ok(Operand::error("#NUM!"));
                };
                self.map_scalars(args, |values| {
                    calendar
                        .calculate(name, values, culture)
                        .unwrap_or_else(|err| err)
                })
            }
            "PMT" => self.map_scalars(args, |values| {
                finance::payment(values, culture).unwrap_or_else(|err| err)
            }),
            _ => Err(EvalError::Unsupported(name.into())),
        }
    }

    /// Next to an array, many of these functions refuse a range for the first result, take its first cell for
    /// the second one and its last cell for all others. Each further range is refused once more.
    /// In a 1904 workbook only a typed text loses the epoch. The text of a cell counts like its number.
    pub(super) fn cell_texts(
        &mut self,
        mut args: Vec<Operand>,
        count: usize,
    ) -> Result<Vec<Operand>> {
        if self.culture.system != DateSystem::Excel1904 {
            return Ok(args);
        }
        for arg in args.iter_mut().take(count) {
            let one = matches!(&*arg, Operand::Areas(areas) if areas.len() == 1);
            if !one || !arg.shape().single() {
                continue;
            }
            let value = self.scalar(arg.clone())?;
            if matches!(value, Value::Text(_))
                && let Ok(found) = numeric(&value, self.culture)
            {
                *arg = Operand::Scalar(number(found));
            }
        }
        Ok(args)
    }

    pub(super) fn walked_inputs(&mut self, mut args: Vec<Operand>) -> Result<Vec<Operand>> {
        let arrays = args.iter().filter(|arg| matches!(arg, Operand::Array(_)));
        let shape = arrays.fold(Shape::ONE, |shape, arg| shape.join(arg.shape()));
        if shape.single() {
            return self.toolpak_inputs(args);
        }
        let count = shape.rows as usize * shape.columns as usize;
        let mut refused = 1;
        for arg in &mut args {
            let whole = arg.shape();
            let one = matches!(&*arg, Operand::Areas(areas) if areas.len() == 1);
            if !one || whole.single() {
                continue;
            }
            let first = self.selected(arg, 0, 0)?;
            let last = self.selected(arg, whole.rows - 1, whole.columns - 1)?;
            let mut grid = self.grid(shape)?;
            grid.values.resize(refused.min(count), error("#VALUE!"));
            if refused == 1 {
                grid.values.push(first);
            }
            grid.values.resize(count, last);
            refused += 1;
            *arg = Operand::Array(grid);
        }
        self.toolpak_inputs(args)
    }

    /// The arguments of a former Analysis ToolPak function that takes single values.
    pub(super) fn toolpak_inputs(&mut self, args: Vec<Operand>) -> Result<Vec<Operand>> {
        args.into_iter()
            .map(|arg| {
                Ok(match arg {
                    Operand::Missing => Operand::error("#N/A"),
                    Operand::Areas(_) => Operand::Scalar(self.scalar(arg)?),
                    other => other,
                })
            })
            .collect()
    }

    /// The numbers of a former Analysis ToolPak function that takes ranges. Their empty cells are skipped.
    pub(super) fn plain_numbers(&mut self, args: Vec<Operand>) -> Result<Scalar<Vec<f64>>> {
        let culture = self.culture;
        let mut numbers = Vec::new();
        for (index, arg) in args.into_iter().enumerate() {
            let values = match arg {
                Operand::Missing if index == 0 => return Ok(Err(error("#N/A"))),
                Operand::Missing => continue,
                Operand::Scalar(value) => vec![value],
                Operand::Array(grid) => grid.values,
                Operand::Areas(areas) => {
                    let [area] = areas.as_slice() else {
                        return Ok(Err(error("#VALUE!")));
                    };
                    let mut values = Vec::new();
                    for cell in self.populated(*area)? {
                        self.charge(size_of::<Value>())?;
                        values.push(self.value(cell)?);
                    }
                    values.retain(|value| *value != Value::Blank);
                    if values.is_empty() {
                        if Shape::of(*area).single() {
                            return Ok(Err(error("#VALUE!")));
                        }
                        values.push(Value::Number(0.0));
                    }
                    values
                }
            };
            self.charge(size_of::<f64>() * values.len())?;
            for value in &values {
                match plain(value, culture) {
                    Ok(n) => numbers.push(n),
                    Err(found) => return Ok(Err(found)),
                }
            }
        }
        Ok(Ok(numbers))
    }

    /// The former Analysis ToolPak refuses ranges and logical values, and an omitted argument is #N/A.
    fn toolpak(&mut self, name: &str, args: Vec<Operand>) -> Result<Operand> {
        let mut inputs = Vec::with_capacity(args.len());
        for (index, arg) in args.into_iter().enumerate() {
            inputs.push(match arg {
                Operand::Missing
                    if index == 1 && matches!(name, "DEC2HEX" | "DELTA" | "GESTEP") =>
                {
                    continue;
                }
                // Only text typed into the formula keeps its number in a 1904 workbook.
                Operand::Areas(_) if name == "EDATE" && arg.shape().single() => {
                    match self.scalar(arg)? {
                        text @ Value::Text(_) => {
                            Operand::Scalar(numeric(&text, self.culture).map_or_else(|e| e, number))
                        }
                        other => Operand::Scalar(other),
                    }
                }
                other => other,
            });
        }
        let inputs = if matches!(name, "EDATE" | "DELTA" | "GESTEP") {
            self.walked_inputs(inputs)?
        } else {
            self.toolpak_inputs(inputs)?
        };
        let culture = self.culture;
        let typed = name == "EDATE" && matches!(inputs[0], Operand::Scalar(Value::Text(_)));
        let mut later = false;
        self.map_scalars(inputs, |values| {
            // Only the first result of several counts a typed date from the other epoch.
            let again = std::mem::replace(&mut later, true);
            if typed
                && again
                && let Ok(start) = numeric(&values[0], culture)
            {
                let values = [number(start), values[1].clone()];
                return evaluate(name, &values, culture).unwrap_or_else(|err| err);
            }
            evaluate(name, values, culture).unwrap_or_else(|err| err)
        })
    }
}

pub(super) fn plain(value: &Value, culture: Culture) -> Scalar<f64> {
    match value {
        Value::Boolean(_) => Err(error("#VALUE!")),
        _ => numeric(value, culture),
    }
}

fn evaluate(name: &str, args: &[Value], culture: Culture) -> Scalar<Value> {
    match name {
        "EDATE" => {
            let start = match &args[0] {
                text @ Value::Text(_) => calendar::typed(numeric(text, culture)?, culture.system),
                value => {
                    let start = plain(value, culture)?;
                    // The start is checked before the months are converted.
                    calendar::Calendar::new(culture.system)
                        .and_then(|calendar| calendar.day(start))
                        .ok_or_else(|| error("#NUM!"))?;
                    start
                }
            };
            let months = plain(&args[1], culture)?;
            calendar::shifted(start, months as i32, culture.system)
        }
        "CONVERT" => units::convert(args, culture),
        "DELTA" | "GESTEP" => {
            // The second argument is converted first.
            let right = plain(args.get(1).unwrap_or(&Value::Blank), culture)?;
            let left = plain(&args[0], culture)?;
            let yes = if name == "DELTA" {
                left == right
            } else {
                left >= right
            };
            Ok(number(if yes { 1.0 } else { 0.0 }))
        }
        "DEC2HEX" => decimal(args, culture),
        "HEX2DEC" => hexadecimal(&args[0]),
        _ => Err(error("#VALUE!")),
    }
}

// HEX2DEC and DEC2HEX use a signed 40-bit two's-complement representation.
const SIGN: i64 = 1 << 39;

fn hexadecimal(value: &Value) -> Scalar<Value> {
    if matches!(value, Value::Boolean(_)) {
        return Err(error("#VALUE!"));
    }
    let digits = text(value, Culture::default())?;
    if digits.is_empty() {
        return Ok(number(0.0));
    }
    if digits.len() > 10 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(error("#NUM!"));
    }
    let raw = i64::from_str_radix(&digits, 16).map_err(|_| error("#NUM!"))?;
    let signed = if raw >= SIGN { raw - 2 * SIGN } else { raw };
    Ok(number(signed as f64))
}

fn decimal(args: &[Value], culture: Culture) -> Scalar<Value> {
    let width = match args.get(1) {
        Some(value) => match plain(value, culture)?.trunc() {
            places if (1.0..=10.0).contains(&places) => Some(places as usize),
            _ => return Err(error("#NUM!")),
        },
        None => None,
    };
    let n = plain(&args[0], culture)?.trunc() as i64;
    if !(-SIGN..SIGN).contains(&n) {
        return Err(error("#NUM!"));
    }
    if n < 0 {
        return Ok(Value::Text(format!("{:010X}", n + 2 * SIGN)));
    }
    let Some(width) = width else {
        return Ok(Value::Text(format!("{n:X}")));
    };
    let digits = format!("{n:0width$X}");
    if digits.len() > width {
        return Err(error("#NUM!"));
    }
    Ok(Value::Text(digits))
}
