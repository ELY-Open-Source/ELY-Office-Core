use super::{Engine, EvalError, Operand, Result, Scalar, Value, calendar, error, number, numeric};
use crate::eval::{Shape, start};

pub(super) fn payment(args: &[Value], locale: super::Locale) -> Scalar<Value> {
    let rate = numeric(&args[0], locale)?;
    let periods = numeric(&args[1], locale)?;
    let present = numeric(&args[2], locale)?;
    let future = numeric(args.get(3).unwrap_or(&Value::Blank), locale)?;
    let due = numeric(args.get(4).unwrap_or(&Value::Blank), locale)? != 0.0;
    let timing = if due { 1.0 + rate } else { 1.0 };
    if periods == 0.0 || timing == 0.0 {
        return Err(error("#DIV/0!"));
    }
    if rate == 0.0 {
        return Ok(number(-(present + future) / periods));
    }
    // Discount the smaller term, avoiding overflow on long loans and cancellation near zero.
    let (balance, annuity) = if rate > -1.0 {
        let growth = periods * rate.ln_1p();
        if growth > 0.0 {
            let d = (-growth).exp_m1();
            let balance = if growth < 0.5 {
                (present + future) + future * d
            } else {
                present + future * (-growth).exp()
            };
            (balance, -d)
        } else {
            let d = growth.exp_m1();
            let balance = if growth > -0.5 {
                (present + future) + present * d
            } else {
                future + present * growth.exp()
            };
            (balance, d)
        }
    } else {
        let growth = (1.0 + rate).powf(periods);
        if !growth.is_finite() {
            return Err(error("#NUM!"));
        }
        (present * growth + future, growth - 1.0)
    };
    if annuity == 0.0 {
        return Err(error("#DIV/0!"));
    }
    Ok(number(-balance * (rate / annuity) / timing))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Series {
    Npv,
    Irr,
    Dated,
}

impl Engine<'_> {
    fn flows(
        &mut self,
        arg: Operand,
        kind: Series,
        values: &mut Vec<f64>,
    ) -> Result<Option<Value>> {
        let mut push = |engine: &mut Self, value: Value| -> Result<Option<Value>> {
            match value {
                Value::Number(n) => {
                    engine.charge(size_of::<f64>())?;
                    values.try_reserve(1).map_err(|_| EvalError::Limit)?;
                    values.push(n);
                }
                Value::Error(_) if kind != Series::Npv => return Ok(Some(value)),
                _ if kind == Series::Dated => return Ok(Some(error("#VALUE!"))),
                _ => {}
            }
            Ok(None)
        };
        match arg {
            Operand::Missing => return push(self, Value::Blank),
            Operand::Scalar(value) => return push(self, value),
            Operand::Array(grid) => {
                for value in grid.values {
                    if let Some(err) = push(self, value)? {
                        return Ok(Some(err));
                    }
                }
            }
            Operand::Areas(areas) => {
                for area in areas {
                    if Shape::of(area).single() {
                        self.dependency(area)?;
                        let value = self.value(start(area))?;
                        if let Some(err) = push(self, value)? {
                            return Ok(Some(err));
                        }
                        continue;
                    }
                    let cells = self.populated(area)?;
                    // A blank in a dated series cannot be compacted independently of its partner.
                    if kind == Series::Dated
                        && cells.len() as u64
                            != u64::from(area.row_count) * u64::from(area.column_count)
                    {
                        return Ok(Some(error("#VALUE!")));
                    }
                    for cell in cells {
                        let value = self.value(cell)?;
                        if let Some(err) = push(self, value)? {
                            return Ok(Some(err));
                        }
                    }
                }
            }
        }
        Ok(None)
    }

    pub(super) fn cash_flows(&mut self, name: &str, mut args: Vec<Operand>) -> Result<Operand> {
        let input = match name {
            "NPV" | "XNPV" => args.remove(0),
            "IRR" | "XIRR" => {
                let index = if name == "IRR" { 1 } else { 2 };
                match args.get(index) {
                    None | Some(Operand::Missing) => {
                        args.truncate(index);
                        Operand::Scalar(number(0.1))
                    }
                    Some(_) => args.remove(index),
                }
            }
            _ => return Err(EvalError::Unsupported(name.into())),
        };
        let kind = match name {
            "NPV" => Series::Npv,
            "IRR" => Series::Irr,
            _ => Series::Dated,
        };
        let mut amounts = Vec::new();
        let mut times = Vec::new();
        for (i, arg) in args.into_iter().enumerate() {
            let values = if kind == Series::Dated && i == 1 {
                &mut times
            } else {
                &mut amounts
            };
            if let Some(err) = self.flows(arg, kind, values)? {
                return Ok(Operand::Scalar(err));
            }
        }
        if kind == Series::Dated {
            if amounts.len() != times.len() || times.is_empty() {
                return Ok(Operand::error("#NUM!"));
            }
            let Some(calendar) =
                calendar::Calendar::new(self.model.calculation_settings().date_system)
            else {
                return Ok(Operand::error("#VALUE!"));
            };
            let Some(start) = calendar.day(times[0]) else {
                return Ok(Operand::error("#VALUE!"));
            };
            for t in &mut times {
                let Some(day) = calendar.day(*t) else {
                    return Ok(Operand::error("#VALUE!"));
                };
                if day < start {
                    return Ok(Operand::error("#NUM!"));
                }
                *t = (day - start) as f64 / 365.0;
            }
        }
        if kind != Series::Npv
            && !(amounts.iter().any(|&n| n > 0.0) && amounts.iter().any(|&n| n < 0.0))
        {
            return Ok(Operand::error("#NUM!"));
        }
        let schedule = Schedule::new(&amounts, &times);
        let mut cost = Cost {
            used: 0,
            limit: self.work,
            length: amounts.len(),
        };
        let locale = self.locale;
        let result = self.map_scalars(vec![input], |args| {
            let rate = match numeric(&args[0], locale) {
                Ok(n) => n,
                Err(err) => return err,
            };
            match name {
                "NPV" | "XNPV" => schedule.present(rate, &mut cost),
                "IRR" => schedule.solve(rate, 20, &mut cost),
                _ => schedule.solve(rate, 100, &mut cost),
            }
        })?;
        self.steps(cost.used)?;
        Ok(result)
    }
}

struct Cost {
    used: usize,
    limit: usize,
    length: usize,
}

impl Cost {
    fn pass(&mut self) -> bool {
        self.used = self.used.saturating_add(self.length);
        self.used <= self.limit
    }
}

#[derive(Default)]
struct Sum {
    value: f64,
    lost: f64,
}

impl Sum {
    fn add(&mut self, x: f64) {
        let next = self.value + x;
        self.lost += if self.value.abs() >= x.abs() {
            (self.value - next) + x
        } else {
            (x - next) + self.value
        };
        self.value = next;
    }

    fn total(self) -> f64 {
        self.value + self.lost
    }
}

struct Schedule<'a> {
    amounts: &'a [f64],
    times: &'a [f64],
    first: f64,
    last: f64,
    magnitude: f64,
}

impl<'a> Schedule<'a> {
    fn new(amounts: &'a [f64], times: &'a [f64]) -> Self {
        let mut schedule = Self {
            amounts,
            times,
            first: f64::INFINITY,
            last: f64::NEG_INFINITY,
            magnitude: 0.0,
        };
        for (i, &amount) in amounts.iter().enumerate() {
            if amount != 0.0 {
                let t = schedule.time(i);
                schedule.first = schedule.first.min(t);
                schedule.last = schedule.last.max(t);
                schedule.magnitude = schedule.magnitude.max(amount.abs());
            }
        }
        schedule
    }

    fn time(&self, i: usize) -> f64 {
        self.times.get(i).copied().unwrap_or(i as f64)
    }

    fn present(&self, rate: f64, cost: &mut Cost) -> Value {
        if rate == -1.0 {
            return error("#DIV/0!");
        }
        let regular = self.times.is_empty();
        if !regular && rate < -1.0 || !cost.pass() {
            return error("#NUM!");
        }
        let mut sum = Sum::default();
        let log = rate.ln_1p();
        for (i, &amount) in self.amounts.iter().enumerate() {
            if amount == 0.0 {
                continue;
            }
            let discounted = if rate < -1.0 {
                amount / (1.0 + rate).powi(i as i32 + 1)
            } else {
                let t = if regular {
                    (i + 1) as f64
                } else {
                    self.time(i)
                };
                amount * (-t * log).exp()
            };
            sum.add(discounted);
        }
        number(sum.total())
    }

    fn solve(&self, mut rate: f64, iterations: u32, cost: &mut Cost) -> Value {
        if rate <= -1.0 || self.first >= self.last {
            return error("#NUM!");
        }
        for _ in 0..iterations {
            if !cost.pass() {
                break;
            }
            let log = rate.ln_1p();
            let anchor = if rate < 0.0 { self.last } else { self.first };
            let mut value = Sum::default();
            let mut slope = Sum::default();
            let mut scale = 0.0;
            for (i, &amount) in self.amounts.iter().enumerate() {
                if amount == 0.0 {
                    continue;
                }
                let t = self.time(i);
                // Apply the same factor to both Newton sums to avoid overflow for negative rates.
                let term = (amount / self.magnitude) * ((anchor - t) * log).exp();
                value.add(term);
                slope.add(t * term);
                scale += term.abs();
            }
            let value = value.total();
            let slope = slope.total();
            if scale == 0.0 {
                break;
            }
            if value == 0.0 {
                return number(rate);
            }
            if slope == 0.0 {
                break;
            }
            let step = (value / slope) * (1.0 + rate);
            let next = rate + step;
            if !next.is_finite() {
                break;
            }
            if next > -1.0
                && step.abs() <= 1e-13 * rate.abs().max(1.0)
                && value.abs() <= 1e-13 * scale
            {
                return number(next);
            }
            rate = if next <= -1.0 {
                rate.midpoint(-1.0)
            } else {
                next
            };
            if rate <= -1.0 {
                break;
            }
        }
        error("#NUM!")
    }
}
