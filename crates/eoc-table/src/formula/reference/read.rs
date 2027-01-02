use std::ops::Range;

use super::{
    Endpoint, ErrorKind, Reference, Result, Structured, Taken, Target, error, name_char,
    name_start, parameter_name, valid_name, valid_sheet_name,
};
use crate::formula::lexer::quoted;
use crate::formula::quotes::inside;

#[derive(Default)]
struct Prefix {
    qualifier: Option<Range<usize>>,
    sheet: Option<String>,
    end_sheet: Option<String>,
    workbook: Option<String>,
}

fn qualifier_end(source: &str, start: usize) -> Result<Option<usize>> {
    let tail = &source[start..];
    if tail.starts_with('\'') {
        let end = quoted(source, start, '\'')?;
        if !source[end..].starts_with('!') {
            return Err(error(ErrorKind::InvalidSheet, start..end));
        }
        return Ok(Some(end));
    }
    let mut pos = start;
    if let Some(book) = tail.strip_prefix('[') {
        let Some(close) = book
            .find([']', '['])
            .filter(|&n| book.as_bytes()[n] == b']')
        else {
            return Ok(None);
        };
        pos += close + 2;
    }
    for part in 0..2 {
        let after = source[pos..].trim_start_matches(|c: char| {
            inside(c) || c.is_alphanumeric() || !c.is_ascii() && !c.is_whitespace()
        });
        pos = source.len() - after.len();
        if after.starts_with('!') {
            return Ok(Some(pos));
        }
        if part == 0 && after.starts_with(':') {
            pos += 1;
        } else {
            break;
        }
    }
    Ok(None)
}

/// Whether a sheet name without quotes stands here. It may begin with a sign that no other name has.
pub(in crate::formula) fn qualified(source: &str, start: usize) -> bool {
    qualifier_end(source, start).is_ok_and(|end| end.is_some())
}

fn prefix(source: &str, start: usize, end: usize) -> Result<Prefix> {
    let invalid = || error(ErrorKind::InvalidSheet, start..end);
    let mut result = Prefix {
        qualifier: Some(start..end),
        ..Prefix::default()
    };
    let raw = &source[start..end];
    let value = if raw.starts_with('\'') {
        raw[1..raw.len() - 1].replace("''", "'")
    } else {
        raw.to_owned()
    };
    let mut sheet = value.as_str();
    if let Some((path, rest)) = sheet.split_once('[') {
        let (book, name) = rest.split_once(']').ok_or_else(invalid)?;
        if book.is_empty() || book.contains('[') || path.contains(']') {
            return Err(invalid());
        }
        result.workbook = Some(format!("{path}{book}"));
        sheet = name;
    }
    if sheet.is_empty() && (result.workbook.is_some() || raw.is_empty()) {
        return Ok(result);
    }
    if let Some((first, last)) = sheet.split_once(':') {
        if !valid_sheet_name(last) {
            return Err(invalid());
        }
        result.end_sheet = Some(last.to_owned());
        sheet = first;
    }
    if !valid_sheet_name(sheet) {
        return Err(invalid());
    }
    result.sheet = Some(sheet.to_owned());
    Ok(result)
}

fn word_end(source: &str, start: usize) -> usize {
    source.len()
        - source[start..]
            .trim_start_matches(|c| name_char(c) || c == '$')
            .len()
}

fn area(source: &str, start: usize, end: usize) -> Option<(Target, usize)> {
    let first = Endpoint::parse(&source[start..end])?;
    if let Some(tail) = source[end..].strip_prefix(':') {
        let last_at = source.len() - tail.len();
        let last_end = word_end(source, last_at);
        if let Some(last) = Endpoint::parse(&source[last_at..last_end])
            && first.matches(last)
            && !source[last_end..].starts_with(['!', '(', '['])
        {
            return Some((
                Target::Cells {
                    first,
                    last: Some(last),
                },
                last_end,
            ));
        }
    }
    first
        .cell()
        .then_some((Target::Cells { first, last: None }, end))
}

pub(in crate::formula) enum Read {
    Reference(Box<Reference>),
    Broken(usize),
    Other,
}

pub(in crate::formula) fn read(source: &str, start: usize) -> Result<Read> {
    let end = qualifier_end(source, start)?;
    let pos = end.map_or(start, |n| n + 1);
    let prefix = match end {
        Some(n) => prefix(source, start, n)?,
        None => Prefix::default(),
    };
    let end = word_end(source, pos);
    let word = &source[pos..end];
    let plain = prefix.qualifier.is_none();
    if plain
        && (word.eq_ignore_ascii_case("TRUE")
            || word.eq_ignore_ascii_case("FALSE")
            || source[end..].starts_with('(') && word.starts_with(name_start))
    {
        return Ok(Read::Other);
    }
    if !plain
        && source[pos..]
            .get(..5)
            .is_some_and(|s| s.eq_ignore_ascii_case("#REF!"))
    {
        return Ok(Read::Broken(pos + 5));
    }
    let (target, end) = if source[end..].starts_with('[') {
        if !(word.is_empty() || valid_name(word)) || prefix.end_sheet.is_some() {
            return Err(error(ErrorKind::InvalidStructure, pos..end));
        }
        let (value, end) =
            Structured::read(source, end, (!word.is_empty()).then(|| word.to_owned()))?;
        (Target::Structured(value), end)
    } else if let Some(area) = area(source, pos, end) {
        area
    } else if plain && word.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
        return Ok(Read::Other);
    } else if prefix.end_sheet.is_none() && (valid_name(word) || plain && parameter_name(word)) {
        (Target::Name(word.to_owned()), end)
    } else {
        let kind = if word.contains('$') || word.is_empty() {
            ErrorKind::InvalidReference
        } else {
            ErrorKind::InvalidName
        };
        return Err(error(kind, pos..end));
    };
    Ok(Read::Reference(Box::new(Reference {
        bytes: start..end,
        qualifier: prefix.qualifier,
        sheet: prefix.sheet,
        end_sheet: prefix.end_sheet,
        workbook: prefix.workbook,
        target,
        taken: Taken::Whole,
    })))
}
