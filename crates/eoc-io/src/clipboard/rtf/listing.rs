//! The list table, its overrides, and the marks that older programs write instead of both.

use std::collections::{HashMap, HashSet};

use eoc_model::{Marker, NumberFormat};

use super::super::lists::{Level, Lists, from_text};

/// The code of a number format, MSONFC in MS-OSHARED 2.2.1.3.
pub(super) fn code(format: NumberFormat) -> i32 {
    use NumberFormat::*;
    match format {
        Decimal => 0,
        UpperRoman => 1,
        LowerRoman => 2,
        UpperLetter => 3,
        LowerLetter => 4,
        Ordinal => 5,
        CardinalText => 6,
        OrdinalText => 7,
        Hex => 8,
        IdeographDigital => 10,
        JapaneseCounting => 11,
        Aiueo => 12,
        Iroha => 13,
        FullWidth => 14,
        HalfWidth => 15,
        JapaneseLegal => 16,
        Circled => 18,
        FullWidthOther => 19,
        AiueoFullWidth => 20,
        IrohaFullWidth => 21,
        DecimalZero => 22,
        Ganada => 24,
        Chosung => 25,
        FullStop => 26,
        Parenthesis => 27,
        CircledChinese => 28,
        IdeographParenthesis => 29,
        HeavenlyStem => 30,
        EarthlyBranch => 31,
        StemBranch => 32,
        TaiwaneseCounting => 33,
        TraditionalLegal => 34,
        TaiwaneseCountingThousand => 35,
        TaiwaneseDigital => 36,
        ChineseCounting => 37,
        ChineseLegal => 38,
        ChineseCountingThousand => 39,
        KoreanDigital => 41,
        KoreanCounting => 42,
        KoreanLegal => 43,
        KoreanDigitalHanja => 44,
        HindiNumbers => 51,
        ThaiNumbers => 54,
        NumberInDash => 57,
    }
}

const LEVELS: usize = 9;
const MAX_TEXT: usize = 256;

#[derive(Clone, Debug)]
struct Rule {
    format: i32,
    start: u32,
    /// The length of the mark, then its text with a control character for every number.
    text: String,
}

#[derive(Debug, Default)]
pub(super) struct Definition {
    id: i32,
    levels: Vec<Rule>,
}

#[derive(Debug, Default)]
struct Override {
    number: i32,
    list: i32,
    levels: usize,
    starts: [Option<u32>; LEVELS],
}

#[derive(Default)]
pub(super) struct Definitions {
    lists: Vec<Definition>,
    overrides: Vec<Override>,
    /// The words belong to an override, or else to a list.
    overriding: bool,
    /// The list of the builder for a definition, or for an override that starts anew.
    made: HashMap<(bool, i32), usize>,
    /// Levels whose number format was reported as unknown.
    reported: HashSet<(i32, usize)>,
}

/// The list of paragraphs that have only a mark, whose levels show in their indents.
#[derive(Default)]
pub(super) struct Plain {
    list: Option<usize>,
    indents: Vec<i32>,
}

impl Plain {
    /// The list and the level of the next paragraph.
    pub(super) fn item(&mut self, mark: &str, indent: i32, lists: &mut Lists) -> (usize, usize) {
        while self.indents.last().is_some_and(|last| *last > indent) {
            self.indents.pop();
        }
        if self.indents.last() != Some(&indent) && self.indents.len() < LEVELS {
            self.indents.push(indent);
        }
        let level = self.indents.len() - 1;
        let list = lists.define(self.list, level, from_text(mark, level));
        self.list = Some(list);
        (list, level)
    }
}

impl Definitions {
    pub(super) fn open(&mut self, word: &str) {
        match word {
            "list" => {
                self.overriding = false;
                self.lists.push(Definition::default());
            }
            "listoverride" => {
                self.overriding = true;
                self.overrides.push(Override::default());
            }
            "lfolevel" => {
                if let Some(last) = self.overrides.last_mut() {
                    last.levels += 1;
                }
            }
            _ => {
                if !self.overriding
                    && let Some(list) = self.lists.last_mut()
                    && list.levels.len() < LEVELS
                {
                    list.levels.push(Rule {
                        format: 0,
                        start: 1,
                        text: String::new(),
                    });
                }
            }
        }
    }

    pub(super) fn word(&mut self, word: &str, value: Option<i32>) {
        let value = value.unwrap_or(0);
        if self.overriding {
            let Some(last) = self.overrides.last_mut() else {
                return;
            };
            match word {
                "listid" => last.list = value,
                "ls" => last.number = value,
                "levelstartat" => {
                    let level = last.levels.wrapping_sub(1);
                    if let Some(start) = last.starts.get_mut(level) {
                        *start = u32::try_from(value).ok();
                    }
                }
                _ => {}
            }
            return;
        }
        let Some(list) = self.lists.last_mut() else {
            return;
        };
        if word == "listid" {
            list.id = value;
        } else if let Some(level) = list.levels.last_mut() {
            match word {
                "levelnfc" | "levelnfcn" => level.format = value,
                "levelstartat" => level.start = u32::try_from(value).unwrap_or(1),
                _ => {}
            }
        }
    }

    pub(super) fn text(&mut self, text: &str) {
        if !self.overriding
            && let Some(level) = self
                .lists
                .last_mut()
                .and_then(|list| list.levels.last_mut())
            && level.text.len() + text.len() <= MAX_TEXT
        {
            level.text.push_str(text);
        }
    }

    /// True once for a level whose number format has no rule here, and which counts with plain numbers instead.
    pub(super) fn without_rule(&mut self, number: i32, level: usize) -> bool {
        let over = self.overrides.iter().find(|over| over.number == number);
        let list = over.and_then(|over| self.lists.iter().find(|list| list.id == over.list));
        let rule = list.and_then(|list| Some((list.id, list.levels.get(level)?.format)));
        rule.is_some_and(|(id, format)| {
            !matches!(format, 23 | 255)
                && NumberFormat::ALL.iter().all(|&known| code(known) != format)
                && self.reported.insert((id, level))
        })
    }

    /// The list behind `\ls`. Nothing when it is not defined or shows no mark at this level.
    pub(super) fn list(&mut self, number: i32, level: usize, lists: &mut Lists) -> Option<usize> {
        let over = self.overrides.iter().find(|over| over.number == number)?;
        let list = self.lists.iter().find(|list| list.id == over.list)?;
        if list.levels.get(level).is_none_or(|rule| rule.format == 255) {
            return None;
        }
        // Overrides of one list count together unless one of them starts again.
        let anew = over.starts.iter().any(Option::is_some);
        let key = (anew, if anew { number } else { list.id });
        if let Some(&known) = self.made.get(&key) {
            return Some(known);
        }
        let levels = list.levels.iter().enumerate().map(|(depth, rule)| {
            let mut level = rule.level(depth);
            if let Some(start) = over.starts[depth] {
                level.start = start;
            }
            level
        });
        let made = lists.add(levels);
        self.made.insert(key, made);
        Some(made)
    }
}

impl Rule {
    fn level(&self, depth: usize) -> Level {
        let mut chars = self.text.chars();
        // The length counts UTF-16 units, and the text ends with a semicolon that is not a part of it.
        let mut left = chars.next().map_or(0, |c| c as usize);
        let mut pattern = String::new();
        for c in chars {
            let Some(rest) = left.checked_sub(c.len_utf16()) else {
                break;
            };
            left = rest;
            match u32::from(c) {
                number @ 0..=8 => pattern.push_str(&format!("%{}", number + 1)),
                _ if c.is_control() => {}
                _ => pattern.push(c),
            }
        }
        let format = match self.format {
            23 => {
                let bullet = from_text(&pattern, depth);
                return match bullet.marker {
                    Marker::Bullet => bullet,
                    Marker::Number(_) => Level {
                        marker: Marker::Bullet,
                        pattern,
                        start: 1,
                    },
                };
            }
            number => {
                let known = NumberFormat::ALL.iter().find(|&&f| code(f) == number);
                known.copied().unwrap_or_default()
            }
        };
        Level {
            marker: Marker::Number(format),
            pattern,
            start: self.start,
        }
    }
}
