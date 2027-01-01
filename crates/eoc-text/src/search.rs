use std::borrow::Cow;
use std::iter::{Peekable, once};
use std::ops::Range;

use regex::{Regex, RegexBuilder};
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

use super::{Boundary, Position, boundaries, locate};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Direction {
    #[default]
    Forward,
    Backward,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchOptions {
    pub regex: bool,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub direction: Direction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchError {
    InvalidPattern,
    InvalidRange,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHit {
    pub start: Boundary,
    pub end: Boundary,
    pub replacement: Option<String>,
}

pub struct Search {
    expression: Regex,
    options: SearchOptions,
}

impl Search {
    pub fn new(pattern: &str, options: SearchOptions) -> Result<Self, SearchError> {
        let source = if options.regex {
            Cow::Borrowed(pattern)
        } else if pattern.is_empty() {
            return Err(SearchError::InvalidPattern);
        } else {
            Cow::Owned(regex::escape(pattern))
        };
        let expression = RegexBuilder::new(&source)
            .case_insensitive(!options.case_sensitive)
            // The default of 250 can exhaust a 2 MiB stack while the pattern is translated.
            .nest_limit(64)
            .build()
            .map_err(|_| SearchError::InvalidPattern)?;
        Ok(Self {
            expression,
            options,
        })
    }

    pub fn direction(&self) -> Direction {
        self.options.direction
    }

    /// Anchors use the selected slice. Word boundaries and returned positions use the full text.
    pub fn scan(
        &self,
        text: &str,
        range: Option<Range<Position>>,
        replacement: Option<&str>,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Vec<SearchHit>, SearchError> {
        check(&mut cancelled)?;
        let scope = scope(text, range, &mut cancelled)?;
        let selected = &text[scope.clone()];
        let words = self
            .options
            .whole_word
            .then(|| word_edges(text, &scope, &mut cancelled))
            .transpose()?;
        let mut points = boundaries(text).peekable();
        let mut hits = Vec::new();
        let mut offset = 0;
        let mut previous_end = None;
        loop {
            check(&mut cancelled)?;
            let next = if self.options.regex && replacement.is_some() {
                self.expression
                    .captures_at(selected, offset)
                    .and_then(|groups| Some((groups.get(0)?, Some(groups))))
            } else {
                self.expression
                    .find_at(selected, offset)
                    .map(|found| (found, None))
            };
            let Some((found, groups)) = next else {
                break;
            };
            let from = scope.start + found.start();
            let to = scope.start + found.end();
            let start = advance(&mut points, from, &mut cancelled)?;
            let whole = words.as_ref().is_none_or(|edges| {
                !found.is_empty()
                    && edges[found.start()] & WORD_START != 0
                    && edges[found.end()] & WORD_END != 0
            });
            if start.utf8 == from
                && whole
                && !(found.is_empty() && previous_end == Some(to))
                && GraphemeCursor::new(to, text.len(), true).is_boundary(text, 0) == Ok(true)
            {
                let end = advance(&mut points, to, &mut cancelled)?;
                let replacement = replacement.map(|template| {
                    if let Some(groups) = groups {
                        let mut value = String::new();
                        groups.expand(template, &mut value);
                        value
                    } else {
                        template.to_owned()
                    }
                });
                hits.push(SearchHit {
                    start,
                    end,
                    replacement,
                });
                previous_end = Some(to);
                if !found.is_empty() {
                    offset = found.end();
                    continue;
                }
            }
            if from == scope.end {
                break;
            }
            // A rejected match may cover the start of a later valid one.
            offset = advance(&mut points, from + 1, &mut cancelled)?.utf8 - scope.start;
        }
        if self.options.direction == Direction::Backward {
            hits.reverse();
        }
        check(&mut cancelled)?;
        Ok(hits)
    }
}

fn check(cancelled: &mut impl FnMut() -> bool) -> Result<(), SearchError> {
    if cancelled() {
        Err(SearchError::Cancelled)
    } else {
        Ok(())
    }
}

fn scope(
    text: &str,
    range: Option<Range<Position>>,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<Range<usize>, SearchError> {
    let Some(range) = range else {
        return Ok(0..text.len());
    };
    let mut interrupted = false;
    let mut points = boundaries(text).take_while(|point| {
        interrupted = point.grapheme.is_multiple_of(1024) && cancelled();
        !interrupted
    });
    let bytes = locate(&mut points, range.start, |_| {}).and_then(|start| {
        locate(&mut once(start).chain(points), range.end, |_| {}).map(|end| start.utf8..end.utf8)
    });
    if interrupted {
        Err(SearchError::Cancelled)
    } else {
        bytes.ok_or(SearchError::InvalidRange)
    }
}

fn advance(
    points: &mut Peekable<impl Iterator<Item = Boundary>>,
    byte: usize,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<Boundary, SearchError> {
    while let Some(point) = points.next_if(|point| point.utf8 < byte) {
        if point.grapheme.is_multiple_of(1024) {
            check(cancelled)?;
        }
    }
    points.peek().copied().ok_or(SearchError::InvalidRange)
}

const WORD_START: u8 = 1;
const WORD_END: u8 = 2;

fn word_edges(
    text: &str,
    scope: &Range<usize>,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<Vec<u8>, SearchError> {
    let mut edges = vec![0; scope.len() + 1];
    for (index, (byte, word)) in text.unicode_word_indices().enumerate() {
        if byte >= scope.end {
            break;
        }
        if index.is_multiple_of(1024) {
            check(cancelled)?;
        }
        let end = byte + word.len();
        if byte >= scope.start {
            edges[byte - scope.start] |= WORD_START;
        }
        if (scope.start..=scope.end).contains(&end) {
            edges[end - scope.start] |= WORD_END;
        }
    }
    Ok(edges)
}
