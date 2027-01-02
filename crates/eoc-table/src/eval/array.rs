use super::{
    Binary, CellAddress, CellRange, Engine, EvalError, Result, Unary, Value, scalar, start,
};

#[derive(Clone, Copy)]
pub(super) struct Shape {
    pub rows: u32,
    pub columns: u32,
}

impl Shape {
    pub const ONE: Self = Self {
        rows: 1,
        columns: 1,
    };

    pub fn of(area: CellRange) -> Self {
        Self {
            rows: area.row_count,
            columns: area.column_count,
        }
    }

    pub fn join(self, other: Self) -> Self {
        Self {
            rows: self.rows.max(other.rows),
            columns: self.columns.max(other.columns),
        }
    }

    pub fn single(self) -> bool {
        self.rows == 1 && self.columns == 1
    }

    pub(super) fn index(self, row: u32, column: u32) -> Option<usize> {
        let r = if self.rows == 1 { 0 } else { row };
        let c = if self.columns == 1 { 0 } else { column };
        (r < self.rows && c < self.columns).then(|| r as usize * self.columns as usize + c as usize)
    }
}

#[derive(Clone)]
pub(super) struct Grid {
    pub shape: Shape,
    pub values: Vec<Value>,
}

impl Grid {
    pub fn one(value: Value) -> Self {
        Self {
            shape: Shape::ONE,
            values: vec![value],
        }
    }

    pub fn get(&self, row: u32, column: u32) -> Option<&Value> {
        self.values.get(self.shape.index(row, column)?)
    }

    pub fn result(mut self) -> Operand {
        if self.shape.single() {
            Operand::Scalar(self.values.remove(0))
        } else {
            Operand::Array(self)
        }
    }
}

#[derive(Clone)]
pub(super) enum Operand {
    Missing,
    Scalar(Value),
    Array(Grid),
    Areas(Vec<CellRange>),
}

impl Operand {
    pub fn error(code: &str) -> Self {
        Self::Scalar(scalar::error(code))
    }

    pub fn area(area: CellRange) -> Self {
        Self::Areas(vec![area])
    }

    pub fn shape(&self) -> Shape {
        match self {
            Self::Array(grid) => grid.shape,
            Self::Areas(areas) if areas.len() == 1 => Shape::of(areas[0]),
            _ => Shape::ONE,
        }
    }

    pub fn into_scalar(self) -> Value {
        match self {
            Self::Missing => Value::Number(0.0),
            Self::Scalar(value) => value,
            Self::Array(mut grid) if grid.shape.single() => grid.values.remove(0),
            _ => scalar::error("#VALUE!"),
        }
    }
}

/// A calculation with an array of one cell gives another one. Only GROUPBY and its kin tell it from a value.
pub(super) fn sized(result: Operand, array: bool) -> Operand {
    match result {
        Operand::Scalar(value) if array => Operand::Array(Grid::one(value)),
        result => result,
    }
}

impl Engine<'_> {
    pub(super) fn selected(&mut self, operand: &Operand, row: u32, column: u32) -> Result<Value> {
        match operand {
            Operand::Missing => Ok(Value::Number(0.0)),
            Operand::Scalar(value) => Ok(value.clone()),
            Operand::Array(grid) => Ok(grid
                .get(row, column)
                .cloned()
                .unwrap_or_else(|| scalar::error("#N/A"))),
            Operand::Areas(areas) => {
                let [area] = areas.as_slice() else {
                    return Ok(scalar::error("#VALUE!"));
                };
                let r = if area.row_count == 1 { 0 } else { row };
                let c = if area.column_count == 1 { 0 } else { column };
                if r >= area.row_count || c >= area.column_count {
                    return Ok(scalar::error("#N/A"));
                }
                let address = CellAddress {
                    table: area.table,
                    row: area.first_row + r,
                    column: area.first_column + c,
                };
                self.dependency(super::single(address))?;
                self.value(address)
            }
        }
    }

    pub(super) fn grid(&mut self, shape: Shape) -> Result<Grid> {
        let count = (shape.rows as usize)
            .checked_mul(shape.columns as usize)
            .ok_or(EvalError::Limit)?;
        if count == 0 || count > self.context.cell_limit {
            return Err(EvalError::Limit);
        }
        if count >= super::CANCEL_BATCH {
            self.checkpoint()?;
        }
        self.charge(
            count
                .checked_mul(size_of::<Value>())
                .ok_or(EvalError::Limit)?,
        )?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(count)
            .map_err(|_| EvalError::Limit)?;
        Ok(Grid { shape, values })
    }

    pub(super) fn generate(
        &mut self,
        shape: Shape,
        mut make: impl FnMut(u32, u32) -> Value,
    ) -> Result<Operand> {
        let mut grid = self.grid(shape)?;
        for row in 0..shape.rows {
            for column in 0..shape.columns {
                self.batch(grid.values.len())?;
                let value = make(row, column);
                if let Value::Text(s) | Value::Error(s) = &value {
                    self.charge(s.len())?;
                }
                grid.values.push(value);
            }
        }
        Ok(grid.result())
    }

    pub(super) fn materialize(&mut self, operand: Operand) -> Result<Grid> {
        match operand {
            Operand::Array(grid) => Ok(grid),
            Operand::Areas(areas) if areas.len() == 1 => {
                let area = areas[0];
                self.dependency(area)?;
                let mut grid = self.grid(Shape::of(area))?;
                for row in area.first_row..area.first_row + area.row_count {
                    for column in area.first_column..area.first_column + area.column_count {
                        grid.values.push(self.value(CellAddress {
                            table: area.table,
                            row,
                            column,
                        })?);
                    }
                }
                Ok(grid)
            }
            other => Ok(Grid::one(other.into_scalar())),
        }
    }

    /// The value of a single cell in place of its address.
    pub(super) fn single(&mut self, operand: Operand) -> Result<Operand> {
        match &operand {
            Operand::Areas(areas) if matches!(areas.as_slice(), [one] if Shape::of(*one).single()) => {
                Ok(Operand::Scalar(self.scalar(operand)?))
            }
            _ => Ok(operand),
        }
    }

    pub(super) fn scalar(&mut self, operand: Operand) -> Result<Value> {
        if let Operand::Areas(ref areas) = operand
            && let [area] = areas.as_slice()
        {
            if !Shape::of(*area).single() {
                return Ok(scalar::error("#VALUE!"));
            }
            self.dependency(*area)?;
            self.value(start(*area))
        } else {
            Ok(operand.into_scalar())
        }
    }

    pub(super) fn map_scalars(
        &mut self,
        args: Vec<Operand>,
        mut apply: impl FnMut(&[Value]) -> Value,
    ) -> Result<Operand> {
        let mut grids = Vec::with_capacity(args.len());
        let mut shape = Shape::ONE;
        let array = args.iter().any(|arg| matches!(arg, Operand::Array(_)));
        for arg in args {
            let grid = match arg {
                Operand::Missing => Grid::one(Value::Blank),
                other => self.materialize(other)?,
            };
            shape = shape.join(grid.shape);
            grids.push(grid);
        }
        let mut inputs = Vec::with_capacity(grids.len());
        let result = self.generate(shape, |row, col| {
            inputs.clear();
            inputs.extend(grids.iter().map(|grid| {
                grid.get(row, col)
                    .cloned()
                    .unwrap_or_else(|| scalar::error("#N/A"))
            }));
            apply(&inputs)
        })?;
        Ok(sized(result, array))
    }

    pub(super) fn unary(&mut self, op: Unary, input: Operand) -> Result<Operand> {
        match op {
            Unary::Spill => self.spilled(input),
            Unary::ImplicitIntersection => Ok(self.implicit(input)),
            _ => {
                let array = matches!(input, Operand::Array(_));
                let grid = self.materialize(input)?;
                let culture = self.culture;
                let result = self.generate(grid.shape, |r, c| {
                    scalar::unary(
                        op,
                        &grid.values[r as usize * grid.shape.columns as usize + c as usize],
                        culture,
                    )
                })?;
                Ok(sized(result, array))
            }
        }
    }

    pub(super) fn binary(
        &mut self,
        op: Binary,
        a: Operand,
        b: Operand,
        terminal: bool,
    ) -> Result<Operand> {
        if matches!(op, Binary::Union | Binary::Intersection | Binary::Range) {
            return self.combine(op, a, b);
        }
        // A parameter without a value acts like an empty cell.
        let given = |operand| match operand {
            Operand::Missing => Operand::Scalar(Value::Blank),
            operand => operand,
        };
        let array = matches!(a, Operand::Array(_)) || matches!(b, Operand::Array(_));
        let left = self.materialize(given(a))?;
        let right = self.materialize(given(b))?;
        let culture = self.culture;
        let result = self.generate(left.shape.join(right.shape), |row, col| {
            match (left.get(row, col), right.get(row, col)) {
                (Some(a), Some(b)) => scalar::binary(op, a, b, terminal, culture),
                _ => scalar::error("#N/A"),
            }
        })?;
        Ok(sized(result, array))
    }
}
