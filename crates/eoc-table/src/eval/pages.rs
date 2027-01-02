//! Codes of characters in a code page, and the narrow and wide forms of letters as Windows converts them.
use encoding_rs::{self as known, Encoding};

use crate::format::CodePage;

const UNKNOWN: u16 = b'?' as u16;
const WIDE: u32 = 0xfee0;
const VOICED_MARK: char = '\u{3099}';
const SEMI_VOICED_MARK: char = '\u{309a}';
/// The wide forms of U+FF61 to U+FF9F.
const KANA: &str = "。「」、・ヲァィゥェォャュョッーアイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワン\u{3099}\u{309a}";
/// The narrow forms of U+FFE0 to U+FFE6.
const SIGNS: &str = "¢£¬¯¦¥₩";
/// The narrow and wide starts of the Korean letters, and how many follow each other.
const KOREAN: [(u32, u32, u32); 6] = [
    (0xffa0, 0x3164, 1),
    (0xffa1, 0x3131, 30),
    (0xffc2, 0x314f, 6),
    (0xffca, 0x3155, 6),
    (0xffd2, 0x315b, 6),
    (0xffda, 0x3161, 3),
];
const KATAKANA: [(&str, &str, char); 2] = [
    (
        "ウカキクケコサシスセソタチツテトハヒフヘホワヰヱヲヽ",
        "ヴガギグゲゴザジズゼゾダヂヅデドバビブベボヷヸヹヺヾ",
        VOICED_MARK,
    ),
    ("ハヒフヘホ", "パピプペポ", SEMI_VOICED_MARK),
];
const HIRAGANA: [(&str, &str, char); 2] = [
    (
        "うかきくけこさしすせそたちつてとはひふへほゝ",
        "ゔがぎぐげござじずぜぞだぢづでどばびぶべぼゞ",
        VOICED_MARK,
    ),
    ("はひふへほ", "ぱぴぷぺぽ", SEMI_VOICED_MARK),
];

/// These tables agree with those of Windows but for private characters, the code 0x80 of the pages 949 and 950, and `▓`
/// and `仝` in page 950.
fn encoding(page: CodePage) -> &'static Encoding {
    match page.number() {
        874 => known::WINDOWS_874,
        932 => known::SHIFT_JIS,
        936 => known::GBK,
        949 => known::EUC_KR,
        950 => known::BIG5,
        1250 => known::WINDOWS_1250,
        1251 => known::WINDOWS_1251,
        1253 => known::WINDOWS_1253,
        1254 => known::WINDOWS_1254,
        1255 => known::WINDOWS_1255,
        1256 => known::WINDOWS_1256,
        1257 => known::WINDOWS_1257,
        1258 => known::WINDOWS_1258,
        65001 => known::UTF_8,
        _ => known::WINDOWS_1252,
    }
}

/// The character of a code. Two bytes are read as one number, the first byte high.
pub(super) fn character(page: CodePage, code: u16) -> Option<char> {
    if code > 0xff && !page.is_double_byte() {
        return None;
    }
    if page == CodePage::UTF_8 && code > 0x7f {
        return Some(char::REPLACEMENT_CHARACTER);
    }
    let bytes = code.to_be_bytes();
    let (text, wrong) = encoding(page).decode_without_bom_handling(if code > 0xff {
        &bytes[..]
    } else {
        &bytes[1..]
    });
    let mut characters = text.chars();
    match (wrong, characters.next(), characters.next()) {
        (false, Some(c), None) => Some(c),
        _ => None,
    }
}

/// A character outside the code page reads as a question mark.
pub(super) fn code(page: CodePage, c: char) -> u16 {
    let mut room = [0; 4];
    let (bytes, _, unknown) = encoding(page).encode(c.encode_utf8(&mut room));
    match (unknown, &*bytes) {
        (false, &[one]) => u16::from(one),
        (false, &[high, low]) if page.is_double_byte() => u16::from_be_bytes([high, low]),
        _ => UNKNOWN,
    }
}

fn moved(c: char, from: u32, to: u32, count: u32) -> Option<char> {
    let at = u32::from(c).checked_sub(from).filter(|&at| at < count)?;
    char::from_u32(to + at)
}

/// The character of `to` at the place that `c` has in `from`.
fn paired(c: char, from: &str, to: &str) -> Option<char> {
    to.chars().nth(from.chars().position(|known| known == c)?)
}

fn narrow_letter(c: char) -> char {
    let kana = || {
        let at = KANA.chars().position(|known| known == c)?;
        char::from_u32(0xff61 + at as u32)
    };
    let korean = || {
        KOREAN
            .iter()
            .find_map(|&(narrow, wide, count)| moved(c, wide, narrow, count))
    };
    let sign = || {
        let at = u32::from(c).checked_sub(0xffe0)?;
        SIGNS.chars().nth(at as usize)
    };
    match c {
        '\u{3000}' => ' ',
        '‘' | '’' => '\'',
        '“' | '”' => '"',
        '゛' => '\u{ff9e}',
        '゜' => '\u{ff9f}',
        '\u{ff01}'..='\u{ff5e}' => moved(c, 0xff01, 0x21, 0x5e).unwrap_or(c),
        _ => kana().or_else(korean).or_else(sign).unwrap_or(c),
    }
}

fn wide_letter(c: char) -> char {
    match c {
        ' ' => '\u{3000}',
        '゛' => VOICED_MARK,
        '゜' => SEMI_VOICED_MARK,
        '!'..='~' => moved(c, 0x21, 0x21 + WIDE, 0x5e).unwrap_or(c),
        '\u{ff61}'..='\u{ff9f}' => KANA
            .chars()
            .nth((u32::from(c) - 0xff61) as usize)
            .unwrap_or(c),
        _ => KOREAN
            .iter()
            .find_map(|&(narrow, wide, count)| moved(c, narrow, wide, count))
            .or_else(|| paired(c, SIGNS, "￠￡￢￣￤￥￦"))
            .unwrap_or(c),
    }
}

pub(super) fn narrow(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for c in text.chars() {
        let parts = KATAKANA
            .iter()
            .find_map(|&(plain, marked, mark)| Some((paired(c, marked, plain)?, mark)));
        match parts {
            Some((plain, mark)) => {
                result.extend([narrow_letter(plain), narrow_letter(mark)]);
            }
            None => result.push(narrow_letter(c)),
        }
    }
    result
}

/// A sound mark joins the letter before it.
pub(super) fn wide(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for c in text.chars().map(wide_letter) {
        let joined = result.chars().next_back().and_then(|last| {
            KATAKANA
                .iter()
                .chain(&HIRAGANA)
                .filter(|&&(_, _, mark)| mark == c)
                .find_map(|&(plain, marked, _)| paired(last, plain, marked))
        });
        if let Some(joined) = joined {
            result.pop();
            result.push(joined);
        } else {
            result.push(c);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOWS: &str = include_str!("../../../../tests/fixtures/pages/windows.tsv");

    fn text(units: &str) -> String {
        let units: Vec<u16> = units
            .split(' ')
            .map(|unit| u16::from_str_radix(unit, 16).unwrap())
            .collect();
        String::from_utf16(&units).unwrap()
    }

    #[test]
    fn codes_and_widths_agree_with_windows() {
        let mut count = 0;
        let mut wrong = Vec::new();
        for line in WINDOWS.lines() {
            let fields: Vec<_> = line.split('\t').collect();
            let page = || CodePage::new(fields[1].parse().unwrap()).unwrap();
            let found = match fields[0] {
                "read" => character(page(), fields[2].parse().unwrap())
                    .map_or_else(String::new, String::from),
                // A code is no character: many double-byte codes lie among the surrogates.
                "write" => code(page(), text(fields[3]).chars().next().unwrap()).to_string(),
                "narrow" => narrow(&text(fields[2])),
                "wide" => wide(&text(fields[2])),
                other => panic!("{other}"),
            };
            let expected = match fields[0] {
                "write" => fields[2].to_owned(),
                _ => text(fields[3]),
            };
            count += 1;
            if found != expected {
                wrong.push(format!("{line}\t{found:?}"));
            }
        }
        assert!(count > 2_000, "{count}");
        assert!(
            wrong.is_empty(),
            "{} of {count}\n{}",
            wrong.len(),
            wrong.join("\n")
        );
    }

    #[test]
    fn a_page_without_double_bytes_refuses_larger_codes() {
        for number in [1252, 1251, 65001] {
            assert_eq!(character(CodePage::new(number).unwrap(), 54_992), None);
        }
        assert_eq!(character(CodePage::new(936).unwrap(), 0xc8), None);
        assert_eq!(character(CodePage::UTF_8, 200), Some('\u{fffd}'));
        assert_eq!(code(CodePage::UTF_8, 'é'), 63);
        assert_eq!(CodePage::new(437), None);
    }
}
