use eoc_model::{CalculatedValue as Value, PivotFunction as Function, PivotItem};

#[derive(Default)]
pub(super) struct Aggregate<'a> {
    count: u32,
    value: f64,
    extra: f64,
    error: Option<&'a str>,
}

impl<'a> Aggregate<'a> {
    pub(super) fn add(&mut self, function: Function, item: &'a PivotItem) {
        use Function::*;
        if self.error.is_some() || item.is_blank() {
            return;
        }
        if function == Count {
            self.count += 1;
            return;
        }
        let Some(n) = item.as_number() else {
            if function != CountNumbers {
                self.error = item.error();
            }
            return;
        };
        self.count += 1;
        match function {
            Count | CountNumbers => {}
            Sum | Average => {
                let next = self.value + n;
                self.extra += if n.abs() > self.value.abs() {
                    (n - next) + self.value
                } else {
                    (self.value - next) + n
                };
                self.value = next;
            }
            Min | Max | Product if self.count == 1 => self.value = n,
            Min => self.value = self.value.min(n),
            Max => self.value = self.value.max(n),
            Product => self.value *= n,
            StdDev | StdDevP | Variance | VarianceP => {
                // Welford's recurrence uses all records at every subtotal depth.
                let delta = n - self.value;
                self.value += delta / f64::from(self.count);
                self.extra += delta * (n - self.value);
            }
        }
        if !self.value.is_finite() || !self.extra.is_finite() {
            self.error = Some("#NUM!");
        }
    }

    pub(super) fn finish(&self, function: Function) -> Value {
        use Function::*;
        if let Some(code) = self.error {
            return Value::Error(code.into());
        }
        let count = f64::from(self.count);
        let result = match function {
            Count | CountNumbers => count,
            Sum => self.value + self.extra,
            Average if self.count == 0 => return Value::Error("#DIV/0!".into()),
            Average => (self.value + self.extra) / count,
            Min | Max | Product if self.count == 0 => return Value::Blank,
            Min | Max | Product => self.value,
            StdDev | StdDevP | Variance | VarianceP => {
                let offset = u32::from(matches!(function, StdDev | Variance));
                if self.count <= offset {
                    return Value::Error("#DIV/0!".into());
                }
                let variance = self.extra.max(0.) / f64::from(self.count - offset);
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
