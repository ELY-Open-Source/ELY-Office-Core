use super::{Rule, Unit, Width, hard};
use crate::{LayoutError, Paragraph, TabAlignment, TabLeader};
use unicode_linebreak::{BreakClass, break_property};

pub(super) fn validate(p: &Paragraph) -> Result<(), LayoutError> {
    if p.tab_interval <= 0
        || p.tabs.first().is_some_and(|&stop| stop <= 0)
        || p.tabs.windows(2).any(|pair| pair[0] >= pair[1])
        || p.tab_stops
            .windows(2)
            .any(|pair| pair[0].position >= pair[1].position)
    {
        return Err(LayoutError::InvalidMetric);
    }
    for tab in &p.tab_stops {
        if let TabAlignment::Decimal(ch) = tab.alignment
            && (ch.is_whitespace() || ch.is_control() || ch.is_numeric())
        {
            return Err(LayoutError::InvalidStyle);
        }
    }
    Ok(())
}

pub(super) struct Field<'a> {
    pub text: &'a str,
    pub units: &'a [Unit],
    pub rules: &'a [Rule],
}

#[derive(Default)]
pub(super) struct Advance {
    pub width: i64,
    pub leader: TabLeader,
    pub alignment: TabAlignment,
}

fn digit(c: char) -> bool {
    break_property(c as u32) == BreakClass::Numeric
}

impl Field<'_> {
    fn offset(&self, alignment: TabAlignment, rtl: bool) -> i128 {
        if alignment == TabAlignment::Start {
            return 0;
        }
        let mut width = 0;
        let mut after_number = None;
        let mut in_number = false;
        let mut separator_at = None;
        for (unit, rule) in self.units.iter().zip(self.rules) {
            let value = &self.text[unit.bytes.clone()];
            if rule.width == Width::Tab || value.starts_with(hard) {
                break;
            }
            width += i128::from(rule.gap);
            if let TabAlignment::Decimal(separator) = alignment {
                if value.starts_with(separator) && separator_at.is_none() {
                    separator_at = Some(width);
                }
                if value.starts_with(digit) && (in_number || after_number.is_none()) {
                    after_number = Some(width + i128::from(unit.advance));
                    in_number = true;
                } else {
                    in_number = in_number
                        && matches!(
                            value,
                            "," | "." | "'" | "’" | "\u{a0}" | "\u{202f}" | "\u{66c}"
                        )
                        && self.text[unit.bytes.end..].starts_with(digit);
                }
            }
            if rule.width != Width::Zero {
                width += i128::from(unit.advance);
            }
        }
        match alignment {
            TabAlignment::Center => width / 2,
            // MS-OI29500 §2.1.556 places an implicit separator after the first number.
            TabAlignment::Decimal(_) => {
                let anchor = separator_at.or(after_number).unwrap_or(width);
                if rtl { width - anchor } else { anchor }
            }
            _ => width,
        }
    }

    pub fn next(&self, x: i128, p: &Paragraph) -> Result<Advance, LayoutError> {
        let origin = i128::from(p.tab_origin);
        let current = x + origin;
        let plain = p.tabs.partition_point(|&at| i128::from(at) <= x);
        let plain = p.tabs.get(plain).map(|&at| i128::from(at) + origin);
        let custom = p
            .tab_stops
            .partition_point(|stop| i128::from(stop.position) <= current);
        if let Some(stop) = p.tab_stops.get(custom)
            && plain.is_none_or(|at| i128::from(stop.position) <= at)
        {
            let width = i128::from(stop.position)
                - current
                - self.offset(stop.alignment, p.rtl == Some(true));
            let width = i64::try_from(width.max(0)).map_err(|_| LayoutError::InvalidMetric)?;
            return Ok(Advance {
                width,
                leader: stop.leader,
                alignment: stop.alignment,
            });
        }
        let width = if let Some(at) = plain {
            at - current
        } else {
            let interval = i128::from(p.tab_interval);
            interval - current.rem_euclid(interval)
        };
        Ok(Advance {
            width: width as i64,
            ..Advance::default()
        })
    }
}
