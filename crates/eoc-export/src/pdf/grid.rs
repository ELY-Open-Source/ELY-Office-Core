//! The places of Word text and lines on a page. Word 16.0.20625 writes level lines on a grid of 600 dots per inch.
use eoc_doc::{PrintedLine, PrintedRect, Turn};
use eoc_model::EMU_PER_PT;
use eoc_text::Cluster;

/// EMU in one dot.
const DOT: i64 = EMU_PER_PT * 12 / 100;
/// The thickest border of Word.
const LINE: i64 = 6 * EMU_PER_PT;

/// Whole dots in a length. Word's dots are a little longer than 1/600 inch, by `more` EMU in 10,000.
fn dots(length: i64, more: i64) -> i64 {
    let dot = i128::from(DOT * 10_000 + more);
    (20_000 * i128::from(length) + dot).div_euclid(2 * dot) as i64
}

/// The dots of a page side.
fn side(length: i64) -> i64 {
    nearest(length).max(1)
}

/// Word counts a place in 1/3000 inch from the left or the top of the page. Over a whole side of
/// `side` dots it gains almost one dot.
fn units(dots: i64, side: i64) -> i64 {
    let [dots, side] = [dots, side].map(i128::from);
    let parts = 10_600 * side;
    (5 * dots * parts + 50_000 * dots + 5_724 * side).div_euclid(parts) as i64
}

/// The length that Word writes for a count of 1/3000 inch: a number of points with five digits.
fn written(units: i64) -> i64 {
    let value = i128::from(units) * 24;
    let step = match value {
        ..100_000 => 1,
        100_000..1_000_000 => 10,
        _ => 100,
    };
    let thousandths = (value + step / 2).div_euclid(step) * step;
    ((thousandths * i128::from(EMU_PER_PT) + 500).div_euclid(1_000)) as i64
}

/// The distance from the left of a page.
fn across(dots: i64, width: i64) -> i64 {
    written(units(dots, side(width)))
}

/// The distance from the top of a page. The file counts from the bottom.
fn down(dots: i64, height: i64) -> i64 {
    let side = side(height);
    side * DOT - written(5 * side - units(dots, side))
}

/// Top, height and depth of a line are rounded each on its own.
fn line(baseline: i64, ascent: i64, thickness: i64) -> i64 {
    const DOWN_THE_PAGE: i64 = 575;
    const IN_THE_LINE: i64 = 700;
    let [top, depth] = [baseline, thickness].map(|end| end.saturating_sub(ascent));
    dots(top, DOWN_THE_PAGE) + dots(thickness, IN_THE_LINE) - dots(depth, IN_THE_LINE)
}

/// The baseline of a line as Word writes it on a page of this height.
pub(super) fn baseline(item: &PrintedLine, height: i64) -> i64 {
    if item.turn != Turn::None {
        return item.baseline;
    }
    let dots = line(item.baseline, item.line.ascent, item.line.thickness);
    down(dots, height)
}

/// The thickness of a line in whole dots. Borders come in eighths of a point and are cut off. Lines
/// that take their thickness from a font are rounded up.
fn thickness(length: i64) -> i64 {
    // An odd number of eighths is rounded to a whole EMU, up or down.
    let border = matches!(8 * length % EMU_PER_PT, 0 | 4 | 12_696);
    let dots = match border {
        true => length / DOT,
        false => (length + DOT - 1) / DOT,
    };
    dots.max(1)
}

/// The first and last dot of a rectangle in one direction.
fn ends(from: i64, size: i64, line: bool) -> [i64; 2] {
    // Shading is drawn before its borders. It starts a little early, so that no gap opens between them.
    let start = match line {
        true => nearest(from),
        false => from.div_euclid(DOT),
    };
    let end = match size <= LINE {
        true => start + thickness(size),
        false => nearest(from + size),
    };
    [start, end]
}

/// Left, bottom, width and height of a rectangle as Word writes them on a page of this size.
pub(super) fn rectangle(rect: &PrintedRect, [width, height]: [i64; 2]) -> [i64; 4] {
    let line = rect.width.min(rect.height) <= LINE;
    let [left, right] = ends(rect.x, rect.width, line);
    let [top, bottom] = ends(rect.y, rect.height, line);
    let [across, up] = [side(width), side(height)];
    // The thickness of a line stays the same everywhere on the page.
    let length = |from: i64, to: i64, side: i64| match (to - from) * DOT <= LINE {
        true => 5 * (to - from),
        false => units(to, side) - units(from, side),
    };
    [
        written(units(left, across)),
        written(5 * up - units(bottom, up)),
        written(length(left, right, across)),
        written(length(top, bottom, up)),
    ]
}

/// A type size in whole dots.
pub(super) fn size(item: &PrintedLine, emu: i64) -> i64 {
    match item.turn {
        Turn::None => nearest(emu).max(1) * DOT,
        _ => emu,
    }
}

fn nearest(length: i64) -> i64 {
    (length + DOT / 2).div_euclid(DOT)
}

#[derive(Clone, Copy, PartialEq)]
enum Script {
    EastAsian,
    /// Spaces behind East Asian text are a run of their own.
    Space,
    Other,
}

fn script(text: &str, before: Option<Script>) -> Script {
    match text.chars().next() {
        Some('“' | '”' | '‘' | '’' | '…' | '—' | '·' | '\u{2e80}'..) => {
            Script::EastAsian
        }
        Some(' ') if matches!(before, Some(Script::EastAsian | Script::Space)) => Script::Space,
        _ => Script::Other,
    }
}

/// A letter of a line with its exact place and the type size of its run.
struct Letter<'a> {
    x: i64,
    advance: i64,
    size: i64,
    text: &'a str,
    /// It looks like the one before.
    alike: bool,
}

/// Word's layout takes each letter a little wider than its font, by one part in 12,800.
const PARTS: i64 = 12_800;
const WIDER: i64 = PARTS + 1;

/// The width of a letter in whole dots, from a font of a whole number of dots. Word rounds up from
/// 0.464 dots.
fn whole(width: i64, size: i64) -> i64 {
    let size = size.max(1);
    let parts = i128::from(1_000 * size) * i128::from(PARTS);
    let dots = i128::from(width * WIDER) * i128::from(1_000 * nearest(size));
    (dots + parts * 536 / 1_000).div_euclid(parts) as i64
}

/// The dots of the letters of a run. Each takes its width in whole dots. It gives
/// or takes one dot when the next letter would end more than one and a half dots from its exact
/// place. After less than 1,024 dots Word returns to the exact place and counts anew.
fn spread(first: i64, run: &[(i64, i64)], out: &mut Vec<i64>) {
    const ONE: i64 = DOT * PARTS;
    let (mut at, mut rest) = (first, run);
    while !rest.is_empty() {
        let mut room = 1_024 * ONE;
        let fits = |&&(width, _): &&(i64, i64)| {
            room -= width * WIDER;
            room > 0
        };
        let (part, next) = rest.split_at(rest.iter().take_while(fits).count().max(1));
        // How far the letters stand beyond their exact place.
        let mut ahead = 0;
        for (index, &(width, size)) in part.iter().enumerate() {
            out.push(at);
            let mut step = whole(width, size);
            ahead += step * ONE - width * WIDER;
            let change = match part.get(index + 1) {
                Some(&(width, size)) => {
                    let then = ahead + whole(width, size) * ONE - width * WIDER;
                    i64::from(2 * then < -3 * ONE) - i64::from(2 * then > 3 * ONE)
                }
                None => (ONE / 2 - ahead).div_euclid(ONE),
            };
            step += change;
            ahead += change * ONE;
            at += step;
        }
        rest = next;
    }
}

/// The correction that all or nearly all letters of a run need, in the units of `written_steps`. Word
/// then states it once. It bears single exceptions only while the correction is small.
fn common(needs: &[i64], size: i64) -> i64 {
    let mut counts = std::collections::BTreeMap::new();
    for need in needs {
        *counts.entry(*need).or_insert(0_usize) += 1;
    }
    let most = counts.into_iter().max_by_key(|&(_, count)| count);
    let kept = most.filter(|&(need, count)| {
        count == needs.len() || 10 * count > 8 * needs.len() && need.abs() <= 2 * size
    });
    kept.map_or(0, |(need, _)| need)
}

/// How far the letters of a run stand from its start in a file of Word, in EMU. The file moves them by
/// their stated widths in thousandths of the type size, which has `size` whole dots. Word adds a
/// correction in whole thousandths once the letters are three of them away from their dots, and one
/// to the right comes out one too small.
fn written_steps(dots: &[i64], widths: &[i64], size: i64) -> Vec<i64> {
    let size = size.max(1);
    let steps = dots.windows(2).map(|pair| pair[1] - pair[0]);
    let needs: Vec<_> = steps
        .zip(widths)
        .map(|(step, width)| width * size - step * 1_000)
        .collect();
    let common = common(&needs, size);
    let (mut at, mut missing) = (0, 0);
    let mut out = vec![0];
    for (need, width) in needs.iter().zip(widths) {
        at += width * size - common;
        missing += need - common;
        if missing >= 3 * size || missing < -3 * size {
            let correction = (2 * missing + size).div_euclid(2 * size);
            at -= (correction + i64::from(missing < 0)) * size;
            missing = 0;
        }
        out.push((at * DOT + 500).div_euclid(1_000));
    }
    out
}

/// The dots of the letters of a line, and where its runs start. A run starts on the next whole dot,
/// and its letters follow it in whole dots. The text behind a tab is placed afresh.
fn letters(line: &[Letter<'_>]) -> (Vec<i64>, Vec<usize>) {
    /// What the letters of a run add to the place of the next one, in EMU.
    const PASSED: i64 = 15;
    let (mut out, mut runs) = (Vec::with_capacity(line.len()), Vec::new());
    let (mut start, mut passed, mut before, mut afresh) = (0, 0, None, true);
    while let Some(letter) = line.get(start) {
        let now = script(letter.text, before);
        before = Some(now);
        let first = match afresh {
            true => nearest(letter.x),
            false => -(-(letter.x + PASSED * passed)).div_euclid(DOT),
        };
        if afresh {
            passed = 0;
        }
        afresh = letter.text == "\t";
        let mut end = start + 1;
        while let Some(next) = line.get(end).filter(|_| !afresh)
            && next.alike
            && script(next.text, before) == now
        {
            afresh = next.text == "\t";
            end += 1;
        }
        let ends = line[start + 1..].iter().map(|next| Some(next.x));
        let widths = line[start..end].iter().zip(ends.chain([None]));
        let widths = widths.map(|(letter, end)| {
            let width = end.map_or(letter.advance, |end| end - letter.x);
            (width, letter.size)
        });
        spread(first, &widths.collect::<Vec<_>>(), &mut out);
        runs.push(start);
        if now == Script::Other {
            passed += (end - start) as i64;
        }
        start = end;
    }
    (out, runs)
}

/// Where the clusters of a line start as Word writes them on a page of this width. `widths` are those
/// of the font in thousandths of the type size.
pub(super) fn starts(item: &PrintedLine, widths: &[i64], width: i64) -> Vec<i64> {
    let clusters = &item.line.clusters;
    if item.turn != Turn::None || clusters.iter().any(|c| c.rtl) {
        return clusters.iter().map(|c| item.x + c.start).collect();
    }
    let look = |c: &Cluster| (c.font, c.x_size_emu, c.size_emu);
    let before = std::iter::once(None).chain(clusters.iter().map(Some));
    let line = clusters.iter().zip(before).map(|(c, before)| Letter {
        x: item.x + c.start,
        advance: c.advance,
        size: c.x_size_emu,
        text: item.text.get(c.bytes.clone()).unwrap_or_default(),
        alike: before.is_some_and(|before| look(before) == look(c)),
    });
    let (dots, runs) = letters(&line.collect::<Vec<_>>());
    let ends = runs.iter().copied().skip(1).chain([clusters.len()]);
    let mut out = Vec::with_capacity(clusters.len());
    for (from, to) in runs.iter().copied().zip(ends) {
        let start = across(dots[from], width);
        let size = nearest(clusters[from].x_size_emu);
        let steps = written_steps(&dots[from..to], &widths[from..to], size);
        out.extend(steps.into_iter().map(|step| start + step));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    // PDFs of Word 16.0.20625. Rounding the baseline itself gives another dot for each of them.
    #[test]
    fn baselines_stand_on_the_dot_where_word_has_them() {
        for (dot, baseline, ascent, thickness) in [
            (1_584, 2_413_233, 147_273, 239_126),
            (4_020, 6_127_583, 145_107, 215_491),
            (1_403, 2_137_289, 110_455, 154_830),
            (1_615, 2_462_287, 147_273, 206_440),
            (2_810, 4_283_614, 145_107, 186_035),
            (1_430, 2_180_228, 210_966, 317_754),
            (1_999, 3_047_630, 145_107, 279_053),
            (3_138, 4_781_454, 171_818, 278_980),
        ] {
            assert_eq!(line(baseline, ascent, thickness), dot, "{baseline}");
            assert_ne!(dots(baseline, 575), dot, "{baseline}");
        }
    }

    // Borders of 2 to 48 eighths of a point and lines of a font, in PDFs of Word 16.0.20625.
    #[test]
    fn borders_are_cut_off_to_whole_dots_and_lines_of_a_font_rounded_up() {
        for (eighths, dots) in [
            (2, 2),
            (4, 4),
            (6, 6),
            (8, 8),
            (12, 12),
            (18, 18),
            (24, 25),
            (36, 37),
            (48, 50),
        ] {
            assert_eq!(thickness(eighths * EMU_PER_PT / 8), dots, "{eighths}");
        }
        // Seven eighths, rounded down and up.
        assert_eq!([11_112, 11_113].map(thickness), [7, 7]);
        assert_eq!([9_893, 9_970, 12_129].map(thickness), [7, 7, 8]);
        assert_eq!(thickness(635), 1);
    }

    // Side of the page in dots, place in dots, and the number in thousandths of a point that
    // Word 16.0.20625 writes for it. Heights are written from the bottom of the page.
    #[test]
    fn places_are_written_as_word_writes_them() {
        let length = |thousandths: i64| (thousandths * EMU_PER_PT + 500) / 1_000;
        for (side, dots, number) in [
            (4_961, 1_376, 430_180),
            (4_961, 2_022, 352_630),
            (5_100, 1_412, 442_540),
            (5_100, 4_773, 39_144),
            (6_600, 395, 744_600),
            (6_600, 2_096, 540_430),
            (6_600, 3_665, 352_130),
            (7_016, 1_081, 712_180),
            (7_016, 3_564, 414_190),
        ] {
            let height = side * DOT;
            assert_eq!(height - down(dots, height), length(number), "{side} {dots}");
        }
        for (side, dots, number) in [
            (3_496, 2_473, 296_830),
            (4_961, 658, 78_984),
            (4_961, 4_344, 521_380),
            (5_100, 421, 50_520),
            (5_100, 1_786, 214_370),
            (5_100, 4_350, 522_100),
            (6_600, 5_882, 705_940),
        ] {
            assert_eq!(across(dots, side * DOT), length(number), "{side} {dots}");
        }
    }

    // The start of a line in Calibri and DengXian of 12 pt, in a PDF of Word 16.0.20625.
    #[test]
    fn runs_start_on_the_next_dot_and_east_asian_letters_keep_their_width() {
        let line = [
            ("项目", 100.),
            (" ", 22.61),
            ("Alpha ", 256.4 / 6.),
            ("于", 100.),
        ];
        let line = line
            .into_iter()
            .chain([(" ", 22.61), ("2024 ", 45.07), ("年", 100.)]);
        let emu = |dots: f64| (dots * DOT as f64) as i64;
        let (mut x, mut exact) = (750., Vec::new());
        for (run, width) in line {
            for (at, letter) in run.char_indices() {
                let text = &run[at..at + letter.len_utf8()];
                let (alike, size) = (!exact.is_empty(), 100 * DOT);
                let (x_emu, advance) = (emu(x), emu(width));
                exact.push(Letter {
                    x: x_emu,
                    advance,
                    size,
                    text,
                    alike,
                });
                x += width;
            }
        }
        let (found, runs) = letters(&exact);
        assert_eq!(runs, [0, 2, 3, 9, 10, 11, 16]);
        let starts = [0, 1, 2, 3, 9, 10, 11, 16].map(|index| found[index] - 750);
        assert_eq!(starts, [0, 100, 200, 223, 480, 580, 602, 828]);
    }

    #[test]
    fn a_tab_starts_afresh_and_another_look_starts_a_run() {
        let at = |dots: f64| (dots * DOT as f64) as i64;
        let places = |alike| {
            let line = [
                (10.4, "a", false),
                (20.3, "b", alike),
                (30.3, "\t", true),
                (99.4, "c", true),
            ];
            let line = line.map(|(x, text, alike)| Letter {
                x: at(x),
                advance: at(10.),
                size: 100 * DOT,
                text,
                alike,
            });
            letters(&line).0
        };
        assert_eq!(places(true), [10, 20, 30, 99]);
        assert_eq!(places(false), [10, 21, 31, 99]);
    }

    // Calibri of 12 pt in PDFs of Word 16.0.20625, in thousandths: (b)-4(b)-4(b)5(b)-4(b)5, the letter
    // spacing of 2017, and (Th)-7(e )4(q).
    #[test]
    fn letters_lag_behind_their_dots_as_in_files_of_word() {
        let thousandths = |dots: &[i64], widths: &[i64]| {
            let steps = written_steps(dots, widths, 100).into_iter();
            steps
                .map(|emu| (emu * 10 + DOT / 2) / DOT)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            thousandths(&[0, 53, 106, 158, 211, 263], &[525; 6]),
            [0, 529, 1_058, 1_578, 2_107, 2_627]
        );
        assert_eq!(
            thousandths(&[0, 51, 102, 153], &[507; 4]),
            [0, 510, 1_020, 1_530]
        );
        assert_eq!(
            thousandths(&[0, 49, 102, 152, 174], &[487, 525, 498, 226, 525]),
            [0, 487, 1_019, 1_517, 1_739]
        );
    }

    // Lines of one repeated letter in Calibri, in PDFs of Word 16.0.20625: its width in the font, twice
    // the type size, the usual step, and which of the first 30 letters are a dot narrower or wider.
    #[test]
    fn letters_take_whole_dots_and_return_to_their_exact_place() {
        for (width, half_points, usual, odd) in [
            (981, 24, 48, &[15, 21][..]),
            (470, 24, 23, &[30]),
            (
                931,
                24,
                45,
                &[3, 5, 7, 9, 11, 14, 16, 18, 20, 22, 25, 27, 29],
            ),
            (1_636, 24, 80, &[12, 24]),
            (
                1_076,
                24,
                53,
                &[3, 5, 7, 9, 12, 14, 16, 18, 19, 22, 24, 26, 28],
            ),
            (801, 24, 39, &[13, 21, 26]),
            (
                686,
                24,
                34,
                &[2, 4, 6, 8, 10, 12, 14, 16, 18, 20, 22, 24, 26, 28, 30],
            ),
            (
                1_322,
                24,
                65,
                &[3, 5, 7, 10, 12, 14, 15, 18, 20, 22, 25, 27, 29, 30],
            ),
            (1_822, 24, 89, &[]),
            (981, 21, 42, &[17, 24]),
            (
                1_019,
                21,
                44,
                &[3, 5, 7, 9, 11, 14, 16, 18, 20, 22, 23, 26, 28, 30],
            ),
            (1_076, 22, 48, &[9, 15, 21, 30]),
            (1_080, 22, 48, &[1, 4, 7, 10, 13, 16, 18, 22, 25, 28]),
            (1_076, 28, 61, &[1, 4, 8, 11, 14, 17, 20, 24, 27, 30]),
            (686, 28, 39, &[18, 26]),
            // 国 in DengXian and SimSun.
            (
                2_048,
                21,
                88,
                &[3, 5, 7, 9, 11, 14, 16, 18, 20, 22, 25, 27, 29],
            ),
        ] {
            let size = half_points * EMU_PER_PT / 2;
            let run = vec![((width * size + 1_024) / 2_048, size); 46];
            let mut places = Vec::new();
            spread(750, &run, &mut places);
            let steps = places.windows(2).map(|pair| pair[1] - pair[0]);
            let found = steps.take(30).zip(1..).filter(|(step, _)| *step != usual);
            let found: Vec<_> = found.map(|(_, letter)| letter).collect();
            assert_eq!(found, odd, "{width} {half_points}");
        }
    }
}
