use super::{Edge, Line, Unit, Width, class, fit, hard, wide};
use crate::{Justification, LayoutError, Paragraph, Squeeze, TabAlignment};
use unicode_linebreak::BreakClass;
use unicode_script::{Script, UnicodeScript};

#[derive(Clone, Copy, Debug, Default)]
pub(crate) enum EastAsian {
    #[default]
    General,
    Hans,
    Hant,
    Japanese,
    Korean,
}

impl EastAsian {
    pub fn language(tag: &str) -> Self {
        let mut pieces = tag.split('-');
        let first = pieces.next().unwrap_or_default();
        if first.eq_ignore_ascii_case("zh") {
            if pieces.any(|part| {
                ["Hant", "TW", "HK", "MO"]
                    .iter()
                    .any(|s| part.eq_ignore_ascii_case(s))
            }) {
                Self::Hant
            } else {
                Self::Hans
            }
        } else if first.eq_ignore_ascii_case("ja") {
            Self::Japanese
        } else if first.eq_ignore_ascii_case("ko") {
            Self::Korean
        } else {
            Self::General
        }
    }

    pub(super) fn hang(self, ch: char) -> bool {
        // MS-OI29500 §2.1.52 defines the terminal punctuation independently per language.
        match self {
            Self::Hans => {
                "!%),.:;>?]}¢°·ˇ’”‰′″℃∶、。〃〉》」』〕】〗〞﹚﹜﹞！＂％＇），．：；？］｝￠"
            }
            Self::Hant => "!),.:;?]}’”′、。〉》」』〕】〗〞﹚﹜﹞！），．：；？］｝",
            Self::Japanese => ",.’”、。」』】），．］｝｡､",
            Self::Korean => "!%),.:;?]}¢°’”′″℃〉》」』〕】〗！％），．：；？］｝￠",
            Self::General => "!%),.:;>?]}’”‰′″℃、。〉》」』〕】〗〞﹚﹜﹞！％），．：；？］｝｡､",
        }
        .contains(ch)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Hints {
    pub em: i64,
    pub grid: Option<i64>,
    pub kana: [i64; 2],
    pub language: EastAsian,
    pub inline: bool,
    /// Takes part in closing up pairs of marks.
    pub kerned: bool,
    /// As wide as the font is high, before any spacing.
    pub full: bool,
    /// Has given its empty half to the next mark.
    pub closed: bool,
    /// A mark with an empty half, and whether that stands before it.
    pub mark: Option<bool>,
    /// A font for East Asian text.
    pub asian: bool,
    /// The automatic gap between this letter and an East Asian one after it, if the font decides on it.
    pub after: Option<i64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Region {
    East,
    Latin,
    Number,
    Other,
}

fn region(ch: char) -> Region {
    if class(ch) == BreakClass::Numeric && !matches!(ch, '０'..='９') {
        return Region::Number;
    }
    match ch.script() {
        Script::Han | Script::Hiragana | Script::Katakana | Script::Hangul | Script::Bopomofo => {
            Region::East
        }
        Script::Latin if !matches!(ch, 'Ａ'..='Ｚ' | 'ａ'..='ｚ') => Region::Latin,
        _ => Region::Other,
    }
}

pub(super) fn east(ch: char) -> bool {
    region(ch) == Region::East
}

/// Whether a letter stands like an East Asian one in a line that Word fills. Signs such as quotation marks
/// and ellipses do in an East Asian font, however narrow it draws them.
pub(super) fn asian(ch: char, hint: Hints) -> bool {
    let sign = !ch.is_ascii() && !ch.is_whitespace() && !western(ch);
    east(ch) || wide(ch) || hint.asian && sign
}

pub(crate) fn western(ch: char) -> bool {
    matches!(region(ch), Region::Latin | Region::Number)
}

pub(super) fn gap(left: (char, Hints), right: (char, Hints), p: &Paragraph) -> i64 {
    if left.1.grid.is_some()
        || right.1.grid.is_some()
        || !(p.auto_space_latin || p.auto_space_digits)
    {
        return 0;
    }
    let (other, gap) = match (region(left.0), region(right.0)) {
        (Region::East, other) => (other, left.1.em / 4),
        (other, Region::East) => (other, left.1.after.unwrap_or(right.1.em / 4)),
        _ => return 0,
    };
    match other {
        Region::Latin if p.auto_space_latin => gap,
        Region::Number if p.auto_space_digits => gap,
        _ => 0,
    }
}

pub(super) fn shrink(
    ch: char,
    hint: Hints,
    width: Width,
    advance: i64,
    squeeze: Squeeze,
) -> [i64; 2] {
    if hint.grid.is_some() || hint.closed {
        return [0; 2];
    }
    let amount = advance / 2;
    // Word closes up the same marks here as in pairs, and takes the half after all that do not open.
    if squeeze != Squeeze::Marks && width != Width::Space {
        return match hint.mark {
            Some(true) => [amount, 0],
            Some(false) => [0, amount],
            None => hint.kana,
        };
    }
    if width == Width::Punctuation {
        if class(ch) == BreakClass::OpenPunctuation {
            return [amount, 0];
        }
        if matches!(hint.language, EastAsian::Hant) || matches!(ch, '：' | '；' | '・' | '·') {
            return [amount / 2, amount - amount / 2];
        }
        return [0, amount];
    }
    hint.kana
}

pub(crate) fn justify(
    text: &str,
    units: &[Unit],
    p: &Paragraph,
    order: &[usize],
    line: &mut Line,
) -> Result<(), LayoutError> {
    let word = p.squeeze != Squeeze::Marks;
    if word && p.justify != Justification::Distribute {
        return fit::fill(text, units, p, order, line);
    }
    if units.len() < 2 || p.justify == Justification::None || line.hanging != 0 && !word {
        return Ok(());
    }
    let at = |index: usize| &text[units[index].bytes.clone()];
    let last = units.len() - 1;
    if p.justify == Justification::Justify
        && (units[last].bytes.end == text.len()
            || !p.justify_hard_breaks && at(last).starts_with(hard))
    {
        return Ok(());
    }
    let start = (0..units.len())
        .rfind(|&i| at(i) == "\t")
        .map_or(0, |i| i + 1);
    // A measured end, center or decimal tab anchors the following field.
    if line.last_tab != TabAlignment::Start {
        return Ok(());
    }
    let ink = |i: usize| line.advances[i] > 0 && at(i) != " ";
    let Some(first) = (start..units.len()).find(|&i| ink(i)) else {
        return Ok(());
    };
    let Some(end) = (first..units.len()).rfind(|&i| ink(i)) else {
        return Ok(());
    };
    let extra = p.limit + line.hanging - line.advances[..=end].iter().sum::<i64>();
    if extra <= 0 {
        return Ok(());
    }
    let mut slots: Vec<usize> = Vec::new();
    if p.justify == Justification::Justify {
        slots.extend((first..end).filter(|&i| at(i) == " "));
    }
    if slots.is_empty() {
        for pair in order.windows(2) {
            let (left, right) = (pair[0], pair[1]);
            if !(first..=end).contains(&left)
                || !(first..=end).contains(&right)
                || line.advances[left] == 0
                || line.advances[right] == 0
            {
                continue;
            }
            let a = at(left).chars().next().ok_or(LayoutError::InvalidRange)?;
            let b = at(right).chars().next().ok_or(LayoutError::InvalidRange)?;
            let locked = |ch| {
                matches!(
                    class(ch),
                    BreakClass::WordJoiner | BreakClass::NonBreakingGlue
                )
            };
            if locked(a)
                || locked(b)
                || a == '\u{fffc}'
                    && p.inline_boxes
                        .binary_search_by_key(&units[left].bytes.start, |object| object.byte)
                        .is_ok()
            {
                continue;
            }
            if p.justify == Justification::Distribute
                || ((region(a) == Region::East || region(b) == Region::East)
                    && super::edge(at(left), a, Some(b), true, false, p) != Edge::Locked)
            {
                slots.push(left);
            }
        }
    }
    let mut remaining = slots.len() as i64;
    let mut spare = extra;
    for i in slots {
        let amount = spare / remaining;
        line.advances[i] += amount;
        spare -= amount;
        remaining -= 1;
    }
    Ok(())
}
