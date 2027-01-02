//! Where Word writes the lines and letters of a page, in EMU, worked out without the code of the PDF writer.
// Not every test that shares this file looks at sizes and letters.
#![allow(dead_code)]

/// Whole dots of 1/600 inch, which Word takes a little longer than 1524 EMU.
fn dots(length: i64, dot: f64) -> i64 {
    (length as f64 / dot + 0.5).floor() as i64
}

/// Word writes whole 1/3000 inch, in points with five digits, and gains almost a dot over a page side.
fn units(dots: i64, side: f64) -> f64 {
    let dots = dots as f64;
    (5.0 * dots + dots / (0.212 * side) + 0.04 + 0.5).floor()
}

fn written(units: f64) -> i64 {
    let points = units * 0.024;
    let digits = 4 - points.abs().max(1.0).log10().floor() as usize;
    let points: f64 = format!("{points:.digits$}").parse().unwrap();
    (points * 12_700.0).round() as i64
}

fn side(length: i64) -> f64 {
    (length as f64 / 1524.0).round()
}

/// A baseline on a page of the given height, from its top.
pub fn baseline(baseline: i64, ascent: i64, thickness: i64, height: i64) -> i64 {
    let (top, depth) = (baseline - ascent, thickness - ascent);
    let down = dots(top, 1524.0575) + dots(thickness, 1524.07) - dots(depth, 1524.07);
    let side = side(height);
    side as i64 * 1524 - written(5.0 * side - units(down, side))
}

/// Left, bottom, width and height of a rectangle at `x` and `y` from the top left of a page. Borders
/// are up to 6 pt thick and go to the nearest dot. Larger areas start on the dot before their edge.
pub fn rectangle([x, y, width, height]: [i64; 4], [page_width, page_height]: [i64; 2]) -> [i64; 4] {
    let thin = |size: i64| size <= 6 * 12_700;
    let round = |value: i64| (value as f64 / 1524.0 + 0.5).floor();
    let border = thin(width) || thin(height);
    let place = |from: i64, size: i64, side: f64| {
        let start = if border {
            round(from)
        } else {
            (from as f64 / 1524.0).floor()
        };
        if thin(size) {
            // Eighths of a point, as borders have them, are cut off.
            let eighths = size as f64 / 1_587.5;
            let dots = if (eighths - eighths.round()).abs() < 0.001 {
                (size as f64 / 1524.0).floor()
            } else {
                (size as f64 / 1524.0).ceil()
            };
            let dots = dots.max(1.0);
            (
                units(start as i64, side),
                units((start + dots) as i64, side),
                5.0 * dots,
            )
        } else {
            let [from, to] = [start, round(from + size)].map(|dot| units(dot as i64, side));
            (from, to, to - from)
        }
    };
    let (left, _, wide) = place(x, width, side(page_width));
    let (_, bottom, high) = place(y, height, side(page_height));
    [left, 5.0 * side(page_height) - bottom, wide, high].map(written)
}

/// A type size in whole dots.
pub fn size(size: i64) -> i64 {
    (size as f64 / 1524.0).round() as i64 * 1524
}

/// The starts of the letters of a line, given as their exact start, text, look, and whether they run
/// from right to left, on a page of the given width. Lines with such letters keep their exact places.
pub fn starts<'a, Look: PartialEq>(
    width: i64,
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
        let dot = dot + (inside as f64 / 1524.0).round() as i64;
        out.push(written(units(dot, side(width))));
        latin += i64::from(kinds[index] == 0);
    }
    out
}
