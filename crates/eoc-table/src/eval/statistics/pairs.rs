//! Measures of two samples whose values belong together by position.
use super::{
    Engine, Operand, Result, Scalar, Shape, Value, error, number, numeric, range_error,
    samples::{mean, sum},
};

/// The values of an argument with their positions. Blank cells are left out.
struct Placed {
    count: u64,
    values: Vec<(u64, Value)>,
}

impl Placed {
    fn error(&self) -> Option<Value> {
        let mut values = self.values.iter().map(|(_, value)| value);
        values.find(|v| matches!(v, Value::Error(_))).cloned()
    }
}

struct Sums {
    count: f64,
    x: f64,
    y: f64,
    xx: f64,
    yy: f64,
    xy: f64,
}

impl Sums {
    fn new(x: &[f64], y: &[f64]) -> Self {
        let (a, b) = (mean(x), mean(y));
        let both = || x.iter().zip(y);
        Self {
            count: x.len() as f64,
            x: a,
            y: b,
            xx: sum(x.iter().map(|n| (n - a) * (n - a))),
            yy: sum(y.iter().map(|n| (n - b) * (n - b))),
            xy: sum(both().map(|(p, q)| (p - a) * (q - b))),
        }
    }

    fn correlation(&self) -> Scalar<f64> {
        if self.xx == 0.0 || self.yy == 0.0 {
            return Err(error("#DIV/0!"));
        }
        Ok(self.xy / self.xx.sqrt() / self.yy.sqrt())
    }

    /// Slope and intercept of y over x.
    fn line(&self) -> Scalar<(f64, f64)> {
        if self.xx == 0.0 {
            return Err(error("#DIV/0!"));
        }
        let slope = self.xy / self.xx;
        Ok((slope, self.y - slope * self.x))
    }
}

fn measure(name: &str, first: &[f64], second: &[f64]) -> Scalar<f64> {
    let both = || first.iter().zip(second);
    match name {
        "SUMX2MY2" => return Ok(sum(both().map(|(x, y)| x * x - y * y))),
        "SUMX2PY2" => return Ok(sum(both().map(|(x, y)| x * x + y * y))),
        "SUMXMY2" => return Ok(sum(both().map(|(x, y)| (x - y) * (x - y)))),
        _ => {}
    }
    // Functions of a line take the dependent values first.
    let sums = match name {
        "SLOPE" | "INTERCEPT" | "STEYX" => Sums::new(second, first),
        _ => Sums::new(first, second),
    };
    Ok(match name {
        "CORREL" | "PEARSON" => sums.correlation()?,
        "RSQ" => sums.correlation()?.powi(2),
        "SLOPE" => sums.line()?.0,
        "INTERCEPT" => sums.line()?.1,
        "STEYX" => {
            let (slope, _) = sums.line()?;
            if sums.count < 3.0 {
                return Err(error("#DIV/0!"));
            }
            ((sums.yy - slope * sums.xy).max(0.0) / (sums.count - 2.0)).sqrt()
        }
        "COVAR" | "COVARIANCE.P" => sums.xy / sums.count,
        "COVARIANCE.S" if sums.count < 2.0 => return Err(error("#DIV/0!")),
        "COVARIANCE.S" => sums.xy / (sums.count - 1.0),
        _ => return Err(range_error()),
    })
}

impl Engine<'_> {
    fn placed(&mut self, arg: Operand) -> Result<Placed> {
        let (count, mut values) = match arg {
            Operand::Scalar(value) => (1, vec![(0, value)]),
            Operand::Array(grid) => (grid.values.len() as u64, (0..).zip(grid.values).collect()),
            Operand::Areas(areas) if areas.len() == 1 => {
                let area = areas[0];
                let columns = u64::from(area.column_count);
                let mut values = Vec::new();
                for cell in self.populated(area)? {
                    self.charge(size_of::<(u64, Value)>())?;
                    let row = u64::from(cell.row - area.first_row);
                    let column = u64::from(cell.column - area.first_column);
                    values.push((row * columns + column, self.value(cell)?));
                }
                (u64::from(area.row_count) * columns, values)
            }
            _ => (1, vec![(0, error("#VALUE!"))]),
        };
        values.retain(|(_, value)| *value != Value::Blank);
        Ok(Placed { count, values })
    }

    /// The numbers that stand at the same place in both arguments.
    pub(super) fn paired(
        &mut self,
        first: Operand,
        second: Operand,
    ) -> Result<Scalar<(Vec<f64>, Vec<f64>)>> {
        for arg in [&first, &second] {
            if let Operand::Scalar(found @ Value::Error(_)) = arg {
                return Ok(Err(found.clone()));
            }
        }
        for arg in [&first, &second] {
            let union = matches!(arg, Operand::Areas(areas) if areas.len() != 1);
            if union || matches!(arg, Operand::Missing) {
                return Ok(Err(error("#VALUE!")));
            }
        }
        let (first, second) = (self.placed(first)?, self.placed(second)?);
        if let Some(found) = first.error().or_else(|| second.error()) {
            return Ok(Err(found));
        }
        if first.count != second.count {
            return Ok(Err(error("#N/A")));
        }
        let mut result = (Vec::new(), Vec::new());
        let mut others = second.values.iter().peekable();
        for (place, value) in &first.values {
            while others.next_if(|(at, _)| at < place).is_some() {}
            if let Some((_, Value::Number(y))) = others.next_if(|(at, _)| at == place)
                && let Value::Number(x) = value
            {
                self.charge(2 * size_of::<f64>())?;
                result.0.push(*x);
                result.1.push(*y);
            }
        }
        Ok(if result.0.is_empty() {
            Err(error("#DIV/0!"))
        } else {
            Ok(result)
        })
    }

    pub(in crate::eval) fn pair_measure(
        &mut self,
        name: &str,
        mut args: Vec<Operand>,
    ) -> Result<Operand> {
        let second = args.remove(1);
        let pairs = self.paired(args.remove(0), second)?;
        let result = pairs.and_then(|(x, y)| measure(name, &x, &y));
        Ok(Operand::Scalar(result.map_or_else(|e| e, number)))
    }

    pub(super) fn forecast(&mut self, mut args: Vec<Operand>) -> Result<Operand> {
        let known_x = args.remove(2);
        let pairs = self.paired(args.remove(1), known_x)?;
        let line = pairs.and_then(|(y, x)| Sums::new(&x, &y).line());
        let culture = self.culture;
        self.map_scalars(args, |values| {
            let result = numeric(&values[0], culture).and_then(|x| {
                let (slope, start) = line.as_ref().map_err(Clone::clone)?;
                Ok(start + slope * x)
            });
            result.map_or_else(|e| e, number)
        })
    }

    pub(super) fn probability(&mut self, args: Vec<Operand>) -> Result<Operand> {
        for arg in &args[..2] {
            if let Operand::Scalar(found @ Value::Error(_)) = arg {
                return Ok(Operand::Scalar(found.clone()));
            }
        }
        let culture = self.culture;
        let mut args = args.into_iter();
        let (Some(points), Some(chances)) = (args.next(), args.next()) else {
            return Ok(Operand::error("#VALUE!"));
        };
        let mut limits = Vec::new();
        for arg in args {
            limits.push(match arg {
                Operand::Missing if limits.len() == 1 => limits[0],
                arg => match numeric(&self.scalar(arg)?, culture) {
                    Ok(limit) => limit,
                    Err(found) => return Ok(Operand::Scalar(found)),
                },
            });
        }
        let (low, high) = (limits[0], limits.last().copied().unwrap_or(limits[0]));
        let result = match self.paired(points, chances)? {
            Err(found) if found == error("#DIV/0!") => Err(range_error()),
            other => other,
        };
        Ok(Operand::Scalar(
            result
                .and_then(|(points, chances)| {
                    let total = sum(chances.iter().copied());
                    if chances.iter().any(|&p| p > 1.0) || (total - 1.0).abs() > 1e-7 {
                        return Err(range_error());
                    }
                    let inside = points.iter().zip(&chances);
                    let inside = inside.filter(|(x, _)| (low..=high).contains(x));
                    Ok(sum(inside.map(|(_, p)| *p)))
                })
                .map_or_else(|e| e, number),
        ))
    }

    /// The share of one sum in another. Typed values convert, an error in a range is #NUM!.
    pub(in crate::eval) fn share(&mut self, args: Vec<Operand>) -> Result<Operand> {
        let culture = self.culture;
        let mut totals = Vec::new();
        for arg in args {
            let single = match &arg {
                Operand::Missing => Some(Value::Blank),
                Operand::Scalar(value) => Some(value.clone()),
                _ => None,
            };
            let total = match single {
                Some(value) => match numeric(&value, culture) {
                    Ok(n) => n,
                    Err(found) => return Ok(Operand::Scalar(found)),
                },
                None => match self.listed(arg)? {
                    Ok(items) => sum(items),
                    Err(_) => f64::NAN,
                },
            };
            totals.push(total);
        }
        if totals.iter().any(|n| n.is_nan()) {
            return Ok(Operand::Scalar(range_error()));
        }
        if totals[1] == 0.0 {
            return Ok(Operand::error("#DIV/0!"));
        }
        Ok(Operand::Scalar(number(totals[0] / totals[1])))
    }

    pub(super) fn common_values(&mut self, args: Vec<Operand>) -> Result<Operand> {
        let items = match self.array_numbers(args)? {
            Ok(items) => items,
            Err(found) => return Ok(Operand::Scalar(found)),
        };
        let mut counts = std::collections::HashMap::new();
        for n in &items {
            *counts.entry(n.to_bits()).or_insert(0_usize) += 1;
        }
        let most = counts.values().copied().max().unwrap_or(0);
        if most < 2 {
            return Ok(Operand::error("#N/A"));
        }
        let mut found: Vec<f64> = Vec::new();
        for n in items {
            if counts.get(&n.to_bits()) == Some(&most) {
                counts.remove(&n.to_bits());
                found.push(n);
            }
        }
        let shape = Shape {
            rows: found.len() as u32,
            columns: 1,
        };
        self.generate(shape, |row, _| number(found[row as usize]))
    }
}
