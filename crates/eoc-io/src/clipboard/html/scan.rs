//! Tokens of HTML text as browsers read it. Nothing is copied, and every byte is visited a fixed number of times.

use std::borrow::Cow;
use std::ops::Range;

use super::entities::ENTITIES;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Token<'a> {
    /// Character references are still encoded. Use `decode`.
    Text(&'a str),
    /// The content of an element whose text is not markup, such as a style sheet.
    Raw(&'a str),
    Open {
        name: &'a str,
        attributes: Attributes<'a>,
    },
    Close(&'a str),
    /// Comments, declarations and the conditional marks of Office.
    Comment(&'a str),
}

pub(super) struct Scanner<'a> {
    source: &'a str,
    at: usize,
    raw: Option<&'a str>,
    /// Set once no comment end follows, so that the rest is not searched again.
    open_comments: bool,
}

const RAW: [&str; 8] = [
    "script", "style", "title", "textarea", "xmp", "iframe", "noembed", "noframes",
];

fn space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0c)
}

impl<'a> Scanner<'a> {
    pub(super) fn new(source: &'a str) -> Self {
        Self {
            source,
            at: 0,
            raw: None,
            open_comments: false,
        }
    }

    pub(super) fn next(&mut self) -> Option<(Range<usize>, Token<'a>)> {
        let start = self.at;
        let rest = &self.source[start..];
        if rest.is_empty() {
            return None;
        }
        if let Some(name) = self.raw.take() {
            let length = raw_end(rest, name);
            if length > 0 {
                self.at += length;
                return Some((start..self.at, Token::Raw(&rest[..length])));
            }
        }
        let (length, token) = markup(rest, &mut self.open_comments).unwrap_or_else(|| {
            let length = text_length(rest);
            (length, Token::Text(&rest[..length]))
        });
        if let Token::Open { name, .. } = token
            && RAW.iter().any(|raw| name.eq_ignore_ascii_case(raw))
        {
            self.raw = Some(name);
        }
        self.at += length;
        Some((start..self.at, token))
    }
}

/// Bytes up to the end tag of a raw element, or up to the end of the source.
fn raw_end(rest: &str, name: &str) -> usize {
    let bytes = rest.as_bytes();
    rest.match_indices("</")
        .map(|(at, _)| at)
        .find(|&at| {
            let after = at + 2 + name.len();
            bytes
                .get(at + 2..after)
                .is_some_and(|found| found.eq_ignore_ascii_case(name.as_bytes()))
                && bytes
                    .get(after)
                    .is_none_or(|&b| space(b) || matches!(b, b'/' | b'>'))
        })
        .unwrap_or(rest.len())
}

/// Bytes before the next `<` that starts markup. The first byte always belongs to the text.
fn text_length(rest: &str) -> usize {
    let bytes = rest.as_bytes();
    // An unfinished tag at the end of the source is text as a whole.
    if starts_markup(bytes) {
        return rest.len();
    }
    (1..bytes.len())
        .find(|&at| bytes[at] == b'<' && starts_markup(&bytes[at..]))
        .unwrap_or(rest.len())
}

fn starts_markup(bytes: &[u8]) -> bool {
    match bytes {
        [b'<', b'!' | b'?', ..] => true,
        [b'<', b'/', next, ..] => next.is_ascii_alphabetic(),
        [b'<', next, ..] => next.is_ascii_alphabetic(),
        _ => false,
    }
}

fn markup<'a>(rest: &'a str, open_comments: &mut bool) -> Option<(usize, Token<'a>)> {
    let bytes = rest.as_bytes();
    if !starts_markup(bytes) {
        return None;
    }
    if matches!(bytes[1], b'!' | b'?') {
        return comment(rest, open_comments);
    }
    let closing = bytes[1] == b'/';
    let start = 1 + usize::from(closing);
    let end =
        (start..bytes.len()).find(|&at| space(bytes[at]) || matches!(bytes[at], b'/' | b'>'))?;
    let name = &rest[start..end];
    let mut attributes = Attributes { rest: &rest[end..] };
    let first = attributes;
    while attributes.next().is_some() {}
    // The iterator stops at the closing bracket, which an unfinished tag does not have.
    let length = rest.len() - attributes.rest.len() + 1;
    attributes.rest.starts_with('>').then_some((
        length,
        if closing {
            Token::Close(name)
        } else {
            Token::Open {
                name,
                attributes: first,
            }
        },
    ))
}

fn comment<'a>(rest: &'a str, open_comments: &mut bool) -> Option<(usize, Token<'a>)> {
    if let Some(body) = rest.strip_prefix("<!--") {
        for (empty, length) in [(">", 5), ("->", 6)] {
            if body.starts_with(empty) {
                return Some((length, Token::Comment("")));
            }
        }
        if !*open_comments {
            if let Some(end) = body.find("-->") {
                return Some((4 + end + 3, Token::Comment(&body[..end])));
            }
            *open_comments = true;
        }
    }
    // Without its own end a comment stops at the first bracket, so that it cannot hide the remaining text.
    let end = rest.find('>')?;
    Some((
        end + 1,
        Token::Comment(rest[2..end].trim_start_matches("--")),
    ))
}

/// The attributes of one tag, read on demand. Names keep their case and values their references.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Attributes<'a> {
    rest: &'a str,
}

impl<'a> Iterator for Attributes<'a> {
    type Item = (&'a str, &'a str);

    fn next(&mut self) -> Option<Self::Item> {
        let skip =
            |rest: &'a str| rest.trim_start_matches(|c: char| c.is_ascii() && space(c as u8));
        self.rest = self
            .rest
            .trim_start_matches(|c: char| c == '/' || c.is_ascii() && space(c as u8));
        if self.rest.is_empty() || self.rest.starts_with('>') {
            return None;
        }
        // An equals sign in the first place belongs to the name.
        let end = self
            .rest
            .bytes()
            .enumerate()
            .position(|(at, b)| space(b) || matches!(b, b'/' | b'>') || b == b'=' && at > 0)
            .unwrap_or(self.rest.len());
        let (name, rest) = self.rest.split_at(end);
        self.rest = rest;
        let Some(value) = skip(rest).strip_prefix('=').map(skip) else {
            return Some((name, ""));
        };
        for quote in ['"', '\''] {
            if let Some(body) = value.strip_prefix(quote) {
                let Some((value, rest)) = body.split_once(quote) else {
                    self.rest = "";
                    return None;
                };
                self.rest = rest;
                return Some((name, value));
            }
        }
        let end = value
            .bytes()
            .position(|b| space(b) || b == b'>')
            .unwrap_or(value.len());
        let (value, rest) = value.split_at(end);
        self.rest = rest;
        Some((name, value))
    }
}

impl<'a> Attributes<'a> {
    /// The decoded value of the first attribute with this name. Later ones do not count.
    pub(super) fn get(mut self, name: &str) -> Option<Cow<'a, str>> {
        self.find(|(found, _)| found.eq_ignore_ascii_case(name))
            .map(|(_, value)| decode(value, true))
    }
}

/// Replace character references. Unknown ones stay as they are.
pub(super) fn decode(text: &str, attribute: bool) -> Cow<'_, str> {
    let Some(first) = text.find('&') else {
        return Cow::Borrowed(text);
    };
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..first]);
    let mut rest = &text[first..];
    while !rest.is_empty() {
        if let Some((c, length)) = reference(rest, attribute) {
            out.push(c);
            rest = &rest[length..];
        } else {
            out.push('&');
            rest = &rest[1..];
        }
        let next = rest.find('&').unwrap_or(rest.len());
        out.push_str(&rest[..next]);
        rest = &rest[next..];
    }
    Cow::Owned(out)
}

/// The character and the length of the reference at the start of `text`.
fn reference(text: &str, attribute: bool) -> Option<(char, usize)> {
    let body = text.strip_prefix('&')?;
    if let Some(number) = body.strip_prefix('#') {
        let (digits, radix, prefix) = match number.strip_prefix(['x', 'X']) {
            Some(digits) => (digits, 16, 3),
            None => (number, 10, 2),
        };
        let length = digits
            .bytes()
            .take_while(|b| char::from(*b).is_digit(radix))
            .count();
        if length == 0 {
            return None;
        }
        let code = digits[..length].bytes().fold(0u32, |code, b| {
            let digit = char::from(b).to_digit(radix).unwrap_or(0);
            code.saturating_mul(radix).saturating_add(digit)
        });
        let end = prefix + length;
        return Some((
            character(code),
            end + usize::from(text[end..].starts_with(';')),
        ));
    }
    let length = body
        .bytes()
        .take(MAX_NAME)
        .take_while(u8::is_ascii_alphanumeric)
        .count();
    let find = |name: &str| {
        ENTITIES
            .binary_search_by_key(&name, |(known, _)| known)
            .ok()
            .map(|at| ENTITIES[at].1)
    };
    if body[length..].starts_with(';') {
        return Some((find(&body[..length])?, length + 2));
    }
    // Old pages leave out the semicolon after the names of Latin-1. In a link that can be a parameter.
    (2..=length).rev().find_map(|length| {
        let c = find(&body[..length]).filter(|&c| u32::from(c) < 0x100)?;
        let next = body.as_bytes().get(length);
        let parameter = next.is_some_and(|b| *b == b'=' || b.is_ascii_alphanumeric());
        (!attribute || !parameter).then_some((c, length + 1))
    })
}

const MAX_NAME: usize = 8;

fn character(code: u32) -> char {
    // Numbers from 0x80 to 0x9f mean Windows-1252.
    const WINDOWS: [u16; 32] = [
        0x20ac, 0x81, 0x201a, 0x0192, 0x201e, 0x2026, 0x2020, 0x2021, 0x02c6, 0x2030, 0x0160,
        0x2039, 0x0152, 0x8d, 0x017d, 0x8f, 0x90, 0x2018, 0x2019, 0x201c, 0x201d, 0x2022, 0x2013,
        0x2014, 0x02dc, 0x2122, 0x0161, 0x203a, 0x0153, 0x9d, 0x017e, 0x0178,
    ];
    let code = match code {
        0 => 0xfffd,
        0x80..=0x9f => u32::from(WINDOWS[code as usize - 0x80]),
        _ => code,
    };
    char::from_u32(code).unwrap_or('\u{fffd}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(source: &str) -> Vec<String> {
        let mut scanner = Scanner::new(source);
        let mut out = Vec::new();
        let mut end = 0;
        while let Some((span, token)) = scanner.next() {
            assert_eq!(span.start, end, "{source}");
            assert!(span.end > end, "{source}");
            end = span.end;
            out.push(match token {
                Token::Text(text) => format!("'{}", decode(text, false)),
                Token::Raw(text) => format!("raw {text}"),
                Token::Open { name, attributes } => {
                    let list: Vec<_> = attributes
                        .map(|(name, value)| format!(" {name}={}", decode(value, true)))
                        .collect();
                    format!("<{name}{}", list.concat())
                }
                Token::Close(name) => format!("/{name}"),
                Token::Comment(text) => format!("!{text}"),
            });
        }
        assert_eq!(end, source.len(), "{source}");
        out
    }

    #[test]
    fn tags_attributes_and_text_are_read_as_browsers_do() {
        for (source, expected) in [
            ("a<b>c</b >d", &["'a", "<b", "'c", "/b", "'d"][..]),
            (
                "<A HREF='x>y' b=1/2 c d = \"&amp;\"/>",
                &["<A HREF=x>y b=1/2 c= d=&"],
            ),
            ("1 < 2 <3 </ 4> <>", &["'1 < 2 <3 </ 4> <>"]),
            ("<o:p>&nbsp;</o:p>", &["<o:p", "'\u{a0}", "/o:p"]),
            ("x<b class=", &["'x", "'<b class="]),
            ("x<b class='y>z", &["'x", "'<b class='y>z"]),
            ("<p =a>", &["<p =a="]),
        ] {
            assert_eq!(tokens(source), expected, "{source}");
        }
    }

    #[test]
    fn comments_declarations_and_conditions_of_office_hide_only_themselves() {
        for (source, expected) in [
            ("<!DOCTYPE html>a", &["!DOCTYPE html", "'a"][..]),
            (
                "<!--[if mso]><b>x<![endif]-->a",
                &["![if mso]><b>x<![endif]", "'a"],
            ),
            (
                "<![if !supportLists]>1.<![endif]>a",
                &["![if !supportLists]", "'1.", "![endif]", "'a"],
            ),
            (
                "<?xml:namespace prefix=o />a",
                &["!xml:namespace prefix=o /", "'a"],
            ),
            ("<!-->a<!--->b", &["!", "'a", "!", "'b"]),
            ("<!-- a>b<!-- c", &["! a", "'b", "'<!-- c"]),
        ] {
            assert_eq!(tokens(source), expected, "{source}");
        }
    }

    #[test]
    fn raw_elements_end_only_at_their_own_tag() {
        for (source, expected) in [
            (
                "<style>a<b></styles></STYLE>x",
                &["<style", "raw a<b></styles>", "/STYLE", "'x"][..],
            ),
            ("<script></script>", &["<script", "/script"]),
            ("<title>a</b>", &["<title", "raw a</b>"]),
        ] {
            assert_eq!(tokens(source), expected, "{source}");
        }
    }

    #[test]
    fn references_cover_numbers_names_and_missing_semicolons() {
        for (source, text, attribute) in [
            (
                "&lt;&#65;&#x1F600;&copy;",
                "<A\u{1f600}\u{a9}",
                "<A\u{1f600}\u{a9}",
            ),
            (
                "&#150;&#0;&#xD800;&#99999999999;",
                "\u{2013}\u{fffd}\u{fffd}\u{fffd}",
                "\u{2013}\u{fffd}\u{fffd}\u{fffd}",
            ),
            ("a&copy=1&ampx", "a\u{a9}=1&x", "a&copy=1&ampx"),
            (
                "&bogus; &; &#; & &rarr",
                "&bogus; &; &#; & &rarr",
                "&bogus; &; &#; & &rarr",
            ),
        ] {
            assert_eq!(decode(source, false), text, "{source}");
            assert_eq!(decode(source, true), attribute, "{source}");
        }
        assert!(ENTITIES.is_sorted_by(|a, b| a.0 < b.0));
        assert_eq!(
            ENTITIES.iter().map(|(name, _)| name.len()).max(),
            Some(MAX_NAME)
        );
    }
}
