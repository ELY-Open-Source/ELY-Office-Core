//! Where Word writes the lines and letters of a page, in EMU, worked out without the code of the PDF writer.
// Not every test that shares this file looks at sizes and letters.
#![allow(dead_code)]

/// Whole dots of 1/600 inch, which Word takes a little longer than 1524 EMU.
fn dots(length: i64, dot: f64) -> i64 {
    (length as f64 / dot + 0.5).floor() as i64
}

fn written(dots: i64) -> i64 {
    dots * 1524 * 100_016 / 100_000
}

pub fn baseline(baseline: i64, ascent: i64, thickness: i64) -> i64 {
    let (top, depth) = (baseline - ascent, thickness - ascent);
    written(dots(top, 1524.0575) + dots(thickness, 1524.07) - dots(depth, 1524.07))
}

/// A type size in whole dots.
pub fn size(size: i64) -> i64 {
    (size as f64 / 1524.0).round() as i64 * 1524
}

/// The starts of the letters of a line, given as their exact start, text, look, and whether they run
/// from right to left. Lines with such letters keep their exact places.
pub fn starts<'a, Look: PartialEq>(
    letters: impl Iterator<Item = (i64, &'a str, Look, bool)>,
) -> Vec<i64> {
    let letters: Vec<_> = letters.collect();
    if letters.iter().any(|letter| letter.3) {
        return letters.iter().map(|letter| letter.0).collect();
    }
    let east = |text: &str| text.starts_with(|c| c >= '\u{2e80}' || "“”‘’…—·".contains(c));
    let mut kinds: Vec<u8> = Vec::new();
    for (_, text, ..) in &letters {
        let behind_east = kinds.last().is_some_and(|&kind| kind > 0);
        kinds.push(match east(text) {
            true => 2,
            false => u8::from(text.starts_with(' ') && behind_east),
        });
    }
    let (mut from, mut dot, mut latin) = (0, 0, 0);
    let mut out = Vec::new();
    for (index, (x, _, look, _)) in letters.iter().enumerate() {
        let last = index
            .checked_sub(1)
            .map(|last| (&letters[last], kinds[last]));
        match last {
            Some((letter, kind)) if letter.1 != "\t" => {
                if kind != kinds[index] || letter.2 != *look {
                    // The next whole dot, after 15 EMU more for each Latin letter passed.
                    (from, dot) = (*x, ((x + 15 * latin) as f64 / 1524.0).ceil() as i64);
                }
            }
            _ => (from, dot, latin) = (*x, (*x as f64 / 1524.0).round() as i64, 0),
        }
        let lag = if kinds[index] == 0 { 9_994 } else { 10_000 };
        let inside = (x - from) * lag / 10_000;
        out.push(written(dot + (inside as f64 / 1524.0).round() as i64));
        latin += i64::from(kinds[index] == 0);
    }
    out
}
