use eoc_model::halves;

use super::{Engine, Grid, Operand, Result, Shape, Value, scalar, start};
use crate::format::{Culture, display, round_number};
use scalar::{Scalar, error, number};

/// MOD gives up from this quotient on.
const MOD_LIMIT: f64 = 1.1259e12;

fn apply(name: &str, args: &[Value], culture: Culture) -> Scalar<Value> {
    let a = &args[0];
    let numeric = |v: &Value| scalar::numeric(v, culture);
    let text = |v: &Value| scalar::text(v, culture);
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
            if (x / y).abs() >= MOD_LIMIT {
                return Err(error("#NUM!"));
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
        "LEN" => number(halves::count(&text(a)?, culture.characters) as f64),
        "LEFT" => {
            let mut s = text(a)?;
            let length = args.get(1).map(numeric).transpose()?.unwrap_or(1.0);
            if length < 0.0 {
                return Err(error("#VALUE!"));
            }
            if halves::has_halves(&s) {
                let letters = halves::letters(&s, true);
                s = halves::from_letters(&letters[..letters.len().min(length as usize)]);
            } else if let Some((end, _)) = s.char_indices().nth(length as usize) {
                s.truncate(end);
            }
            Value::Text(s)
        }
        "TEXT" => {
            let value = match a {
                Value::Text(_) => match numeric(a) {
                    Ok(n) => Value::Number(n),
                    Err(_) => a.clone(),
                },
                Value::Blank => Value::Number(0.0),
                Value::Error(_) => return Err(a.clone()),
                _ => a.clone(),
            };
            let code = text(&args[1])?;
            // An empty code shows nothing but the sign.
            if code.is_empty()
                && let Value::Number(n) = value
            {
                return Ok(Value::Text(if n < 0.0 { "-" } else { "" }.into()));
            }
            let formatted = display(&value, &code, culture.locale, culture.system)
                .map_err(|_| error("#VALUE!"))?;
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
    culture: Culture,
}

impl Joined {
    fn append(&mut self, value: &Value) -> Scalar<()> {
        let part = scalar::text(value, self.culture)?;
        self.units += halves::count(&part, false);
        if self.units > 32767 {
            return Err(error("#VALUE!"));
        }
        self.result.push_str(&part);
        Ok(())
    }
}

impl Engine<'_> {
    pub(super) fn ordinary(&mut self, name: &str, args: Vec<Operand>) -> Result<Operand> {
        let culture = self.culture;
        match name {
            "NA" => Ok(Operand::error("#N/A")),
            "PI" => Ok(Operand::Scalar(number(std::f64::consts::PI))),
            "CONCAT" => self.concat(args),
            // One link shows every name. Several links, or an error, show the first name only.
            "HYPERLINK" => {
                let mut args = args;
                let link = match args.remove(0) {
                    Operand::Missing => Grid::one(Value::Blank),
                    link => self.materialize(link)?,
                };
                if (!link.shape.single() || matches!(link.values[0], Value::Error(_)))
                    && let Some(name) = args.get_mut(0)
                    && !matches!(name, Operand::Missing)
                {
                    *name = Operand::Scalar(self.selected(name, 0, 0)?);
                }
                args.insert(0, link.result());
                self.map_scalars(args, |inputs| {
                    apply("HYPERLINK", inputs, culture).unwrap_or_else(|e| e)
                })
            }
            _ => self.map_scalars(args, |inputs| {
                apply(name, inputs, culture).unwrap_or_else(|e| e)
            }),
        }
    }

    fn concat(&mut self, args: Vec<Operand>) -> Result<Operand> {
        if let Some(error) = args
            .iter()
            .find(|arg| matches!(arg, Operand::Scalar(Value::Error(_))))
        {
            return Ok(error.clone());
        }
        let mut joined = Joined {
            culture: self.culture,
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
        Ok(Operand::Scalar(Value::Text(halves::join(joined.result))))
    }
}
