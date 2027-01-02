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

/// The steps of one run of letters, each given as its exact width and type size. They are whole dots
/// that stay within one and a half dots of the exact place, looking one letter ahead, and return to
/// it before 1,024 dots have passed.
fn steps(run: &[[i64; 2]]) -> Vec<i64> {
    let exact = |index: usize| run[index][0] as f64 * (1.0 + 1.0 / 12_800.0) / 1524.0;
    let whole = |index: usize| {
        let size = run[index][1].max(1) as f64;
        (exact(index) * (size / 1524.0).round() / (size / 1524.0) + 0.536).floor()
    };
    let (mut out, mut drift, mut passed) = (Vec::new(), 0.0, 0.0);
    for index in 0..run.len() {
        let mut step = whole(index);
        drift += step - exact(index);
        passed += exact(index);
        let more = index + 1 < run.len();
        if more && passed + exact(index + 1) < 1024.0 {
            let next = drift + whole(index + 1) - exact(index + 1);
            if next.abs() > 1.5 {
                step -= next.signum();
                drift -= next.signum();
            }
        } else {
            step += (0.5 - drift).floor();
            (drift, passed) = (0.0, 0.0);
        }
        out.push(step as i64);
    }
    out
}

/// The places of the letters of a run behind its start as a file of Word holds them, in EMU. A letter
/// moves by its width in whole thousandths of the type size. Word corrects the sum once it is three
/// thousandths away from the dots, by one less when it goes to the right. A correction that every
/// letter needs is a letter spacing, which also bears few exceptions if it is at most two.
fn in_file(steps: &[i64], widths: &[f64], size: i64) -> Vec<i64> {
    let dots = (size as f64 / 1524.0).round().max(1.0);
    let wanted = |index: usize| steps[index] as f64 * 1000.0 / dots;
    let gaps = steps.len() - 1;
    let needs: Vec<f64> = (0..gaps).map(|i| widths[i] - wanted(i)).collect();
    let alike = |need: f64| needs.iter().filter(|n| (*n - need).abs() < 1e-6).count();
    let spacing = needs.iter().copied().find(|&need| {
        alike(need) == gaps || alike(need) as f64 > 0.8 * gaps as f64 && need.abs() < 2.0 + 1e-6
    });
    let spacing = spacing.unwrap_or(0.0);
    let (mut at, mut missing, mut out) = (0.0, 0.0, vec![0]);
    for (need, width) in needs.iter().zip(widths) {
        at += width - spacing;
        missing += need - spacing;
        if missing > 3.0 - 1e-6 || missing < -3.0 - 1e-6 {
            let lag = if missing < 0.0 { 1.0 } else { 0.0 };
            at -= (missing + 0.5 + 1e-6).floor() + lag;
            missing = 0.0;
        }
        out.push((at * dots * 1.524).round() as i64);
    }
    out
}

/// The starts of the letters of a line, given as their exact start, width, type size and the width of
/// their glyphs, their text, look, and whether they run from right to left, on a page of the given width. Lines with such
/// letters keep their exact places.
pub fn starts<'a, Look: PartialEq>(
    width: i64,
    letters: impl Iterator<Item = ([i64; 4], &'a str, Look, bool)>,
) -> Vec<i64> {
    let letters: Vec<_> = letters.collect();
    if letters.iter().any(|letter| letter.3) {
        return letters.iter().map(|letter| letter.0[0]).collect();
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
    let begins = |index: usize| {
        let Some(last) = index.checked_sub(1) else {
            return true;
        };
        letters[last].1 == "\t"
            || letters[last].2 != letters[index].2
            || kinds[last] != kinds[index]
    };
    let (mut from, mut latin) = (0, 0);
    let mut out = Vec::new();
    while from < letters.len() {
        let to = (from + 1..letters.len())
            .find(|&index| begins(index))
            .unwrap_or(letters.len());
        let start = letters[from].0[0];
        let dot = if from == 0 || letters[from - 1].1 == "\t" {
            latin = 0;
            (start as f64 / 1524.0).round() as i64
        } else {
            // The next whole dot, after 15 EMU more for each Latin letter passed.
            ((start + 15 * latin) as f64 / 1524.0).ceil() as i64
        };
        let run: Vec<_> = (from..to)
            .map(|index| {
                let [x, advance, size, _] = letters[index].0;
                let end = letters.get(index + 1).map_or(x + advance, |next| next.0[0]);
                [end - x, size]
            })
            .collect();
        let drawn = letters[from..to].iter().map(|letter| {
            let [_, _, size, drawn] = letter.0;
            (drawn as f64 * 1000.0 / size as f64 + 0.51).floor()
        });
        let first = written(units(dot, side(width)));
        let places = in_file(&steps(&run), &drawn.collect::<Vec<_>>(), run[0][1]);
        out.extend(places.into_iter().map(|place| first + place));
        if kinds[from] == 0 {
            latin += (to - from) as i64;
        }
        from = to;
    }
    out
}
