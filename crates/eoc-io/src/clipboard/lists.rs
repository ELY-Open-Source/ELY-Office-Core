//! Lists of a fragment. Every paragraph of a list gets the same definition, so all levels are collected first.

use std::collections::HashMap;
use std::sync::Arc;

use eoc_model::{ListLevel, ListSuffix, Marker, Model, NumberFormat, Numbering, ObjectId};

use crate::Result;

const LEVELS: usize = 9;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Level {
    pub marker: Marker,
    pub pattern: String,
    pub start: u32,
}

#[derive(Default)]
struct List {
    levels: [Option<Level>; LEVELS],
}

struct Item {
    paragraph: ObjectId,
    list: usize,
    level: u8,
    restart: Option<u32>,
}

#[derive(Default)]
pub(super) struct Lists {
    lists: Vec<List>,
    items: Vec<Item>,
    /// Lists of Word by the name of their definition.
    named: HashMap<String, usize>,
}

/// The nearest counter style of CSS, and whether it counts as Word does.
pub(super) fn counter_style(format: NumberFormat) -> (&'static str, bool) {
    use NumberFormat::*;
    match format {
        Decimal | HalfWidth => ("decimal", true),
        UpperRoman => ("upper-roman", true),
        LowerRoman => ("lower-roman", true),
        UpperLetter => ("upper-alpha", true),
        LowerLetter => ("lower-alpha", true),
        Ordinal | CardinalText | OrdinalText | Hex | NumberInDash | FullWidth | FullWidthOther
        | Circled | CircledChinese | FullStop | Parenthesis => ("decimal", false),
        DecimalZero => ("decimal-leading-zero", true),
        IdeographParenthesis | ChineseCounting => ("simp-chinese-informal", false),
        ChineseCountingThousand => ("simp-chinese-informal", true),
        ChineseLegal => ("simp-chinese-formal", true),
        TaiwaneseCounting => ("trad-chinese-informal", false),
        TaiwaneseCountingThousand => ("trad-chinese-informal", true),
        TaiwaneseDigital | KoreanDigitalHanja => ("cjk-decimal", false),
        TraditionalLegal => ("trad-chinese-formal", true),
        IdeographDigital => ("cjk-decimal", true),
        HeavenlyStem | StemBranch => ("cjk-heavenly-stem", false),
        EarthlyBranch => ("cjk-earthly-branch", false),
        JapaneseCounting => ("japanese-informal", true),
        JapaneseLegal => ("japanese-formal", true),
        Aiueo => ("katakana", false),
        AiueoFullWidth => ("katakana", true),
        Iroha => ("katakana-iroha", false),
        IrohaFullWidth => ("katakana-iroha", true),
        KoreanDigital | KoreanCounting | KoreanLegal => ("korean-hangul-formal", false),
        Ganada => ("hangul", false),
        Chosung => ("hangul-consonant", false),
        ThaiNumbers => ("thai", true),
        HindiNumbers => ("devanagari", true),
    }
}

/// What a list mark looks like, from `type` or `list-style-type`. `None` shows no mark at all.
pub(super) fn kind(name: &str, ordered: bool) -> Option<std::result::Result<Marker, Marker>> {
    use NumberFormat::{Decimal, LowerLetter, LowerRoman, UpperLetter, UpperRoman};
    Some(Ok(match name {
        "none" => return None,
        "a" | "lower-alpha" | "lower-latin" => Marker::Number(LowerLetter),
        "A" | "upper-alpha" | "upper-latin" => Marker::Number(UpperLetter),
        "i" | "lower-roman" => Marker::Number(LowerRoman),
        "I" | "upper-roman" => Marker::Number(UpperRoman),
        "1" | "decimal" => Marker::Number(Decimal),
        "disc" | "circle" | "square" => Marker::Bullet,
        "" if ordered => Marker::Number(Decimal),
        "" => Marker::Bullet,
        _ if let Some(&format) = counted(name) => Marker::Number(format),
        _ if ordered => return Some(Err(Marker::Number(Decimal))),
        _ => return Some(Err(Marker::Bullet)),
    }))
}

fn counted(name: &str) -> Option<&'static NumberFormat> {
    NumberFormat::ALL
        .iter()
        .find(|&&format| counter_style(format) == (name, true))
}

pub(super) fn level(marker: Marker, name: &str, depth: usize, start: u32) -> Level {
    let pattern = match (marker, name) {
        (Marker::Number(_), _) => format!("%{}.", depth + 1),
        (Marker::Bullet, "circle") => "\u{25e6}".into(),
        (Marker::Bullet, "square") => "\u{25aa}".into(),
        (Marker::Bullet, "disc") => "\u{2022}".into(),
        (Marker::Bullet, _) => ["\u{2022}", "\u{25e6}", "\u{25aa}"][depth % 3].into(),
    };
    Level {
        marker,
        pattern,
        start,
    }
}

/// The definition behind the mark that Word wrote into the text, such as `1.1.`, `(a)` or a bullet.
pub(super) fn from_text(mark: &str, depth: usize) -> Level {
    let mark: String = mark
        .trim_matches(|c: char| c.is_whitespace() || c == '\u{a0}')
        .chars()
        .take(64)
        .filter(|c| !c.is_control())
        .collect();
    let bullet = |pattern: &str| Level {
        marker: Marker::Bullet,
        pattern: pattern.to_owned(),
        start: 1,
    };
    match mark.as_str() {
        // The letters of Symbol, Courier New and Wingdings that Word uses as bullets.
        "" | "\u{b7}" | "\u{f0b7}" => return bullet("\u{2022}"),
        "o" => return bullet("\u{25e6}"),
        "\u{a7}" | "\u{f0a7}" => return bullet("\u{25aa}"),
        _ => {}
    }
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for (at, c) in mark
        .char_indices()
        .filter(|(_, c)| c.is_ascii_alphanumeric())
    {
        match runs.last_mut() {
            Some((_, end)) if *end == at => *end += c.len_utf8(),
            _ => runs.push((at, at + 1)),
        }
    }
    let Some((format, start)) = runs.last().and_then(|&(from, to)| number(&mark[from..to])) else {
        return bullet(&mark);
    };
    // The last numbers of the mark belong to the last levels up to this one.
    let used = runs.len().min(depth + 1);
    let mut pattern = String::new();
    let mut end = 0;
    for (index, &(from, to)) in runs[runs.len() - used..].iter().enumerate() {
        pattern.push_str(&mark[end..from]);
        pattern.push_str(&format!("%{}", depth + 2 - used + index));
        end = to;
    }
    pattern.push_str(&mark[end..]);
    Level {
        marker: Marker::Number(format),
        pattern,
        start,
    }
}

fn number(text: &str) -> Option<(NumberFormat, u32)> {
    if text.bytes().all(|b| b.is_ascii_digit()) {
        return Some((NumberFormat::Decimal, text.parse().ok()?));
    }
    let lower = text.to_ascii_lowercase();
    let upper = match text {
        _ if text == lower => false,
        _ if text == text.to_ascii_uppercase() => true,
        _ => return None,
    };
    // A single letter is a letter, except the one that starts Roman numbers.
    if (lower.len() > 1 || lower == "i")
        && let Some(value) = roman(&lower)
    {
        let format = [NumberFormat::LowerRoman, NumberFormat::UpperRoman][usize::from(upper)];
        return Some((format, value));
    }
    let first = lower.bytes().next()?;
    // After z, Word repeats the letter.
    let repeated = first.is_ascii_lowercase() && lower.bytes().all(|b| b == first);
    let value = u32::from(first.wrapping_sub(b'a')) + 1 + 26 * (lower.len() as u32 - 1);
    let format = [NumberFormat::LowerLetter, NumberFormat::UpperLetter][usize::from(upper)];
    repeated.then_some((format, value))
}

fn roman(text: &str) -> Option<u32> {
    let mut rest = text;
    let mut value = 0;
    for (digits, worth) in [
        ("m", 1000),
        ("cm", 900),
        ("d", 500),
        ("cd", 400),
        ("c", 100),
        ("xc", 90),
        ("l", 50),
        ("xl", 40),
        ("x", 10),
        ("ix", 9),
        ("v", 5),
        ("iv", 4),
        ("i", 1),
    ] {
        let mut count = 0;
        while let Some(next) = rest.strip_prefix(digits) {
            count += 1;
            if count
                > if digits.len() == 1 && !matches!(worth, 5 | 50 | 500) {
                    3
                } else {
                    1
                }
            {
                return None;
            }
            value += worth;
            rest = next;
        }
    }
    rest.is_empty().then_some(value)
}

impl Lists {
    /// A level of a list. A list that already uses this level differently is left, and a new one starts.
    pub(super) fn define(&mut self, list: Option<usize>, depth: usize, level: Level) -> usize {
        let depth = depth.min(LEVELS - 1);
        if let Some(index) = list {
            let known = &mut self.lists[index].levels[depth];
            match known {
                None => {
                    *known = Some(level);
                    return index;
                }
                Some(known) if known.marker == level.marker && known.pattern == level.pattern => {
                    return index;
                }
                Some(_) => {}
            }
        }
        let mut list = List::default();
        list.levels[depth] = Some(level);
        self.lists.push(list);
        self.lists.len() - 1
    }

    /// A list with all levels known, from the outermost.
    pub(super) fn add(&mut self, levels: impl Iterator<Item = Level>) -> usize {
        let mut list = List::default();
        for (known, level) in list.levels.iter_mut().zip(levels) {
            *known = Some(level);
        }
        self.lists.push(list);
        self.lists.len() - 1
    }

    /// The list of a Word paragraph. Its first mark at each level defines that level.
    pub(super) fn word(&mut self, name: &str, depth: usize, level: Level) -> usize {
        let known = self.named.get(name).copied();
        if let Some(index) = known
            && self.lists[index].levels[depth.min(LEVELS - 1)].is_some()
        {
            return index;
        }
        let index = self.define(known, depth, level);
        self.named.insert(name.to_owned(), index);
        index
    }

    pub(super) fn item(
        &mut self,
        paragraph: ObjectId,
        list: usize,
        depth: usize,
        restart: Option<u32>,
    ) {
        self.items.push(Item {
            paragraph,
            list,
            level: depth.min(LEVELS - 1) as u8,
            restart,
        });
    }

    /// Number the paragraphs, now that every level of every list is known.
    pub(super) fn apply(self, model: &mut Model) -> Result<()> {
        let definitions: Vec<Arc<[ListLevel]>> = self
            .lists
            .into_iter()
            .map(|list| {
                list.levels
                    .into_iter()
                    .enumerate()
                    .map(|(depth, known)| {
                        let known = known.unwrap_or_else(|| level(Marker::Bullet, "", depth, 1));
                        ListLevel {
                            marker: known.marker,
                            pattern: known.pattern,
                            start: known.start,
                            restart_after: None,
                            suffix: ListSuffix::Tab,
                            alignment: None,
                            tab: None,
                            format: eoc_model::Format::default(),
                            indent: 720 * (depth as i32 + 1),
                            first_line: -360,
                        }
                    })
                    .collect()
            })
            .collect();
        for item in self.items {
            let mut properties = model.paragraph_properties(item.paragraph)?.clone();
            properties.flow.numbering = Some(Numbering {
                instance: format!("clipboard-{}", item.list + 1),
                levels: Arc::clone(&definitions[item.list]),
                level: item.level,
                restart: item.restart,
            });
            model.set_paragraph_properties(item.paragraph, properties)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_written_by_word_become_patterns() {
        use NumberFormat::{Decimal, LowerLetter, LowerRoman, UpperLetter, UpperRoman};
        for (mark, depth, marker, pattern, start) in [
            ("1.\u{a0}\u{a0}", 0, Marker::Number(Decimal), "%1.", 1),
            ("2.13.", 1, Marker::Number(Decimal), "%1.%2.", 13),
            ("(c)", 1, Marker::Number(LowerLetter), "(%2)", 3),
            ("BB)", 0, Marker::Number(UpperLetter), "%1)", 28),
            ("i.", 2, Marker::Number(LowerRoman), "%3.", 1),
            ("XIV", 0, Marker::Number(UpperRoman), "%1", 14),
            ("v.", 0, Marker::Number(LowerLetter), "%1.", 22),
            ("\u{b7}", 0, Marker::Bullet, "\u{2022}", 1),
            ("o", 1, Marker::Bullet, "\u{25e6}", 1),
            ("\u{2013}", 0, Marker::Bullet, "\u{2013}", 1),
            ("99999999999.", 0, Marker::Bullet, "99999999999.", 1),
            ("1.2.3.", 0, Marker::Number(Decimal), "1.2.%1.", 3),
        ] {
            let expected = Level {
                marker,
                pattern: pattern.into(),
                start,
            };
            assert_eq!(from_text(mark, depth), expected, "{mark}");
        }
        for (text, value) in [
            ("mcmxciv", Some(1994)),
            ("iiii", None),
            ("vv", None),
            ("ic", None),
        ] {
            assert_eq!(roman(text), value, "{text}");
        }
    }
}
