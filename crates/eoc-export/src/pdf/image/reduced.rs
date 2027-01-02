//! Pictures with the detail that Word 16.0.20625 keeps at its standard quality.
//! Word treats width and height apart and writes JPEG, except for pictures with a palette.
use std::ops::Range;

use super::super::{PdfError, Result, Writer};
use super::Samples;
use image::codecs::jpeg::JpegEncoder;
use image::{ExtendedColorType, ImageEncoder};

const INCH: f64 = 914_400.;
/// Word kept 274.7 samples per inch and reduced 275.
const LIMIT: f64 = 275.;
const DENSITY: f64 = 200.;
/// The quantization tables in the files of Word are those of this quality.
const QUALITY: u8 = 75;

/// The samples that are left of `count` over a length in EMU.
pub(super) fn target(count: usize, length: f64) -> usize {
    let inches = length / INCH;
    if (count as f64) < LIMIT * inches {
        count
    } else {
        ((DENSITY * inches) as usize).clamp(1, count)
    }
}

/// Screenshots and drawings with few colors stay sharp and lossless, as in Word. So do pictures
/// with one bit for each sample.
pub(super) fn stays_sharp(data: &[u8]) -> bool {
    let png = data.starts_with(b"\x89PNG\r\n\x1a\n")
        && (data.get(24) == Some(&1) || data.get(25) == Some(&3));
    png || data.starts_with(b"GIF8")
}

fn spans(from: usize, to: usize) -> Vec<Range<f64>> {
    let step = from as f64 / to as f64;
    (0..to)
        .map(|i| i as f64 * step..((i + 1) as f64 * step).min(from as f64))
        .collect()
}

/// Calls `add` with every sample that the span covers, and with the covered part of it.
fn covered(span: &Range<f64>, mut add: impl FnMut(usize, f64)) {
    for index in span.start as usize..span.end.ceil() as usize {
        let part = span.end.min((index + 1) as f64) - span.start.max(index as f64);
        if part > 0. {
            add(index, part);
        }
    }
}

/// The mean of all samples below each new one. Transparent samples lend no color.
pub(super) fn shrink(
    out: &mut Writer<'_>,
    source: &Samples,
    [width, height]: [usize; 2],
) -> Result<Samples> {
    let len = width.checked_mul(height).ok_or(PdfError::ResourceLimit)?;
    let mut made = Samples::room([width, height], len)?;
    let columns = spans(source.size[0], width);
    let mut sums = vec![[0f64; 4]; width];
    for (index, rows) in spans(source.size[1], height).iter().enumerate() {
        if index.is_multiple_of(16) {
            out.check()?;
        }
        sums.fill([0.; 4]);
        covered(rows, |row, down| {
            let first = row * source.size[0];
            let colors = source.rgb[first * 3..][..source.size[0] * 3]
                .as_chunks::<3>()
                .0;
            let alpha = &source.alpha[first..][..source.size[0]];
            for (sum, span) in sums.iter_mut().zip(&columns) {
                covered(span, |column, across| {
                    let weight = down * across * f64::from(alpha[column]);
                    for (sum, color) in sum.iter_mut().zip(colors[column]) {
                        *sum += weight * f64::from(color);
                    }
                    sum[3] += weight;
                });
            }
        });
        for (&[r, g, b, a], span) in sums.iter().zip(&columns) {
            let area = (rows.end - rows.start) * (span.end - span.start);
            let color = |sum: f64| if a > 0. { (sum / a).round() as u8 } else { 0 };
            made.push([color(r), color(g), color(b), (a / area).round() as u8]);
        }
    }
    Ok(made)
}

/// Gives transparent samples the mean color of their block, so that JPEG draws no dark rim there.
fn fill(samples: &mut Samples) {
    let [width, height] = samples.size;
    for top in (0..height).step_by(8) {
        for left in (0..width).step_by(8) {
            let block = || {
                (top..height.min(top + 8))
                    .flat_map(move |y| (left..width.min(left + 8)).map(move |x| y * width + x))
            };
            let mut sums = [0u32; 3];
            let mut count = 0;
            for at in block().filter(|&at| samples.alpha[at] > 0) {
                for (sum, color) in sums.iter_mut().zip(&samples.rgb[at * 3..]) {
                    *sum += u32::from(*color);
                }
                count += 1;
            }
            if count == 0 {
                continue;
            }
            for at in block().filter(|&at| samples.alpha[at] == 0) {
                for (color, sum) in samples.rgb[at * 3..].iter_mut().zip(sums) {
                    *color = (sum / count) as u8;
                }
            }
        }
    }
}

/// JPEG data and whether it is gray. None for a size that JPEG cannot hold.
pub(super) fn jpeg(samples: &mut Samples) -> Option<(Vec<u8>, bool)> {
    if !samples.opaque {
        fill(samples);
    }
    let [width, height] = samples.size.map(u32::try_from);
    let colors = samples.rgb.as_chunks::<3>().0;
    let gray = colors.iter().all(|[r, g, b]| r == g && g == b);
    let mut data = Vec::new();
    let encoder = JpegEncoder::new_with_quality(&mut data, QUALITY);
    let (width, height) = (width.ok()?, height.ok()?);
    if gray {
        let tones: Vec<u8> = colors.iter().map(|color| color[0]).collect();
        encoder.write_image(&tones, width, height, ExtendedColorType::L8)
    } else {
        encoder.write_image(&samples.rgb, width, height, ExtendedColorType::Rgb8)
    }
    .ok()?;
    Some((data, gray))
}
