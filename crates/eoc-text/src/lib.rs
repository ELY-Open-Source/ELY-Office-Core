#![forbid(unsafe_code)]

mod breaks;
mod device;
mod face;
mod fonts;
mod ink;
mod itemize;
mod layout;
mod memory;
mod printer;
mod rows;
pub use device::printed_twips;
pub use printer::{PrinterFace, PrinterMetrics};
pub use rows::PixelMetrics;
pub mod search;
mod shape;
mod synthesis;

pub use breaks::{PASSED_BREAK, hard as is_hard_break};
pub use face::{Axis, AxisRange, FaceInfo, FontStyle};
pub use fonts::{
    ChartWord, DeclaredFont, Discovery, EmojiColors, FontEnvironment, FontId, FontKind, Fonts,
    OfficeApp, OfficeFonts, UnlistedFonts,
};
pub use itemize::is_leftward_letter;
pub use layout::{
    Baseline, Caps, Cluster, Feature, FontIssue, FontIssueKind, Glyph, Glyphs, InlineBox,
    Justification, LayoutError, LineBox, LineEnding, LineMetrics, Marks, Paragraph, Ruby, RubyBox,
    Shift, StyledRange, TabAlignment, TabLeader, TabStop, TextLayout, TextStyle,
};
pub use synthesis::{Ink, Synthesis, is_picture};

use std::cmp::Ordering;
use std::iter;
use unicode_segmentation::UnicodeSegmentation;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Position {
    Utf8(usize),
    Utf16(usize),
    Grapheme(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Boundary {
    pub utf8: usize,
    pub utf16: usize,
    pub grapheme: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Movement {
    Previous,
    Next,
    PreviousWord,
    NextWord,
    Start,
    End,
}

const START: Boundary = Boundary {
    utf8: 0,
    utf16: 0,
    grapheme: 0,
};

pub fn boundaries(text: &str) -> impl Iterator<Item = Boundary> {
    let mut point = START;
    iter::once(START).chain(text.grapheme_indices(true).map(move |(byte, cluster)| {
        point.utf8 = byte + cluster.len();
        point.utf16 += cluster.encode_utf16().count();
        point.grapheme += 1;
        point
    }))
}

fn locate(
    points: &mut impl Iterator<Item = Boundary>,
    at: Position,
    mut before: impl FnMut(Boundary),
) -> Option<Boundary> {
    for point in points {
        let order = match at {
            Position::Utf8(i) => point.utf8.cmp(&i),
            Position::Utf16(i) => point.utf16.cmp(&i),
            Position::Grapheme(i) => point.grapheme.cmp(&i),
        };
        match order {
            Ordering::Less => before(point),
            Ordering::Equal => return Some(point),
            Ordering::Greater => return None,
        }
    }
    None
}

pub fn boundary(text: &str, at: Position) -> Option<Boundary> {
    locate(&mut boundaries(text), at, |_| {})
}

pub fn snap(text: &str, byte: usize, forward: bool) -> Option<Boundary> {
    if byte > text.len() {
        return None;
    }
    let mut previous = START;
    for point in boundaries(text) {
        if point.utf8 == byte {
            return Some(point);
        }
        if point.utf8 > byte {
            return Some(if forward { point } else { previous });
        }
        previous = point;
    }
    None
}

fn word_starts(text: &str) -> impl FnMut(&Boundary) -> bool {
    let mut words = text.unicode_word_indices().peekable();
    move |point| {
        while let Some((byte, _)) = words.next_if(|&(byte, _)| byte <= point.utf8) {
            if byte == point.utf8 {
                return true;
            }
        }
        false
    }
}

/// Word movements visit word starts in logical order, falling back to the text edges.
pub fn navigate(text: &str, at: Position, movement: Movement) -> Option<Boundary> {
    let mut points = boundaries(text);
    let mut is_word_start = word_starts(text);
    let mut previous = START;
    let current = locate(&mut points, at, |point| {
        if movement == Movement::Previous
            || (movement == Movement::PreviousWord && is_word_start(&point))
        {
            previous = point;
        }
    })?;
    Some(match movement {
        Movement::Previous | Movement::PreviousWord => previous,
        Movement::Next => points.next().unwrap_or(current),
        Movement::NextWord => points
            .find(|point| point.utf8 == text.len() || is_word_start(point))
            .unwrap_or(current),
        Movement::Start => START,
        Movement::End => points.last().unwrap_or(current),
    })
}
