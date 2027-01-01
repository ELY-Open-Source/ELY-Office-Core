use super::*;

fn numeric(engine: &mut Engine<'_>, operand: Operand) -> Checked<Vec<f64>> {
    let grid = engine.materialize(operand)?;
    engine.charge(grid.values.len() * size_of::<f64>())?;
    let mut result = Vec::with_capacity(grid.values.len());
    for value in grid.values {
        match value {
            Value::Number(n) => result.push(n),
            Value::Error(_) => return Err(value.into()),
            _ => return Err(invalid().into()),
        }
    }
    Ok(result)
}

fn work(engine: &mut Engine<'_>, m: u32, n: u32, k: u32) -> Checked<()> {
    let terms = (m as usize)
        .checked_mul(n as usize)
        .and_then(|size| size.checked_mul(k as usize))
        .ok_or(EvalError::Limit)?;
    engine.steps(terms)?;
    Ok(())
}

fn product(engine: &mut Engine<'_>, left: Operand, right: Operand) -> Checked<Operand> {
    let a = rectangle(&left)?;
    let b = rectangle(&right)?;
    if a.columns != b.rows {
        // Values are converted before the sizes are compared. A range too large to read holds blank cells.
        for operand in [left, right] {
            let size = operand.shape();
            if u64::from(size.rows) * u64::from(size.columns) <= engine.context.cell_limit as u64 {
                numeric(engine, operand)?;
            }
        }
        return Err(invalid().into());
    }
    work(engine, a.rows, b.columns, a.columns)?;
    let left = numeric(engine, left)?;
    let right = numeric(engine, right)?;
    let shape = Shape {
        rows: a.rows,
        columns: b.columns,
    };
    let stride = b.columns as usize;
    let n = a.columns as usize;
    let mut overflow = false;
    let output = engine.generate(shape, |row, col| {
        let mut sum = 0.0_f64;
        let mut residual = 0.0;
        for i in 0..n {
            let x = left[row as usize * n + i] * right[i * stride + col as usize];
            let next = sum + x;
            residual += if sum.abs() >= x.abs() {
                (sum - next) + x
            } else {
                (x - next) + sum
            };
            sum = next;
        }
        overflow |= !(sum + residual).is_finite();
        scalar::number(sum + residual)
    })?;
    if overflow {
        return Err(scalar::error("#NUM!").into());
    }
    Ok(output)
}

// Keep the product of pivots scaled even when a partial determinant overflows.
fn determinant(lu: &[f64], n: usize, sign: f64) -> Value {
    let (mut fraction, mut exponent) = (sign, 0i64);
    for i in 0..n {
        let d = lu[i * n + i];
        let bits = d.abs().to_bits();
        let mantissa = (bits & ((1_u64 << 52) - 1)) | (1023_u64 << 52);
        fraction *= f64::from_bits(mantissa).copysign(d);
        exponent += (bits >> 52) as i64 - 1023;
        if fraction.abs() >= 2.0 {
            fraction *= 0.5;
            exponent += 1;
        }
    }
    match exponent {
        ..=-1023 => Value::Number(0.0),
        1024.. => scalar::error("#NUM!"),
        _ => scalar::number(fraction * f64::from_bits(((exponent + 1023) as u64) << 52)),
    }
}

fn solve(engine: &mut Engine<'_>, input: Operand, inverse: bool) -> Checked<Operand> {
    let shape = rectangle(&input)?;
    if shape.rows != shape.columns {
        return Err(invalid().into());
    }
    work(engine, shape.rows, shape.rows, shape.rows)?;
    let mut lu = numeric(engine, input)?;
    let n = shape.rows as usize;
    let mut order: Vec<_> = (0..n).collect();
    let mut sign = 1.0;
    for column in 0..n {
        let mut pivot = column;
        for r in column + 1..n {
            if lu[r * n + column].abs() > lu[pivot * n + column].abs() {
                pivot = r;
            }
        }
        if pivot != column {
            for j in 0..n {
                lu.swap(pivot * n + j, column * n + j);
            }
            order.swap(pivot, column);
            sign = -sign;
        }
        let diagonal = lu[column * n + column];
        if !diagonal.is_normal() {
            if !diagonal.is_finite() || inverse {
                return Err(scalar::error("#NUM!").into());
            }
            return Ok(Operand::Scalar(Value::Number(0.0)));
        }
        for row in column + 1..n {
            let ratio = lu[row * n + column] / diagonal;
            lu[row * n + column] = ratio;
            for j in column + 1..n {
                let updated = lu[row * n + j] - ratio * lu[column * n + j];
                if !updated.is_finite() {
                    return Err(scalar::error("#NUM!").into());
                }
                lu[row * n + j] = updated;
            }
        }
    }
    if !inverse {
        return Ok(Operand::Scalar(determinant(&lu, n, sign)));
    }
    let mut out = engine.grid(shape)?;
    out.values.resize(n * n, Value::Blank);
    let mut solution = vec![0.0; n];
    for col in 0..n {
        // Solve L y = P e_j and U x = y using the same row permutation as the factorization.
        for i in 0..n {
            let mut rhs = if order[i] == col { 1.0 } else { 0.0 };
            for j in 0..i {
                rhs -= lu[i * n + j] * solution[j];
            }
            solution[i] = rhs;
        }
        for i in (0..n).rev() {
            let mut rhs = solution[i];
            for j in i + 1..n {
                rhs -= lu[i * n + j] * solution[j];
            }
            let value = rhs / lu[i * n + i];
            if !value.is_finite() {
                return Err(scalar::error("#NUM!").into());
            }
            solution[i] = value;
            out.values[i * n + col] = scalar::number(value);
        }
    }
    Ok(out.result())
}

pub(super) fn apply(engine: &mut Engine<'_>, name: &str, mut args: Args) -> Checked<Operand> {
    let first = next(&mut args)?;
    match name {
        "MUNIT" => {
            let n = integer(&engine.scalar(first)?, engine.culture)?;
            if n < 1 {
                return Err(invalid().into());
            }
            let size = u32::try_from(n).map_err(|_| EvalError::Limit)?;
            Ok(engine.generate(
                Shape {
                    rows: size,
                    columns: size,
                },
                |r, c| Value::Number(if r == c { 1.0 } else { 0.0 }),
            )?)
        }
        "MMULT" => product(engine, first, next(&mut args)?),
        "MINVERSE" | "MDETERM" => solve(engine, first, name == "MINVERSE"),
        _ => Err(EvalError::Unsupported(name.into()).into()),
    }
}
