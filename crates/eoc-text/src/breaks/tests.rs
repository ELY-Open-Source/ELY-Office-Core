use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

use super::{Hints, LayoutError, Line, Paragraph, Unit, lines, plan};

fn units(text: &str) -> Vec<Unit> {
    text.grapheme_indices(true)
        .map(|(start, cluster)| Unit {
            bytes: start..start + cluster.len(),
            advance: 10,
            ruby: false,
            hyphen: 5,
        })
        .collect()
}

fn wrap(text: &str, limit: i64) -> Vec<Line> {
    lines(text, &units(text), limit, &[], 40, &[], false).unwrap()
}

fn ranges(lines: &[Line]) -> Vec<Range<usize>> {
    lines.iter().map(|line| line.units.clone()).collect()
}

#[test]
fn mandatory_breaks_include_the_control_and_keep_the_final_empty_line() {
    let empty = wrap("", 0);
    assert_eq!(empty.len(), 1);
    assert_eq!(empty[0].units, 0..0);
    assert!(empty[0].advances.is_empty());
    for newline in [
        "\r\n", "\r", "\n", "\u{b}", "\u{c}", "\u{1c}", "\u{1d}", "\u{1e}", "\u{85}", "\u{2028}",
        "\u{2029}",
    ] {
        let text = format!("a{newline}{newline}b{newline}");
        let result = wrap(&text, 10);
        assert_eq!(ranges(&result), [0..2, 2..3, 3..5, 5..5]);
        assert_eq!(result[0].advances, [10, 0]);
        assert_eq!(result[1].advances, [0]);
        assert_eq!(result[2].advances, [10, 0]);
        assert!(result[3].advances.is_empty());
        assert!(result.iter().all(|line| !line.hyphenated));
    }
    assert_eq!(ranges(&wrap("a\r\nb", 0)), [0..2, 2..3]);
}

#[test]
fn unicode_opportunities_precede_emergency_word_splitting() {
    assert_eq!(ranges(&wrap("ab cde", 40)), [0..3, 3..6]);
    assert_eq!(ranges(&wrap("abcdefg", 30)), [0..3, 3..6, 6..7]);
    let result = wrap("a\u{200b}bcd", 30);
    assert_eq!(ranges(&result), [0..2, 2..5]);
    assert_eq!(result[0].advances, [10, 0]);
    let result = wrap("abc   def", 30);
    assert_eq!(ranges(&result), [0..6, 6..9]);
    assert_eq!(result[0].advances, [10; 6]);
}

#[test]
fn emergency_breaks_preserve_entire_complex_clusters_and_atomic_groups() {
    let text = "e\u{301}👩🏾\u{200d}💻🇯🇵किبِאָ";
    assert_eq!(ranges(&wrap(text, 1)), [0..1, 1..2, 2..3, 3..4, 4..5, 5..6]);
    let text = "ffi東京A";
    let groups = [
        Unit {
            bytes: 0..3,
            advance: 23,
            ruby: false,
            hyphen: 4,
        },
        Unit {
            bytes: 3..9,
            advance: 28,
            ruby: false,
            hyphen: 4,
        },
        Unit {
            bytes: 9..10,
            advance: 10,
            ruby: false,
            hyphen: 4,
        },
    ];
    let result = lines(text, &groups, 15, &[], 40, &[1, 2, 6], true).unwrap();
    assert_eq!(ranges(&result), [0..1, 1..2, 2..3]);
    assert_eq!(result[0].advances, [23]);
    assert_eq!(result[1].advances, [28]);
    assert!(result.iter().all(|line| !line.hyphenated));
}

#[test]
fn no_break_characters_survive_tiny_margins_and_supplied_hyphens() {
    for ch in ['\u{a0}', '\u{202f}', '\u{2011}', '\u{2060}', '\u{feff}'] {
        let text = format!("a{ch}b");
        let points = [1, 1 + ch.len_utf8()];
        let result = lines(&text, &units(&text), 10, &[], 40, &points, true).unwrap();
        assert_eq!(result.len(), 1);
        assert!(!result[0].hyphenated);
        let middle = if matches!(ch, '\u{2060}' | '\u{feff}') {
            0
        } else {
            10
        };
        assert_eq!(result[0].advances, [10, middle, 10]);
    }
}

#[test]
fn strict_line_edges_keep_punctuation_kana_and_iteration_marks_attached() {
    for text in ["甲乙、丙", "あきゃう", "한글。끝", "天地！人", "甲山々乙"] {
        assert_eq!(ranges(&wrap(text, 20)), [0..1, 1..3, 3..4]);
    }
    for text in ["甲「乙」丙", "甲（乙）丙", "甲“乙”丙"] {
        assert_eq!(ranges(&wrap(text, 20)), [0..1, 1..4, 4..5]);
    }
}

#[test]
fn squeezing_reclaims_only_the_needed_fraction_of_wide_punctuation() {
    let text = "甲、乙";
    let measured = units(text);
    let adjusted = |limit| lines(text, &measured, limit, &[], 40, &[], true).unwrap();
    assert_eq!(ranges(&wrap(text, 27)), [0..2, 2..3]);
    assert_eq!(adjusted(30)[0].advances, [10, 10, 10]);
    assert_eq!(adjusted(27)[0].advances, [10, 7, 10]);
    assert_eq!(adjusted(25)[0].advances, [10, 5, 10]);
    assert_eq!(ranges(&adjusted(24)), [0..2, 2..3]);
    let result = lines("a,b", &units("a,b"), 25, &[], 40, &[], true).unwrap();
    assert_eq!(result[0].advances, [10, 10]);
}

#[test]
fn tabs_use_the_next_explicit_stop_then_the_grid_from_each_line_origin() {
    let text = "a\t\t\tb";
    let result = lines(text, &units(text), 50, &[10, 17, 33], 20, &[], false).unwrap();
    assert_eq!(result[0].advances, [10, 7, 16, 7, 10]);
    let text = "ab\tc";
    let result = lines(text, &units(text), 25, &[13], 20, &[], false).unwrap();
    assert_eq!(ranges(&result), [0..2, 2..4]);
    assert_eq!(result[1].advances, [13, 10]);
    let text = "甲、\t乙";
    let result = lines(text, &units(text), 28, &[18], 20, &[], true).unwrap();
    assert_eq!(result[0].advances, [10, 7, 1, 10]);
}

#[test]
fn soft_hyphens_contribute_only_when_the_break_is_used() {
    let text = "ab\u{ad}cd";
    let full = wrap(text, 40);
    assert_eq!(full.len(), 1);
    assert_eq!(full[0].advances, [10, 10, 0, 10, 10]);
    assert!(!full[0].hyphenated);
    let wrapped = wrap(text, 25);
    assert_eq!(ranges(&wrapped), [0..3, 3..5]);
    assert_eq!(wrapped[0].advances, [10, 10, 5]);
    assert!(wrapped[0].hyphenated);
    assert!(!wrapped[1].hyphenated);
    let tighter = wrap(text, 20);
    assert_eq!(ranges(&tighter), [0..1, 1..3, 3..5]);
    assert_eq!(tighter[1].advances, [10, 5]);
    assert!(tighter[1].hyphenated);
    for text in ["ab\u{ad}", "ab\u{ad}\n"] {
        let result = wrap(text, 20);
        assert!(!result[0].hyphenated);
        assert_eq!(result[0].advances[2], 0);
    }
}

#[test]
fn caller_points_use_utf8_offsets_and_the_actual_hyphen_cost() {
    let text = "école";
    let mut measured = units(text);
    let result = lines(text, &measured, 35, &[], 40, &[3, 4], false).unwrap();
    assert_eq!(ranges(&result), [0..3, 3..5]);
    assert_eq!(result[0].advances, [10, 10, 15]);
    assert!(result[0].hyphenated);
    measured[2].hyphen = 6;
    let result = lines(text, &measured, 35, &[], 40, &[3, 4], false).unwrap();
    assert_eq!(ranges(&result), [0..2, 2..5]);
    assert_eq!(result[0].advances, [10, 15]);
    assert!(result[0].hyphenated);
}

#[test]
fn invalid_partitions_and_hyphens_reject_the_whole_plan() {
    for (text, ranges) in [
        ("abc", vec![0..1, 2..3]),
        ("abc", vec![0..2, 1..3]),
        ("abc", vec![0..0, 0..3]),
        ("abc", vec![0..1, 1..4]),
        ("e\u{301}", vec![0..1, 1..3]),
        ("\r\n", vec![0..1, 1..2]),
        ("甲", vec![0..1, 1..3]),
    ] {
        let measured: Vec<_> = ranges
            .into_iter()
            .map(|bytes| Unit {
                bytes,
                advance: 1,
                ruby: false,
                hyphen: 0,
            })
            .collect();
        assert_eq!(
            lines(text, &measured, 10, &[], 40, &[], true),
            Err(LayoutError::InvalidRange)
        );
    }
    for text in ["a\t", "\nb", "c\u{ad}", "d\u{2028}"] {
        let measured = [Unit {
            bytes: 0..text.len(),
            advance: 1,
            ruby: false,
            hyphen: 0,
        }];
        assert_eq!(
            lines(text, &measured, 10, &[], 40, &[], true),
            Err(LayoutError::InvalidRange)
        );
    }
    let text = "e\u{301}abc";
    for points in [
        vec![0],
        vec![1],
        vec![2],
        vec![6],
        vec![7],
        vec![3, 3],
        vec![4, 3],
    ] {
        assert_eq!(
            lines(text, &units(text), 20, &[], 40, &points, false),
            Err(LayoutError::InvalidRange)
        );
    }
}

#[test]
fn invalid_measurements_and_unrepresentable_lines_are_reported() {
    let mut measured = units("ab");
    for (limit, stops, step) in [
        (-1, vec![], 10),
        (10, vec![], 0),
        (10, vec![0], 10),
        (10, vec![8, 7], 10),
        (10, vec![8, 8], 10),
    ] {
        assert_eq!(
            lines("ab", &measured, limit, &stops, step, &[], false),
            Err(LayoutError::InvalidMetric)
        );
    }
    measured[0].advance = -1;
    assert_eq!(
        lines("ab", &measured, 10, &[], 40, &[], false),
        Err(LayoutError::InvalidMetric)
    );
    measured[0].advance = i64::MAX;
    let split = lines("ab", &measured, i64::MAX, &[], 40, &[], true).unwrap();
    assert_eq!(ranges(&split), [0..1, 1..2]);
    let text = "a\u{a0}b";
    let mut measured = units(text);
    measured[0].advance = i64::MAX;
    assert_eq!(
        lines(text, &measured, i64::MAX, &[], 40, &[], true),
        Err(LayoutError::ResourceLimit)
    );
}

#[test]
fn every_margin_consumes_each_logical_unit_exactly_once() {
    let text = "اَلْعَرَبِيَّةُ אֶבֶן 東京（あっ）\t가나다\r\nक्षि👨‍👩‍👧‍👦 co\u{ad}operate\u{a0}X\n";
    let measured = units(text);
    for limit in 0..=80 {
        for compress in [false, true] {
            let result = lines(text, &measured, limit, &[18, 44], 30, &[], compress).unwrap();
            let mut cursor = 0;
            for line in &result {
                assert_eq!(line.units.start, cursor);
                assert!(line.units.end > cursor || cursor == measured.len());
                assert_eq!(line.advances.len(), line.units.len());
                assert!(line.advances.iter().all(|&advance| advance >= 0));
                cursor = line.units.end;
            }
            assert_eq!(cursor, measured.len());
            assert!(result.last().unwrap().units.is_empty());
        }
    }
}

/// Measured in Word 16.0.20625 in steps of a tenth of a point: how much may be missing before the line no
/// longer takes its last letter. Words are two letters wide, in Times New Roman between letters of SimSun.
#[test]
fn a_justified_line_takes_one_more_letter_up_to_the_limits_of_word() {
    use crate::{Justification, Squeeze};
    const PT: i64 = 12_700;
    // Words, spaces, a mark that hangs, and the missing width that still fits and that does not.
    let measured = [
        (1, 0, false, 2.67, 2.77),
        (2, 0, false, 3.44, 3.54),
        (3, 0, false, 3.67, 3.77),
        (4, 0, false, 3.84, 3.94),
        (0, 2, false, 1.45, 1.55),
        (1, 1, false, 3.07, 3.17),
        (2, 3, false, 3.64, 3.74),
        (2, 0, true, 1.64, 1.74),
        (3, 0, true, 0.67, 0.77),
        (2, 2, true, 0.94, 1.04),
    ];
    for (words, spaces, hangs, fits, fails) in measured {
        let mut text = "字h".repeat(words) + &"字 ".repeat(spaces);
        let width = |c: char| match c {
            ' ' => 3.0,
            'h' => 14.67,
            _ => 12.0,
        };
        let natural = |text: &str| text.chars().map(width).sum::<f64>() + words as f64 * 5.406;
        while natural(&text) < 228.0 {
            text.push('字');
        }
        let full = natural(&text);
        let end = text.chars().count() + usize::from(hangs);
        text += if hangs { "。字字字" } else { "字字字" };
        let units: Vec<_> = (text.char_indices())
            .map(|(at, c)| Unit {
                bytes: at..at + c.len_utf8(),
                advance: (width(c) * PT as f64) as i64,
                hyphen: 0,
                ruby: false,
            })
            .collect();
        let hint = |c: char| Hints {
            em: 12 * PT,
            full: c != 'h',
            after: Some((2.406 * PT as f64) as i64),
            ..Hints::default()
        };
        let hints: Vec<_> = text.chars().map(hint).collect();
        for (missing, taken) in [(fits, true), (fails, false)] {
            let mut p = Paragraph::new(((full - missing) * PT as f64) as i64, 1);
            (p.auto_space_latin, p.auto_space_digits) = (true, true);
            (p.justify, p.squeeze) = (Justification::Justify, Squeeze::Balanced);
            (p.compress, p.hanging) = (false, hangs);
            let lines = plan(&text, &units, &p, &hints).unwrap();
            let case = (words, spaces, hangs, missing);
            assert_eq!(lines[0].units.end == end, taken, "{case:?}");
        }
    }
}
