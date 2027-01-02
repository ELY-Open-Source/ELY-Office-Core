use super::{Engine, EvalError, Operand, Result, Scalar, Value, calendar, error, number, numeric};
use crate::eval::{Shape, start};
use crate::format::DateSystem;

pub(super) fn payment(args: &[Value], culture: super::Culture) -> Scalar<Value> {
    let rate = numeric(&args[0], culture)?;
    let periods = numeric(&args[1], culture)?;
    let present = numeric(&args[2], culture)?;
    let future = numeric(args.get(3).unwrap_or(&Value::Blank), culture)?;
    let due = numeric(args.get(4).unwrap_or(&Value::Blank), culture)? != 0.0;
    let timing = if due { 1.0 + rate } else { 1.0 };
    if periods == 0.0 || rate <= -1.0 {
        return Err(error("#NUM!"));
    }
    if rate == 0.0 {
        return Ok(number(-(present + future) / periods));
    }
    // The order of these operations gives the digits of Excel, also where a discount vanishes.
    let annuity = -(-periods * rate.ln_1p()).exp_m1();
    if annuity == 0.0 {
        return Err(error("#DIV/0!"));
    }
    Ok(number(
        -((present + future) / annuity - future) * (rate / timing),
    ))
}

/// The numbers of an argument in order, with None for each cell that holds no number.
#[derive(Default)]
struct Flows {
    values: Vec<Option<f64>>,
    blanks: usize,
    /// The first cell that holds an error, and the first text that is no number.
    failure: Option<Value>,
    unread: bool,
    array: bool,
}

impl Flows {
    fn numbers(&self) -> Vec<f64> {
        self.values.iter().copied().flatten().collect()
    }
}

impl Engine<'_> {
    /// Text counts as a number only where convert says so.
    fn flows(&mut self, arg: &Operand, convert: bool) -> Result<Flows> {
        let mut flows = Flows {
            array: !matches!(arg, Operand::Areas(_)),
            ..Flows::default()
        };
        let culture = self.culture;
        let push = |engine: &mut Self, flows: &mut Flows, value: Value| -> Result<()> {
            engine.charge(size_of::<Option<f64>>())?;
            flows.values.try_reserve(1).map_err(|_| EvalError::Limit)?;
            flows.values.push(match value {
                Value::Number(n) => Some(n),
                Value::Text(_) if convert => {
                    let number = numeric(&value, culture).ok();
                    flows.unread |= number.is_none();
                    number
                }
                Value::Text(_) => {
                    flows.unread = true;
                    None
                }
                Value::Error(_) => {
                    flows.failure.get_or_insert(value);
                    None
                }
                Value::Blank => {
                    flows.blanks += 1;
                    None
                }
                Value::Boolean(_) => None,
            });
            Ok(())
        };
        match arg {
            Operand::Missing => {}
            Operand::Scalar(value) => push(self, &mut flows, value.clone())?,
            Operand::Array(grid) => {
                for value in &grid.values {
                    push(self, &mut flows, value.clone())?;
                }
            }
            Operand::Areas(areas) => {
                for &area in areas {
                    if Shape::of(area).single() {
                        self.dependency(area)?;
                        let value = self.value(start(area))?;
                        push(self, &mut flows, value)?;
                        continue;
                    }
                    let cells = self.populated(area)?;
                    let blanks = (u64::from(area.row_count) * u64::from(area.column_count))
                        .saturating_sub(cells.len() as u64);
                    for cell in cells {
                        let value = self.value(cell)?;
                        push(self, &mut flows, value)?;
                    }
                    flows.blanks += blanks as usize;
                }
            }
        }
        Ok(flows)
    }

    pub(super) fn cash_flows(&mut self, name: &str, args: Vec<Operand>) -> Result<Operand> {
        match name {
            "NPV" => self.net_present(args),
            "IRR" => self.internal_rate(args),
            "XNPV" => self.dated_present(args),
            "XIRR" => self.dated_rate(args),
            _ => Err(EvalError::Unsupported(name.into())),
        }
    }

    fn net_present(&mut self, args: Vec<Operand>) -> Result<Operand> {
        let culture = self.culture;
        let mut args = args.into_iter();
        let rate = args.next().ok_or(EvalError::Limit)?;
        if let Operand::Scalar(value @ (Value::Error(_) | Value::Text(_))) = &rate
            && let Err(error) = numeric(value, culture)
        {
            return Ok(Operand::Scalar(error));
        }
        let rate = self.materialize(rate)?;
        if let [value] = rate.values.as_slice()
            && let Err(error) = numeric(value, culture)
        {
            return Ok(Operand::Scalar(error));
        }
        let args: Vec<Operand> = args.collect();
        // A value typed as an argument is converted, and fails before any range is read.
        let mut typed = Vec::with_capacity(args.len());
        for arg in &args {
            typed.push(match arg {
                Operand::Missing => Some(0.0),
                Operand::Scalar(value) => match numeric(value, culture) {
                    Ok(number) => Some(number),
                    Err(error) => return Ok(Operand::Scalar(error)),
                },
                _ => None,
            });
        }
        let mut amounts = Vec::new();
        for (arg, typed) in args.iter().zip(typed) {
            if let Some(number) = typed {
                amounts.push(number);
                continue;
            }
            let flows = self.flows(arg, false)?;
            if let Some(error) = flows.failure {
                return Ok(Operand::Scalar(error));
            }
            amounts.extend(flows.numbers());
        }
        self.steps(amounts.len().saturating_mul(rate.values.len()))?;
        self.map_scalars(vec![Operand::Array(rate)], |rate| {
            numeric(&rate[0], culture).map_or_else(|e| e, |rate| net_present(rate, &amounts))
        })
    }

    fn internal_rate(&mut self, args: Vec<Operand>) -> Result<Operand> {
        let culture = self.culture;
        let mut args = args.into_iter();
        let data = args.next().ok_or(EvalError::Limit)?;
        match &data {
            Operand::Missing => return Ok(Operand::error("#VALUE!")),
            Operand::Scalar(Value::Error(_)) => return Ok(data),
            _ => {}
        }
        // An omitted guess is zero, an absent one 10 %.
        let guess = args.next().unwrap_or(Operand::Scalar(number(0.1)));
        let flows = self.flows(&data, false)?;
        let amounts = flows.numbers();
        let failed = flows.failure.is_some();
        self.steps(amounts.len().saturating_mul(4 * IRR_STEPS))?;
        self.map_scalars(vec![guess], |guess| {
            let guess = match numeric(&guess[0], culture) {
                Ok(guess) => guess,
                Err(error) => return error,
            };
            if failed || guess <= -1.0 {
                return error("#VALUE!");
            }
            if !changes_sign(&amounts) {
                return error("#NUM!");
            }
            internal(&amounts, guess)
                .or_else(|| internal(&amounts, IRR_RETRY))
                .map_or_else(|| error("#NUM!"), number)
        })
    }

    /// Whether a single argument is a logical value or a text without a number, which XNPV and XIRR refuse.
    fn is_wrong_list(&mut self, arg: &Operand) -> Result<bool> {
        let shape = arg.shape();
        if let Operand::Scalar(Value::Boolean(_)) = arg {
            return Ok(true);
        }
        if (shape.rows, shape.columns) != (1, 1) {
            return Ok(false);
        }
        let value = self.scalar(arg.clone())?;
        Ok(matches!(value, Value::Text(_)) && numeric(&value, self.culture).is_err())
    }

    fn dated_present(&mut self, args: Vec<Operand>) -> Result<Operand> {
        let [rate, values, days]: [Operand; 3] = args.try_into().map_err(|_| EvalError::Limit)?;
        let invalid = |code: &str| Ok(Operand::error(code));
        if matches!(rate, Operand::Missing) {
            return invalid("#N/A");
        }
        let rate = match super::plain(&self.scalar(rate)?, self.culture) {
            Ok(rate) if rate > 0.0 => rate,
            Ok(_) => return invalid("#NUM!"),
            Err(error) => return Ok(Operand::Scalar(error)),
        };
        for arg in [&values, &days] {
            match arg {
                Operand::Scalar(Value::Error(_)) => return Ok(arg.clone()),
                Operand::Missing => return invalid("#N/A"),
                _ => {}
            }
        }
        if self.is_wrong_list(&values)? || self.is_wrong_list(&days)? {
            return invalid("#VALUE!");
        }
        let amounts = self.flows(&values, false)?;
        let dates = self.flows(&days, false)?;
        let size = |operand: &Operand| {
            let shape = operand.shape();
            u64::from(shape.rows) * u64::from(shape.columns)
        };
        if size(&values) != size(&days) {
            return invalid("#NUM!");
        }
        let excel = !matches!(self.culture.system, DateSystem::Odf { .. });
        let early = excel && dates.numbers().iter().any(|&day| day < 1.0);
        if early && dates.array {
            return invalid("#NUM!");
        }
        let failure = amounts.failure.clone().or_else(|| dates.failure.clone());
        if failure.is_none() && amounts.numbers().is_empty() && amounts.blanks > 0 {
            return invalid("#VALUE!");
        }
        if early {
            return invalid("#NUM!");
        }
        if let Some(error) = failure {
            return Ok(Operand::Scalar(error));
        }
        if !dates.array && (dates.unread || dates.blanks > 0) {
            return invalid("#VALUE!");
        }
        let (flows, times) = (amounts.numbers(), dates.numbers());
        if flows.len() != times.len() {
            return invalid("#NUM!");
        }
        if times.is_empty() {
            return invalid("#VALUE!");
        }
        let Some(times) = self.years(&times) else {
            return invalid("#NUM!");
        };
        if times.iter().any(|&time| time < 0.0) {
            return invalid("#NUM!");
        }
        self.steps(flows.len())?;
        Ok(Operand::Scalar(number(discounted(&flows, &times, rate))))
    }

    /// Whole days from the first date, in years of 365 days.
    fn years(&self, dates: &[f64]) -> Option<Vec<f64>> {
        let calendar = calendar::Calendar::new(self.culture.system)?;
        let first = calendar.day(*dates.first()?)?;
        dates
            .iter()
            .map(|&date| Some((calendar.day(date)? - first) as f64 / 365.0))
            .collect()
    }

    fn dated_rate(&mut self, args: Vec<Operand>) -> Result<Operand> {
        let invalid = |code: &str| Ok(Operand::error(code));
        let mut args = args.into_iter();
        let values = args.next().ok_or(EvalError::Limit)?;
        let days = args.next().ok_or(EvalError::Limit)?;
        let guess = match args.next() {
            None | Some(Operand::Missing) => 0.1,
            Some(guess) => match super::plain(&self.scalar(guess)?, self.culture) {
                Ok(guess) => guess,
                Err(error) => return Ok(Operand::Scalar(error)),
            },
        };
        for arg in [&values, &days] {
            match arg {
                Operand::Scalar(Value::Error(_)) => return Ok(arg.clone()),
                Operand::Missing => return invalid("#N/A"),
                _ => {}
            }
        }
        let size = |operand: &Operand| {
            let shape = operand.shape();
            u64::from(shape.rows) * u64::from(shape.columns)
        };
        if size(&values) == 1 && size(&days) == 1 {
            return invalid("#N/A");
        }
        if self.is_wrong_list(&values)? || self.is_wrong_list(&days)? {
            return invalid("#VALUE!");
        }
        let excel = !matches!(self.culture.system, DateSystem::Odf { .. });
        let amounts = self.flows(&values, true)?;
        let dates = self.flows(&days, true)?;
        if size(&values) != size(&days) || excel && dates.numbers().iter().any(|&day| day < 0.0) {
            return invalid("#NUM!");
        }
        if let Some(error) = amounts.failure.clone().or_else(|| dates.failure.clone()) {
            return Ok(Operand::Scalar(error));
        }
        if amounts.unread || dates.unread {
            return invalid("#VALUE!");
        }
        let filled = |values: Vec<Option<f64>>, blanks: usize| {
            let mut values: Vec<f64> = values.into_iter().map(|n| n.unwrap_or(0.0)).collect();
            values.resize(values.len() + blanks, 0.0);
            values
        };
        // A blank or logical value is zero. Its place matters only when both sides have a number.
        if amounts.blanks + dates.blanks > 0 && changes_sign(&amounts.numbers()) {
            return invalid("#VALUE!");
        }
        let (amounts, dates) = (
            filled(amounts.values, amounts.blanks),
            filled(dates.values, dates.blanks),
        );
        if dates.is_empty() {
            return invalid("#VALUE!");
        }
        let Some(times) = self.years(&dates) else {
            return invalid("#NUM!");
        };
        if guess <= -1.0 || !changes_sign(&amounts) {
            return invalid("#NUM!");
        }
        self.steps(amounts.len().saturating_mul(XIRR_STEPS))?;
        Ok(Operand::Scalar(
            dated(&amounts, &times, guess).map_or_else(|| error("#NUM!"), number),
        ))
    }
}

fn changes_sign(amounts: &[f64]) -> bool {
    amounts.iter().any(|&n| n > 0.0) && amounts.iter().any(|&n| n < 0.0)
}

fn net_present(rate: f64, amounts: &[f64]) -> Value {
    if rate == -1.0 {
        return error("#DIV/0!");
    }
    let mut sum = 0.0;
    let log = rate.ln_1p();
    for (i, &amount) in amounts.iter().enumerate() {
        if amount == 0.0 {
            continue;
        }
        let time = (i + 1) as f64;
        sum += if rate < -1.0 {
            amount / (1.0 + rate).powi(i as i32 + 1)
        } else {
            amount * (-time * log).exp()
        };
    }
    number(sum)
}

const IRR_STEPS: usize = 20;
const IRR_TOLERANCE: f64 = 1e-7;
/// The second guess when the first one leads nowhere, fitted to the rates that Excel still finds.
const IRR_RETRY: f64 = -0.416;

/// The value that Excel still takes for zero once its steps are used up.
const IRR_REST: f64 = 1e-6;

/// The secant method on the discount factor. Order of operations, steps and tolerances are fitted to Excel.
fn internal(amounts: &[f64], guess: f64) -> Option<f64> {
    let present = |factor: f64| {
        let growth = 1.0 + (1.0 / factor - 1.0);
        let mut power = 1.0;
        let mut sum = 0.0;
        for amount in amounts {
            sum += amount / power;
            power *= growth;
        }
        sum
    };
    let mut last = 1.0 / (1.0 + guess);
    let mut old = present(last);
    let mut factor = last + if old > 0.0 { 0.001 } else { -0.001 };
    let mut value = present(factor);
    let mut step = f64::INFINITY;
    let mut limit = IRR_REST;
    for _ in 0..IRR_STEPS {
        if value == old {
            break;
        }
        // This form of the secant meets a rate of exactly zero.
        let next = (last * value - factor * old) / (value - old);
        step = next - factor;
        last = factor;
        old = value;
        factor = next;
        value = present(factor);
        if !value.is_finite() || !factor.is_finite() {
            return None;
        }
        if value == 0.0 || step.abs() < IRR_TOLERANCE && value.abs() < IRR_TOLERANCE {
            step = 0.0;
            limit = f64::INFINITY;
            break;
        }
    }
    // A factor below the tolerance cannot be told from zero.
    let settled = step.abs() < IRR_TOLERANCE && value.abs() < limit;
    (settled && factor > IRR_TOLERANCE).then_some(1.0 / factor - 1.0)
}

fn discounted(amounts: &[f64], times: &[f64], rate: f64) -> f64 {
    amounts
        .iter()
        .zip(times)
        .map(|(amount, &time)| amount / (1.0 + rate).powf(time))
        .sum()
}

const XIRR_STEPS: usize = 300;
const DOUBLINGS: usize = 75;
const HALVINGS: usize = 40;
/// Excel starts from this rate when the guess is zero.
const XIRR_START: f64 = 1e-5;

/// Bracket the rate on the side that the value at the guess points to, then halve the bracket.
fn dated(amounts: &[f64], times: &[f64], guess: f64) -> Option<f64> {
    let value = |rate: f64| Some(discounted(amounts, times, rate)).filter(|v| v.is_finite());
    let guess = if guess == 0.0 { XIRR_START } else { guess };
    let mut near = guess;
    let mut at_near = value(near)?;
    let upward = at_near != 0.0 && (at_near > 0.0) == (amounts[0] < 0.0);
    let mut lower = -guess.abs();
    for step in 0..if upward { DOUBLINGS } else { HALVINGS } {
        let far = if upward {
            if guess > 0.0 { near * 2.0 } else { near / 2.0 }
        } else if guess > 0.0 && step == 0 {
            0.0
        } else {
            if step > usize::from(guess > 0.0) || guess < 0.0 {
                lower = (lower - 1.0) / 2.0;
            }
            lower
        };
        let at_far = value(far)?;
        if at_far * at_near <= 0.0 {
            let limit = 2e-8 * amounts[0].abs();
            let (low, high) = (near.min(far), near.max(far));
            return halve(value, (low, high), limit);
        }
        near = far;
        at_near = at_far;
    }
    None
}

fn halve(
    value: impl Fn(f64) -> Option<f64>,
    (mut low, mut high): (f64, f64),
    limit: f64,
) -> Option<f64> {
    let at_low = value(low)?;
    for _ in 0..200 {
        let middle = low.midpoint(high);
        let found = value(middle)?;
        let width = 5e-9 * (1.0 + low.abs() + high.abs());
        if (high - low) / 2.0 < width && found.abs() < limit {
            return Some(middle);
        }
        if found * at_low > 0.0 {
            low = middle;
        } else {
            high = middle;
        }
    }
    None
}
