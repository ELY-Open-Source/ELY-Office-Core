use std::ops::Range;

use unicode_script::{Script, UnicodeScript};
use unicode_segmentation::UnicodeSegmentation;

use super::SpellingError;

pub(super) fn apostrophe(c: char) -> bool {
    matches!(c, '\'' | '\u{2019}' | '\u{02bc}' | '\u{ff07}')
}

pub(super) fn hyphen(c: char) -> bool {
    matches!(c, '-' | '\u{2010}' | '\u{2011}')
}

fn latin(c: char) -> bool {
    c.script() == Script::Latin && c.is_alphabetic()
}

// Keep only internal connectors. Quotation marks and soft punctuation stay outside the range.
pub(super) fn ranges(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut start = None;
    let mut end = 0;
    let mut identifier = false;
    text.grapheme_indices(true)
        .chain(std::iter::once((text.len(), "\0")))
        .filter_map(move |(at, cluster)| {
            let c = cluster.chars().next()?;
            let letter = latin(c);
            if letter || c.is_numeric() || c == '_' {
                start.get_or_insert(at);
                end = at + cluster.len();
                identifier |= !letter;
                return None;
            }
            if start.is_some()
                && end == at
                && !identifier
                && cluster.len() == c.len_utf8()
                && (apostrophe(c) || hyphen(c) || c == '\u{ad}')
                && text[at + cluster.len()..].starts_with(latin)
            {
                return None;
            }
            let first = start.take()?;
            (!std::mem::take(&mut identifier)).then_some(first..end)
        })
}

pub(super) fn parts(word: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut start = 0;
    word.char_indices()
        .filter(|(_, c)| hyphen(*c))
        .map(|(at, c)| (at, c.len_utf8()))
        .chain(std::iter::once((word.len(), 0)))
        .map(move |(end, width)| {
            let bytes = start..end;
            start = end + width;
            bytes
        })
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Word {
    pub(super) folded: String,
    pub(super) spelling: String,
}

impl Word {
    pub(super) fn new(word: &str) -> Self {
        let spelling: String = word
            .chars()
            .filter(|&c| c != '\u{ad}')
            .map(|c| {
                if apostrophe(c) {
                    '\''
                } else if hyphen(c) {
                    '-'
                } else {
                    c
                }
            })
            .collect();
        Self {
            folded: spelling.to_lowercase(),
            spelling,
        }
    }

    pub(super) fn entry(word: &str, line: usize) -> Result<Self, SpellingError> {
        if ranges(word).next() != Some(0..word.len()) {
            return Err(SpellingError::InvalidEntry { line });
        }
        Ok(Self::new(word))
    }

    pub(super) fn capitals(&self) -> bool {
        !self.spelling.chars().any(char::is_lowercase)
    }

    fn accepts(&self, other: &Self) -> bool {
        if self.spelling == other.spelling || other.capitals() {
            return true;
        }
        let mut letters = other.spelling.chars();
        self.spelling == self.folded
            && letters.next().is_some_and(char::is_uppercase)
            && !letters.any(char::is_uppercase)
    }
}

#[derive(Default)]
pub(super) struct Words(Vec<Word>);

impl Words {
    pub(super) fn parse(input: &str) -> Result<Self, SpellingError> {
        let mut words = Vec::new();
        let input = input.strip_prefix('\u{feff}').unwrap_or(input);
        for (index, line) in input.lines().enumerate() {
            if !line.is_empty() {
                words.push(Word::entry(line, index + 1)?);
            }
        }
        if words.is_empty() {
            return Err(SpellingError::EmptyDictionary);
        }
        words.sort_unstable();
        words.dedup();
        Ok(Self(words))
    }

    pub(super) fn entries(&self) -> std::slice::Iter<'_, Word> {
        self.0.iter()
    }

    pub(super) fn contains(&self, word: &Word) -> bool {
        let index = self
            .0
            .partition_point(|candidate| candidate.folded < word.folded);
        self.0[index..]
            .iter()
            .take_while(|item| item.folded == word.folded)
            .any(|item| item.accepts(word))
    }

    pub(super) fn insert(&mut self, word: Word) -> bool {
        let Err(index) = self.0.binary_search(&word) else {
            return false;
        };
        self.0.insert(index, word);
        true
    }

    pub(super) fn remove(&mut self, word: &str) -> bool {
        let Ok(word) = Word::entry(word, 1) else {
            return false;
        };
        let Ok(index) = self.0.binary_search(&word) else {
            return false;
        };
        self.0.remove(index);
        true
    }
}
