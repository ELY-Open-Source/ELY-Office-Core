use eoc_model::{CalculatedValue as Value, PivotFunction as Function, PivotItem};

/// Adds and rounds like Excel 16, which keeps plain running sums of the numbers and of their squares.
#[derive(Default)]
pub(super) struct Aggregate<'a> {
    /// Values that are not blank.
    filled: u32,
    numbers: u32,
    value: f64,
    squares: f64,
    error: Option<&'a str>,
}

impl<'a> Aggregate<'a> {
    pub(super) fn add(&mut self, function: Function, item: &'a PivotItem) {
        use Function::*;
        if item.is_blank() {
            return;
        }
        self.filled += 1;
        if self.error.is_some() {
            return;
        }
        if function == Count {
            self.error = item.error();
            return;
        }
        let Some(n) = item.as_number() else {
            if function != CountNumbers {
                self.error = item.error();
            }
            return;
        };
        self.numbers += 1;
        match function {
            Count | CountNumbers => {}
            Min | Max | Product if self.numbers == 1 => self.value = n,
            Min => self.value = self.value.min(n),
            Max => self.value = self.value.max(n),
            Product => self.value *= n,
            Sum | Average => self.value += n,
            StdDev | StdDevP | Variance | VarianceP => {
                self.value += n;
                self.squares += n * n;
            }
        }
        if !self.value.is_finite() || !self.squares.is_finite() {
            self.error = Some("#NUM!");
        }
    }

    /// Like `finish`, but a count over an error is that error, as Excel shows it above the innermost
    /// cells when other functions stand beside the count.
    pub(super) fn total(&self, function: Function) -> Value {
        match self.error {
            Some(code) => Value::Error(code.into()),
            None => self.finish(function),
        }
    }

    pub(super) fn finish(&self, function: Function) -> Value {
        use Function::*;
        if self.filled == 0 {
            return Value::Blank;
        }
        if function == Count {
            return Value::Number(f64::from(self.filled));
        }
        if let Some(code) = self.error {
            return Value::Error(code.into());
        }
        let n = f64::from(self.numbers);
        let sample = matches!(function, StdDev | Variance);
        let result = match function {
            Count | CountNumbers => n,
            Sum | Min | Max | Product => self.value,
            _ if self.numbers <= u32::from(sample) => return Value::Error("#DIV/0!".into()),
            Average => self.value / n,
            StdDev | StdDevP | Variance | VarianceP => {
                // The two forms are equal, but round differently.
                let variance = if sample {
                    (self.squares - self.value * self.value / n) / (n - 1.)
                } else {
                    (n * self.squares - self.value * self.value) / (n * n)
                };
                let variance = variance.max(0.);
                if matches!(function, StdDev | StdDevP) {
                    variance.sqrt()
                } else {
                    variance
                }
            }
        };
        if result.is_finite() {
            Value::Number(result)
        } else {
            Value::Error("#NUM!".into())
        }
    }
}
