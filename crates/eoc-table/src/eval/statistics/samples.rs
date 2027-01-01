//! Measures of one sample.
use super::{Engine, Operand, Result, Scalar, Shape, Value, error, number, numeric, range_error};

/// Which values of a range or array take part besides numbers.
#[derive(Clone, Copy, PartialEq)]
enum Counted {
    Numbers,
    /// Text and logical values of a range, and with the flag also text of an array.
    Values {
        array_text: bool,
    },
}

pub(super) fn sum(values: impl IntoIterator<Item = f64>) -> f64 {
    let (mut total, mut rest) = (0.0_f64, 0.0);
    for n in values {
        let next = total + n;
        rest += if total.abs() >= n.abs() {
            (total - next) + n
        } else {
            (n - next) + total
        };
        total = next;
    }
    if total.is_finite() {
        total + rest
    } else {
        total
    }
}

pub(super) fn mean(items: &[f64]) -> f64 {
    sum(items.iter().copied()) / items.len() as f64
}

fn moment(items: &[f64], power: i32) -> f64 {
    let middle = mean(items);
    sum(items.iter().map(|n| (n - middle).powi(power)))
}

fn overflows(items: &[f64]) -> bool {
    items.iter().map(|n| n * n).sum::<f64>().is_infinite()
}

fn variance(items: &[f64], lost: usize) -> Scalar<f64> {
    if overflows(items) {
        return Err(range_error());
    }
    if items.len() <= lost {
        return Err(error("#DIV/0!"));
    }
    Ok(moment(items, 2) / (items.len() - lost) as f64)
}

fn skewness(items: &[f64], lost: usize) -> Scalar<f64> {
    let n = items.len() as f64;
    let spread = moment(items, 2) / (n - lost as f64);
    if items.len() < 3 || spread == 0.0 || overflows(items) {
        return Err(error("#DIV/0!"));
    }
    let third = moment(items, 3) / spread.powf(1.5);
    Ok(if lost == 0 {
        third / n
    } else {
        third * n / ((n - 1.0) * (n - 2.0))
    })
}

fn kurtosis(items: &[f64]) -> Scalar<f64> {
    let n = items.len() as f64;
    if items.len() < 4 || overflows(items) {
        return Err(error("#DIV/0!"));
    }
    let spread = moment(items, 2) / (n - 1.0);
    if spread == 0.0 {
        return Err(error("#DIV/0!"));
    }
    let (b, c, d) = (n - 1.0, n - 2.0, n - 3.0);
    let scaled = moment(items, 4) / (spread * spread);
    Ok(n * (n + 1.0) / (b * c * d) * scaled - 3.0 * b * b / (c * d))
}

fn measure(name: &str, items: &[f64]) -> Scalar<f64> {
    let positive = items.iter().all(|&n| n > 0.0);
    Ok(match name {
        "AVERAGEA" if items.is_empty() => return Err(error("#DIV/0!")),
        "AVERAGEA" => mean(items),
        "MAXA" => items.iter().copied().reduce(f64::max).unwrap_or(0.0),
        "MINA" => items.iter().copied().reduce(f64::min).unwrap_or(0.0),
        "VARA" => variance(items, 1)?,
        "VARPA" => variance(items, 0)?,
        "STDEVA" => variance(items, 1)?.sqrt(),
        "STDEVPA" => variance(items, 0)?.sqrt(),
        "HARMEAN" if items.is_empty() => return Err(error("#N/A")),
        "HARMEAN" if positive => items.len() as f64 / sum(items.iter().map(|n| 1.0 / n)),
        "GEOMEAN" if positive && !items.is_empty() => {
            (sum(items.iter().map(|n| n.ln())) / items.len() as f64).exp()
        }
        "AVEDEV" if !items.is_empty() => {
            let middle = mean(items);
            sum(items.iter().map(|n| (n - middle).abs())) / items.len() as f64
        }
        "DEVSQ" if !items.is_empty() => moment(items, 2),
        "KURT" => kurtosis(items)?,
        "SKEW" if items.len() > 1 => skewness(items, 1)?,
        "SKEW" => return Err(error("#DIV/0!")),
        "SKEW.P" if !items.is_empty() => skewness(items, 0)?,
        "SKEW.P" => return Err(error("#DIV/0!")),
        _ => return Err(range_error()),
    })
}

impl Engine<'_> {
    /// Typed values convert and fail first. Ranges and arrays give the values that count.
    fn sample(&mut self, args: Vec<Operand>, counted: Counted) -> Result<Scalar<Vec<f64>>> {
        let culture = self.culture;
        for arg in &args {
            if let Operand::Scalar(value) = arg
                && let Err(found) = numeric(value, culture)
            {
                return Ok(Err(found));
            }
        }
        let mut items = Vec::new();
        for arg in args {
            let (values, range) = match arg {
                Operand::Missing => {
                    items.push(0.0);
                    continue;
                }
                Operand::Scalar(value) => {
                    items.extend(numeric(&value, culture));
                    continue;
                }
                Operand::Array(grid) => (grid.values, false),
                Operand::Areas(areas) => {
                    let mut values = Vec::new();
                    for area in areas {
                        for cell in self.populated(area)? {
                            self.charge(size_of::<Value>())?;
                            values.push(self.value(cell)?);
                        }
                    }
                    (values, true)
                }
            };
            self.charge(size_of::<f64>() * values.len())?;
            for value in values {
                match (value, counted) {
                    (Value::Number(n), _) => items.push(n),
                    (found @ Value::Error(_), _) => return Ok(Err(found)),
                    (Value::Boolean(b), Counted::Values { .. }) if range => {
                        items.push(f64::from(u8::from(b)));
                    }
                    (Value::Text(_), Counted::Values { array_text }) if range || array_text => {
                        items.push(0.0);
                    }
                    _ => {}
                }
            }
        }
        Ok(Ok(items))
    }

    pub(super) fn measured(&mut self, name: &str, args: Vec<Operand>) -> Result<Operand> {
        let counted = match name {
            "AVERAGEA" => Counted::Values { array_text: true },
            "MAXA" | "MINA" | "VARA" | "VARPA" | "STDEVA" | "STDEVPA" => {
                Counted::Values { array_text: false }
            }
            _ => Counted::Numbers,
        };
        let items = self.sample(args, counted)?;
        let result = items.and_then(|items| measure(name, &items));
        Ok(Operand::Scalar(result.map_or_else(|e| e, number)))
    }

    /// A list of numbers in one argument: typed values convert, ranges give their numbers.
    pub(super) fn listed(&mut self, arg: Operand) -> Result<Scalar<Vec<f64>>> {
        self.sample(vec![arg], Counted::Numbers)
    }

    pub(super) fn trimmed_mean(&mut self, mut args: Vec<Operand>) -> Result<Operand> {
        let items = self.listed(args.remove(0))?;
        let items = items.map(|mut items| {
            items.sort_unstable_by(f64::total_cmp);
            items
        });
        let culture = self.culture;
        self.map_scalars(args, |values| {
            let result = numeric(&values[0], culture).and_then(|share| {
                let items = items.as_ref().map_err(Clone::clone)?;
                if items.is_empty() || !(0.0..1.0).contains(&share) {
                    return Err(range_error());
                }
                let cut = (items.len() as f64 * share / 2.0) as usize;
                Ok(mean(&items[cut..items.len() - cut]))
            });
            result.map_or_else(|e| e, number)
        })
    }

    pub(super) fn percent_rank(&mut self, name: &str, mut args: Vec<Operand>) -> Result<Operand> {
        let list = args.remove(0);
        let typed = matches!(list, Operand::Scalar(_));
        let items = self.listed(list)?;
        if matches!(args.get(1), Some(Operand::Missing)) {
            args.truncate(1);
        }
        let exclusive = name == "PERCENTRANK.EXC";
        let culture = self.culture;
        self.map_scalars(args, |values| {
            let result = || -> Scalar<f64> {
                let items = match &items {
                    Err(found) if typed => return Err(found.clone()),
                    items => items,
                };
                let x = numeric(&values[0], culture)?;
                let digits = values.get(1).map_or(Ok(3.0), |v| numeric(v, culture))?;
                let items = items.as_ref().map_err(Clone::clone)?;
                percent(items, x, digits.trunc(), exclusive)
            };
            result().map_or_else(|e| e, number)
        })
    }

    /// How many numbers fall up to each limit. Anything but a number is no limit.
    pub(super) fn frequencies(&mut self, mut args: Vec<Operand>) -> Result<Operand> {
        let limits = args.remove(1);
        let data = args.remove(0);
        for arg in [&data, &limits] {
            if let Operand::Scalar(found @ Value::Error(_)) = arg {
                return Ok(Operand::Scalar(found.clone()));
            }
        }
        if matches!(data, Operand::Missing) {
            return Ok(Operand::error("#VALUE!"));
        }
        let items = match self.plain_list(data, true)? {
            Ok(items) => items,
            Err(found) => return Ok(Operand::Scalar(found)),
        };
        let mut limits = self.plain_list(limits, false)?.unwrap_or_default();
        if limits.is_empty() {
            limits.push(0.0);
        }
        let mut order: Vec<usize> = (0..limits.len()).collect();
        order.sort_by(|&a, &b| limits[a].total_cmp(&limits[b]));
        let sorted: Vec<f64> = order.iter().map(|&i| limits[i]).collect();
        let mut counts = vec![0.0; limits.len() + 1];
        for (index, n) in items.into_iter().enumerate() {
            self.batch(index)?;
            // Equal limits count in the first of them.
            let place = sorted.partition_point(|&limit| limit < n);
            counts[order.get(place).copied().unwrap_or(limits.len())] += 1.0;
        }
        let shape = Shape {
            rows: counts.len() as u32,
            columns: 1,
        };
        self.generate(shape, |row, _| number(counts[row as usize]))
    }

    /// The numbers of an argument without any conversion. Errors count only when asked for.
    pub(super) fn plain_list(&mut self, arg: Operand, errors: bool) -> Result<Scalar<Vec<f64>>> {
        let values = match arg {
            Operand::Missing => Vec::new(),
            Operand::Scalar(value) => vec![value],
            Operand::Array(grid) => grid.values,
            Operand::Areas(areas) => {
                let mut values = Vec::new();
                for area in areas {
                    for cell in self.populated(area)? {
                        self.charge(size_of::<Value>())?;
                        values.push(self.value(cell)?);
                    }
                }
                values
            }
        };
        let mut items = Vec::with_capacity(values.len());
        for value in values {
            match value {
                Value::Number(n) => items.push(n),
                Value::Error(_) if errors => return Ok(Err(value)),
                _ => {}
            }
        }
        Ok(Ok(items))
    }
}

fn percent(items: &[f64], x: f64, digits: f64, exclusive: bool) -> Scalar<f64> {
    let below = items.iter().filter(|&&n| n < x).count();
    let equal = items.contains(&x);
    let n = items.len();
    if n == 0 || below == n || below == 0 && !equal {
        return Err(error("#N/A"));
    }
    if digits < 1.0 {
        return Err(range_error());
    }
    if n == 1 {
        return Ok(1.0);
    }
    let mut rank = below as f64;
    if !equal {
        let lower = items
            .iter()
            .copied()
            .filter(|&n| n < x)
            .fold(f64::MIN, f64::max);
        let upper = items
            .iter()
            .copied()
            .filter(|&n| n > x)
            .fold(f64::MAX, f64::min);
        rank += (x - lower) / (upper - lower) - 1.0;
    }
    let share = if exclusive {
        (rank + 1.0) / (n + 1) as f64
    } else {
        rank / (n - 1) as f64
    };
    // Digits are cut, but not because the product misses an integer in its last bit.
    let scale = 10_f64.powi(digits.min(300.0) as i32);
    Ok((share * scale * (1.0 + 1e-15)).floor() / scale)
}
