use super::{Point, Result, invalid};
use eoc_model::Trendline;

pub(super) fn samples(kind: Trendline, values: &[Option<Point>]) -> Result<Vec<Vec<Point>>> {
    if let Trendline::MovingAverage(period) = kind {
        if !(2..=255).contains(&period) {
            return Err(invalid());
        }
        let count = usize::from(period);
        let mut runs = Vec::new();
        for group in values.split(Option::is_none) {
            if group.len() < count {
                continue;
            }
            let mut run = Vec::with_capacity(group.len() - count + 1);
            let mut y = 0.;
            for (index, p) in group.iter().flatten().enumerate() {
                if index >= count {
                    y -= group[index - count].ok_or_else(invalid)?.y / f64::from(period);
                }
                y += p.y / f64::from(period);
                if !y.is_finite() {
                    return Err(invalid());
                }
                if index + 1 >= count {
                    run.push(Point { x: p.x, y });
                }
            }
            runs.push(run);
        }
        if runs.is_empty() {
            return Err(invalid());
        }
        return Ok(runs);
    }
    let degree = match kind {
        Trendline::Polynomial(n) if (2..=6).contains(&n) => usize::from(n),
        Trendline::Polynomial(_) => return Err(invalid()),
        _ => 1,
    };
    let log_x = matches!(kind, Trendline::Logarithmic | Trendline::Power);
    let log_y = matches!(kind, Trendline::Exponential | Trendline::Power);
    let tx = |x: f64| if log_x { x.ln() } else { x };
    let ty = |y: f64| if log_y { y.ln() } else { y };
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    let mut scale = 0.;
    for &Point { x, y } in values.iter().flatten() {
        if (log_x && x <= 0.) || (log_y && y <= 0.) {
            return Err(invalid());
        }
        min = min.min(x);
        max = max.max(x);
        scale = ty(y).abs().max(scale);
    }
    if min >= max {
        return Err(invalid());
    }
    if scale == 0. {
        scale = 1.;
    }
    let center = tx(min).midpoint(tx(max));
    let radius = (tx(max) - center).max(center - tx(min));
    if radius <= 0. || !radius.is_finite() {
        return Err(invalid());
    }
    let z = |x: f64| (tx(x) - center) / radius;
    // Incremental QR with Givens rotations avoids squaring the condition number of the fit.
    let mut r = [[0_f64; 8]; 7];
    for &Point { x, y } in values.iter().flatten() {
        let mut row = [1.; 8];
        let v = z(x);
        for i in 1..=degree {
            row[i] = row[i - 1] * v;
        }
        row[degree + 1] = ty(y) / scale;
        for i in 0..=degree {
            let norm = r[i][i].hypot(row[i]);
            if norm == 0. {
                continue;
            }
            let (c, s) = (r[i][i] / norm, row[i] / norm);
            for (a, b) in r[i][i..=degree + 1]
                .iter_mut()
                .zip(&mut row[i..=degree + 1])
            {
                (*a, *b) = (c * *a + s * *b, -s * *a + c * *b);
            }
        }
    }
    let mut coefficients = [0.; 7];
    for i in (0..=degree).rev() {
        if r[i][i].abs() <= f64::EPSILON * r[0][0] * 64. {
            return Err(invalid());
        }
        let rest = (i + 1..=degree)
            .map(|j| r[i][j] * coefficients[j])
            .sum::<f64>();
        coefficients[i] = (r[i][degree + 1] - rest) / r[i][i];
    }
    let mut curve = Vec::new();
    for i in 0..=64 {
        let t = f64::from(i) / 64.;
        let x = min * (1. - t) + max * t;
        let value = coefficients[..=degree]
            .iter()
            .rev()
            .fold(0., |a, b| a * z(x) + b)
            * scale;
        let y = if log_y { value.exp() } else { value };
        if !x.is_finite() || !y.is_finite() {
            return Err(invalid());
        }
        curve.push(Point { x, y });
    }
    Ok(vec![curve])
}
