//! Statistical functions and their older names. Limits and conversions follow Excel's own answers.
use super::{
    CellRange, Engine, EvalError, Operand, Result, Shape, Value,
    aggregate::{Function, ordered},
    scalar::{Scalar, error, number, numeric},
    signature::Signature,
};
use crate::format::Culture;
use crate::formula::Parameter::*;

mod distributions;
mod hypotheses;
mod pairs;
mod regression;
mod samples;
mod smoothing;
mod tails;
mod timeline;

pub(super) const SIGNATURES: &[Signature] = &[
    Signature::new("AVEDEV", &[Number], 1).repeating(1, 255),
    Signature::new("AVERAGEA", &[Value], 1).repeating(1, 255),
    Signature::new(
        "BETA.DIST",
        &[Number, Alpha, Beta, Cumulative, Lowest, Highest],
        4,
    ),
    Signature::new("BETA.INV", &[Chance, Alpha, Beta, Lowest, Highest], 3),
    Signature::new("BETADIST", &[Number, Alpha, Beta, Lowest, Highest], 3),
    Signature::new("BETAINV", &[Chance, Alpha, Beta, Lowest, Highest], 3),
    Signature::new("BINOM.DIST", &[Successes, Trials, Chance, Cumulative], 4),
    Signature::new(
        "BINOM.DIST.RANGE",
        &[Trials, Chance, Successes, Successes],
        3,
    ),
    Signature::new("BINOM.INV", &[Trials, Chance, Chance], 3),
    Signature::new("BINOMDIST", &[Successes, Trials, Chance, Cumulative], 4),
    Signature::new("CHIDIST", &[Number, Freedom], 2),
    Signature::new("CHIINV", &[Chance, Freedom], 2),
    Signature::new("CHISQ.DIST", &[Number, Freedom, Cumulative], 3),
    Signature::new("CHISQ.DIST.RT", &[Number, Freedom], 2),
    Signature::new("CHISQ.INV", &[Chance, Freedom], 2),
    Signature::new("CHISQ.INV.RT", &[Chance, Freedom], 2),
    Signature::new("CHISQ.TEST", &[Range, Range], 2),
    Signature::new("CHITEST", &[Range, Range], 2),
    Signature::new("CONFIDENCE", &[Chance, Deviation, Size], 3),
    Signature::new("CONFIDENCE.NORM", &[Chance, Deviation, Size], 3),
    Signature::new("CONFIDENCE.T", &[Chance, Deviation, Size], 3),
    Signature::new("CORREL", &[Range, Range], 2),
    Signature::new("COUNTBLANK", &[Range], 1),
    Signature::new("COVAR", &[Range, Range], 2),
    Signature::new("COVARIANCE.P", &[Range, Range], 2),
    Signature::new("COVARIANCE.S", &[Range, Range], 2),
    Signature::new("CRITBINOM", &[Trials, Chance, Chance], 3),
    Signature::new("DEVSQ", &[Number], 1).repeating(1, 255),
    Signature::new("EXPON.DIST", &[Number, Rate, Cumulative], 3),
    Signature::new("EXPONDIST", &[Number, Rate, Cumulative], 3),
    Signature::new("F.DIST", &[Number, Freedom, Freedom, Cumulative], 4),
    Signature::new("F.DIST.RT", &[Number, Freedom, Freedom], 3),
    Signature::new("F.INV", &[Chance, Freedom, Freedom], 3),
    Signature::new("F.INV.RT", &[Chance, Freedom, Freedom], 3),
    Signature::new("F.TEST", &[Range, Range], 2),
    Signature::new("FDIST", &[Number, Freedom, Freedom], 3),
    Signature::new("FINV", &[Chance, Freedom, Freedom], 3),
    Signature::new("FISHER", &[Number], 1),
    Signature::new("FISHERINV", &[Number], 1),
    Signature::new("FORECAST", &[XNumber, KnownY, KnownX], 3),
    Signature::new(
        "FORECAST.ETS",
        &[
            TargetTime,
            KnownY,
            Timeline,
            Seasonality,
            FilledGaps,
            Aggregation,
        ],
        3,
    )
    .lifting(0b11_1001),
    Signature::new(
        "FORECAST.ETS.CONFINT",
        &[
            TargetTime,
            KnownY,
            Timeline,
            ConfidenceLevel,
            Seasonality,
            FilledGaps,
            Aggregation,
        ],
        3,
    )
    .lifting(0b111_1001),
    Signature::new(
        "FORECAST.ETS.STAT",
        &[
            KnownY,
            Timeline,
            StatisticType,
            Seasonality,
            FilledGaps,
            Aggregation,
        ],
        3,
    )
    .lifting(0b11_1100),
    Signature::new("FORECAST.LINEAR", &[XNumber, KnownY, KnownX], 3),
    Signature::new("FREQUENCY", &[Range, Bins], 2).array(),
    Signature::new("FTEST", &[Range, Range], 2),
    Signature::new("GAMMA", &[Number], 1),
    Signature::new("GAMMA.DIST", &[Number, Alpha, Beta, Cumulative], 4),
    Signature::new("GAMMA.INV", &[Chance, Alpha, Beta], 3),
    Signature::new("GAMMADIST", &[Number, Alpha, Beta, Cumulative], 4),
    Signature::new("GAMMAINV", &[Chance, Alpha, Beta], 3),
    Signature::new("GAMMALN", &[Number], 1),
    Signature::new("GAMMALN.PRECISE", &[Number], 1),
    Signature::new("GAUSS", &[Number], 1),
    Signature::new("GEOMEAN", &[Number], 1).repeating(1, 255),
    Signature::new("GROWTH", &[KnownY, KnownX, NewX, Constant], 1).array(),
    Signature::new("HARMEAN", &[Number], 1).repeating(1, 255),
    Signature::new(
        "HYPGEOM.DIST",
        &[Successes, Size, Successes, Size, Cumulative],
        5,
    ),
    Signature::new("HYPGEOMDIST", &[Successes, Size, Successes, Size], 4),
    Signature::new("INTERCEPT", &[KnownY, KnownX], 2),
    Signature::new("KURT", &[Number], 1).repeating(1, 255),
    Signature::new("LINEST", &[KnownY, KnownX, Constant, Details], 1).array(),
    Signature::new("LOGEST", &[KnownY, KnownX, Constant, Details], 1).array(),
    Signature::new("LOGINV", &[Chance, Mean, Deviation], 3),
    Signature::new("LOGNORM.DIST", &[Number, Mean, Deviation, Cumulative], 4),
    Signature::new("LOGNORM.INV", &[Chance, Mean, Deviation], 3),
    Signature::new("LOGNORMDIST", &[Number, Mean, Deviation], 3),
    Signature::new("MAXA", &[Value], 1).repeating(1, 255),
    Signature::new("MINA", &[Value], 1).repeating(1, 255),
    Signature::new("MODE", &[Number], 1).repeating(1, 255),
    Signature::new("MODE.MULT", &[Number], 1)
        .repeating(1, 255)
        .array(),
    Signature::new("MODE.SNGL", &[Number], 1).repeating(1, 255),
    Signature::new(
        "NEGBINOM.DIST",
        &[Failures, Successes, Chance, Cumulative],
        4,
    ),
    Signature::new("NEGBINOMDIST", &[Failures, Successes, Chance], 3),
    Signature::new("NORM.DIST", &[Number, Mean, Deviation, Cumulative], 4),
    Signature::new("NORM.INV", &[Chance, Mean, Deviation], 3),
    Signature::new("NORM.S.DIST", &[Number, Cumulative], 2),
    Signature::new("NORM.S.INV", &[Chance], 1),
    Signature::new("NORMDIST", &[Number, Mean, Deviation, Cumulative], 4),
    Signature::new("NORMINV", &[Chance, Mean, Deviation], 3),
    Signature::new("NORMSDIST", &[Number], 1),
    Signature::new("NORMSINV", &[Chance], 1),
    Signature::new("PEARSON", &[Range, Range], 2),
    Signature::new("PERCENTILE", &[Range, Percentile], 2),
    Signature::new("PERCENTILE.EXC", &[Range, Percentile], 2),
    Signature::new("PERCENTILE.INC", &[Range, Percentile], 2),
    Signature::new("PERCENTRANK", &[Range, Number, Digits], 2),
    Signature::new("PERCENTRANK.EXC", &[Range, Number, Digits], 2),
    Signature::new("PERCENTRANK.INC", &[Range, Number, Digits], 2),
    Signature::new("PERMUTATIONA", &[Number, Chosen], 2),
    Signature::new("PHI", &[Number], 1),
    Signature::new("POISSON", &[Number, Mean, Cumulative], 3),
    Signature::new("POISSON.DIST", &[Number, Mean, Cumulative], 3),
    Signature::new("PROB", &[Range, Chances, Lowest, Highest], 3),
    Signature::new("QUARTILE", &[Range, Quartile], 2),
    Signature::new("QUARTILE.EXC", &[Range, Quartile], 2),
    Signature::new("QUARTILE.INC", &[Range, Quartile], 2),
    Signature::new("RANK", &[Number, Range, Order], 2),
    Signature::new("RANK.AVG", &[Number, Range, Order], 2),
    Signature::new("RANK.EQ", &[Number, Range, Order], 2),
    Signature::new("RSQ", &[KnownY, KnownX], 2),
    Signature::new("SKEW", &[Number], 1).repeating(1, 255),
    Signature::new("SKEW.P", &[Number], 1).repeating(1, 255),
    Signature::new("SLOPE", &[KnownY, KnownX], 2),
    Signature::new("SMALL", &[Range, Rank], 2),
    Signature::new("STANDARDIZE", &[Number, Mean, Deviation], 3),
    Signature::new("STDEV.P", &[Number], 1).repeating(1, 255),
    Signature::new("STDEVA", &[Value], 1).repeating(1, 255),
    Signature::new("STDEVP", &[Number], 1).repeating(1, 255),
    Signature::new("STDEVPA", &[Value], 1).repeating(1, 255),
    Signature::new("STEYX", &[KnownY, KnownX], 2),
    Signature::new("T.DIST", &[Number, Freedom, Cumulative], 3),
    Signature::new("T.DIST.2T", &[Number, Freedom], 2),
    Signature::new("T.DIST.RT", &[Number, Freedom], 2),
    Signature::new("T.INV", &[Chance, Freedom], 2),
    Signature::new("T.INV.2T", &[Chance, Freedom], 2),
    Signature::new("T.TEST", &[Range, Range, Tails, TestKind], 4),
    Signature::new("TDIST", &[Number, Freedom, Tails], 3),
    Signature::new("TINV", &[Chance, Freedom], 2),
    Signature::new("TREND", &[KnownY, KnownX, NewX, Constant], 1).array(),
    Signature::new("TRIMMEAN", &[Range, Percentile], 2),
    Signature::new("TTEST", &[Range, Range, Tails, TestKind], 4),
    Signature::new("VAR", &[Number], 1).repeating(1, 255),
    Signature::new("VAR.P", &[Number], 1).repeating(1, 255),
    Signature::new("VAR.S", &[Number], 1).repeating(1, 255),
    Signature::new("VARA", &[Value], 1).repeating(1, 255),
    Signature::new("VARP", &[Number], 1).repeating(1, 255),
    Signature::new("VARPA", &[Value], 1).repeating(1, 255),
    Signature::new("WEIBULL", &[Number, Alpha, Beta, Cumulative], 4),
    Signature::new("WEIBULL.DIST", &[Number, Alpha, Beta, Cumulative], 4),
    Signature::new("Z.TEST", &[Range, Number, Deviation], 2),
    Signature::new("ZTEST", &[Range, Number, Deviation], 2),
];

fn range_error() -> Value {
    error("#NUM!")
}

fn single_values(name: &str, args: &[Value], culture: Culture) -> Scalar<Value> {
    let x = numeric(&args[0], culture)?;
    let y = numeric(&args[1], culture)?;
    if name == "STANDARDIZE" {
        let spread = numeric(&args[2], culture)?;
        if spread <= 0.0 {
            return Err(range_error());
        }
        return Ok(number((x - y) / spread));
    }
    let (items, chosen) = (x.trunc(), y.trunc());
    let most = f64::from(i32::MAX);
    if !(0.0..most).contains(&items) || !(0.0..most).contains(&chosen) {
        return Err(range_error());
    }
    Ok(number(items.powf(chosen)))
}

/// Text never names a direction, not even when it holds a number.
fn ascending(order: Option<&Value>, culture: Culture) -> Scalar<bool> {
    match order {
        None => Ok(false),
        Some(Value::Text(_)) => Err(error("#VALUE!")),
        Some(value) => Ok(numeric(value, culture)? != 0.0),
    }
}

fn rank(name: &str, args: &[Value], items: &Scalar<Vec<f64>>, culture: Culture) -> Scalar<Value> {
    let x = numeric(&args[0], culture)?;
    let up = ascending(args.get(1), culture)?;
    let items = items.as_ref().map_err(Clone::clone)?;
    let equal = items.iter().filter(|&&n| n == x).count();
    if equal == 0 {
        return Err(error("#N/A"));
    }
    let before = items.iter().filter(|&&n| if up { n < x } else { n > x });
    let first = before.count() as f64 + 1.0;
    Ok(number(if name == "RANK.AVG" {
        first + (equal - 1) as f64 / 2.0
    } else {
        first
    }))
}

impl Engine<'_> {
    /// The numbers of some ranges in reading order, or their first error.
    fn range_numbers(&mut self, areas: Vec<CellRange>) -> Result<Scalar<Vec<f64>>> {
        let mut items = Vec::new();
        for area in areas {
            for cell in self.populated(area)? {
                match self.value(cell)? {
                    Value::Number(n) => {
                        self.charge(size_of::<f64>())?;
                        items.push(n);
                    }
                    found @ Value::Error(_) => return Ok(Err(found)),
                    _ => {}
                }
            }
        }
        Ok(Ok(items))
    }

    /// The numbers of arguments that Excel takes as arrays, where typed text and logical values do not count.
    fn array_numbers(&mut self, args: Vec<Operand>) -> Result<Scalar<Vec<f64>>> {
        for arg in &args {
            if let Operand::Scalar(found @ Value::Error(_)) = arg {
                return Ok(Err(found.clone()));
            }
            let refused = match arg {
                Operand::Missing => true,
                Operand::Areas(areas) => match areas.as_slice() {
                    [area] if Shape::of(*area).single() => {
                        self.selected(arg, 0, 0)? == Value::Blank
                    }
                    [_] => false,
                    _ => true,
                },
                _ => false,
            };
            if refused {
                return Ok(Err(error("#VALUE!")));
            }
        }
        let mut items = Vec::new();
        for arg in args {
            let values = match arg {
                Operand::Areas(areas) => {
                    match self.range_numbers(areas)? {
                        Ok(found) => items.extend(found),
                        Err(found) => return Ok(Err(found)),
                    }
                    continue;
                }
                Operand::Array(grid) => grid.values,
                other => vec![other.into_scalar()],
            };
            for value in values {
                match value {
                    Value::Number(n) => {
                        self.charge(size_of::<f64>())?;
                        items.push(n);
                    }
                    Value::Error(_) => return Ok(Err(value)),
                    _ => {}
                }
            }
        }
        Ok(Ok(items))
    }

    fn most_common(&mut self, args: Vec<Operand>) -> Result<Operand> {
        let items = match self.array_numbers(args)? {
            Ok(items) => items,
            Err(found) => return Ok(Operand::Scalar(found)),
        };
        ordered(self, Function::Mode, items, None, None)
    }

    fn ranked(&mut self, name: &str, mut args: Vec<Operand>) -> Result<Operand> {
        let areas = match args.remove(1) {
            Operand::Areas(areas) => areas,
            Operand::Scalar(found @ Value::Error(_)) => return Ok(Operand::Scalar(found)),
            _ => return Ok(Operand::error("#VALUE!")),
        };
        let items = self.range_numbers(areas)?;
        let culture = self.culture;
        self.map_scalars(args, |values| {
            rank(name, values, &items, culture).unwrap_or_else(|e| e)
        })
    }

    /// Empty cells and cells that show an empty text.
    fn blanks(&mut self, arg: Operand) -> Result<Operand> {
        let area = match arg {
            Operand::Areas(areas) if areas.len() == 1 => areas[0],
            Operand::Scalar(found @ Value::Error(_)) => return Ok(Operand::Scalar(found)),
            _ => return Ok(Operand::error("#VALUE!")),
        };
        let shape = Shape::of(area);
        let mut count = f64::from(shape.rows) * f64::from(shape.columns);
        for cell in self.populated(area)? {
            match self.value(cell)? {
                Value::Blank => {}
                Value::Text(text) if text.is_empty() => {}
                _ => count -= 1.0,
            }
        }
        Ok(Operand::Scalar(number(count)))
    }
}

pub(super) fn evaluate(
    engine: &mut Engine<'_>,
    name: &str,
    mut args: Vec<Operand>,
    _: u64,
) -> Result<Operand> {
    if let Some(kinds) = distributions::kinds(name) {
        // A bound that is left out after a comma keeps its default.
        let bounds = match name {
            "BETA.DIST" => 4,
            "BETA.INV" | "BETADIST" | "BETAINV" => 3,
            _ => args.len(),
        };
        for (arg, default) in args.iter_mut().skip(bounds).zip([0.0, 1.0]) {
            if matches!(arg, Operand::Missing) {
                *arg = Operand::Scalar(number(default));
            }
        }
        if name == "BINOM.DIST.RANGE" && matches!(args.last(), Some(Operand::Missing)) {
            args.truncate(3);
        }
        let culture = engine.culture;
        return engine.map_scalars(args, |values| {
            distributions::evaluate(name, kinds, values, culture).unwrap_or_else(|e| e)
        });
    }
    match name {
        "AVEDEV" | "AVERAGEA" | "DEVSQ" | "GEOMEAN" | "HARMEAN" | "KURT" | "MAXA" | "MINA"
        | "SKEW" | "SKEW.P" | "STDEVA" | "STDEVPA" | "VARA" | "VARPA" => {
            engine.measured(name, args)
        }
        "CORREL" | "COVAR" | "COVARIANCE.P" | "COVARIANCE.S" | "INTERCEPT" | "PEARSON" | "RSQ"
        | "SLOPE" | "STEYX" => engine.pair_measure(name, args),
        "COUNTBLANK" => engine.blanks(args.remove(0)),
        "FORECAST" | "FORECAST.LINEAR" => engine.forecast(args),
        "FORECAST.ETS" | "FORECAST.ETS.CONFINT" | "FORECAST.ETS.STAT" => {
            engine.smoothed(name, args)
        }
        "FREQUENCY" => engine.frequencies(args),
        "MODE.MULT" => engine.common_values(args),
        "PERCENTRANK" | "PERCENTRANK.EXC" | "PERCENTRANK.INC" => engine.percent_rank(name, args),
        "PERMUTATIONA" | "STANDARDIZE" => {
            let culture = engine.culture;
            engine.map_scalars(args, |values| {
                single_values(name, values, culture).unwrap_or_else(|e| e)
            })
        }
        "LINEST" | "LOGEST" => engine.fitted(name == "LOGEST", args),
        "TREND" | "GROWTH" => engine.continued(name == "GROWTH", args),
        "PROB" => engine.probability(args),
        "CHISQ.TEST" | "CHITEST" => engine.expectation_test(args),
        "F.TEST" | "FTEST" => engine.spread_test(args),
        "T.TEST" | "TTEST" => engine.student_test(args),
        "Z.TEST" | "ZTEST" => engine.mean_test(args),
        "TRIMMEAN" => engine.trimmed_mean(args),
        "MODE" | "MODE.SNGL" => engine.most_common(args),
        "RANK" | "RANK.AVG" | "RANK.EQ" => engine.ranked(name, args),
        _ if super::signature::find(name).is_some() => engine.aggregate(name, args),
        _ => Err(EvalError::Unsupported(name.into())),
    }
}
