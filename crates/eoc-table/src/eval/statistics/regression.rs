//! Least squares over several variables, as straight lines and as exponential curves.
//!
//! The columns are centred and made orthogonal, the longest remaining one first (Gram-Schmidt with
//! a second pass). A column that depends on the others gets the coefficient zero, as in Excel.
use super::{
    Engine, Operand, Result, Scalar, Shape, Value, error, number, range_error,
    samples::{mean, sum},
};
use crate::eval::scalar::logical;

/// The smallest part of a column that must be left for it to count as independent.
const INDEPENDENT: f64 = 1e-7;

struct Matrix {
    rows: usize,
    columns: usize,
    /// Row by row. Anything but a number is NaN.
    values: Vec<f64>,
}

impl Matrix {
    /// 1, 2, 3 and so on in the shape of the known values.
    fn counting(like: &Self) -> Self {
        Self {
            rows: like.rows,
            columns: like.columns,
            values: (1..=like.values.len()).map(|n| n as f64).collect(),
        }
    }

    fn incomplete(&self) -> bool {
        self.values.iter().any(|n| n.is_nan())
    }
}

/// Columns hold one variable each. `across` tells that observations stand side by side.
struct Known {
    columns: Vec<Vec<f64>>,
    results: Vec<f64>,
    across: bool,
}

impl Known {
    fn new(y: &Matrix, x: &Matrix, log: bool) -> Scalar<Self> {
        let down = |count: usize| -> Vec<Vec<f64>> {
            let column = |c| x.values.iter().skip(c).step_by(count).copied().collect();
            (0..count).map(column).collect()
        };
        let (columns, across) = if (x.rows, x.columns) == (y.rows, y.columns) {
            (vec![x.values.clone()], y.rows == 1 && y.columns > 1)
        } else if y.columns == 1 && x.rows == y.rows {
            (down(x.columns), false)
        } else if y.rows == 1 && x.columns == y.columns {
            let rows = x.values.chunks(x.columns).map(<[f64]>::to_vec);
            (rows.collect(), true)
        } else {
            return Err(error("#REF!"));
        };
        if y.incomplete() || x.incomplete() {
            return Err(error("#VALUE!"));
        }
        if log && y.values.iter().any(|&n| n <= 0.0) {
            return Err(range_error());
        }
        let results = y.values.iter().map(|&n| if log { n.ln() } else { n });
        Ok(Self {
            columns,
            results: results.collect(),
            across,
        })
    }
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    sum(a.iter().zip(b).map(|(x, y)| x * y))
}

struct Fit {
    factors: Vec<f64>,
    start: f64,
    /// Sums of squares of the centred results and of what the line misses.
    total: f64,
    missed: f64,
    used: usize,
    freedom: f64,
    /// Variance factors of the coefficients and of the start.
    spreads: Vec<f64>,
    start_spread: f64,
}

/// An orthogonal basis of the independent columns with the triangle that leads back to them.
struct Basis {
    order: Vec<usize>,
    directions: Vec<Vec<f64>>,
    triangle: Vec<Vec<f64>>,
}

impl Basis {
    fn new(columns: &[Vec<f64>], mut pause: impl FnMut() -> Result<()>) -> Result<Self> {
        let mut rest = columns.to_vec();
        let whole: Vec<f64> = rest.iter().map(|c| dot(c, c).sqrt()).collect();
        let mut left: Vec<usize> = (0..rest.len()).collect();
        let mut shares = vec![Vec::new(); rest.len()];
        let mut basis = Self {
            order: Vec::new(),
            directions: Vec::new(),
            triangle: Vec::new(),
        };
        while !left.is_empty() {
            let mut best = (0, -1.0);
            for (place, &column) in left.iter().enumerate() {
                pause()?;
                let size = dot(&rest[column], &rest[column]).sqrt();
                if size > best.1 {
                    best = (place, size);
                }
            }
            let (place, size) = best;
            let column = left.remove(place);
            if whole[column] == 0.0 || size <= INDEPENDENT * whole[column] {
                continue;
            }
            let direction: Vec<f64> = rest[column].iter().map(|n| n / size).collect();
            for &other in &left {
                pause()?;
                let mut share = 0.0;
                for _ in 0..2 {
                    let part = dot(&direction, &rest[other]);
                    share += part;
                    for (n, d) in rest[other].iter_mut().zip(&direction) {
                        *n -= part * d;
                    }
                }
                shares[other].push(share);
            }
            let mut above = std::mem::take(&mut shares[column]);
            above.push(size);
            basis.order.push(column);
            basis.directions.push(direction);
            basis.triangle.push(above);
        }
        Ok(basis)
    }

    /// Coefficients in the order of the basis that reproduce the results best.
    fn solve(&self, results: &[f64]) -> Vec<f64> {
        let mut parts: Vec<f64> = self.directions.iter().map(|d| dot(d, results)).collect();
        for i in (0..parts.len()).rev() {
            parts[i] /= self.triangle[i][i];
            for j in 0..i {
                parts[j] -= self.triangle[i][j] * parts[i];
            }
        }
        parts
    }

    /// The vector w with triangle' w = values, whose length gives a variance factor.
    fn lift(&self, values: &[f64]) -> Vec<f64> {
        let mut result: Vec<f64> = Vec::with_capacity(values.len());
        for (i, value) in values.iter().enumerate() {
            let known = sum(result.iter().zip(&self.triangle[i]).map(|(w, r)| w * r));
            result.push((value - known) / self.triangle[i][i]);
        }
        result
    }
}

fn fit(known: &Known, with_start: bool, mut pause: impl FnMut() -> Result<()>) -> Result<Fit> {
    let middle = |items: &[f64]| if with_start { mean(items) } else { 0.0 };
    let centred = |items: &[f64], middle: f64| items.iter().map(|n| n - middle).collect::<Vec<_>>();
    let middles: Vec<f64> = known.columns.iter().map(|c| middle(c)).collect();
    let columns: Vec<_> = known
        .columns
        .iter()
        .zip(&middles)
        .map(|(c, &m)| centred(c, m))
        .collect();
    let result_middle = middle(&known.results);
    let results = centred(&known.results, result_middle);
    let basis = Basis::new(&columns, &mut pause)?;
    let missed = |factors: &[f64]| {
        let mut left = results.clone();
        for (column, factor) in columns.iter().zip(factors) {
            for (n, x) in left.iter_mut().zip(column) {
                *n -= factor * x;
            }
        }
        left
    };
    let mut factors = vec![0.0; columns.len()];
    if let ([column], [only]) = (basis.order.as_slice(), columns.as_slice()) {
        factors[*column] = dot(only, &results) / dot(only, only);
    } else {
        // The second round removes the rounding errors of the first.
        for _ in 0..2 {
            let found = basis.solve(&missed(&factors));
            for (&column, part) in basis.order.iter().zip(found) {
                factors[column] += part;
            }
        }
    }
    let left = missed(&factors);
    let used = basis.order.len();
    let count = results.len() as f64;
    let mut spreads = vec![0.0; columns.len()];
    for (place, &column) in basis.order.iter().enumerate() {
        let mut unit = vec![0.0; used];
        unit[place] = 1.0;
        let lifted = basis.lift(&unit);
        spreads[column] = dot(&lifted, &lifted);
    }
    let centre: Vec<f64> = basis.order.iter().map(|&c| middles[c]).collect();
    let lifted = basis.lift(&centre);
    Ok(Fit {
        start: if with_start {
            result_middle - dot(&middles, &factors)
        } else {
            0.0
        },
        total: dot(&results, &results),
        missed: dot(&left, &left),
        used,
        freedom: count - used as f64 - if with_start { 1.0 } else { 0.0 },
        spreads,
        start_spread: 1.0 / count + dot(&lifted, &lifted),
        factors,
    })
}

/// The five rows of numbers that describe a fit, with the last variable first.
fn describe(fit: &Fit, log: bool, with_start: bool, details: bool) -> Vec<Vec<Value>> {
    let shown = |n: f64| number(if log { n.exp() } else { n });
    let mut first: Vec<Value> = fit.factors.iter().rev().map(|&n| shown(n)).collect();
    first.push(shown(fit.start));
    if !details {
        return vec![first];
    }
    let exact = fit.freedom <= 0.0 || fit.missed < 1e-30 * fit.total.max(1e-300);
    let missed = if exact { 0.0 } else { fit.missed };
    let explained = fit.total - missed;
    let variance = if fit.freedom > 0.0 {
        missed / fit.freedom
    } else {
        0.0
    };
    let error_of = |factor: f64| number((variance * factor).max(0.0).sqrt());
    let mut second: Vec<Value> = fit.spreads.iter().rev().map(|&n| error_of(n)).collect();
    second.push(if with_start {
        error_of(fit.start_spread)
    } else {
        error("#N/A")
    });
    let share = if fit.total == 0.0 {
        1.0
    } else {
        explained / fit.total
    };
    let score = if variance == 0.0 {
        range_error()
    } else {
        number(explained / fit.used as f64 / variance)
    };
    let mut rows = vec![first, second];
    for pair in [
        [number(share), number(variance.sqrt())],
        [score, number(fit.freedom)],
        [number(explained), number(missed)],
    ] {
        let mut row = pair.to_vec();
        row.resize(fit.factors.len() + 1, error("#N/A"));
        rows.push(row);
    }
    rows
}

impl Engine<'_> {
    fn matrix(&mut self, arg: Operand) -> Result<Scalar<Matrix>> {
        match &arg {
            Operand::Scalar(found @ Value::Error(_)) => return Ok(Err(found.clone())),
            Operand::Areas(areas) if areas.len() != 1 => return Ok(Err(error("#VALUE!"))),
            _ => {}
        }
        let grid = self.materialize(arg)?;
        self.charge(size_of::<f64>() * grid.values.len())?;
        let values = grid.values.iter().map(|value| match value {
            Value::Number(n) => *n,
            _ => f64::NAN,
        });
        Ok(Ok(Matrix {
            rows: grid.shape.rows as usize,
            columns: grid.shape.columns as usize,
            values: values.collect(),
        }))
    }

    fn known_matrices(&mut self, args: Vec<Operand>) -> Result<Scalar<Vec<Option<Matrix>>>> {
        let mut found = Vec::new();
        for (index, arg) in args.into_iter().enumerate() {
            found.push(match arg {
                Operand::Missing if index == 0 => return Ok(Err(error("#VALUE!"))),
                Operand::Missing => None,
                arg => match self.matrix(arg)? {
                    Ok(matrix) => Some(matrix),
                    Err(error) => return Ok(Err(error)),
                },
            });
        }
        Ok(Ok(found))
    }

    fn switch(&mut self, arg: Option<Operand>, default: bool) -> Result<Scalar<bool>> {
        Ok(match arg {
            None | Some(Operand::Missing) => Ok(default),
            Some(arg) => logical(&self.scalar(arg)?),
        })
    }

    /// LINEST and LOGEST.
    pub(super) fn fitted(&mut self, log: bool, mut args: Vec<Operand>) -> Result<Operand> {
        let mut options = args.split_off(args.len().min(2)).into_iter();
        let mut known = match self.known_matrices(args)? {
            Ok(found) => found.into_iter().flatten(),
            Err(found) => return Ok(Operand::Scalar(found)),
        };
        let with_start = self.switch(options.next(), true)?;
        let details = self.switch(options.next(), false)?;
        let (with_start, details) = match (with_start, details) {
            (Ok(with_start), Ok(details)) => (with_start, details),
            (Err(found), _) | (_, Err(found)) => return Ok(Operand::Scalar(found)),
        };
        let Some(y) = known.next() else {
            return Ok(Operand::error("#VALUE!"));
        };
        let x = known.next().unwrap_or_else(|| Matrix::counting(&y));
        let known = match Known::new(&y, &x, log) {
            Ok(known) => known,
            Err(found) => return Ok(Operand::Scalar(found)),
        };
        let fit = fit(&known, with_start, || self.checkpoint())?;
        let rows = describe(&fit, log, with_start, details);
        let shape = Shape {
            rows: rows.len() as u32,
            columns: rows[0].len() as u32,
        };
        self.generate(shape, |row, column| {
            rows[row as usize][column as usize].clone()
        })
    }

    /// TREND and GROWTH.
    pub(super) fn continued(&mut self, log: bool, mut args: Vec<Operand>) -> Result<Operand> {
        let option = args.split_off(args.len().min(3)).pop();
        let mut matrices = match self.known_matrices(args)? {
            Ok(found) => found.into_iter(),
            Err(found) => return Ok(Operand::Scalar(found)),
        };
        let with_start = match self.switch(option, true)? {
            Ok(with_start) => with_start,
            Err(found) => return Ok(Operand::Scalar(found)),
        };
        let Some(y) = matrices.next().flatten() else {
            return Ok(Operand::error("#VALUE!"));
        };
        let x = matrices.next().flatten();
        let x = x.unwrap_or_else(|| Matrix::counting(&y));
        let known = match Known::new(&y, &x, log) {
            Ok(known) => known,
            Err(found) => return Ok(Operand::Scalar(found)),
        };
        let new = matrices.next().flatten().unwrap_or(x);
        if new.incomplete() {
            return Ok(Operand::error("#VALUE!"));
        }
        let variables = known.columns.len();
        let (rows, columns) = if variables == 1 {
            (new.rows, new.columns)
        } else if known.across && new.rows == variables {
            (1, new.columns)
        } else if !known.across && new.columns == variables {
            (new.rows, 1)
        } else {
            return Ok(Operand::error("#REF!"));
        };
        let fit = fit(&known, with_start, || self.checkpoint())?;
        let shape = Shape {
            rows: rows as u32,
            columns: columns as u32,
        };
        self.generate(shape, |row, column| {
            let (row, column) = (row as usize, column as usize);
            let value = |variable: usize| {
                new.values[if variables == 1 {
                    row * new.columns + column
                } else if known.across {
                    variable * new.columns + column
                } else {
                    row * new.columns + variable
                }]
            };
            let parts = fit.factors.iter().enumerate();
            let result = fit.start + sum(parts.map(|(i, factor)| factor * value(i)));
            number(if log { result.exp() } else { result })
        })
    }
}
