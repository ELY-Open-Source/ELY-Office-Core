//! Places of the names below the bars. The limits come from pictures of Excel.
use super::{Font, Painter, Result};

const ELLIPSIS: char = '\u{2026}';
/// The share of the height below title and legend that names may take.
const ROOM: f64 = 0.35;
/// How many bars a turned name may reach across.
const REACH: f64 = 1.56;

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

    /// `height` is what title and legend leave to the chart.
    pub(super) fn arrange(
        &mut self,
        names: &[&str],
        height: f64,
        slot: f64,
        line: f64,
        font: &Font,
    ) -> Result<Names> {
        let mut widest = 0f64;
        for name in names {
            widest = widest.max(self.measure(name, font)?);
        }
        let most = height * ROOM;
        let pair = (slot * 1.3).min(most).max(slot);
        let (arrangement, limit) = if widest <= slot - 2. {
            (Arrangement::Rows(1), slot)
        } else if widest <= pair || slot * 1.3 >= most {
            (Arrangement::Rows(2), pair)
        } else {
            // Turned as little as possible while neighbours stay a line apart.
            let fits = |angle: &f64| {
                let (sin, cos) = angle.to_radians().sin_cos();
                slot * sin >= line && widest.min(most) * cos + line * sin <= REACH * slot
            };
            let angle = [30., 60.].into_iter().find(fits).unwrap_or(90.);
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
                // Excel leaves the whole room when it cuts a name.
                let (sin, cos) = angle.to_radians().sin_cos();
                widest.min(most) * sin + line * cos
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
