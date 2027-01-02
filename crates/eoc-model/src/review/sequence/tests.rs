//! What Word 16.0.20625 makes of edits over open changes. "F" is another author and "m" is mine.
//! [+F:A] was inserted, [-m:B] removed and [~F:C] formatted by them. Marks can stand together.
use super::*;

fn mark(author: &str) -> ReviewMark {
    ReviewMark::new(author, None).unwrap()
}

fn bold() -> Format {
    Format {
        bold: Some(true),
        ..Format::default()
    }
}

fn italic() -> Format {
    Format {
        italic: Some(true),
        ..Format::default()
    }
}

fn run(len: usize, format: Format) -> Vec<TextFormat> {
    vec![TextFormat {
        bytes: 0..len,
        format,
    }]
}

/// Reads the notation of the expected values.
fn parse(source: &str) -> Sequence {
    let mut found = Sequence::default();
    let mut add = |part: ReviewPart| {
        if !part.text.is_empty() {
            found.parts.push(part);
        }
    };
    let mut rest = source;
    while let Some(start) = rest.find('[') {
        add(ReviewPart {
            text: rest[..start].into(),
            ..ReviewPart::default()
        });
        let (marks, tail) = rest[start + 1..].split_once(':').unwrap();
        let (text, tail) = tail.split_once(']').unwrap();
        let mut part = ReviewPart {
            text: text.into(),
            ..ReviewPart::default()
        };
        let marks: Vec<_> = marks.chars().collect();
        for pair in marks.chunks(2) {
            let mark = mark(&pair[1].to_string());
            match pair[0] {
                '+' => part.inserted = Some(mark),
                '-' => part.removed = Some(mark),
                _ => {
                    part.changed = Some((mark, Vec::new()));
                    part.formats = run(text.len(), italic());
                }
            }
        }
        add(part);
        rest = tail;
    }
    add(ReviewPart {
        text: rest.into(),
        ..ReviewPart::default()
    });
    let mut at = 0;
    for part in found.parts.iter_mut().filter(|p| p.removed.is_none()) {
        part.source = Some(at..at + part.text.len());
        at += part.text.len();
    }
    found
}

fn show(sequence: &Sequence) -> String {
    let (mut out, mut last) = (String::new(), String::new());
    for part in &sequence.parts {
        let mut marks = String::new();
        let changed = part.changed.as_ref().map(|(mark, _)| mark);
        for (sign, mark) in [
            ('+', part.inserted.as_ref()),
            ('-', part.removed.as_ref()),
            ('~', changed),
        ] {
            if let Some(mark) = mark {
                marks.push(sign);
                marks.push_str(&mark.author);
            }
        }
        if marks != last {
            if !last.is_empty() {
                out.push(']');
            }
            if !marks.is_empty() {
                out.push_str(&format!("[{marks}:"));
            }
        }
        out.push_str(&part.text);
        last = marks;
    }
    if !last.is_empty() {
        out.push(']');
    }
    out
}

fn text(sequence: &Sequence) -> String {
    let kept = sequence.parts.iter().filter(|p| p.removed.is_none());
    kept.map(|p| p.text.as_str()).collect()
}

/// The list names everything that the sequence holds.
fn check(sequence: &Sequence, expected: &str) {
    assert_eq!(show(sequence), expected);
    let list = sequence.revisions().unwrap();
    let text = text(sequence);
    crate::review::validate(&text, &list).unwrap();
    let again = Sequence::new(&text, &[], &list);
    assert_eq!(show(&again), expected, "{list:#?}");
    assert_eq!(again.revisions().unwrap(), list);
}

enum Edit {
    /// Without tracking.
    Plain(Range<usize>, &'static str),
    Track(Range<usize>, &'static str),
    /// The selection lies in this word.
    Type(Range<usize>, Range<usize>, &'static str),
    Bold(Range<usize>),
}
use Edit::{Bold, Plain, Track, Type};

fn apply(source: &str, edits: &[Edit]) -> Sequence {
    let mut sequence = parse(source);
    for edit in edits {
        match edit {
            Plain(bytes, text) => sequence.edit(bytes, text),
            Track(bytes, text) => sequence.track(bytes, text, "m", None),
            Type(word, bytes, text) => sequence.retype(word, bytes, text, "m", None),
            Bold(bytes) => sequence.reformat(bytes, &bold(), "m", None),
        }
        .unwrap();
    }
    sequence
}

#[test]
fn edits_over_open_changes_are_marked_as_in_word() {
    let other = "1[+F:ABCD]2";
    let own = "1[+m:ABCD]2";
    let gone = "1[-F:ABCD]2";
    let red = "1[~F:ABCD]2";
    let mixed = "1AB[+F:CD]EF[+m:GH]2";
    for (source, edits, expected) in [
        (other, vec![Track(3..3, "x")], "1[+F:AB][+m:x][+F:CD]2"),
        (other, vec![Track(1..1, "x")], "1[+m:x][+F:ABCD]2"),
        (other, vec![Track(5..5, "x")], "1[+F:ABCD][+m:x]2"),
        (other, vec![Plain(3..3, "x")], "1[+F:AB]x[+F:CD]2"),
        (other, vec![Plain(1..1, "x")], "1x[+F:ABCD]2"),
        (other, vec![Plain(5..5, "x")], "1[+F:ABCD]x2"),
        (other, vec![Plain(2..4, "")], "1[+F:AD]2"),
        (other, vec![Plain(2..6, "")], "1[+F:A]"),
        (other, vec![Track(2..4, "")], "1[+F:A][+F-m:BC][+F:D]2"),
        (other, vec![Track(0..6, "")], "[-m:1][+F-m:ABCD][-m:2]"),
        (
            other,
            vec![Track(2..4, "xy")],
            "1[+F:A][+F-m:BC][+m:xy][+F:D]2",
        ),
        (other, vec![Bold(2..4)], "1[+F:A][+F~m:BC][+F:D]2"),
        (own, vec![Track(3..3, "x")], "1[+m:ABxCD]2"),
        (own, vec![Track(5..5, "x")], "1[+m:ABCDx]2"),
        (own, vec![Plain(5..5, "x")], "1[+m:ABCD]x2"),
        (own, vec![Track(2..4, "")], "1[+m:AD]2"),
        (own, vec![Bold(2..4)], "1[+m:A][+m~m:BC][+m:D]2"),
        (gone, vec![Track(0..2, "")], "[-m:1ABCD2]"),
        (gone, vec![Plain(0..2, "")], ""),
        (gone, vec![Track(1..1, "x")], "1[-F:ABCD][+m:x]2"),
        (gone, vec![Plain(1..1, "x")], "1[-F:ABCD]x2"),
        (red, vec![Plain(3..3, "x")], "1[~F:AB]x[~F:CD]2"),
        (red, vec![Track(3..3, "x")], "1[~F:AB][+m:x][~F:CD]2"),
        (red, vec![Plain(2..4, "")], "1[~F:AD]2"),
        (red, vec![Track(2..4, "")], "1[~F:A][-m~F:BC][~F:D]2"),
        (red, vec![Bold(2..4)], "1[~F:A][~m:BC][~F:D]2"),
        (red, vec![Bold(1..5)], "1[~m:ABCD]2"),
        (
            "ABCD",
            vec![Track(2..2, "x"), Track(3..3, "y")],
            "AB[+m:xy]CD",
        ),
        ("ABCD", vec![Track(2..3, ""), Track(1..2, "")], "A[-m:BC]D"),
        (
            "ABCD",
            vec![Track(1..3, ""), Track(1..1, "x")],
            "A[-m:BC][+m:x]D",
        ),
        // A selection over plain text, someone else's insertion and my own one.
        (
            mixed,
            vec![Track(2..8, "")],
            "1A[-m:B][+F-m:CD][-m:EF][+m:H]2",
        ),
        (
            mixed,
            vec![Track(4..8, "xyz")],
            "1AB[+F:C][+F-m:D][-m:EF][+m:xyzH]2",
        ),
        (
            mixed,
            vec![Track(4..6, "xyz")],
            "1AB[+F:C][+F-m:D][-m:E][+m:xyz]F[+m:GH]2",
        ),
        (mixed, vec![Track(7..9, "xyz")], "1AB[+F:CD]EF[+m:xyz]2"),
        // Typing over a part of a word marks the whole word.
        (
            mixed,
            vec![Type(0..10, 2..8, "xyz")],
            "[-m:1AB][+F-m:CD][-m:EF2][+m:1AxyzH2]",
        ),
        (
            mixed,
            vec![Type(0..10, 1..9, "xyz")],
            "[-m:1AB][+F-m:CD][-m:EF2][+m:1xyz2]",
        ),
        (
            mixed,
            vec![Type(0..10, 6..8, "x"), Track(7..7, "yz")],
            "[-m:1AB][+F-m:CD][-m:EF2][+m:1ABCDExyzH2]",
        ),
        (
            mixed,
            vec![Type(0..10, 2..4, "xyz")],
            "[-m:1AB][+F-m:CD][-m:EF2][+m:1AxyzDEFGH2]",
        ),
        (
            "one brown fox",
            vec![Type(4..10, 5..7, "x")],
            "one [-m:brown ][+m:bxwn ]fox",
        ),
        (
            "one brown fox",
            vec![Type(4..10, 4..9, "red")],
            "one [-m:brown ][+m:red ]fox",
        ),
    ] {
        check(&apply(source, &edits), expected);
    }
}

#[test]
fn a_divided_change_keeps_its_id_in_front_and_joined_ones_keep_the_older() {
    let ids = |sequence: &Sequence| -> Vec<_> {
        let list = sequence.revisions().unwrap();
        list.iter().map(|r| r.id).collect()
    };
    let mut sequence = parse("1[+F:ABCD]2");
    let first = ids(&sequence)[0];
    sequence.edit(&(3..3), "x").unwrap();
    let divided = ids(&sequence);
    assert_eq!((divided.len(), divided[0]), (2, first));
    let mut sequence = parse("1[+m:AB]x[+m:CD]2");
    let before = ids(&sequence);
    // My own text between two of my insertions is the third one until nothing divides them.
    sequence.track(&(3..3), "y", "m", None).unwrap();
    assert_eq!(ids(&sequence), before);
    assert_eq!(show(&sequence), "1[+m:ABy]x[+m:CD]2");
    let mut sequence = parse("1[-m:AB]C[-m:DE]2");
    let before = ids(&sequence);
    sequence.track(&(1..2), "", "m", None).unwrap();
    assert_eq!(show(&sequence), "1[-m:ABCDE]2");
    assert_eq!(ids(&sequence), before[..1]);
}

#[test]
fn going_back_to_the_first_format_leaves_no_change() {
    let mut sequence = parse("ABCD");
    sequence.reformat(&(0..4), &bold(), "m", None).unwrap();
    sequence.reformat(&(1..3), &italic(), "F", None).unwrap();
    assert_eq!(show(&sequence), "[~m:A][~F:BC][~m:D]");
    let (_, previous) = sequence.parts[1].changed.clone().unwrap();
    assert!(previous.is_empty());
    let plain = Format::default();
    sequence.reformat(&(0..4), &plain, "m", None).unwrap();
    check(&sequence, "ABCD");
}

#[test]
fn each_change_over_the_same_text_is_decided_alone() {
    let source = "1[+F:A][+F-m~G:BC][+F:D]2";
    for (author, accept, expected) in [
        ("F", true, "1A[-m~G:BC]D2"),
        ("F", false, "12"),
        ("m", true, "1[+F:AD]2"),
        ("m", false, "1[+F:A][+F~G:BC][+F:D]2"),
        ("G", true, "1[+F:A][+F-m:BC][+F:D]2"),
        ("G", false, "1[+F:A][+F-m:BC][+F:D]2"),
    ] {
        let mut sequence = parse(source);
        let marks = sequence.parts.iter().flat_map(|part| {
            let changed = part.changed.iter().map(|(mark, _)| mark);
            part.inserted.iter().chain(&part.removed).chain(changed)
        });
        let ids: HashSet<_> = marks.filter(|m| m.author == author).map(|m| m.id).collect();
        sequence.decide(accept, |id| ids.contains(&id));
        assert_eq!(show(&sequence), expected, "{author} {accept}");
        let formats: usize = sequence.parts.iter().map(|p| p.formats.len()).sum();
        let kept = expected.contains("BC") && (author, accept) != ("G", false);
        assert_eq!(formats, usize::from(kept), "{author} {accept}");
    }
}

#[test]
fn moved_text_can_be_edited_and_text_at_its_edges_stays_outside() {
    let mut sequence = parse("1[+F:ABCD]2");
    for part in &mut sequence.parts {
        if let Some(mark) = &mut part.inserted {
            mark.moved = true;
        }
    }
    for (bytes, plain, tracked) in [
        (3..3, "1[+F:ABxCD]2", "1[+F:AB][+m:x][+F:CD]2"),
        (2..4, "1[+F:AxD]2", "1[+F:A][+F-m:BC][+m:x][+F:D]2"),
        (0..6, "x", "[-m:1][+F-m:ABCD][-m:2][+m:x]"),
    ] {
        let mut typed = sequence.clone();
        typed.edit(&bytes, "x").unwrap();
        let mut marked = sequence.clone();
        marked.track(&bytes, "x", "m", None).unwrap();
        assert_eq!([show(&typed), show(&marked)], [plain, tracked], "{bytes:?}");
    }
    sequence.edit(&(1..1), "x").unwrap();
    sequence.edit(&(6..6), "y").unwrap();
    assert_eq!(show(&sequence), "1x[+F:ABCD]y2");
}
