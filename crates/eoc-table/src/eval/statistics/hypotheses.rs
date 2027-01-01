//! Tests that compare samples with each other or with an expectation.
use super::{
    Engine, Operand, Result, Scalar, Value, error, number, numeric, range_error,
    samples::{mean, sum},
    tails,
};

fn no_result() -> Value {
    error("#DIV/0!")
}

fn variance(items: &[f64]) -> f64 {
    let middle = mean(items);
    sum(items.iter().map(|n| (n - middle).powi(2))) / (items.len() as f64 - 1.0)
}

fn equal_spread(first: &[f64], second: &[f64]) -> Scalar<f64> {
    if first.len() < 2 || second.len() < 2 {
        return Err(no_result());
    }
    let (a, b) = (variance(first), variance(second));
    if a == 0.0 || b == 0.0 {
        return Err(no_result());
    }
    let (below, above) = tails::ratio(a / b, first.len() as f64 - 1.0, second.len() as f64 - 1.0);
    Ok((2.0 * below.min(above)).min(1.0))
}

fn of_differences(pairs: &(Vec<f64>, Vec<f64>)) -> Scalar<(f64, f64)> {
    let gaps: Vec<f64> = pairs.0.iter().zip(&pairs.1).map(|(x, y)| x - y).collect();
    let count = gaps.len() as f64;
    if gaps.len() < 2 || variance(&gaps) == 0.0 {
        return Err(no_result());
    }
    Ok((mean(&gaps) / (variance(&gaps) / count).sqrt(), count - 1.0))
}

/// The score of two separate samples and its degrees of freedom.
fn of_samples(first: &[f64], second: &[f64], same_spread: bool) -> Scalar<(f64, f64)> {
    if first.len() < 2 || second.len() < 2 {
        return Err(no_result());
    }
    let (n, m) = (first.len() as f64, second.len() as f64);
    let (a, b) = (variance(first), variance(second));
    let (error, freedom) = if same_spread {
        let freedom = n + m - 2.0;
        let pooled = ((n - 1.0) * a + (m - 1.0) * b) / freedom;
        (pooled * (1.0 / n + 1.0 / m), freedom)
    } else {
        let (a, b) = (a / n, b / m);
        let all = a + b;
        (all, all * all / (a * a / (n - 1.0) + b * b / (m - 1.0)))
    };
    if error == 0.0 {
        return Err(no_result());
    }
    Ok(((mean(first) - mean(second)) / error.sqrt(), freedom))
}

impl Engine<'_> {
    /// An error, nothing or a union in place of a sample.
    fn refused_sample(args: &[Operand]) -> Option<Value> {
        let found = args.iter().find_map(|arg| match arg {
            Operand::Scalar(found @ Value::Error(_)) => Some(found.clone()),
            _ => None,
        });
        found.or_else(|| {
            let refused = args.iter().any(|arg| match arg {
                Operand::Missing => true,
                Operand::Areas(areas) => areas.len() != 1,
                _ => false,
            });
            refused.then(|| error("#VALUE!"))
        })
    }

    pub(super) fn spread_test(&mut self, mut args: Vec<Operand>) -> Result<Operand> {
        if let Some(found) = Self::refused_sample(&args) {
            return Ok(Operand::Scalar(found));
        }
        let second = args.remove(1);
        let first = self.plain_list(args.remove(0), true)?;
        let second = self.plain_list(second, true)?;
        let result = first.and_then(|first| equal_spread(&first, &second?));
        Ok(Operand::Scalar(result.map_or_else(|e| e, number)))
    }

    pub(super) fn student_test(&mut self, mut args: Vec<Operand>) -> Result<Operand> {
        let refused = Self::refused_sample(&args[..2]);
        let options = args.split_off(2);
        if let Some(found) = refused {
            return self.map_scalars(options, |_| found.clone());
        }
        let second = args.remove(1);
        let first = args.remove(0);
        let separate = (
            self.plain_list(first.clone(), true)?,
            self.plain_list(second.clone(), true)?,
        );
        let pairs = self.paired(first, second)?;
        let culture = self.culture;
        self.map_scalars(options, |values| {
            let result = || -> Scalar<f64> {
                let sides = numeric(&values[0], culture)?.trunc();
                let kind = numeric(&values[1], culture)?.trunc();
                if sides != 1.0 && sides != 2.0 {
                    return Err(range_error());
                }
                let (score, freedom) = if kind == 1.0 {
                    of_differences(pairs.as_ref().map_err(Clone::clone)?)?
                } else if kind == 2.0 || kind == 3.0 {
                    let first = separate.0.as_ref().map_err(Clone::clone)?;
                    let second = separate.1.as_ref().map_err(Clone::clone)?;
                    of_samples(first, second, kind == 2.0)?
                } else {
                    return Err(range_error());
                };
                Ok(sides * tails::student(score, freedom))
            };
            result().map_or_else(|e| e, number)
        })
    }

    pub(super) fn expectation_test(&mut self, mut args: Vec<Operand>) -> Result<Operand> {
        if let Some(found) = Self::refused_sample(&args) {
            return Ok(Operand::Scalar(found));
        }
        let shape = args[0].shape();
        let single = args.iter().all(|arg| arg.shape().single());
        let second = args.remove(1);
        let pairs = match self.paired(args.remove(0), second)? {
            Err(found) if single && found == no_result() => Err(error("#N/A")),
            Ok(_) if single => Err(error("#N/A")),
            other => other,
        };
        let result = pairs.and_then(|(actual, expected)| {
            if expected.contains(&0.0) {
                return Err(no_result());
            }
            let parts = actual.iter().zip(&expected);
            let score = sum(parts.map(|(a, e)| (a - e).powi(2) / e));
            if score < 0.0 {
                return Err(range_error());
            }
            let (rows, columns) = (f64::from(shape.rows), f64::from(shape.columns));
            let freedom = if shape.rows > 1 && shape.columns > 1 {
                (rows - 1.0) * (columns - 1.0)
            } else {
                rows * columns - 1.0
            };
            Ok(tails::gamma(freedom / 2.0, score / 2.0).1)
        });
        Ok(Operand::Scalar(result.map_or_else(|e| e, number)))
    }

    pub(super) fn mean_test(&mut self, mut args: Vec<Operand>) -> Result<Operand> {
        let list = args.remove(0);
        let typed = matches!(list, Operand::Scalar(_));
        let items = self.listed(list)?;
        if let (Err(found), true) = (&items, typed) {
            return Ok(Operand::Scalar(found.clone()));
        }
        let mut options = Vec::new();
        for arg in args {
            match numeric(&self.scalar(arg)?, self.culture) {
                Ok(n) => options.push(n),
                Err(found) => return Ok(Operand::Scalar(found)),
            }
        }
        let result = items.and_then(|items| {
            if items.is_empty() {
                return Err(error("#N/A"));
            }
            if items.len() < 2 {
                return Err(no_result());
            }
            let spread = match options.get(1) {
                Some(&spread) => spread,
                None => variance(&items).sqrt(),
            };
            if options.len() < 2 && spread == 0.0 {
                return Err(no_result());
            }
            if spread <= 0.0 || !spread.is_finite() {
                return Err(range_error());
            }
            let score = (mean(&items) - options[0]) / (spread / (items.len() as f64).sqrt());
            Ok(tails::normal(-score))
        });
        Ok(Operand::Scalar(result.map_or_else(|e| e, number)))
    }
}
