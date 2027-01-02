//! Bonds whose first or last interest period has another length, and interest that accrues from the issue.
use super::{
    Scalar,
    bond::{YIELD_STEP, YIELD_STEPS, estimate},
    days::{Basis, Days, nominal},
    invalid,
};

/// How a security counts its days and payments.
#[derive(Clone, Copy)]
pub(super) struct Terms {
    pub days: Days,
    pub frequency: i32,
    pub basis: Basis,
}

impl Terms {
    /// A regular payment date, counted from another one.
    fn at(self, anchor: i64, count: i32) -> Scalar<i64> {
        self.days.regular(anchor, count * 12 / self.frequency)
    }

    fn between(self, start: i64, end: i64) -> Scalar<f64> {
        self.days.between(start, end, self.basis)
    }

    fn size(self, start: i64, end: i64) -> f64 {
        nominal(self.basis, self.frequency, end - start)
    }

    fn months30(self) -> bool {
        matches!(self.basis, Basis::American30 | Basis::European30)
    }
}

fn refused(priced: bool, [rate, given, redemption]: [f64; 3]) -> bool {
    let wrong = if priced { given < 0.0 } else { given <= 0.0 };
    rate < 0.0 || redemption <= 0.0 || wrong
}

/// ODDLPRICE and ODDLYIELD, for a settlement after the last regular payment.
pub(super) fn last(priced: bool, terms: Terms, dates: [i64; 3], numbers: [f64; 3]) -> Scalar<f64> {
    let [settled, due, paid] = dates;
    if paid >= settled || settled >= due || refused(priced, numbers) {
        return Err(invalid());
    }
    let [rate, given, redemption] = numbers;
    // Excel also counts the payments back from the maturity, which must not leave the calendar.
    let mut count = 0;
    while terms.at(due, -count)? > paid {
        count += 1;
    }
    let months = 12 / terms.frequency;
    let reaches = |end: bool| -> Scalar<bool> {
        let mut date = paid;
        while date < due {
            date = terms.days.following(date, months, end)?;
        }
        Ok(date == due)
    };
    // A maturity that only month ends lead to stretches the last period instead of beginning another one.
    let stretched = terms.days.ends_month(paid)? && reaches(true)? && !reaches(false)?;
    let (mut whole, mut gone, mut left) = (0.0, 0.0, 0.0);
    let mut start = paid;
    while start < due {
        let end = terms.days.clipped(start, months)?;
        let size = terms.days.whole(start, end, terms.basis)?;
        let closing = stretched && end < due && terms.days.clipped(end, months)? > due;
        let paying = if closing { due } else { end.min(due) };
        whole += terms.days.whole(start, paying, terms.basis)? / size;
        if end <= settled {
            gone += 1.0;
        } else {
            if start < settled {
                gone += terms.between(start, settled)? / size;
            }
            left += terms.between(start.max(settled), end.min(due))? / size;
        }
        if closing {
            break;
        }
        start = end;
    }
    let frequency = f64::from(terms.frequency);
    let payment = 100.0 * rate / frequency;
    let end = redemption + whole * payment;
    if priced {
        return Ok(end / (left * given / frequency + 1.0) - gone * payment);
    }
    let cost = given + gone * payment;
    Ok((end - cost) / cost * frequency / left)
}

/// A bond with an odd first period, measured in regular ones.
struct First {
    /// Regular payments after the first one.
    count: i32,
    /// The time to the first payment.
    wait: f64,
    /// The size of the first payment.
    begun: f64,
    /// The interest that has already built up.
    gone: f64,
    /// Whole periods before the first payment, and the time to it from all its days.
    missed: i32,
    through: f64,
}

impl First {
    fn new(terms: Terms, dates: [i64; 4]) -> Scalar<Self> {
        let [settled, due, issued, first] = dates;
        let mut count = 0;
        while terms.at(due, -count)? > first {
            count += 1;
        }
        if terms.at(due, -count)? != first {
            return Err(invalid());
        }
        let mut back = -1;
        while terms.at(first, back)? > settled {
            back -= 1;
        }
        let (previous, next) = (terms.at(first, back)?, terms.at(first, back + 1)?);
        let size = terms.size(previous, next);
        let (whole, regular) = (
            terms.between(issued, first)?,
            terms.size(terms.at(first, -1)?, first),
        );
        // Excel knows a short and a long first period, but not one of exactly the regular length.
        if whole == regular {
            return Err(invalid());
        }
        let ahead = terms.between(settled, next)? / size;
        let (missed, through) = (-back - 1, terms.between(settled, first)? / size);
        if whole < regular {
            return Ok(Self {
                count,
                wait: ahead,
                begun: whole / regular,
                gone: terms.between(issued, settled)? / regular,
                missed,
                through,
            });
        }
        let (mut begun, mut gone) = (0.0, 0.0);
        let (mut end, mut periods) = (first, 0);
        while end > issued {
            let start = terms.days.clipped(end, -12 / terms.frequency)?;
            let size = terms.size(start, end);
            periods += 1;
            let complete = start > issued || terms.at(first, -periods)? > issued;
            begun += if complete {
                1.0
            } else {
                terms.between(issued, end)? / size
            };
            if start < settled {
                gone += terms.between(start.max(issued), end.min(settled))? / size;
            }
            end = start;
        }
        if !matches!(terms.basis, Basis::American30 | Basis::Actual) {
            gone = terms.between(issued, settled)? / size;
        }
        let part = if terms.months30() {
            1.0 - terms.between(previous, settled)? / size
        } else {
            ahead
        };
        let wait = terms.days.periods(settled, first, 12 / terms.frequency)? + part;
        Ok(Self {
            count,
            wait,
            begun,
            gone,
            missed,
            through,
        })
    }

    fn price(&self, payment: f64, growth: f64, redemption: f64) -> f64 {
        let flow = |amount: f64, time: f64| amount * growth.powf(-time);
        let mut value = flow(payment * self.begun, self.wait);
        for k in 1..=self.count {
            value += flow(payment, f64::from(k) + self.wait);
        }
        value + flow(redemption, f64::from(self.count) + self.wait) - payment * self.gone
    }

    /// How much the price falls when the yield for one period rises. Excel takes the slope of a bond with full
    /// payments only, and counts the periods before the first one twice.
    fn slope(&self, payment: f64, growth: f64, redemption: f64) -> f64 {
        let weighted = |amount: f64, time: f64| time * amount * growth.powf(-time);
        let count = self.count + self.missed;
        let mut slope = weighted(redemption, f64::from(count) + self.through);
        for k in 0..=count {
            slope += weighted(payment, f64::from(k) + self.through);
        }
        slope / growth
    }
}

/// ODDFPRICE and ODDFYIELD, for a settlement before the first payment.
pub(super) fn first(priced: bool, terms: Terms, dates: [i64; 4], numbers: [f64; 3]) -> Scalar<f64> {
    let [settled, due, issued, paid] = dates;
    if issued >= settled || settled >= paid || paid >= due || refused(priced, numbers) {
        return Err(invalid());
    }
    let [rate, given, redemption] = numbers;
    let bond = First::new(terms, dates)?;
    let frequency = f64::from(terms.frequency);
    let payment = 100.0 * rate / frequency;
    if priced {
        return Ok(bond.price(payment, 1.0 + given / frequency, redemption));
    }
    let years = terms.days.years(settled, due, terms.basis)?;
    let mut found = estimate(rate, given, years);
    for _ in 0..YIELD_STEPS {
        let growth = 1.0 + found / frequency;
        let value = bond.price(payment, growth, redemption) - given;
        let step = value * frequency / bond.slope(payment, growth, redemption);
        if !step.is_finite() {
            return Err(invalid());
        }
        if step.abs() < YIELD_STEP {
            break;
        }
        found += step;
    }
    // Excel shows the last value even where the search jumps to and fro. YIELD refuses that.
    Ok(found)
}

/// ACCRINT. The last part runs from the payment before the settlement, or from the one before the first payment, so it
/// is negative for an early settlement. Without the interest since the issue, Excel leaves out the whole periods
/// between the two parts. It walks from payment to payment, so a day that a short month cut stays cut.
pub(super) fn accrued(
    terms: Terms,
    dates: [i64; 3],
    rate: f64,
    par: f64,
    all: bool,
) -> Scalar<f64> {
    let [issued, first, settled] = dates;
    let none = terms.days.first;
    if issued >= settled || issued == none || first == none || rate <= 0.0 || par <= 0.0 {
        return Err(invalid());
    }
    let end = terms.days.ends_month(first)?;
    let months = 12 / terms.frequency;
    let earlier = |date: i64| terms.days.following(date, -months, end);
    let size = match terms.basis {
        Basis::Actual => terms.size(earlier(first)?, first),
        _ => terms.size(0, 0),
    };
    let part = |start: i64| Ok(terms.between(start, settled)? / size);
    let payment = par * rate / f64::from(terms.frequency);
    let mut paid = first;
    let reached = all && settled > first;
    if reached {
        let mut next = terms.days.following(paid, months, end)?;
        while next < settled {
            paid = next;
            next = terms.days.following(paid, months, end)?;
        }
    }
    if paid <= issued {
        return Ok(payment * part(issued)?);
    }
    // A period before the issue matters only when the issue is no payment date itself.
    let (mut whole, mut date, mut before) = (0, paid, None);
    while date > issued {
        let start = earlier(date)?;
        if start < issued {
            before = Some(start);
            break;
        }
        (whole, date) = (whole + 1, start);
    }
    if !reached && whole == 0 {
        return Ok(payment * part(issued)?);
    }
    let own = match (before, terms.basis) {
        (None, _) | (_, Basis::Actual365) => size,
        // Excel measures this period in months of 30 days.
        (Some(start), Basis::Actual360) => terms.days.whole(start, date, Basis::American30)?,
        (Some(start), basis) => terms.days.whole(start, date, basis)?,
    };
    let opening = terms.between(issued, date)? / own;
    let total = if reached {
        opening + f64::from(whole) + part(paid)?
    } else {
        let between = if all { f64::from(whole - 1) } else { 0.0 };
        opening + (between + part(earlier(first)?)?)
    };
    Ok(payment * total)
}
