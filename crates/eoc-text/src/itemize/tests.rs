use std::ops::Range;
use std::slice;

use unicode_bidi::BidiInfo;

use super::{Analysis, sign};
use crate::LayoutError;

fn units(analysis: &Analysis<'_>) -> Vec<Range<usize>> {
    analysis
        .items
        .iter()
        .map(|item| item.bytes.clone())
        .collect()
}

fn scripts(text: &str) -> Vec<[u8; 4]> {
    Analysis::new(text, None, false, &[])
        .items
        .into_iter()
        .map(|item| item.script)
        .collect()
}

fn check(text: &str, rtl: Option<bool>, levels: &[u8], order: &[usize]) {
    let analysis = Analysis::new(text, rtl, false, &[]);
    let actual: Vec<_> = analysis.items.iter().map(|item| item.level).collect();
    assert_eq!(actual, levels);
    assert_eq!(analysis.visual_order(&units(&analysis)).unwrap(), order);
}

#[test]
fn grapheme_bytes_keep_marks_indic_conjuncts_flags_and_joiners() {
    let clusters = [
        "A\u{301}",
        "क्षि",
        "ক্ত",
        "中",
        "한",
        "カ",
        "あ",
        "ب\u{64e}",
        "א\u{5b0}",
        "👩🏽\u{200d}💻",
        "🇮🇳",
        "1\u{fe0f}\u{20e3}",
        "\r\n",
    ];
    let text = clusters.concat();
    let analysis = Analysis::new(&text, None, false, &[]);
    let mut pos = 0;
    assert_eq!(analysis.items.len(), clusters.len());
    for (item, cluster) in analysis.items.iter().zip(clusters) {
        assert_eq!(item.bytes, pos..pos + cluster.len());
        assert_eq!(&text[item.bytes.clone()], cluster);
        assert!(!item.sideways);
        pos += cluster.len();
    }
    assert_eq!(pos, text.len());
    assert_eq!(
        scripts(&text),
        [
            *b"Latn", *b"Deva", *b"Beng", *b"Hani", *b"Hang", *b"Kana", *b"Hira", *b"Arab",
            *b"Hebr", *b"Zyyy", *b"Zyyy", *b"Zyyy", *b"Zyyy",
        ]
    );
}

#[test]
fn common_and_inherited_characters_use_compatible_neighbors() {
    assert_eq!(scripts("\u{301}a!"), [*b"Latn"; 3]);
    assert_eq!(scripts("12.ב"), [*b"Hebr"; 4]);
    assert_eq!(scripts("Aーカ"), [*b"Latn", *b"Kana", *b"Kana"]);
    assert_eq!(scripts("A。漢"), [*b"Latn", *b"Hani", *b"Hani"]);
    assert_eq!(scripts("A।क"), [*b"Latn", *b"Deva", *b"Deva"]);
    assert_eq!(scripts("A😀B"), [*b"Latn", *b"Zyyy", *b"Latn"]);
    assert_eq!(scripts("A\u{20e3}#\u{20e3}"), [*b"Latn"; 2]);
    assert_eq!(scripts("A#\u{fe0f}\u{20e3}"), [*b"Latn", *b"Zyyy"]);
    assert_eq!(scripts("12?!"), [*b"Zyyy"; 4]);
    assert_eq!(scripts("AーB"), [*b"Latn", *b"Zyyy", *b"Latn"]);
}

#[test]
fn closing_punctuation_uses_the_outer_script_even_after_nested_runs() {
    assert_eq!(
        scripts("A(α[中]β)!"),
        [
            *b"Latn", *b"Latn", *b"Grek", *b"Grek", *b"Hani", *b"Grek", *b"Grek", *b"Latn",
            *b"Latn",
        ]
    );
    assert_eq!(
        scripts("あ「A」“β”"),
        [
            *b"Hira", *b"Hira", *b"Latn", *b"Hira", *b"Hira", *b"Grek", *b"Hira"
        ]
    );
    assert_eq!(
        scripts("A(\nב)"),
        [*b"Latn", *b"Latn", *b"Zyyy", *b"Hebr", *b"Hebr"]
    );
    assert_eq!(
        scripts("A\u{2067}א\u{2069}.中"),
        [*b"Latn", *b"Zyyy", *b"Hebr", *b"Zyyy", *b"Latn", *b"Hani"]
    );
}

#[test]
fn vertical_orientation_is_uniform_across_the_grapheme() {
    let text = "A\u{301}中。〈あー한Ａ3אa\u{20dd}1\u{fe0f}\u{20e3}👩🏽\u{200d}💻";
    let vertical = Analysis::new(text, None, true, &[]);
    let horizontal = Analysis::new(text, None, false, &[]);
    let rotated: Vec<_> = vertical.items.iter().map(|item| item.sideways).collect();
    assert_eq!(
        rotated,
        [
            true, false, false, true, false, true, false, false, true, true, false, false, false
        ]
    );
    assert_eq!(units(&vertical), units(&horizontal));
    assert!(horizontal.items.iter().all(|item| !item.sideways));
    let line = units(&vertical);
    assert_eq!(vertical.visual_order(&line), horizontal.visual_order(&line));
}

#[test]
fn digits_stay_in_logical_sequence_inside_right_to_left_runs() {
    check("Aאב12B", None, &[0, 1, 1, 2, 2, 0], &[0, 3, 4, 2, 1, 5]);
    check("ب١٢ت", None, &[1, 2, 2, 1], &[3, 1, 2, 0]);
    check("א\u{5b0}ב 12", None, &[1, 1, 1, 2, 2], &[3, 4, 2, 1, 0]);
    check("ב A", None, &[1, 1, 2], &[2, 1, 0]);
    check("ב A", Some(false), &[1, 0, 0], &[0, 1, 2]);
    check("ab א", Some(true), &[2, 2, 1, 1], &[3, 2, 0, 1]);
}

#[test]
fn isolates_and_overrides_retain_logical_indices_for_invisible_controls() {
    check(
        "A\u{2068}אב12\u{2069}B",
        None,
        &[0, 0, 1, 1, 2, 2, 0, 0],
        &[0, 1, 4, 5, 3, 2, 6, 7],
    );
    check(
        "A\u{202e}BC\u{202c}D",
        None,
        &[0, 0, 1, 1, 1, 0],
        &[0, 1, 4, 3, 2, 5],
    );
}

#[test]
fn wrapping_resets_trailing_spaces_without_changing_paragraph_levels() {
    let analysis = Analysis::new("Aאב גדZ", None, false, &[]);
    let line = units(&analysis);
    assert_eq!(analysis.items[3].level, 1);
    assert_eq!(analysis.visual_order(&line[..4]).unwrap(), [0, 2, 1, 3]);
    assert_eq!(analysis.visual_order(&line[4..]).unwrap(), [1, 0, 2]);
    assert_eq!(analysis.visual_order(&line).unwrap(), [0, 5, 4, 3, 2, 1, 6]);
    assert_eq!(analysis.items[3].level, 1);

    let rtl = Analysis::new("אab cdב", None, false, &[]);
    let line = units(&rtl);
    assert_eq!(rtl.items[3].level, 2);
    assert_eq!(rtl.visual_order(&line[..4]).unwrap(), [3, 1, 2, 0]);
    let tab = Analysis::new("Aאב \tגדZ", None, false, &[]);
    assert_eq!(
        tab.visual_order(&units(&tab)).unwrap(),
        [0, 2, 1, 3, 4, 6, 5, 7]
    );
}

#[test]
fn each_paragraph_including_its_terminator_has_its_own_base_level() {
    let analysis = Analysis::new("אב\r\nA12\u{2029}ب١٢", None, false, &[]);
    let line = units(&analysis);
    assert_eq!(analysis.visual_order(&line[..3]).unwrap(), [2, 1, 0]);
    assert_eq!(analysis.visual_order(&line[3..7]).unwrap(), [0, 1, 2, 3]);
    assert_eq!(analysis.visual_order(&line[7..]).unwrap(), [1, 2, 0]);
    assert_eq!(analysis.visual_order(&line), Err(LayoutError::InvalidRange));
}

#[test]
fn shaped_groups_remain_atomic_and_indices_are_relative_to_the_line() {
    let analysis = Analysis::new("אfiב漢字ג", None, false, &[]);
    let grouped = [0..2, 2..4, 4..6, 6..12, 12..14];
    assert_eq!(analysis.visual_order(&grouped).unwrap(), [4, 3, 2, 1, 0]);
    assert_eq!(analysis.visual_order(&grouped[2..]).unwrap(), [2, 1, 0]);
}

#[test]
fn invalid_units_reject_gaps_overlaps_split_graphemes_and_overflow() {
    let analysis = Analysis::new("a\u{301}中b\r\n", None, false, &[]);
    for range in [
        0..0,
        0..1,
        1..3,
        2..3,
        3..4,
        4..6,
        7..8,
        8..9,
        0..usize::MAX,
    ] {
        assert_eq!(
            analysis.visual_order(slice::from_ref(&range)),
            Err(LayoutError::InvalidRange)
        );
    }
    for bad in [[0..3, 6..7], [0..6, 3..7], [3..6, 0..3], [0..3, 3..3]] {
        assert_eq!(analysis.visual_order(&bad), Err(LayoutError::InvalidRange));
    }
    assert!(analysis.visual_order(&[]).unwrap().is_empty());
    check("", None, &[], &[]);
    assert_eq!(
        analysis.visual_order(&[0..3, 3..6, 6..7, 7..9]).unwrap(),
        [0, 1, 2, 3]
    );
}

#[test]
fn every_wrap_matches_the_reference_l1_levels_at_unit_starts() {
    for text in [
        "א\u{2066}A \tB\u{2069} 12ג",
        "A\u{202b}ب\u{64e} \u{ad}١٢\u{202c} Z",
        "Aא \u{301}ב\u{200d}\u{200b}גד\u{2028}Z",
    ] {
        let analysis = Analysis::new(text, None, false, &[]);
        let line = units(&analysis);
        let reference = BidiInfo::new(text, None);
        for i in 0..line.len() {
            for j in i..line.len() {
                let part = &line[i..=j];
                let bytes = line[i].start..line[j].end;
                let levels = reference.reordered_levels(&reference.paragraphs[0], bytes);
                let selected: Vec<_> = part.iter().map(|unit| levels[unit.start]).collect();
                assert_eq!(
                    analysis.visual_order(part).unwrap(),
                    BidiInfo::reorder_visual(&selected)
                );
            }
        }
    }
}

/// Word 16.0.20625, in paragraphs from right to left. Uppercase letters stand for Hebrew ones.
#[test]
fn runs_of_a_stated_direction_are_ordered_as_in_word() {
    let hebrew = |text: &str| -> String {
        let letter = |c: char| char::from_u32(c as u32 - 'A' as u32 + 0x5d0).unwrap();
        text.chars()
            .map(|c| if c.is_ascii_uppercase() { letter(c) } else { c })
            .collect()
    };
    let latin = |c: char| match c as u32 {
        code @ 0x5d0..=0x5ea => char::from_u32(code - 0x5d0 + 'A' as u32).unwrap(),
        _ => c,
    };
    let shown = |base: bool, runs: &[(&str, bool)]| -> String {
        let mut text = String::new();
        let mut stated = Vec::new();
        for (run, rtl) in runs {
            let start = text.len();
            text.push_str(&hebrew(run));
            stated.push((start..text.len(), *rtl));
        }
        let analysis = Analysis::new(&text, Some(base), false, &stated);
        let units: Vec<_> = analysis.items.iter().map(|i| i.bytes.clone()).collect();
        let order = analysis.visual_order(&units).unwrap();
        let signs = order.iter().map(|&i| &text[units[i].clone()]);
        signs
            .flat_map(str::chars)
            .map(latin)
            .filter(|c| *c != ' ')
            .collect()
    };
    for (text, plain, stated) in [
        ("AB CD.", "DCBA.", ".DCBA"),
        ("(AB) CD", "DC)BA(", "DC)BA("),
        ("AB (CD)", ")DC(BA", ")DC(BA"),
        ("AB (abc)", "BA(abc)", ")abc(BA"),
        ("abc (AB)", "abc(BA)", ")BA(abc"),
        ("(abc) AB", "(abc)BA", "BA)abc("),
        ("(AB (abc) CD)", "(BA(abc)DC)", ")DC)abc(BA("),
        ("(abc) 123 AB CD", "(abc)123DCBA", "DCBA(abc)123"),
        ("AB, CD!", "DC,BA!", "!DC,BA"),
        ("AB abc CD.", "BAabcDC.", ".DCabcBA"),
        ("AB 12/34-5 CD", "DC12/34-5BA", "DC34-5/12BA"),
        ("AB 12.5", "12.5BA", "12.5BA"),
        ("AB 50%", "50%BA", "50%BA"),
        ("12:30 AB", "12:30BA", "BA12:30"),
        ("- AB", "-BA", "BA-"),
        ("1. AB", "1.BA", "BA.1"),
        ("abc def.", "abcdef.", ".abcdef"),
        ("5%", "5%", "%5"),
        ("$5", "$5", "5$"),
        ("+5", "+5", "5+"),
        ("5-7", "5-7", "7-5"),
        ("1.5%", "1.5%", "%1.5"),
        ("1,234", "1,234", "1,234"),
        ("50% AB", "50%BA", "BA%50"),
        ("5-7 AB", "5-7BA", "BA7-5"),
        ("AB 5-7", "5-7BA", "5-7BA"),
        ("a 5%", "a5%", "a5%"),
        ("5% a", "5%a", "a%5"),
        ("5% 6%", "5%6%", "%6%5"),
        ("(5%)", "(5%)", ")%5("),
    ] {
        assert_eq!(shown(true, &[(text, false)]), plain, "{text}");
        assert_eq!(shown(false, &[(text, false)]), plain, "{text}");
        assert_eq!(shown(true, &[(text, true)]), stated, "{text}");
        assert_eq!(shown(false, &[(text, true)]), stated, "{text}");
    }
    // Runs of one direction go together, and others follow in the direction of the paragraph.
    for (runs, left, right) in [
        (
            [("AB CD", true), (".", false), ("", true)],
            "DCBA.",
            ".DCBA",
        ),
        (
            [("AB", true), (" - ", false), ("CD", true)],
            "BA-DC",
            "DC-BA",
        ),
        (
            [("AB", false), (" - ", true), ("CD", false)],
            "BA-DC",
            "DC-BA",
        ),
        (
            [("AB ", true), ("123", false), (" CD", true)],
            "BA123DC",
            "DC123BA",
        ),
        (
            [("abc", false), (". ", true), ("def", false)],
            "abc.def",
            "def.abc",
        ),
        ([("AB ", true), ("CD", true), ("", false)], "DCBA", "DCBA"),
        ([("AB ", false), ("CD", false), ("", true)], "DCBA", "DCBA"),
    ] {
        assert_eq!(shown(false, &runs), left, "{runs:?}");
        assert_eq!(shown(true, &runs), right, "{runs:?}");
    }
    // Numbers behind a run of the other direction begin anew.
    for (runs, right) in [
        ([("AB ", true), ("abc ", false), ("5%", true)], "%5abcBA"),
        ([("AB ", true), ("abc ", false), ("5-7", true)], "7-5abcBA"),
        ([("AB ", false), ("5%", true), ("", true)], "%5BA"),
    ] {
        assert_eq!(shown(true, &runs), right, "{runs:?}");
    }
}

/// The signs whose fonts were read from the PDFs of Word, Excel and PowerPoint 16.0.20625.
#[test]
fn signs_with_fonts_of_their_own_are_told_apart() {
    for text in ["😀", "👨‍👩‍👧", "☺️", "❤️", "🇨🇳", "👍🏽", "1️⃣", "⌚", "✔️"]
    {
        assert_eq!(sign(text), Some(*b"Zsye"), "{text}");
    }
    for text in ["☺", "❤", "✈", "✔", "😀\u{fe0e}", "☺\u{fe0e}"] {
        assert_eq!(sign(text), Some(*b"Zsym"), "{text}");
    }
    assert_eq!(sign("𝒜"), Some(*b"Zmth"));
    for text in [
        "",
        "1",
        "1\u{20e3}",
        "#",
        "a",
        "→",
        "∑",
        "■",
        "☆",
        "①",
        "汉",
        "\u{e123}",
    ] {
        assert_eq!(sign(text), None, "{text}");
    }
}

/// Times New Roman and Arial draw A closer to a space. Word does so wherever it shapes both together.
#[test]
fn spaces_go_with_the_latin_text_behind_them_as_in_word() {
    const ANSWERS: &str = include_str!("../../../../tests/word/runs/kerning.tsv");
    let mut seen = [0; 2];
    for line in ANSWERS.lines().skip(2) {
        let cells: Vec<_> = line.split('\t').collect();
        let &[font, marked, moved] = cells.as_slice() else {
            panic!("{line}");
        };
        if !matches!(font, "Times New Roman" | "Arial") {
            continue;
        }
        let mut text = String::new();
        let mut starts = vec![0];
        for part in marked.split('|') {
            let (switch, letters) = part
                .strip_prefix('<')
                .and_then(|part| part.split_once('>'))
                .unwrap_or(("", part));
            if matches!(switch, "b" | "big" | "other") {
                starts.push(text.len());
            }
            text.push_str(letters);
        }
        let mut analysis = Analysis::new(&text, None, false, &[]);
        analysis.join_latin(&text, &starts);
        // The answers hold the letters without the spaces.
        let places: Vec<(char, i32)> = moved
            .split(' ')
            .map(|cell| {
                let letter = cell.chars().next().unwrap();
                (letter, cell[letter.len_utf8()..].parse().unwrap())
            })
            .collect();
        let letters = analysis.items.iter().enumerate();
        let letters = letters.filter(|(_, item)| &text[item.bytes.clone()] != " ");
        for (at, (index, item)) in letters.enumerate() {
            let (letter, place) = places[at];
            assert!(text[item.bytes.clone()].starts_with(letter), "{line}");
            let after_space = index > 0 && &text[analysis.items[index - 1].bytes.clone()] == " ";
            if !after_space || !matches!(letter, 'A' | 'Α') {
                continue;
            }
            // The letter in front can kern with the space as well.
            let before = text[..item.bytes.start].trim_end().chars().next_back();
            if matches!(before, Some('A'..='Z')) {
                continue;
            }
            let kerned = place - places[at - 1].1 < -40;
            let together = analysis.items[index - 1].script == item.script;
            assert_eq!(kerned, together, "{line}");
            seen[usize::from(kerned)] += 1;
        }
    }
    assert!(seen[0] >= 6 && seen[1] >= 30, "{seen:?}");
}

/// Word 16.0.20625.20254 kerns both quotation marks of this text with their letters in Cambria.
#[test]
fn both_quotation_marks_go_with_the_latin_text_between_them() {
    let text = "中 “Ab” 中";
    let mut analysis = Analysis::new(text, None, false, &[]);
    analysis.join_latin(text, &[0]);
    let scripts: Vec<_> = analysis.items.iter().map(|item| item.script).collect();
    let mut expected = [*b"Latn"; 8];
    (expected[0], expected[7]) = (*b"Hani", *b"Hani");
    assert_eq!(scripts, expected);
    // A change of the style in front of the letters ends it on that side alone.
    let mut analysis = Analysis::new(text, None, false, &[]);
    analysis.join_latin(text, &[0, text.find('A').unwrap()]);
    let scripts: Vec<_> = analysis.items.iter().map(|item| item.script).collect();
    expected[1..3].fill(*b"Hani");
    assert_eq!(scripts, expected);
}
