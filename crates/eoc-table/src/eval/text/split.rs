//! TEXTBEFORE and TEXTAFTER.
use super::{Engine, EvalError, Operand, Result, Value, invalid, scalar, upper};

/// The places of a delimiter in a text, as first and last character.
struct Delimiters {
    texts: Vec<Vec<char>>,
    folded: bool,
}

impl Delimiters {
    fn at(&self, text: &[char]) -> Option<usize> {
        self.texts
            .iter()
            .filter(|delimiter| text.starts_with(delimiter))
            .map(Vec::len)
            .max()
    }

    fn before(&self, text: &[char]) -> Option<usize> {
        self.texts
            .iter()
            .filter(|delimiter| text.ends_with(delimiter))
            .map(Vec::len)
            .max()
    }

    fn prepare(&self, text: &str) -> Vec<char> {
        if self.folded {
            text.chars().map(upper).collect()
        } else {
            text.chars().collect()
        }
    }

    /// The nth place from the start, or from the end for a negative number.
    fn nth(&self, text: &[char], instance: i64, ends: bool) -> Option<(usize, usize)> {
        let mut left = instance.unsigned_abs();
        if instance > 0 {
            let mut from = 0;
            while from < text.len() {
                let Some(size) = self.at(&text[from..]) else {
                    from += 1;
                    continue;
                };
                left -= 1;
                if left == 0 {
                    return Some((from, from + size));
                }
                from += size.max(1);
            }
            return (ends && left == 1).then_some((text.len(), text.len()));
        }
        let mut to = text.len();
        while to > 0 {
            let Some(size) = self.before(&text[..to]) else {
                to -= 1;
                continue;
            };
            left -= 1;
            if left == 0 {
                return Some((to - size, to));
            }
            to -= size.max(1);
        }
        (ends && left == 1).then_some((0, 0))
    }
}

type Found<T> = std::result::Result<T, Value>;

impl Engine<'_> {
    fn delimiters(&mut self, arg: Operand, folded: bool) -> Result<Found<Delimiters>> {
        let mut texts = Vec::new();
        for value in self.every_value(arg, true)? {
            match scalar::text(&value, self.culture) {
                Ok(text) if folded => texts.push(text.chars().map(upper).collect()),
                Ok(text) => texts.push(text.chars().collect()),
                Err(error) => return Ok(Err(error)),
            }
        }
        Ok(Ok(Delimiters { texts, folded }))
    }

    /// An optional whole number or logical value.
    fn choice(&mut self, arg: Option<Operand>, default: f64) -> Result<Found<f64>> {
        Ok(match arg {
            None | Some(Operand::Missing) => Ok(default),
            Some(other) => scalar::numeric(&self.scalar(other)?, self.culture).map(f64::trunc),
        })
    }

    pub(super) fn text_beside(&mut self, before: bool, args: Vec<Operand>) -> Result<Operand> {
        let culture = self.culture;
        let counted = !matches!(args.get(2), None | Some(Operand::Missing));
        // An error among the single arguments comes before every complaint about them.
        let wrong = args.iter().skip(1).take(4).find_map(|arg| match arg {
            Operand::Scalar(error @ Value::Error(_)) => Some(error.clone()),
            _ => None,
        });
        let mut args = args.into_iter();
        let source = args.next().ok_or(EvalError::Limit)?;
        let delimiter = args.next().ok_or(EvalError::Limit)?;
        let instance = match args.next() {
            None | Some(Operand::Missing) => Operand::Scalar(Value::Number(1.0)),
            Some(other) => other,
        };
        let mut modes = [false; 2];
        let mut unfit = None;
        for mode in &mut modes {
            match self.choice(args.next(), 0.0)? {
                Ok(chosen) if chosen == 0.0 || chosen == 1.0 => *mode = chosen == 1.0,
                Ok(_) => unfit = Some(invalid()),
                Err(error) => unfit = Some(error),
            }
        }
        let [folded, ends] = modes;
        let missing = match args.next() {
            None | Some(Operand::Missing) => Operand::error("#N/A"),
            Some(other) => other,
        };
        let (delimiters, wrong) = match self.delimiters(delimiter, folded)? {
            Ok(delimiters) => (delimiters, wrong),
            Err(error) => (
                Delimiters {
                    texts: Vec::new(),
                    folded,
                },
                wrong.or(Some(error)),
            ),
        };
        let shortest = delimiters.texts.iter().map(Vec::len).min().unwrap_or(0);
        self.map_scalars(vec![source, instance, missing], |values| {
            let found = || -> Found<Value> {
                let text = scalar::text(&values[0], culture)?;
                if let Some(error) = wrong.as_ref().or(unfit.as_ref()) {
                    return Err(error.clone());
                }
                let instance = scalar::numeric(&values[1], culture)?.floor() as i64;
                let original: Vec<char> = text.chars().collect();
                if instance == 0 {
                    return Err(invalid());
                }
                if shortest == 0 {
                    // An empty delimiter stands at the start, or at the end when counted from there.
                    let whole = before == (instance < 0 || original.len() < 2);
                    return Ok(Value::Text(if whole { text } else { String::new() }));
                }
                let places = (original.len() + 1).saturating_sub(shortest);
                if counted && instance.unsigned_abs() > places as u64 {
                    return Err(invalid());
                }
                let place = if original.is_empty() {
                    None
                } else {
                    delimiters.nth(&delimiters.prepare(&text), instance, ends)
                };
                Ok(match place {
                    Some((at, _)) if before => Value::Text(original[..at].iter().collect()),
                    Some((_, end)) => Value::Text(original[end..].iter().collect()),
                    None => Value::Text(scalar::text(&values[2], culture)?),
                })
            };
            found().unwrap_or_else(|error| error)
        })
    }
}
