//! The places of Word text on a page. Word 16.0.20625 writes level lines on a grid of 600 dots per inch.
use eoc_doc::{PrintedLine, Turn};
use eoc_model::EMU_PER_PT;
use eoc_text::Cluster;

/// EMU in one dot.
const DOT: i64 = EMU_PER_PT * 12 / 100;

/// Whole dots in a length. Word's dots are a little longer than 1/600 inch, by `more` EMU in 10,000.
fn dots(length: i64, more: i64) -> i64 {
    let dot = i128::from(DOT * 10_000 + more);
    (20_000 * i128::from(length) + dot).div_euclid(2 * dot) as i64
}

/// The dots in the file are longer than 1/600 inch by 16 in 100,000.
fn written(dots: i64) -> i64 {
    (i128::from(dots) * i128::from(DOT) * 100_016 / 100_000) as i64
}

/// Top, height and depth of a line are rounded each on its own.
fn line(baseline: i64, ascent: i64, thickness: i64) -> i64 {
    const DOWN_THE_PAGE: i64 = 575;
    const IN_THE_LINE: i64 = 700;
    let [top, depth] = [baseline, thickness].map(|end| end.saturating_sub(ascent));
    dots(top, DOWN_THE_PAGE) + dots(thickness, IN_THE_LINE) - dots(depth, IN_THE_LINE)
}

/// The baseline of a line as Word writes it.
pub(super) fn baseline(item: &PrintedLine) -> i64 {
    if item.turn != Turn::None {
        return item.baseline;
    }
    written(line(item.baseline, item.line.ascent, item.line.thickness))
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

/// The dots of the letters of a line from their exact places. Each letter comes with its text and
/// whether it looks like the one before. A run starts on the next whole dot, and its letters follow
/// it in whole dots. The text behind a tab is placed afresh.
fn letters<'a>(line: impl Iterator<Item = (i64, &'a str, bool)>) -> Vec<i64> {
    /// Word's layout takes each letter a little wider than its font, in EMU.
    const WIDER: i64 = 15;
    let mut out = Vec::with_capacity(line.size_hint().0);
    let mut before = None;
    let (mut origin, mut first, mut passed, mut afresh) = (0, 0, 0, true);
    for (x, text, alike) in line {
        let now = script(text, before);
        if afresh {
            (origin, first, passed) = (x, nearest(x), 0);
        } else if !alike || before != Some(now) {
            (origin, first) = (x, -(-(x + WIDER * passed)).div_euclid(DOT));
        }
        // What Word draws of a run is narrower than the run by about 6 in 10,000.
        let inside = match now {
            Script::Other => (x - origin) * 9_994 / 10_000,
            _ => x - origin,
        };
        out.push(first + nearest(inside));
        passed += i64::from(now == Script::Other);
        afresh = text == "\t";
        before = Some(now);
    }
    out
}

/// Where the clusters of a line start as Word writes them.
pub(super) fn starts(item: &PrintedLine) -> Vec<i64> {
    let clusters = &item.line.clusters;
    if item.turn != Turn::None || clusters.iter().any(|c| c.rtl) {
        return clusters.iter().map(|c| item.x + c.start).collect();
    }
    let look = |c: &Cluster| (c.font, c.x_size_emu, c.size_emu);
    let before = std::iter::once(None).chain(clusters.iter().map(Some));
    let line = clusters.iter().zip(before).map(|(c, before)| {
        let text = item.text.get(c.bytes.clone()).unwrap_or_default();
        let alike = before.is_some_and(|before| look(before) == look(c));
        (item.x + c.start, text, alike)
    });
    letters(line).into_iter().map(written).collect()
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
        // 1584 dots are written as 190.1104 pt.
        assert_eq!(written(1_584), 2_414_402);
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
        let (mut x, mut exact) = (750., Vec::new());
        for (run, width) in line {
            for (at, letter) in run.char_indices() {
                let text = &run[at..at + letter.len_utf8()];
                exact.push(((x * DOT as f64) as i64, text, !exact.is_empty()));
                x += width;
            }
        }
        let found = letters(exact.iter().copied());
        let starts = [0, 1, 2, 3, 9, 10, 11, 16].map(|index| found[index] - 750);
        assert_eq!(starts, [0, 100, 200, 223, 480, 580, 602, 828]);
    }

    #[test]
    fn a_tab_starts_afresh_and_another_look_starts_a_run() {
        let at = |dots: f64| (dots * DOT as f64) as i64;
        let places = |alike| {
            letters(
                [
                    (at(10.4), "a", false),
                    (at(20.3), "b", alike),
                    (at(30.3), "\t", true),
                    (at(99.4), "c", true),
                ]
                .into_iter(),
            )
        };
        assert_eq!(places(true), [10, 20, 30, 99]);
        assert_eq!(places(false), [10, 21, 31, 99]);
    }
}
