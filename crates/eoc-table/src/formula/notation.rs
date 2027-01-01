//! Formula text with the decimal and argument separators of a region. The model always holds the invariant form.
use super::reference::{name_char, name_start};
use super::{ErrorKind, FormulaError, Result, error, limit};
use crate::format::Locale;

/// The separators of typed formulas. Each is one byte, so positions are the same in both forms.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Notation {
    decimal: char,
    list: char,
    column: char,
}

impl Default for Notation {
    fn default() -> Self {
        Self::INVARIANT
    }
}

impl Notation {
    pub const INVARIANT: Self = Self {
        decimal: '.',
        list: ',',
        column: ',',
    };

    /// The separators a host reads from the system. None when a formula could not be read with them.
    pub fn new(decimal: char, list: char, column: char) -> Option<Self> {
        let known = matches!(decimal, '.' | ',')
            && matches!(list, ',' | ';')
            && matches!(column, ',' | '.' | '\\');
        (known && decimal != list && decimal != column).then_some(Self {
            decimal,
            list,
            column,
        })
    }

    /// The usual separators of a region, for a host that does not know the system's own.
    pub fn of(locale: Locale) -> Self {
        if locale.decimal() == '.' {
            return Self::INVARIANT;
        }
        let column = match locale {
            Locale::DeDe | Locale::FrFr => '.',
            _ => '\\',
        };
        Self {
            decimal: ',',
            list: ';',
            column,
        }
    }

    pub fn show(self, source: &str) -> Result<String> {
        limit(source)?;
        let (text, stop) = rewrite(source, Self::INVARIANT, self);
        stop.map_or(Ok(text), Err)
    }

    pub fn read(self, source: &str) -> Result<String> {
        limit(source)?;
        let (text, stop) = self.prefix(source);
        stop.map_or(Ok(text), Err)
    }

    /// The invariant form up to the first separator that does not belong to this notation.
    pub(super) fn prefix(self, source: &str) -> (String, Option<FormulaError>) {
        if self == Self::INVARIANT {
            return (source.to_owned(), None);
        }
        rewrite(source, self, Self::INVARIANT)
    }

    fn separates_columns(self, c: char) -> bool {
        // Without a decimal point both marks are free, and Excel's choice differs between regions.
        c == self.column || self.decimal == ',' && matches!(c, '.' | '\\')
    }
}

fn quotation(source: &str, quote: char) -> usize {
    let mut chars = source.char_indices().skip(1).peekable();
    while let Some((at, c)) = chars.next() {
        if c == quote && chars.next_if(|&(_, next)| next == quote).is_none() {
            return at + 1;
        }
    }
    source.len()
}

fn number(source: &str, from: Notation, to: Notation, array: bool, out: &mut String) -> usize {
    let digits =
        |text: &str| text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let mut end = digits(source);
    out.push_str(&source[..end]);
    if source[end..].starts_with(from.decimal) && !(array && from.column == from.decimal) {
        out.push(to.decimal);
        let after = end + 1 + digits(&source[end + 1..]);
        out.push_str(&source[end + 1..after]);
        end = after;
    }
    end
}

/// A structured reference or the name of a workbook, up to the bracket that closes it.
fn brackets(
    source: &str,
    from: Notation,
    to: Notation,
    out: &mut String,
) -> std::result::Result<usize, usize> {
    let (mut depth, mut closed) = (0, false);
    let mut chars = source.char_indices();
    while let Some((at, c)) = chars.next() {
        if c == '\'' {
            out.push(c);
            out.extend(chars.next().map(|(_, next)| next));
            closed = false;
            continue;
        }
        if depth == 1 && closed && matches!(c, ',' | ';') {
            if c != from.list {
                return Err(at);
            }
            out.push(to.list);
            closed = false;
            continue;
        }
        out.push(c);
        match c {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                closed = true;
            }
            ' ' => (),
            _ => closed = false,
        }
        if depth == 0 {
            return Ok(at + c.len_utf8());
        }
    }
    Ok(source.len())
}

fn rewrite(source: &str, from: Notation, to: Notation) -> (String, Option<FormulaError>) {
    let mut out = String::with_capacity(source.len());
    let mut at = 0;
    if source.starts_with("{=") {
        out.push_str("{=");
        at = 2;
    }
    let mut array = false;
    while let Some(c) = source[at..].chars().next() {
        let rest = &source[at..];
        let digit = |text: &str| text.starts_with(|c: char| c.is_ascii_digit());
        let before = out.chars().next_back();
        // A mark right after an address, a name or a group does not begin a number.
        let joined =
            !array && before.is_some_and(|c| name_char(c) || matches!(c, ')' | ']' | '"' | '\''));
        let fraction = c == from.decimal && !joined && digit(&rest[1..]);
        let stop = |kind| Some(error(kind, at..at + c.len_utf8()));
        let size = if matches!(c, '"' | '\'') {
            let size = quotation(rest, c);
            out.push_str(&rest[..size]);
            size
        } else if before == Some('$') && digit(rest) {
            let size = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            out.push_str(&rest[..size]);
            size
        } else if digit(rest) || fraction && !(array && from.separates_columns(c)) {
            number(rest, from, to, array, &mut out)
        } else if c == '[' {
            match brackets(rest, from, to, &mut out) {
                Ok(size) => size,
                Err(offset) => {
                    let bad = at + offset;
                    return (out, Some(error(ErrorKind::InvalidStructure, bad..bad + 1)));
                }
            }
        } else if !array && name_start(c) {
            let size = rest.len() - rest.trim_start_matches(name_char).len();
            out.push_str(&rest[..size]);
            size
        } else {
            out.push(match c {
                _ if array && from.separates_columns(c) => to.column,
                ';' if array => ';',
                _ if !array && c == from.list => to.list,
                ',' | ';' | '.' => return (out, stop(ErrorKind::InvalidToken)),
                _ => c,
            });
            array = match c {
                '{' => true,
                '}' => false,
                _ => array,
            };
            c.len_utf8()
        };
        at += size;
    }
    (out, None)
}
