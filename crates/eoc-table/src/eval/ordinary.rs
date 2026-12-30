use super::{Engine, Operand, Result, Shape, Value, scalar, start};
use crate::format::{DateSystem, Locale, display, round_number};
use scalar::{Scalar, error, number};

fn apply(name: &str, args: &[Value], system: DateSystem, locale: Locale) -> Scalar<Value> {
    let a = &args[0];
    let numeric = |v: &Value| scalar::numeric(v, locale);
    let text = |v: &Value| scalar::text(v, locale);
    Ok(match name {
        "ISBLANK" => Value::Boolean(*a == Value::Blank),
        "ROUND" => {
            let value = numeric(a)?;
            let places = numeric(&args[1])? as i32;
            number(round_number(value, places).map_err(|_| error("#NUM!"))?)
        }
        "MOD" => {
            let x = numeric(a)?;
            let y = numeric(&args[1])?;
            if y == 0.0 {
                return Err(error("#DIV/0!"));
            }
            let remainder = x % y;
            number(
                if remainder != 0.0 && remainder.is_sign_negative() != y.is_sign_negative() {
                    remainder + y
                } else {
                    remainder
                },
            )
        }
        "LOG10" => {
            let n = numeric(a)?;
            if n <= 0.0 {
                return Err(error("#NUM!"));
            }
            number(n.log10())
        }
        "LEN" => number(text(a)?.chars().count() as f64),
        "LEFT" => {
            let mut s = text(a)?;
            let length = args.get(1).map(numeric).transpose()?.unwrap_or(1.0);
            if length < 0.0 {
                return Err(error("#VALUE!"));
            }
            if let Some((end, _)) = s.char_indices().nth(length as usize) {
                s.truncate(end);
            }
            Value::Text(s)
        }
        "TEXT" => {
            let value = match a {
                Value::Text(source) => match numeric(a) {
                    Ok(n) => Value::Number(n),
                    Err(_) => super::special::parse_date(source, system, locale)
                        .map_or_else(|| a.clone(), |day| number(day as f64)),
                },
                Value::Blank => Value::Number(0.0),
                Value::Error(_) => return Err(a.clone()),
                _ => a.clone(),
            };
            let code = text(&args[1])?;
            if code.is_empty() {
                return Ok(Value::Text(String::new()));
            }
            let formatted = display(&value, &code, locale, system).map_err(|_| error("#VALUE!"))?;
            Value::Text(formatted)
        }
        "HYPERLINK" => {
            let location = text(a)?;
            match args.get(1) {
                None => Value::Text(location),
                Some(Value::Blank) => number(0.0),
                Some(name) => name.clone(),
            }
        }
        _ => unreachable!(),
    })
}

#[derive(Default)]
struct Joined {
    result: String,
    units: usize,
    locale: Locale,
}

impl Joined {
    fn append(&mut self, value: &Value) -> Scalar<()> {
        let part = scalar::text(value, self.locale)?;
        self.units += part.encode_utf16().take(32768).count();
        if self.units > 32767 {
            return Err(error("#VALUE!"));
        }
        self.result.push_str(&part);
        Ok(())
    }
}

impl Engine<'_> {
    pub(super) fn ordinary(&mut self, name: &str, args: Vec<Operand>) -> Result<Operand> {
        let system = self.model.calculation_settings().date_system;
        let locale = self.locale;
        match name {
            "NA" => Ok(Operand::error("#N/A")),
            "PI" => Ok(Operand::Scalar(number(std::f64::consts::PI))),
            "CONCAT" => self.concat(args),
            _ => self.map_scalars(args, |inputs| {
                apply(name, inputs, system, locale).unwrap_or_else(|e| e)
            }),
        }
    }

    fn concat(&mut self, args: Vec<Operand>) -> Result<Operand> {
        let mut joined = Joined {
            locale: self.locale,
            ..Joined::default()
        };
        for arg in args {
            let next = match arg {
                Operand::Missing => Ok(()),
                Operand::Scalar(value) => joined.append(&value),
                Operand::Array(grid) => grid.values.iter().try_for_each(|v| joined.append(v)),
                Operand::Areas(areas) => {
                    for area in areas {
                        let cells = if Shape::of(area).single() {
                            self.dependency(area)?;
                            vec![start(area)]
                        } else {
                            self.populated(area)?
                        };
                        for cell in cells {
                            if let Err(e) = joined.append(&self.value(cell)?) {
                                return Ok(Operand::Scalar(e));
                            }
                        }
                    }
                    Ok(())
                }
            };
            if let Err(e) = next {
                return Ok(Operand::Scalar(e));
            }
        }
        self.charge(joined.result.len())?;
        Ok(Operand::Scalar(Value::Text(joined.result)))
    }
}
