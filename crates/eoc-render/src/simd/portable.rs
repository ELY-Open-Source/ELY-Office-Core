//! Release reference for every operator. Vector paths hand their tails to these functions.
use super::{Band, EXACT_BLOCK, EXACT_LIMIT, InvalidUtf8, Masks};

const LANES: usize = 8;
const ROUND: f64 = 6_755_399_441_055_744.0;

/// Control and markup bytes, and the lead byte of U+F000 to U+FFFF.
const XML_STOP: [bool; 256] = {
    let mut stop = [false; 256];
    let mut byte = 0;
    while byte < 256 {
        stop[byte] = byte < 0x20 || matches!(byte as u8, b'&' | b'<' | b'>' | b'"' | b'\'' | 0xef);
        byte += 1;
    }
    stop
};

pub(super) fn xml_run(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .position(|&b| XML_STOP[usize::from(b)])
        .unwrap_or(bytes.len())
}

pub(super) fn find_any(bytes: &[u8], &[a, b, c, d, e]: &[u8; 5]) -> usize {
    bytes
        .iter()
        .position(|&byte| byte == a || byte == b || byte == c || byte == d || byte == e)
        .unwrap_or(bytes.len())
}

pub(super) fn utf8(bytes: &[u8]) -> Result<(), InvalidUtf8> {
    utf8_from(bytes, 0)
}

/// Validates from the last character start at or before `checked`.
pub(super) fn utf8_from(bytes: &[u8], checked: usize) -> Result<(), InvalidUtf8> {
    let start = (checked.saturating_sub(3)..checked)
        .rev()
        .find(|&at| bytes[at] & 0xc0 != 0x80)
        .unwrap_or(checked);
    match std::str::from_utf8(&bytes[start..]) {
        Ok(_) => Ok(()),
        Err(error) => Err(InvalidUtf8 {
            valid_up_to: start + error.valid_up_to(),
            error_len: error.error_len(),
        }),
    }
}

pub(super) fn digits(bytes: &[u8]) -> Option<u64> {
    bytes.iter().try_fold(0, |n, b| {
        let digit = b.wrapping_sub(b'0');
        (digit < 10).then_some(n * 10 + u64::from(digit))
    })
}

pub(super) fn compare(values: &[f64], band: Band, out: &mut Masks<'_>) {
    compare_from(values, band, out, 0);
}

pub(super) fn compare_from(values: &[f64], band: Band, out: &mut Masks<'_>, first: usize) {
    for (index, block) in values.chunks(64).enumerate() {
        let (mut less, mut equal, mut near) = (0, 0, 0);
        for (bit, &value) in block.iter().enumerate() {
            let same = value == band.target;
            less |= u64::from(value < band.target) << bit;
            equal |= u64::from(same) << bit;
            near |= u64::from(value >= band.low && value <= band.high && !same) << bit;
        }
        out.less[first + index] = less;
        out.equal[first + index] = equal;
        out.near[first + index] = near;
    }
}

pub(super) fn select(values: &[f64], mask: &[u64], out: &mut Vec<f64>) {
    for (block, &word) in values.chunks(64).zip(mask) {
        let mut rest = word;
        while rest != 0 {
            out.push(block[rest.trailing_zeros() as usize]);
            rest &= rest - 1;
        }
    }
}

pub(super) fn intersect(dst: &mut [u64], src: &[u64]) {
    for (d, s) in dst.iter_mut().zip(src) {
        *d &= s;
    }
}

pub(super) fn count(words: &[u64]) -> u64 {
    words.iter().map(|word| u64::from(word.count_ones())).sum()
}

pub(super) fn exact_sum(values: &[f64], start: f64) -> Option<f64> {
    let mut sums = [0.0; LANES];
    let mut peak = [0.0; LANES];
    let mut loss = [0.0; LANES];
    let (blocks, tail) = values.as_chunks::<LANES>();
    for block in blocks {
        for i in 0..LANES {
            let n: f64 = block[i];
            let rest = (n - ((n + ROUND) - ROUND)).abs();
            sums[i] += n;
            peak[i] = if n.abs() > peak[i] { n.abs() } else { peak[i] };
            loss[i] = if rest > loss[i] { rest } else { loss[i] };
        }
    }
    let within = peak.iter().all(|&n| n <= EXACT_LIMIT) && loss.iter().all(|&n| n == 0.0);
    finish_sum(sums.iter().sum(), within, tail, start)
}

/// Every partial result stays an integer below 2^53, so each order of additions is exact.
pub(super) fn finish_sum(sum: f64, within: bool, tail: &[f64], start: f64) -> Option<f64> {
    let exact = |n: f64, limit: f64| n.abs() <= limit && n.trunc() == n;
    if !within
        || !sum.is_finite()
        || !exact(start, EXACT_BLOCK as f64 * EXACT_LIMIT)
        || !tail.iter().all(|&n| exact(n, EXACT_LIMIT))
    {
        return None;
    }
    Some(start + tail.iter().fold(sum, |total, n| total + n))
}

pub(super) fn extremes(values: &[f64]) -> Option<(f64, f64)> {
    let &first = values.first()?;
    let mut low = [first; LANES];
    let mut high = [first; LANES];
    let mut probe = [0.0; LANES];
    let (blocks, tail) = values.as_chunks::<LANES>();
    for block in blocks {
        for i in 0..LANES {
            let n = block[i];
            low[i] = if n < low[i] { n } else { low[i] };
            high[i] = if n > high[i] { n } else { high[i] };
            probe[i] += n * 0.0;
        }
    }
    finish_extremes(&low, &high, &probe, tail)
}

/// Adding positive zero gives both signed zeros one representation.
pub(super) fn finish_extremes(
    low: &[f64],
    high: &[f64],
    probe: &[f64],
    tail: &[f64],
) -> Option<(f64, f64)> {
    let finite = probe.iter().all(|&n| n == 0.0) && tail.iter().all(|n| n.is_finite());
    let min = low.iter().chain(tail).copied().reduce(f64::min)?;
    let max = high.iter().chain(tail).copied().reduce(f64::max)?;
    (finite && min.is_finite() && max.is_finite()).then_some((min + 0.0, max + 0.0))
}

fn divide(value: u16) -> u8 {
    ((value + 127) / 255) as u8
}

pub(super) fn blend(dst: &mut [u8], src: &[u8]) {
    for (d, s) in pixels(dst).iter_mut().zip(src.as_chunks::<4>().0) {
        let rest = 255 - u16::from(s[3]);
        for i in 0..4 {
            d[i] = s[i].saturating_add(divide(u16::from(d[i]) * rest));
        }
    }
}

pub(super) fn cover(dst: &mut [u8], src: &[u8]) {
    for (d, &[r, g, b, a]) in pixels(dst).iter_mut().zip(src.as_chunks::<4>().0) {
        let alpha = u16::from(a);
        for (d, s) in d.iter_mut().zip([r, g, b, 255]) {
            *d = divide(u16::from(s) * alpha + u16::from(*d) * (255 - alpha));
        }
    }
}

pub(super) fn premultiply(rgba: &mut [u8]) {
    for pixel in pixels(rgba) {
        let alpha = u16::from(pixel[3]);
        for value in &mut pixel[..3] {
            *value = divide(u16::from(*value) * alpha);
        }
    }
}

pub(super) fn straighten(rgba: &mut [u8]) {
    for pixel in pixels(rgba) {
        let alpha = u16::from(pixel[3]);
        if alpha != 0 && alpha != 255 {
            for value in &mut pixel[..3] {
                *value = ((u16::from(*value) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
}

pub(super) fn swap_red_blue(pixels_in_place: &mut [u8]) {
    for pixel in pixels(pixels_in_place) {
        pixel.swap(0, 2);
    }
}

fn pixels(bytes: &mut [u8]) -> &mut [[u8; 4]] {
    bytes.as_chunks_mut::<4>().0
}
