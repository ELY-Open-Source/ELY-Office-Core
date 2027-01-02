//! What the characters of an equation are, how they look and how far apart they stand, as in Word 16.
use eoc_model::{Equation, MathStyle};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Class {
    /// Nothing stands before.
    Start,
    Other,
    Open,
    Binary,
    Relation,
    Punctuation,
    /// A fraction, or brackets that grew with their content.
    Inner,
}

pub(super) struct Token {
    pub class: Class,
    pub letters: bool,
    pub bytes: Range<usize>,
}

fn class(c: char, before: Class) -> Class {
    match c {
        '+' | '-' | '\u{2212}' | '\u{d7}' | '\u{f7}' | '\u{b1}' | '\u{2213}' | '\u{22c5}' | '*'
        | '\u{2217}' | '\u{2218}' | '\u{2229}' | '\u{222a}' | '\u{2227}' | '\u{2228}'
        | '\u{2295}' | '\u{2297}' => match before {
            // Without something to its left it is a sign.
            Class::Other | Class::Inner => Class::Binary,
            _ => Class::Other,
        },
        '='
        | '<'
        | '>'
        | '\u{2264}'
        | '\u{2265}'
        | '\u{2260}'
        | '\u{2248}'
        | '\u{2208}'
        | '\u{2209}'
        | '\u{2261}'
        | '\u{223c}'
        | '\u{2245}'
        | '\u{221d}'
        | '\u{2282}'
        | '\u{2283}'
        | '\u{2286}'
        | '\u{2287}'
        | '\u{2190}'..='\u{2194}'
        | '\u{21d0}'..='\u{21d4}' => Class::Relation,
        ',' | ';' | ':' => Class::Punctuation,
        '(' | '[' | '{' => Class::Open,
        _ => Class::Other,
    }
}

/// Runs of letters, runs of other characters, and every operator on its own.
pub(super) fn tokens(value: &str, before: Class) -> Vec<Token> {
    let mut found: Vec<Token> = Vec::new();
    let mut last = before;
    for (at, c) in value.char_indices() {
        last = class(c, last);
        let letters = c.is_alphabetic();
        let bytes = at..at + c.len_utf8();
        match found.last_mut() {
            Some(token)
                if last == Class::Other && token.class == last && token.letters == letters =>
            {
                token.bytes.end = bytes.end;
            }
            _ => found.push(Token {
                class: last,
                letters,
                bytes,
            }),
        }
    }
    found
}

/// The class of the first and the last character.
pub(super) fn ends(eq: &Equation, before: Class) -> (Class, Class) {
    match eq {
        Equation::Atom(text) | Equation::Styled { text, .. } => {
            let mut all = text.chars().scan(before, |last, c| {
                *last = class(c, *last);
                Some(*last)
            });
            let first = all.next().unwrap_or(Class::Other);
            (first, all.last().unwrap_or(first))
        }
        Equation::Row(items) => {
            let mut last = before;
            let mut first = None;
            for item in items {
                let (start, end) = ends(item, last);
                first = first.or(Some(start));
                last = end;
            }
            (first.unwrap_or(Class::Other), last)
        }
        Equation::Fraction { .. } => (Class::Inner, Class::Inner),
        Equation::Delimiter { body, .. } if tall(body) => (Class::Inner, Class::Inner),
        _ => (Class::Other, Class::Other),
    }
}

fn tall(eq: &Equation) -> bool {
    matches!(
        eq,
        Equation::Fraction { .. } | Equation::Nary { .. } | Equation::Matrix(_)
    ) || matches!(eq, Equation::Row(items) if items.iter().any(tall))
}

/// Scripts have no room around their operators.
pub(super) fn space(left: Class, right: Class, em: i64, level: usize) -> i64 {
    let parts = match (left, right) {
        _ if level > 0 => 0,
        (Class::Relation, Class::Relation) => 0,
        (Class::Relation, _) | (_, Class::Relation) => 5,
        (Class::Binary, _) | (_, Class::Binary) => 4,
        (Class::Punctuation, _)
        | (Class::Inner, Class::Other | Class::Open | Class::Inner)
        | (Class::Other, Class::Inner) => 3,
        _ => 0,
    };
    em * parts / 18
}

fn letter(c: char, style: Option<MathStyle>) -> Option<char> {
    // The first capital, small, capital Greek and small Greek letter and the sign of a partial derivative.
    let [capital, small, greek, small_greek, partial] = match style {
        None => [0x1d434, 0x1d44e, 0x1d6e2, 0x1d6fc, 0x1d715],
        Some(MathStyle::Bold) => [0x1d400, 0x1d41a, 0x1d6a8, 0x1d6c2, 0x1d6db],
        Some(MathStyle::BoldItalic) => [0x1d468, 0x1d482, 0x1d71c, 0x1d736, 0x1d74f],
        Some(MathStyle::Upright) => return None,
    };
    let from = |first: u32, base: char| first + (c as u32 - base as u32);
    let value = match c {
        // Unicode has this one among the letter-like symbols.
        'h' if style.is_none() => 0x210e,
        'A'..='Z' => from(capital, 'A'),
        'a'..='z' => from(small, 'a'),
        '\u{391}'..='\u{3a1}' | '\u{3a3}'..='\u{3a9}' => from(greek, '\u{391}'),
        '\u{3b1}'..='\u{3c9}' => from(small_greek, '\u{3b1}'),
        '\u{2202}' => partial,
        '0'..='9' if style.is_some() => from(0x1d7ce, '0'),
        _ => return None,
    };
    char::from_u32(value)
}

/// The characters that Word shows for this text.
pub(super) fn shown(text: &str, style: Option<MathStyle>) -> String {
    text.chars()
        .map(|c| match c {
            '-' => '\u{2212}',
            '*' => '\u{2217}',
            _ => letter(c, style).unwrap_or(c),
        })
        .collect()
}
