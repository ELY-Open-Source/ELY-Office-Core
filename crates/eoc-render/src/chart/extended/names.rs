//! Places of the names below the bars. The limits come from pictures of Excel.
use super::{Font, Painter, Result};

const ELLIPSIS: char = '\u{2026}';

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Arrangement {
    /// One or two rows that take turns, the first name in the lower one.
    Rows(usize),
    /// Degrees against the clock.
    Turned(f64),
}

pub(super) struct Names {
    pub arrangement: Arrangement,
    pub texts: Vec<String>,
    /// Widths of the shown texts.
    pub widths: Vec<f64>,
    /// Height below the gap of the axis.
    pub height: f64,
}

impl Painter<'_, '_> {
    /// Whole words that fit, or as many letters of the first word.
    pub(super) fn shortened(
        &mut self,
        text: &str,
        limit: f64,
        font: &Font,
    ) -> Result<(String, f64)> {
        let width = self.measure(text, font)?;
        if width <= limit {
            return Ok((text.to_owned(), width));
        }
        let mut best = None;
        let breaks = text.match_indices(' ').map(|(at, _)| at);
        for end in breaks {
            let short = format!("{}{ELLIPSIS}", text[..end].trim_end());
            let width = self.measure(&short, font)?;
            if width > limit {
                break;
            }
            best = Some((short, width));
        }
        if let Some(best) = best {
            return Ok(best);
        }
        let mut best = (ELLIPSIS.to_string(), 0.);
        for (end, _) in text.char_indices().skip(1) {
            let short = format!("{}{ELLIPSIS}", &text[..end]);
            let width = self.measure(&short, font)?;
            if width > limit {
                break;
            }
            best = (short, width);
        }
        Ok(best)
    }

    pub(super) fn arrange(
        &mut self,
        names: &[&str],
        slot: f64,
        line: f64,
        font: &Font,
    ) -> Result<Names> {
        let mut widest = 0f64;
        for name in names {
            widest = widest.max(self.measure(name, font)?);
        }
        let most = self.builder.whole.bottom * 0.264;
        let pair = (slot * 1.3).min(most).max(slot);
        let (arrangement, limit) = if widest <= slot - 2. {
            (Arrangement::Rows(1), slot)
        } else if widest <= pair || slot * 1.3 >= most {
            (Arrangement::Rows(2), pair)
        } else {
            // Turned as little as possible while neighbours stay a line apart.
            let long = widest.min(most) / slot;
            let angle = if slot * 0.5 >= line && long <= 1.51 {
                30.
            } else if slot * 0.866 >= line && long <= 2.43 {
                60.
            } else {
                90.
            };
            (Arrangement::Turned(angle), most)
        };
        let mut texts = Vec::with_capacity(names.len());
        let mut widths = Vec::with_capacity(names.len());
        for name in names {
            let (text, width) = self.shortened(name, limit, font)?;
            texts.push(text);
            widths.push(width);
        }
        let height = match arrangement {
            Arrangement::Rows(rows) => rows as f64 * line,
            Arrangement::Turned(angle) => {
                let longest = widths.iter().copied().fold(0., f64::max);
                let (sin, cos) = angle.to_radians().sin_cos();
                longest * sin + line * cos
            }
        };
        Ok(Names {
            arrangement,
            texts,
            widths,
            height,
        })
    }
}
