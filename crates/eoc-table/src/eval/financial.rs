//! Financial functions. Limits and conversions follow Excel's own answers.
use super::{
    Engine, EvalError, Operand, Result, Shape, Value,
    scalar::{self, Scalar, error, number, numeric},
    signature::Signature,
    special::plain,
};
use crate::format::Culture;
use crate::formula::Parameter::*;
use days::{Basis as DayCount, Coupon, Days};
use depreciation::Asset;
use discount::Term;
use odd::Terms;

mod annuity;
mod bond;
mod days;
mod depreciation;
mod discount;
mod odd;

pub(super) const SIGNATURES: &[Signature] = &[
    Signature::new(
        "ACCRINT",
        &[
            Issue,
            FirstInterest,
            Settlement,
            Rate,
            Par,
            Frequency,
            Basis,
            SinceIssue,
        ],
        6,
    ),
    Signature::new("ACCRINTM", &[Issue, Settlement, Rate, Par, Basis], 4),
    Signature::new(
        "AMORDEGRC",
        &[
            Cost,
            PurchaseDate,
            FirstPeriodEnd,
            Salvage,
            Period,
            Rate,
            Basis,
        ],
        6,
    ),
    Signature::new(
        "AMORLINC",
        &[
            Cost,
            PurchaseDate,
            FirstPeriodEnd,
            Salvage,
            Period,
            Rate,
            Basis,
        ],
        6,
    ),
    Signature::new("COUPDAYBS", &[Settlement, Maturity, Frequency, Basis], 3),
    Signature::new("COUPDAYS", &[Settlement, Maturity, Frequency, Basis], 3),
    Signature::new("COUPDAYSNC", &[Settlement, Maturity, Frequency, Basis], 3),
    Signature::new("COUPNCD", &[Settlement, Maturity, Frequency, Basis], 3),
    Signature::new("COUPNUM", &[Settlement, Maturity, Frequency, Basis], 3),
    Signature::new("COUPPCD", &[Settlement, Maturity, Frequency, Basis], 3),
    Signature::new(
        "CUMIPMT",
        &[Rate, Periods, PresentValue, Start, End, PaymentType],
        6,
    ),
    Signature::new(
        "CUMPRINC",
        &[Rate, Periods, PresentValue, Start, End, PaymentType],
        6,
    ),
    Signature::new("DB", &[Cost, Salvage, Life, Period, FirstMonths], 4),
    Signature::new("DDB", &[Cost, Salvage, Life, Period, Factor], 4),
    Signature::new("DISC", &[Settlement, Maturity, Price, Redemption, Basis], 4),
    Signature::new("DOLLARDE", &[Price, Fraction], 2),
    Signature::new("DOLLARFR", &[Price, Fraction], 2),
    Signature::new(
        "DURATION",
        &[Settlement, Maturity, Rate, Yield, Frequency, Basis],
        5,
    ),
    Signature::new("EFFECT", &[Rate, PeriodsPerYear], 2),
    Signature::new(
        "FV",
        &[Rate, Periods, Payment, PresentValue, PaymentType],
        3,
    ),
    Signature::new("FVSCHEDULE", &[PresentValue, Rates], 2),
    Signature::new(
        "INTRATE",
        &[Settlement, Maturity, Price, Redemption, Basis],
        4,
    ),
    Signature::new(
        "IPMT",
        &[
            Rate,
            Period,
            Periods,
            PresentValue,
            FutureValue,
            PaymentType,
        ],
        4,
    ),
    Signature::new("ISPMT", &[Rate, Period, Periods, PresentValue], 4),
    Signature::new(
        "MDURATION",
        &[Settlement, Maturity, Rate, Yield, Frequency, Basis],
        5,
    ),
    Signature::new("MIRR", &[CashFlows, Rate, ReinvestmentRate], 3),
    Signature::new("NOMINAL", &[Rate, PeriodsPerYear], 2),
    Signature::new(
        "NPER",
        &[Rate, Payment, PresentValue, FutureValue, PaymentType],
        3,
    ),
    Signature::new(
        "ODDFPRICE",
        &[
            Settlement,
            Maturity,
            Issue,
            FirstInterest,
            Rate,
            Yield,
            Redemption,
            Frequency,
            Basis,
        ],
        8,
    ),
    Signature::new(
        "ODDFYIELD",
        &[
            Settlement,
            Maturity,
            Issue,
            FirstInterest,
            Rate,
            Price,
            Redemption,
            Frequency,
            Basis,
        ],
        8,
    ),
    Signature::new(
        "ODDLPRICE",
        &[
            Settlement,
            Maturity,
            LastInterest,
            Rate,
            Yield,
            Redemption,
            Frequency,
            Basis,
        ],
        7,
    ),
    Signature::new(
        "ODDLYIELD",
        &[
            Settlement,
            Maturity,
            LastInterest,
            Rate,
            Price,
            Redemption,
            Frequency,
            Basis,
        ],
        7,
    ),
    Signature::new("PDURATION", &[Rate, PresentValue, FutureValue], 3),
    Signature::new(
        "PPMT",
        &[
            Rate,
            Period,
            Periods,
            PresentValue,
            FutureValue,
            PaymentType,
        ],
        4,
    ),
    Signature::new(
        "PRICE",
        &[
            Settlement, Maturity, Rate, Yield, Redemption, Frequency, Basis,
        ],
        6,
    ),
    Signature::new(
        "PRICEDISC",
        &[Settlement, Maturity, DiscountRate, Redemption, Basis],
        4,
    ),
    Signature::new(
        "PRICEMAT",
        &[Settlement, Maturity, Issue, Rate, Yield, Basis],
        5,
    ),
    Signature::new("PV", &[Rate, Periods, Payment, FutureValue, PaymentType], 3),
    Signature::new(
        "RATE",
        &[
            Periods,
            Payment,
            PresentValue,
            FutureValue,
            PaymentType,
            Guess,
        ],
        3,
    ),
    Signature::new(
        "RECEIVED",
        &[Settlement, Maturity, Price, DiscountRate, Basis],
        4,
    ),
    Signature::new("RRI", &[Periods, PresentValue, FutureValue], 3),
    Signature::new("SLN", &[Cost, Salvage, Life], 3),
    Signature::new("SYD", &[Cost, Salvage, Life, Period], 4),
    Signature::new("TBILLEQ", &[Settlement, Maturity, DiscountRate], 3),
    Signature::new("TBILLPRICE", &[Settlement, Maturity, DiscountRate], 3),
    Signature::new("TBILLYIELD", &[Settlement, Maturity, Price], 3),
    Signature::new(
        "VDB",
        &[Cost, Salvage, Life, Start, End, Factor, NoSwitch],
        5,
    ),
    Signature::new(
        "YIELD",
        &[
            Settlement, Maturity, Rate, Price, Redemption, Frequency, Basis,
        ],
        6,
    ),
    Signature::new(
        "YIELDDISC",
        &[Settlement, Maturity, Price, Redemption, Basis],
        4,
    ),
    Signature::new(
        "YIELDMAT",
        &[Settlement, Maturity, Issue, Rate, Price, Basis],
        5,
    ),
];

fn invalid() -> Value {
    error("#NUM!")
}

fn divided(x: f64, y: f64) -> Scalar<f64> {
    if y == 0.0 {
        return Err(error("#DIV/0!"));
    }
    Ok(x / y)
}

/// The arguments in order as numbers, with a default for each one that was not given.
fn read<const N: usize>(
    args: &[Value],
    defaults: [f64; N],
    culture: Culture,
    convert: fn(&Value, Culture) -> Scalar<f64>,
) -> Scalar<[f64; N]> {
    let mut numbers = defaults;
    for (slot, value) in numbers.iter_mut().zip(args) {
        *slot = convert(value, culture)?;
    }
    Ok(numbers)
}

fn apply(name: &str, args: &[Value], culture: Culture) -> Scalar<f64> {
    macro_rules! take {
        ($($default:expr),+) => { read(args, [$($default),+], culture, numeric)? };
    }
    match name {
        "DB" => depreciation::fixed(take!(0.0, 0.0, 0.0, 0.0, 12.0)),
        "DDB" => depreciation::double(take!(0.0, 0.0, 0.0, 0.0, 2.0)),
        "FV" => annuity::future_value(take!(0.0, 0.0, 0.0, 0.0, 0.0)),
        "IPMT" | "PPMT" => annuity::part(name == "PPMT", take!(0.0, 0.0, 0.0, 0.0, 0.0, 0.0)),
        "ISPMT" => annuity::level_interest(take!(0.0, 0.0, 0.0, 0.0)),
        "NPER" => annuity::periods(take!(0.0, 0.0, 0.0, 0.0, 0.0)),
        "PDURATION" => {
            let [rate, present, future] = take!(0.0, 0.0, 0.0);
            annuity::duration(rate, present, future)
        }
        "PV" => annuity::present_value(take!(0.0, 0.0, 0.0, 0.0, 0.0)),
        "RATE" => annuity::rate(take!(0.0, 0.0, 0.0, 0.0, 0.0, 0.1)),
        "RRI" => {
            let [periods, present, future] = take!(0.0, 0.0, 0.0);
            annuity::growth_rate(periods, present, future)
        }
        "SLN" => {
            let [cost, salvage, life] = take!(0.0, 0.0, 0.0);
            depreciation::straight(cost, salvage, life)
        }
        "SYD" => depreciation::digits(take!(0.0, 0.0, 0.0, 0.0)),
        "VDB" => {
            let numbers = take!(0.0, 0.0, 0.0, 0.0, 0.0, 2.0);
            let keep = args.get(6).map_or(Ok(false), scalar::logical)?;
            depreciation::variable(numbers, keep)
        }
        _ => Err(invalid()),
    }
}

/// The dates, frequency and basis of a bond, then the numbers between them. The order decides which
/// error is shown.
fn bond<const N: usize>(args: &[Value], culture: Culture) -> Scalar<(Coupon, [f64; N])> {
    let days = Days::new(culture.system);
    let basis = args
        .get(N + 3)
        .map_or(Ok(0.0), |value| plain(value, culture))?;
    DayCount::new(basis)?;
    let settlement = days.day(&args[0], culture)?;
    let maturity = days.day(&args[1], culture)?;
    let numbers = read(&args[2..N + 2], [0.0; N], culture, plain)?;
    let often = plain(&args[N + 2], culture)?;
    Ok((
        Coupon::new(days, (settlement, maturity), often, basis)?,
        numbers,
    ))
}

/// The dates, two numbers and basis of a security that pays once. The basis is checked first.
fn single<const N: usize>(args: &[Value], culture: Culture) -> Scalar<(Term, [i64; N], [f64; 2])> {
    let days = Days::new(culture.system);
    let basis = args
        .get(N + 4)
        .map_or(Ok(0.0), |value| plain(value, culture))?;
    let basis = DayCount::new(basis)?;
    let settlement = days.day(&args[0], culture)?;
    let maturity = days.day(&args[1], culture)?;
    let mut more = [0; N];
    for (slot, value) in more.iter_mut().zip(&args[2..]) {
        *slot = days.day(value, culture)?;
    }
    let numbers = read(&args[N + 2..N + 4], [0.0; 2], culture, plain)?;
    let term = Term {
        days,
        settlement,
        maturity,
        basis,
    };
    Ok((term, more, numbers))
}

/// Dates, other numbers, then the frequency and the basis, each checked in this order.
fn listed_terms<const D: usize, const N: usize>(
    days: Days,
    args: &[Value],
    culture: Culture,
) -> Scalar<(Terms, [i64; D], [f64; N])> {
    let mut dates = [0; D];
    for (slot, value) in dates.iter_mut().zip(args) {
        *slot = days.day(value, culture)?;
    }
    let numbers = read(&args[D..D + N], [0.0; N], culture, plain)?;
    let frequency = days::frequency(plain(&args[D + N], culture)?)?;
    let basis = args.get(D + N + 1);
    let basis = DayCount::new(basis.map_or(Ok(0.0), |value| plain(value, culture))?)?;
    let terms = Terms {
        days,
        frequency,
        basis,
    };
    Ok((terms, dates, numbers))
}

/// AMORDEGRC and AMORLINC.
fn french(name: &str, args: &[Value], culture: Culture) -> Scalar<f64> {
    let days = Days::new(culture.system);
    let cost = plain(&args[0], culture)?;
    let bought = days.day(&args[1], culture)?;
    let end = days.day(&args[2], culture)?;
    let [salvage, period, rate] = read(&args[3..6], [0.0; 3], culture, plain)?;
    let declining = name == "AMORDEGRC";
    if bought > end || cost <= 0.0 || !(0.0..=cost).contains(&salvage) {
        return Err(invalid());
    }
    if period < 0.0 || rate <= 0.0 || declining && rate >= 0.5 {
        return Err(invalid());
    }
    let basis = args.get(6).map_or(Ok(0.0), |value| plain(value, culture))?;
    let basis = DayCount::new(basis)?;
    if basis == DayCount::Actual360 {
        return Err(invalid());
    }
    let first = if bought == end && !declining {
        1.0
    } else {
        days.first_year(bought, end, basis)?
    };
    let asset = Asset {
        cost,
        salvage,
        rate,
        first,
    };
    let period = if !declining && period > 0.0 {
        period.trunc().max(1.0)
    } else {
        period.trunc()
    };
    Ok(if declining {
        depreciation::french_declining(&asset, period)
    } else {
        depreciation::french_line(&asset, period)
    })
}

/// Functions of the former Analysis ToolPak.
fn apply_plain(name: &str, args: &[Value], culture: Culture) -> Scalar<f64> {
    match name {
        "PRICE" => {
            let (period, [rate, yields, redemption]) = bond(args, culture)?;
            bond::price(period, rate, yields, redemption)
        }
        "YIELD" => {
            let (period, [rate, price, redemption]) = bond(args, culture)?;
            bond::yields(period, rate, price, redemption)
        }
        "ODDFPRICE" | "ODDFYIELD" => {
            let (terms, dates, numbers) = listed_terms(Days::new(culture.system), args, culture)?;
            odd::first(name == "ODDFPRICE", terms, dates, numbers)
        }
        "ODDLPRICE" | "ODDLYIELD" => {
            let (terms, dates, numbers) = listed_terms(Days::new(culture.system), args, culture)?;
            odd::last(name == "ODDLPRICE", terms, dates, numbers)
        }
        "ACCRINT" => {
            if matches!(args.get(7), Some(Value::Text(_))) {
                return Err(error("#VALUE!"));
            }
            let days = Days::exact(culture.system);
            let (terms, dates, [rate, par]) = listed_terms(days, args, culture)?;
            let all = match args.get(7) {
                None => true,
                Some(value) => numeric(value, culture)? != 0.0,
            };
            odd::accrued(terms, dates, rate, par, all)
        }
        "AMORDEGRC" | "AMORLINC" => french(name, args, culture),
        "DURATION" | "MDURATION" => {
            // These two convert every argument before they check more than the dates.
            let days = Days::new(culture.system);
            days.day(&args[0], culture)?;
            days.day(&args[1], culture)?;
            read(&args[2..], [0.0; 4], culture, plain)?;
            let (period, [rate, yields]) = bond(args, culture)?;
            bond::duration(period, rate, yields, name == "MDURATION")
        }
        "DISC" | "INTRATE" | "RECEIVED" | "PRICEDISC" | "YIELDDISC" => {
            let (term, [], numbers) = single(args, culture)?;
            discount::once(name, &term, numbers)
        }
        "PRICEMAT" | "YIELDMAT" => {
            let (term, [issue], numbers) = single(args, culture)?;
            discount::matured(name == "PRICEMAT", &term, issue, numbers)
        }
        "ACCRINTM" => {
            let days = Days::new(culture.system);
            let settlement = days.day(&args[0], culture)?;
            let maturity = days.day(&args[1], culture)?;
            let [rate, par, basis] = read(&args[2..], [0.0; 3], culture, plain)?;
            let basis = DayCount::new(basis)?;
            let term = Term {
                days,
                settlement,
                maturity,
                basis,
            };
            discount::accrued(&term, rate, par)
        }
        "TBILLEQ" | "TBILLPRICE" | "TBILLYIELD" => {
            let days = Days::alike(culture.system);
            let settlement = days.day(&args[0], culture)?;
            let maturity = days.day(&args[1], culture)?;
            discount::bill(
                name,
                days,
                (settlement, maturity),
                plain(&args[2], culture)?,
            )
        }
        _ if name.starts_with("COUP") => {
            let days = if name == "COUPNUM" {
                Days::alike(culture.system)
            } else {
                Days::new(culture.system)
            };
            let settlement = days.day(&args[0], culture)?;
            let maturity = days.day(&args[1], culture)?;
            if settlement >= maturity {
                return Err(invalid());
            }
            let often = plain(&args[2], culture)?;
            days::frequency(often)?;
            let basis = args.get(3).map_or(Ok(0.0), |value| plain(value, culture))?;
            days::coupon(
                name,
                Coupon::new(days, (settlement, maturity), often, basis)?,
            )
        }
        "CUMIPMT" | "CUMPRINC" => {
            annuity::cumulative(name == "CUMPRINC", read(args, [0.0; 6], culture, plain)?)
        }
        _ => {
            let [x, y] = read(args, [0.0; 2], culture, plain)?;
            match name {
                "DOLLARDE" | "DOLLARFR" => annuity::dollar(name == "DOLLARDE", x, y),
                "EFFECT" => annuity::effective(x, y),
                "NOMINAL" => annuity::nominal(x, y),
                _ => Err(invalid()),
            }
        }
    }
}

/// The steps one call may take in a loop over its periods.
fn work(name: &str, args: &[Value], culture: Culture) -> usize {
    let at = |index: usize| {
        args.get(index)
            .and_then(|value| numeric(value, culture).ok())
            .unwrap_or(0.0)
    };
    match name {
        "CUMIPMT" | "CUMPRINC" => annuity::span(at(3), at(4).min(at(1))),
        "VDB" => depreciation::span(at(4).min(at(2))),
        "PRICE" | "DURATION" | "MDURATION" => annuity::span(at(0), at(1).min(3e6)) / 90,
        "YIELD" => annuity::span(at(0), at(1).min(3e6)) / 45,
        "ODDLPRICE" | "ODDLYIELD" | "ODDFPRICE" => annuity::span(at(2), at(1).min(3e6)) / 90,
        "ODDFYIELD" => annuity::span(at(2), at(1).min(3e6)) / 45,
        "ACCRINT" => {
            let (early, late) = (at(0).min(at(1)), at(1).max(at(2)));
            annuity::span(early, late.min(3e6)) / 45
        }
        "AMORDEGRC" => annuity::span(0.0, at(4).min(1.0 / at(5).abs())),
        _ => 0,
    }
}

/// MIRR: outlays are financed and returns reinvested, each at its own rate.
fn modified_rate(flows: &[f64], finance: f64, reinvest: f64) -> Scalar<f64> {
    let periods = flows.len() as f64 - 1.0;
    let present = |rate: f64, sign: f64| -> f64 {
        flows
            .iter()
            .enumerate()
            .filter(|(_, flow)| **flow * sign > 0.0)
            .map(|(index, flow)| flow / (1.0 + rate).powf(index as f64))
            .sum()
    };
    let (gains, costs) = (present(reinvest, 1.0), present(finance, -1.0));
    if reinvest == -1.0 || costs == 0.0 || costs.is_infinite() || periods < 1.0 {
        return Err(error("#DIV/0!"));
    }
    let growth = -gains * (1.0 + reinvest).powf(periods) / costs;
    Ok(growth.powf(1.0 / periods) - 1.0)
}

impl Engine<'_> {
    /// The numbers of a list in reading order, or its first error. Other values are skipped.
    fn cash_list(&mut self, arg: Operand) -> Result<Scalar<Vec<f64>>> {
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
        let mut numbers = Vec::new();
        for value in values {
            match value {
                Value::Number(n) => {
                    self.charge(size_of::<f64>())?;
                    numbers.push(n);
                }
                Value::Error(_) => return Ok(Err(value)),
                _ => {}
            }
        }
        Ok(Ok(numbers))
    }

    fn modified(&mut self, mut args: Vec<Operand>) -> Result<Operand> {
        if matches!(args[0], Operand::Missing) {
            return Ok(Operand::error("#VALUE!"));
        }
        let rates = args.split_off(1);
        let flows = self.cash_list(args.remove(0))?;
        let culture = self.culture;
        let count = flows.as_ref().map_or(0, Vec::len);
        self.steps(count)?;
        self.map_scalars(rates, |rates| {
            let result = || {
                let [finance, reinvest] = read(rates, [0.0; 2], culture, numeric)?;
                let flows = flows.as_ref().map_err(Clone::clone)?;
                modified_rate(flows, finance, reinvest)
            };
            result().map_or_else(|e| e, number)
        })
    }

    fn scheduled(&mut self, mut args: Vec<Operand>) -> Result<Operand> {
        let rates = args.split_off(1);
        let principal = self.toolpak_inputs(args)?;
        if let Operand::Scalar(failure @ Value::Error(_)) = &principal[0] {
            return Ok(Operand::Scalar(failure.clone()));
        }
        // Only a single value may be text. Several areas are refused, and one empty cell holds no rates.
        let refused = |values: &[Value]| {
            values.iter().find_map(|value| match value {
                Value::Text(_) => Some(error("#VALUE!")),
                Value::Error(_) => Some(value.clone()),
                _ => None,
            })
        };
        let mut empty = false;
        let refusal = match &rates[0] {
            Operand::Array(grid) => refused(&grid.values),
            Operand::Areas(areas) if areas.len() > 1 => Some(error("#VALUE!")),
            Operand::Areas(areas) => {
                let single = Shape::of(areas[0]).single();
                let grid = self.materialize(rates[0].clone())?;
                empty = single && grid.values[0] == Value::Blank;
                if single { None } else { refused(&grid.values) }
            }
            _ => None,
        };
        if let Some(refusal) = refusal {
            return Ok(Operand::Scalar(refusal));
        }
        let rates = if empty {
            Ok(Vec::new())
        } else {
            self.plain_numbers(rates)?
        };
        let culture = self.culture;
        self.map_scalars(principal, |values| {
            let result = || {
                let mut value = plain(&values[0], culture)?;
                for rate in rates.as_ref().map_err(Clone::clone)? {
                    value *= 1.0 + rate;
                }
                Ok(value)
            };
            result().map_or_else(|e| e, number)
        })
    }
}

pub(super) fn evaluate(
    engine: &mut Engine<'_>,
    name: &str,
    args: Vec<Operand>,
    _: u64,
) -> Result<Operand> {
    let culture = engine.culture;
    let signature = super::signature::find(name);
    let dated = signature.is_some_and(|row| row.takes(Settlement) || row.takes(Basis));
    let old = dated
        || matches!(
            name,
            "CUMIPMT" | "CUMPRINC" | "DOLLARDE" | "DOLLARFR" | "EFFECT" | "NOMINAL"
        );
    match name {
        "FVSCHEDULE" => engine.scheduled(args),
        "MIRR" => engine.modified(args),
        _ if signature.is_none() => Err(EvalError::Unsupported(name.into())),
        _ => {
            let inputs = if old {
                let mut args = engine.cell_texts(args, 7)?;
                // An omitted par value is 1000.
                let par = signature.and_then(|row| row.position(Par));
                if let Some(arg) = par.and_then(|index| args.get_mut(index))
                    && matches!(arg, Operand::Missing)
                {
                    *arg = Operand::Scalar(number(1000.0));
                }
                let fewer = args.len().saturating_sub(1);
                let optional = signature.is_some_and(|row| row.accepts(fewer));
                // An omitted basis counts as the first one, and an omitted choice as FALSE.
                let omitted = args
                    .iter_mut()
                    .skip(if name == "ACCRINT" { 6 } else { fewer });
                for arg in omitted.filter(|arg| matches!(arg, Operand::Missing)) {
                    if dated && optional {
                        *arg = Operand::Scalar(number(0.0));
                    }
                }
                if matches!(name, "ACCRINT" | "TBILLEQ" | "TBILLPRICE" | "TBILLYIELD") {
                    engine.toolpak_inputs(args)?
                } else {
                    engine.walked_inputs(args)?
                }
            } else {
                args
            };
            let mut steps = 0_usize;
            engine.map_scalars(inputs.clone(), |values| {
                steps = steps.saturating_add(work(name, values, culture));
                Value::Blank
            })?;
            engine.steps(steps)?;
            let mut later = false;
            engine.map_scalars(inputs, |values| {
                // Only the first result of several counts a typed date of a 1904 workbook from 1900.
                let again = std::mem::replace(&mut later, true);
                if dated && again && values.iter().any(|value| matches!(value, Value::Text(_))) {
                    let values: Vec<Value> = values
                        .iter()
                        .map(|value| match value {
                            Value::Text(_) => {
                                numeric(value, culture).map_or_else(|_| value.clone(), number)
                            }
                            _ => value.clone(),
                        })
                        .collect();
                    return apply_plain(name, &values, culture).map_or_else(|e| e, number);
                }
                let apply = if old { apply_plain } else { apply };
                apply(name, values, culture).map_or_else(|e| e, number)
            })
        }
    }
}
