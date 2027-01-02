use std::ops::Range;

use super::reference::{self, Read, name_char, name_start};
use super::{Binary, ErrorKind, FormulaError, Reference, Result, error, limit, open};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Syntax {
    A1,
    Open,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Number,
    Text,
    Boolean(bool),
    Error,
    Reference(usize),
    Function,
    Binary(Binary),
    Percent,
    Implicit,
    Spill,
    Open,
    Close,
    Array,
    EndArray,
    Separator,
    EndRow,
}

#[derive(Clone, Debug)]
pub(super) struct Token {
    pub bytes: Range<usize>,
    pub kind: Kind,
}

pub(super) struct Scan {
    pub tokens: Vec<Token>,
    pub references: Vec<Reference>,
    pub error: Option<FormulaError>,
    pub legacy: bool,
    pub end: usize,
}

pub(super) fn quoted(source: &str, at: usize, quote: char) -> Result<usize> {
    let mut chars = source[at + 1..].char_indices().peekable();
    while let Some((offset, c)) = chars.next() {
        if c == quote && chars.next_if(|&(_, next)| next == quote).is_none() {
            return Ok(at + offset + 2);
        }
    }
    Err(error(ErrorKind::UnclosedString, at..source.len()))
}

fn number(source: &str, at: usize) -> Result<usize> {
    let digits = |s: &str| s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let tail = &source[at..];
    let mut end = source.len() - digits(tail);
    if let Some(fraction) = source[end..].strip_prefix('.') {
        let after = source.len() - digits(fraction);
        if end == at && after == end + 1 {
            return Err(error(ErrorKind::InvalidNumber, at..after));
        }
        end = after;
    }
    if let Some(exponent) = source[end..].strip_prefix(['e', 'E']) {
        let rest = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
        let after = digits(rest);
        if rest.len() == after {
            return Err(error(ErrorKind::InvalidNumber, at..source.len() - after));
        }
        end = source.len() - after;
    }
    if source[end..].starts_with('.') {
        return Err(error(ErrorKind::InvalidNumber, end..end + 1));
    }
    Ok(end)
}

fn hash(source: &str, start: usize, syntax: Syntax) -> Result<(Kind, usize)> {
    for code in [
        "#REF!",
        "#N/A",
        "#DIV/0!",
        "#NULL!",
        "#NUM!",
        "#VALUE!",
        "#NAME?",
        "#GETTING_DATA",
        "#SPILL!",
        "#CALC!",
        "#FIELD!",
        "#BLOCKED!",
        "#UNKNOWN!",
        "#CONNECT!",
        "#BUSY!",
    ] {
        if source[start..]
            .get(..code.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(code))
        {
            return Ok((Kind::Error, start + code.len()));
        }
    }
    if syntax == Syntax::A1 {
        Ok((Kind::Spill, start + 1))
    } else {
        Err(error(ErrorKind::InvalidToken, start..start + 1))
    }
}

fn word(
    source: &str,
    at: usize,
    syntax: Syntax,
    refs: &mut Vec<Reference>,
) -> Result<(Kind, usize)> {
    let tail = &source[at..];
    let read = match syntax {
        Syntax::A1 => reference::read(source, at)?,
        Syntax::Open => open::reference(source, at)?,
    };
    match read {
        Read::Reference(reference) => {
            let end = reference.bytes.end;
            refs.push(*reference);
            return Ok((Kind::Reference(refs.len() - 1), end));
        }
        Read::Broken(end) => return Ok((Kind::Error, end)),
        Read::Other => (),
    }
    if tail.starts_with(|c: char| c == '.' || c.is_ascii_digit()) {
        return Ok((Kind::Number, number(source, at)?));
    }
    let end = source.len() - tail.trim_start_matches(name_char).len();
    let name = &source[at..end];
    let call = source[end..].starts_with('(');
    if call && name.encode_utf16().count() > 255 {
        return Err(error(ErrorKind::InvalidName, at..end));
    }
    if let Some(value) = ["FALSE", "TRUE"]
        .iter()
        .position(|s| name.eq_ignore_ascii_case(s))
    {
        if !call && syntax == Syntax::A1 {
            return Ok((Kind::Boolean(value == 1), end));
        }
        if syntax == Syntax::Open && source[end..].starts_with("()") {
            return Ok((Kind::Boolean(value == 1), end + 2));
        }
    }
    if call && name.starts_with(name_start) {
        return Ok((Kind::Function, end));
    }
    Err(error(ErrorKind::InvalidName, at..end))
}

fn token(
    source: &str,
    at: usize,
    syntax: Syntax,
    refs: &mut Vec<Reference>,
) -> Result<(Kind, usize)> {
    let tail = &source[at..];
    let ch = tail.chars().next().unwrap();
    let excel = syntax == Syntax::A1;
    let kind = match ch {
        '+' => Kind::Binary(Binary::Add),
        '-' => Kind::Binary(Binary::Subtract),
        '*' => Kind::Binary(Binary::Multiply),
        '/' => Kind::Binary(Binary::Divide),
        '^' => Kind::Binary(Binary::Power),
        '&' => Kind::Binary(Binary::Concat),
        '=' => Kind::Binary(Binary::Equal),
        '<' if tail.starts_with("<=") => return Ok((Kind::Binary(Binary::LessEqual), at + 2)),
        '<' if tail.starts_with("<>") => return Ok((Kind::Binary(Binary::NotEqual), at + 2)),
        '>' if tail.starts_with(">=") => return Ok((Kind::Binary(Binary::GreaterEqual), at + 2)),
        '<' => Kind::Binary(Binary::Less),
        '>' => Kind::Binary(Binary::Greater),
        ':' => Kind::Binary(Binary::Range),
        '~' if !excel => Kind::Binary(Binary::Union),
        '!' if !excel => Kind::Binary(Binary::Intersection),
        '%' => Kind::Percent,
        '@' if excel => Kind::Implicit,
        '(' => Kind::Open,
        ')' => Kind::Close,
        '{' => Kind::Array,
        '}' => Kind::EndArray,
        ',' if excel => Kind::Separator,
        ';' if excel => Kind::EndRow,
        ';' => Kind::Separator,
        '|' if !excel => Kind::EndRow,
        '"' => return Ok((Kind::Text, quoted(source, at, '"')?)),
        '#' => return hash(source, at, syntax),
        '0'..='9' | '.' | '\'' | '[' | '$' | '!' => return word(source, at, syntax, refs),
        _ if name_start(ch) || excel && !ch.is_ascii() && reference::qualified(source, at) => {
            return word(source, at, syntax, refs);
        }
        _ => return Err(error(ErrorKind::InvalidToken, at..at + ch.len_utf8())),
    };
    Ok((kind, at + 1))
}

fn intersection(source: &str, before: Option<&Token>, after: &Token) -> bool {
    let broken = |token: &Token| {
        token.kind == Kind::Error
            && source[token.bytes.clone()]
                .to_ascii_uppercase()
                .ends_with("#REF!")
    };
    before.is_some_and(|token| {
        matches!(token.kind, Kind::Reference(_) | Kind::Spill | Kind::Close) || broken(token)
    }) && (matches!(after.kind, Kind::Reference(_) | Kind::Function | Kind::Open) || broken(after))
}

// Keep the valid prefix for assistance while a string or a range is still being typed.
pub(super) fn scan(source: &str, syntax: Syntax) -> Result<Scan> {
    let legacy = syntax == Syntax::A1 && source.starts_with("{=");
    let mut start = usize::from(source.starts_with('='));
    let mut end = source.len();
    if legacy {
        start = 2;
        if source.ends_with('}') {
            end -= 1;
        }
    } else if syntax == Syntax::Open && source.starts_with("of:=") {
        start = 4;
    }
    if syntax == Syntax::Open {
        if let Err(mut e) = limit(&source[start..]) {
            e.bytes = e.bytes.start + start..e.bytes.end + start;
            return Err(e);
        }
    } else {
        limit(source)?;
    }
    let mut result = Scan {
        tokens: Vec::new(),
        references: Vec::new(),
        error: None,
        legacy,
        end,
    };
    let text = &source[..end];
    let mut at = start;
    while at < end {
        let begin = end - text[at..].trim_start_matches([' ', '\n', '\t', '\r']).len();
        if begin == end {
            break;
        }
        let (kind, next) = match token(text, begin, syntax, &mut result.references) {
            Ok(value) => value,
            Err(e) => {
                result.error = Some(e);
                break;
            }
        };
        let token = Token {
            bytes: begin..next,
            kind,
        };
        if syntax == Syntax::A1
            && text[at..begin].contains(' ')
            && intersection(text, result.tokens.last(), &token)
        {
            result.tokens.push(Token {
                bytes: at..begin,
                kind: Kind::Binary(Binary::Intersection),
            });
        }
        result.tokens.push(token);
        at = next;
    }
    if legacy && end == source.len() && result.error.is_none() {
        result.error = Some(error(ErrorKind::UnclosedGroup, end..end));
    }
    Ok(result)
}
