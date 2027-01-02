//! Securities that pay once, treasury bills and accrued interest.
use super::{
    Scalar,
    days::{Basis, Days},
    invalid,
};

/// The time from the settlement to the maturity, and how its days and years are counted.
pub(super) struct Term {
    pub days: Days,
    pub settlement: i64,
    pub maturity: i64,
    pub basis: Basis,
}

/// DISC, INTRATE, RECEIVED, PRICEDISC and YIELDDISC.
pub(super) fn once(name: &str, term: &Term, [first, second]: [f64; 2]) -> Scalar<f64> {
    if term.settlement >= term.maturity || first <= 0.0 || second <= 0.0 {
        return Err(invalid());
    }
    let (start, end, basis) = (term.settlement, term.maturity, term.basis);
    let time = term.days.between(start, end, basis)? / term.days.year(start, end, basis)?;
    Ok(match name {
        "DISC" => (1.0 - first / second) / time,
        "PRICEDISC" => second * (1.0 - first * time),
        "RECEIVED" => {
            let rest = 1.0 - second * time;
            if rest <= 0.0 {
                return Err(invalid());
            }
            first / rest
        }
        _ => (second / first - 1.0) / time,
    })
}

/// PRICEMAT and YIELDMAT. The year up to the settlement measures every part of the term.
pub(super) fn matured(priced: bool, term: &Term, issue: i64, numbers: [f64; 2]) -> Scalar<f64> {
    let [rate, given] = numbers;
    let wrong = if priced { given < 0.0 } else { given <= 0.0 };
    if term.settlement >= term.maturity || issue >= term.settlement || rate < 0.0 || wrong {
        return Err(invalid());
    }
    let year = term.days.year(issue, term.settlement, term.basis)?;
    let until = |day: i64| Ok(term.days.between(issue, day, term.basis)? / year);
    let (whole, passed) = (until(term.maturity)?, until(term.settlement)?);
    let left = whole - passed;
    let value = 1.0 + whole * rate;
    Ok(if priced {
        100.0 * (value / (1.0 + left * given) - passed * rate)
    } else {
        (value / (given / 100.0 + passed * rate) - 1.0) / left
    })
}

/// Interest that is paid at maturity only.
pub(super) fn accrued(term: &Term, rate: f64, par: f64) -> Scalar<f64> {
    if term.settlement > term.maturity || rate <= 0.0 || par <= 0.0 {
        return Err(invalid());
    }
    let (start, end, basis) = (term.settlement, term.maturity, term.basis);
    let time = term.days.between(start, end, basis)? / term.days.year(start, end, basis)?;
    Ok(par * rate * time)
}

/// TBILLEQ, TBILLPRICE and TBILLYIELD. A bill runs for one year at most.
pub(super) fn bill(name: &str, days: Days, span: (i64, i64), given: f64) -> Scalar<f64> {
    let (settlement, maturity) = span;
    let late = days.late();
    if settlement >= maturity
        || maturity - late > days.next_year(settlement - late)?
        || given <= 0.0
    {
        return Err(invalid());
    }
    let count = (maturity - settlement) as f64;
    let price = 100.0 * (1.0 - given * count / 360.0);
    match name {
        "TBILLPRICE" if price >= 0.0 => Ok(price),
        "TBILLYIELD" => Ok((100.0 - given) / given * 360.0 / count),
        "TBILLEQ" if count <= 182.0 => {
            let rest = 360.0 - given * count;
            if rest <= 0.0 {
                return Err(invalid());
            }
            Ok(365.0 * given / rest)
        }
        // A longer bill is compared with a bond that pays interest after half a year.
        "TBILLEQ" if price > 0.0 => {
            let term = count / if count == 366.0 { 366.0 } else { 365.0 };
            let excess = 2.0 * term - 1.0;
            let root = (term * term - excess * (1.0 - 100.0 / price)).sqrt();
            Ok((root - term) * 2.0 / excess)
        }
        _ => Err(invalid()),
    }
}
