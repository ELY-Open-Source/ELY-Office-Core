use super::Movement::{End, Next, NextWord, Previous, PreviousWord, Start};
use super::Position::{Grapheme, Utf8, Utf16};
use super::{Boundary, Position, boundary, navigate, snap};

fn positions(point: Boundary) -> [Position; 3] {
    [
        Utf8(point.utf8),
        Utf16(point.utf16),
        Grapheme(point.grapheme),
    ]
}

fn rejects(text: &str, at: Position) {
    assert_eq!(boundary(text, at), None);
    for movement in [Previous, Next, PreviousWord, NextWord, Start, End] {
        assert_eq!(navigate(text, at, movement), None);
    }
}

fn check_boundaries(text: &str, offsets: &[(usize, usize)]) {
    let points: Vec<_> = offsets
        .iter()
        .enumerate()
        .map(|(grapheme, &(utf8, utf16))| Boundary {
            utf8,
            utf16,
            grapheme,
        })
        .collect();
    let first = points[0];
    let last = points[points.len() - 1];
    assert_eq!(last.utf8, text.len());
    assert_eq!(last.utf16, text.encode_utf16().count());
    for (i, &point) in points.iter().enumerate() {
        for at in positions(point) {
            assert_eq!(boundary(text, at), Some(point));
            let previous = points[i.saturating_sub(1)];
            let next = points[(i + 1).min(last.grapheme)];
            assert_eq!(navigate(text, at, Previous), Some(previous));
            assert_eq!(navigate(text, at, Next), Some(next));
            assert_eq!(navigate(text, at, Start), Some(first));
            assert_eq!(navigate(text, at, End), Some(last));
        }
        assert_eq!(snap(text, point.utf8, false), Some(point));
        assert_eq!(snap(text, point.utf8, true), Some(point));
    }
    for pair in points.windows(2) {
        let (left, right) = (pair[0], pair[1]);
        for byte in left.utf8 + 1..right.utf8 {
            rejects(text, Utf8(byte));
            assert_eq!(snap(text, byte, false), Some(left));
            assert_eq!(snap(text, byte, true), Some(right));
        }
        for unit in left.utf16 + 1..right.utf16 {
            rejects(text, Utf16(unit));
        }
    }
    for at in [
        Utf8(last.utf8 + 1),
        Utf16(last.utf16 + 1),
        Grapheme(last.grapheme + 1),
        Utf8(usize::MAX),
        Utf16(usize::MAX),
        Grapheme(usize::MAX),
    ] {
        rejects(text, at);
    }
    for byte in [last.utf8 + 1, usize::MAX] {
        assert_eq!(snap(text, byte, false), None);
        assert_eq!(snap(text, byte, true), None);
    }
}

#[test]
fn empty_text_has_one_stationary_boundary() {
    check_boundaries("", &[(0, 0)]);
    for at in [Utf8(0), Utf16(0), Grapheme(0)] {
        assert_eq!(navigate("", at, PreviousWord), boundary("", at));
        assert_eq!(navigate("", at, NextWord), boundary("", at));
    }
}

#[test]
fn mixed_scripts_keep_every_offset_in_the_original_encoding() {
    check_boundaries(
        "中e\u{301}\u{323}👩🏽\u{200d}💻🇨🇳ب\u{651}\u{64e}ا\r\n😀Z",
        &[
            (0, 0),
            (3, 1),
            (8, 4),
            (23, 11),
            (31, 15),
            (37, 18),
            (39, 19),
            (41, 21),
            (45, 23),
            (46, 24),
        ],
    );
}

#[test]
fn adjacent_marks_flags_and_line_breaks_keep_their_context() {
    check_boundaries(
        "\u{301}\u{323}a\u{323}\u{301}a\u{301}\u{323}",
        &[(0, 0), (4, 2), (9, 5), (14, 8)],
    );
    check_boundaries("🇯🇵🇨🇦🇦", &[(0, 0), (8, 4), (16, 8), (20, 10)]);
    check_boundaries("\r\r\n\n", &[(0, 0), (1, 1), (3, 3), (4, 4)]);
}

#[test]
fn word_navigation_skips_separators_in_logical_order() {
    let text = "  can't,  12.5\r\nس\u{64e}لام 中文 👩🏽\u{200d}💻!";
    let starts = [2, 10, 15, 20, 21];
    for i in 0..=25 {
        let previous = starts.into_iter().rfind(|&n| n < i).unwrap_or(0);
        let next = starts.into_iter().find(|&n| n > i).unwrap_or(25);
        let point = boundary(text, Grapheme(i)).unwrap();
        for at in positions(point) {
            assert_eq!(
                navigate(text, at, PreviousWord),
                boundary(text, Grapheme(previous))
            );
            assert_eq!(navigate(text, at, NextWord), boundary(text, Grapheme(next)));
        }
    }
}

#[test]
fn text_without_words_has_only_edge_stops_for_word_navigation() {
    let text = "  👨\u{200d}👩\u{200d}👧\u{200d}👦! \r\n";
    for i in 0..=6 {
        let at = Grapheme(i);
        assert_eq!(navigate(text, at, PreviousWord), boundary(text, Utf8(0)));
        assert_eq!(
            navigate(text, at, NextWord),
            boundary(text, Utf8(text.len()))
        );
    }
}
