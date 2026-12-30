use crate::{Error, Result};

const DAY: i64 = 86_400_000;
const EPOCH: i64 = start(1970);

const fn start(year: i64) -> i64 {
    let y = year - 1;
    365 * y + y / 4 - y / 100 + y / 400
}

fn months(year: i64) -> [i64; 12] {
    let february = if start(year + 1) - start(year) == 366 {
        29
    } else {
        28
    };
    [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
}

fn number(bytes: &[u8]) -> Result<i64> {
    bytes.iter().try_fold(0_i64, |n, c| {
        if !c.is_ascii_digit() {
            return Err(Error::InvalidXml);
        }
        Ok(10 * n + i64::from(*c - b'0'))
    })
}

fn zone(bytes: &[u8]) -> Result<i64> {
    match bytes {
        [] | b"Z" => Ok(0),
        [sign @ (b'+' | b'-'), h1, h2, b':', m1, m2] => {
            let hours = number(&[*h1, *h2])?;
            let minutes = number(&[*m1, *m2])?;
            if minutes >= 60 || hours * 60 + minutes > 14 * 60 {
                return Err(Error::InvalidXml);
            }
            let total = (hours * 60 + minutes) * 60_000;
            Ok(if *sign == b'-' { -total } else { total })
        }
        _ => Err(Error::InvalidXml),
    }
}

pub(crate) fn parse(given: &str) -> Result<i64> {
    let s = given.as_bytes();
    if s.len() < 19
        || s[4] != b'-'
        || s[7] != b'-'
        || s[10] != b'T'
        || s[13] != b':'
        || s[16] != b':'
    {
        return Err(Error::InvalidXml);
    }
    let year = number(&s[..4])?;
    let month = number(&s[5..7])? as usize;
    let day = number(&s[8..10])?;
    let hour = number(&s[11..13])?;
    let minute = number(&s[14..16])?;
    let second = number(&s[17..19])?;
    let lengths = months(year);
    if year == 0
        || !(1..=12).contains(&month)
        || !(1..=lengths[month - 1]).contains(&day)
        || hour > 24
        || minute > 59
        || second > 59
    {
        return Err(Error::InvalidXml);
    }
    let mut rest = &s[19..];
    let mut ms = 0;
    if let Some(fraction) = rest.strip_prefix(b".") {
        let digits = fraction.iter().take_while(|b| b.is_ascii_digit()).count();
        if digits == 0 {
            return Err(Error::InvalidXml);
        }
        let used = digits.min(3);
        if fraction[used..digits].iter().any(|&b| b != b'0') {
            return Err(Error::Unsupported);
        }
        ms = number(&fraction[..used])? * 10_i64.pow(3 - used as u32);
        rest = &fraction[digits..];
    }
    if hour == 24 && (minute != 0 || second != 0 || ms != 0) {
        return Err(Error::InvalidXml);
    }
    let date = start(year) + lengths[..month - 1].iter().sum::<i64>() + day - 1;
    let time = ((hour * 60 + minute) * 60 + second) * 1000 + ms;
    let timestamp = (date - EPOCH) * DAY + time - zone(rest)?;
    if !(-EPOCH * DAY..(start(10000) - EPOCH) * DAY).contains(&timestamp) {
        return Err(Error::Unsupported);
    }
    Ok(timestamp)
}

pub(crate) fn format(timestamp: i64) -> Result<String> {
    let day = timestamp.div_euclid(DAY) + EPOCH;
    let ms = timestamp.rem_euclid(DAY);
    if !(0..start(10000)).contains(&day) {
        return Err(Error::Unrepresentable);
    }
    let (mut year, mut upper) = (1, 10000);
    while year + 1 < upper {
        let middle = (year + upper) / 2;
        if day < start(middle) {
            upper = middle;
        } else {
            year = middle;
        }
    }
    let mut offset = day - start(year);
    let mut month = 1;
    for length in months(year) {
        if offset < length {
            break;
        }
        offset -= length;
        month += 1;
    }
    let mut text = format!(
        "{year:04}-{month:02}-{:02}T{:02}:{:02}:{:02}",
        offset + 1,
        ms / 3_600_000,
        (ms / 60_000) % 60,
        (ms / 1000) % 60
    );
    if ms % 1000 != 0 {
        text.push_str(&format!(".{:03}", ms % 1000));
    }
    text.push('Z');
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_timestamps_offsets_and_subseconds_match_known_instants() -> Result<()> {
        for (raw, ms, canonical) in [
            (
                "0001-01-01T00:00:00Z",
                -62_135_596_800_000,
                "0001-01-01T00:00:00Z",
            ),
            ("1969-12-31T23:59:59.999Z", -1, "1969-12-31T23:59:59.999Z"),
            ("1969-12-31T24:00:00.0", 0, "1970-01-01T00:00:00Z"),
            ("1970-01-01T14:00:00+14:00", 0, "1970-01-01T00:00:00Z"),
            (
                "1969-12-31T13:30:00.1-10:30",
                100,
                "1970-01-01T00:00:00.100Z",
            ),
            (
                "2000-02-29T00:00:00Z",
                951_782_400_000,
                "2000-02-29T00:00:00Z",
            ),
            (
                "2023-11-15T06:13:20.123000+08:00",
                1_700_000_000_123,
                "2023-11-14T22:13:20.123Z",
            ),
            (
                "9999-12-31T23:59:59.999Z",
                253_402_300_799_999,
                "9999-12-31T23:59:59.999Z",
            ),
        ] {
            assert_eq!(parse(raw)?, ms);
            assert_eq!(format(ms)?, canonical);
        }
        for day in -73_049..=73_048 {
            let ms = day * DAY + 123;
            assert_eq!(parse(&format(ms)?)?, ms);
        }
        Ok(())
    }

    #[test]
    fn invalid_dates_and_lossy_fractional_seconds_are_rejected() {
        for bad in [
            "",
            "0000-01-01T00:00:00",
            "1900-02-29T00:00:00Z",
            "2025-01-01T24:00:00.001Z",
            "2025-04-31T00:00:00Z",
            "2024-01-01T00:00:00+14:01",
            "2024-01-01T00:00:00-13:60",
            "2024-01-01T00:00:00.Z",
            "2024-01-01T00:00:60Z",
            "2024-01-01T00:00:00.11.Z",
        ] {
            assert_eq!(parse(bad), Err(Error::InvalidXml), "{bad}");
        }
        assert_eq!(parse("2024-01-01T00:00:00.0001Z"), Err(Error::Unsupported));
        for ms in [i64::MIN, -62_135_596_800_001, 253_402_300_800_000, i64::MAX] {
            assert_eq!(format(ms), Err(Error::Unrepresentable));
        }
    }
}
