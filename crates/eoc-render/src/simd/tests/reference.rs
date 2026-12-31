//! One element at a time, written from the definitions and never used by a release path.
use super::*;

pub fn xml_run(text: &str) -> usize {
    text.char_indices()
        .find(|&(_, c)| c < ' ' || "&<>\"'".contains(c) || ('\u{f000}'..='\u{ffff}').contains(&c))
        .map_or(text.len(), |(at, _)| at)
}

pub fn find_any(bytes: &[u8], needles: &[u8; 5]) -> usize {
    for (at, byte) in bytes.iter().enumerate() {
        for needle in needles {
            if byte == needle {
                return at;
            }
        }
    }
    bytes.len()
}

/// Unicode 18 table 3-7, reporting the maximal valid prefix of a broken character.
pub fn utf8(bytes: &[u8]) -> Result<(), InvalidUtf8> {
    let mut at = 0;
    while at < bytes.len() {
        let (extra, second) = match bytes[at] {
            0x00..=0x7f => (0, 0..=0),
            0xc2..=0xdf => (1, 0x80..=0xbf),
            0xe0 => (2, 0xa0..=0xbf),
            0xed => (2, 0x80..=0x9f),
            0xe1..=0xef => (2, 0x80..=0xbf),
            0xf0 => (3, 0x90..=0xbf),
            0xf1..=0xf3 => (3, 0x80..=0xbf),
            0xf4 => (3, 0x80..=0x8f),
            _ => {
                return Err(InvalidUtf8 {
                    valid_up_to: at,
                    error_len: Some(1),
                });
            }
        };
        for step in 1..=extra {
            let expected = if step == 1 {
                second.clone()
            } else {
                0x80..=0xbf
            };
            match bytes.get(at + step) {
                Some(byte) if expected.contains(byte) => {}
                found => {
                    return Err(InvalidUtf8 {
                        valid_up_to: at,
                        error_len: found.map(|_| step),
                    });
                }
            }
        }
        at += extra + 1;
    }
    Ok(())
}

pub fn digits(bytes: &[u8]) -> Option<u64> {
    let mut total = 0u64;
    for &byte in bytes {
        if !byte.is_ascii_digit() {
            return None;
        }
        total = total * 10 + u64::from(byte - b'0');
    }
    (1..=16).contains(&bytes.len()).then_some(total)
}

pub fn compare(values: &[f64], band: Band) -> [Vec<u64>; 3] {
    let mut out = [(); 3].map(|()| vec![0; values.len().div_ceil(64)]);
    for (at, &n) in values.iter().enumerate() {
        let hits = [
            n < band.target,
            n == band.target,
            n != band.target && band.low <= n && n <= band.high,
        ];
        for (words, hit) in out.iter_mut().zip(hits) {
            if hit {
                words[at / 64] |= 1 << (at % 64);
            }
        }
    }
    out
}

pub fn select(values: &[f64], mask: &[u64]) -> Vec<f64> {
    let picked = |at: usize| mask[at / 64] >> (at % 64) & 1 == 1;
    (0..values.len())
        .filter(|&at| picked(at))
        .map(|at| values[at])
        .collect()
}

pub fn count(words: &[u64]) -> u64 {
    let bit = |at: usize| words[at / 64] >> (at % 64) & 1;
    (0..words.len() * 64).map(bit).sum()
}

/// Source-order addition with the residual the calculation engine keeps.
pub fn sum(values: &[f64], start: f64) -> (f64, f64) {
    let (mut total, mut residual) = (start, 0.0);
    for &n in values {
        let next = total + n;
        residual += if total.abs() >= n.abs() {
            (total - next) + n
        } else {
            (n - next) + total
        };
        total = next;
    }
    (total, residual)
}

pub fn extremes(values: &[f64]) -> Option<(f64, f64)> {
    let mut range: Option<(f64, f64)> = None;
    for &n in values {
        if !n.is_finite() {
            return None;
        }
        let n = if n == 0.0 { 0.0 } else { n };
        range = Some(match range {
            None => (n, n),
            Some((low, high)) => (
                if n < low { n } else { low },
                if n > high { n } else { high },
            ),
        });
    }
    range
}

fn rounded(numerator: u32, denominator: u32) -> u32 {
    (2 * numerator + denominator) / (2 * denominator)
}

pub fn blend(dst: &mut [u8], src: &[u8]) {
    for at in 0..dst.len() {
        let rest = 255 - u32::from(src[at / 4 * 4 + 3]);
        let sum = u32::from(src[at]) + rounded(u32::from(dst[at]) * rest, 255);
        dst[at] = if sum > 255 { 255 } else { sum as u8 };
    }
}

pub fn cover(dst: &mut [u8], src: &[u8]) {
    for at in 0..dst.len() {
        let alpha = u32::from(src[at / 4 * 4 + 3]);
        let ink = if at % 4 == 3 { 255 } else { u32::from(src[at]) };
        dst[at] = rounded(ink * alpha + u32::from(dst[at]) * (255 - alpha), 255) as u8;
    }
}

pub fn premultiply(rgba: &mut [u8]) {
    for at in 0..rgba.len() {
        if at % 4 != 3 {
            let alpha = u32::from(rgba[at / 4 * 4 + 3]);
            rgba[at] = rounded(u32::from(rgba[at]) * alpha, 255) as u8;
        }
    }
}

pub fn straighten(rgba: &mut [u8]) {
    for at in 0..rgba.len() {
        let alpha = u32::from(rgba[at / 4 * 4 + 3]);
        if at % 4 != 3 && alpha != 0 {
            let value = (u32::from(rgba[at]) * 255 + alpha / 2) / alpha;
            rgba[at] = if value > 255 { 255 } else { value as u8 };
        }
    }
}

pub fn swap_red_blue(pixels: &mut [u8]) {
    for at in (0..pixels.len()).step_by(4) {
        pixels.swap(at, at + 2);
    }
}
