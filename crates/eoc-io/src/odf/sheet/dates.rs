//! ODF Part 3 §§9.4.2, 19.618. Durations and date-time fractions are measured in days.
use super::{OFFICE, TABLE};
use crate::{Error, Result};
use eoc_table::format::DateSystem;
use roxmltree::Node;

fn unsigned(raw: &str) -> Result<u64> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::InvalidXml);
    }
    raw.parse().map_err(|_| Error::Unsupported)
}

fn civil(raw: &str) -> Result<(i32, u8, u8)> {
    if raw.ends_with('Z') || raw.starts_with('-') || raw.len() > 10 {
        return Err(Error::Unsupported);
    }
    let mut parts = raw.split('-');
    let mut part = |digits| {
        let text = parts
            .next()
            .filter(|s| s.len() == digits)
            .ok_or(Error::InvalidXml)?;
        unsigned(text)
    };
    let result = (part(4)? as i32, part(2)? as u8, part(2)? as u8);
    if parts.next().is_some() {
        return Err(Error::InvalidXml);
    }
    Ok(result)
}

pub(super) fn epoch(root: Node<'_, '_>) -> Result<DateSystem> {
    let Some(book) = root
        .children()
        .find(|n| n.has_tag_name((OFFICE, "body")))
        .and_then(|body| {
            body.children()
                .find(|n| n.has_tag_name((OFFICE, "spreadsheet")))
        })
    else {
        return Ok(DateSystem::ODF);
    };
    let mut dates = book
        .children()
        .filter(|n| n.has_tag_name((TABLE, "calculation-settings")))
        .flat_map(|n| n.children())
        .filter(|n| n.has_tag_name((TABLE, "null-date")));
    let first = dates.next();
    if dates.next().is_some() {
        return Err(Error::InvalidXml);
    }
    let Some(value) = first.and_then(|n| n.attribute((TABLE, "date-value"))) else {
        return Ok(DateSystem::ODF);
    };
    let (year, month, day) = civil(value.trim())?;
    DateSystem::ODF
        .serial(year, month, day)
        .map_err(|_| Error::InvalidXml)?;
    Ok(DateSystem::Odf { year, month, day })
}

fn seconds(text: &str) -> Result<f64> {
    let Some((whole, fraction)) = text.split_once('.') else {
        return unsigned(text).map(|n| n as f64);
    };
    unsigned(whole)?;
    if fraction.is_empty() || !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::InvalidXml);
    }
    crate::xml::finite_number(text)
}

pub(crate) fn date(text: &str, system: DateSystem) -> Result<f64> {
    let (ymd, time) = text
        .split_once('T')
        .map_or((text, None), |(s, t)| (s, Some(t)));
    let (year, month, day) = civil(ymd)?;
    let day = system
        .serial(year, month, day)
        .map_err(|_| Error::InvalidXml)? as f64;
    let Some(time) = time else {
        return Ok(day);
    };
    if time.contains(['+', '-', 'Z']) {
        return Err(Error::Unsupported);
    }
    let (h, rest) = time.split_once(':').ok_or(Error::InvalidXml)?;
    let (m, s) = rest.split_once(':').ok_or(Error::InvalidXml)?;
    if h.len() != 2 || m.len() != 2 || s.split('.').next().is_none_or(|v| v.len() != 2) {
        return Err(Error::InvalidXml);
    }
    let (h, m, s) = (unsigned(h)?, unsigned(m)?, seconds(s)?);
    if h > 24 || m >= 60 || s >= 60.0 || h == 24 && (m != 0 || s != 0.0) {
        return Err(Error::InvalidXml);
    }
    Ok(day + ((h * 60 + m) as f64 * 60.0 + s) / 86400.0)
}

fn duration(text: &str) -> Result<f64> {
    let (sign, text) = text.strip_prefix('-').map_or((1.0, text), |s| (-1.0, s));
    let mut rest = text.strip_prefix('P').ok_or(Error::InvalidXml)?;
    let mut value = 0.0;
    let mut present = false;
    for unit in ['Y', 'M', 'D'] {
        if rest.starts_with('T') {
            break;
        }
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if let Some(tail) = rest[digits..].strip_prefix(unit) {
            let n = unsigned(&rest[..digits])?;
            if unit != 'D' && n != 0 {
                return Err(Error::Unsupported);
            }
            value = n as f64;
            rest = tail;
            present = true;
        }
    }
    if let Some(time) = rest.strip_prefix('T') {
        if time.is_empty() {
            return Err(Error::InvalidXml);
        }
        rest = time;
        let mut total = 0.0;
        for (unit, scale) in [('H', 3600.0), ('M', 60.0), ('S', 1.0)] {
            if let Some((raw, tail)) = rest.split_once(unit) {
                let n = if unit == 'S' {
                    seconds(raw)?
                } else {
                    unsigned(raw)? as f64
                };
                total += scale * n;
                present = true;
                rest = tail;
            }
        }
        value += total / 86400.0;
    }
    if !present || !rest.is_empty() {
        return Err(Error::InvalidXml);
    }
    Ok(sign * value)
}

pub(super) fn value(kind: &str, text: &str, system: DateSystem) -> Result<f64> {
    match kind {
        "date" => date(text.trim(), system),
        "time" => duration(text.trim()),
        _ => Err(Error::InvalidXml),
    }
}

// Shift the civil day, keeping the original fractional seconds (including 24:00:00).
pub(super) fn shifted(raw: &str, from: DateSystem, to: DateSystem) -> Result<(f64, String)> {
    let raw = raw.trim();
    let serial = date(raw, from)?;
    let (day, suffix) = raw.split_at_checked(10).ok_or(Error::InvalidXml)?;
    let mut value = write("date", date(day, from)?, to)?;
    super::append(&mut value, suffix)?;
    if !date(&value, to).is_ok_and(|v| v.to_bits() == serial.to_bits()) {
        return Err(Error::Unrepresentable);
    }
    Ok((serial, value))
}

// Keep native date/time values on numeric edits only if the same binary64 value is read back.
pub(crate) fn write(kind: &str, serial: f64, system: DateSystem) -> Result<String> {
    if !serial.is_finite() {
        return Err(Error::Unrepresentable);
    }
    let (prefix, fraction) = if kind == "date" {
        let day = serial.floor();
        let (year, month, date) = system
            .date(day as i64)
            .map_err(|_| Error::Unrepresentable)?;
        (format!("{year:04}-{month:02}-{date:02}"), serial - day)
    } else {
        let sign = if serial.is_sign_negative() { "-" } else { "" };
        (
            format!("{sign}P{}D", serial.abs().floor()),
            serial.abs().fract(),
        )
    };
    let total = fraction * 86400.0;
    for scale in [1.0, 1000.0, 1_000_000.0, 1_000_000_000.0, 0.0] {
        let mut text = prefix.clone();
        if fraction != 0.0 {
            let seconds = if scale == 0.0 {
                total
            } else {
                (total * scale).round() / scale
            };
            let h = seconds as u32 / 3600;
            let m = seconds as u32 / 60 % 60;
            let s = seconds % 60.0;
            if kind == "date" {
                let pad = if s < 10.0 { "0" } else { "" };
                text.push_str(&format!("T{h:02}:{m:02}:{pad}{s}"));
            } else {
                text.push_str(&format!("T{h}H{m}M{s}S"));
            }
        }
        if value(kind, &text, system).is_ok_and(|v| v.to_bits() == serial.to_bits()) {
            return Ok(text);
        }
    }
    Err(Error::Unrepresentable)
}
