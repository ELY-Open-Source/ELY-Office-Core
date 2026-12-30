//! MS-XLS §§2.4.127, 2.4.260 and 2.5.198. Recover formula text, never evaluate tokens.
mod functions;

use std::collections::BTreeMap;

use super::links::Links;
use super::{Error, Globals, Records, Result, Sheet, cells, charge, check, dword, strings, word};

#[derive(Clone, Copy)]
enum Origin {
    Cell,
    Name,
    Shared(u16, u16),
}

struct Group<'a> {
    bounds: [u16; 4],
    uses: u8,
    tokens: &'a [u8],
}

#[derive(Default)]
pub(super) struct Shared<'a>(BTreeMap<(u16, u16), Group<'a>>);

fn expression(data: &[u8]) -> Result<&[u8]> {
    let len = usize::from(word(data, 0)?);
    check(len > 0 && len + 2 <= data.len())?;
    if len + 2 != data.len() {
        return Err(Error::Unsupported);
    }
    Ok(&data[2..])
}

impl<'a> Shared<'a> {
    pub(super) fn cell(
        &mut self,
        data: &'a [u8],
        records: &mut Records<'a>,
        globals: &Globals<'_>,
        remaining: &mut usize,
    ) -> Result<String> {
        let tokens = expression(data.get(20..).ok_or(Error::InvalidPackage)?)?;
        if word(data, 14)? & 8 == 0 {
            return decode(tokens, Origin::Cell, &globals.links, &globals.sheets);
        }
        check(tokens.len() == 5 && tokens[0] == 1)?;
        let key = (word(tokens, 1)?, word(tokens, 3)?);
        let row = word(data, 0)?;
        let col = word(data, 2)?;
        if key == (row, col) {
            let (kind, body) = records.read()?;
            check(kind == 0x04bc && body.len() >= 10)?;
            let bounds = [
                word(body, 0)?,
                word(body, 2)?,
                u16::from(body[4]),
                u16::from(body[5]),
            ];
            let group = Group {
                bounds,
                uses: body[7],
                tokens: expression(&body[8..])?,
            };
            charge(remaining, size_of::<((u16, u16), Group)>())?;
            check(self.0.insert(key, group).is_none())?;
        }
        let group = self.0.get_mut(&key).ok_or(Error::InvalidPackage)?;
        let [top, bottom, left, right] = group.bounds;
        check((top..=bottom).contains(&row) && (left..=right).contains(&col))?;
        group.uses = group.uses.checked_sub(1).ok_or(Error::InvalidPackage)?;
        decode(
            group.tokens,
            Origin::Shared(row, col),
            &globals.links,
            &globals.sheets,
        )
    }

    pub(super) fn finish(self) -> Result<()> {
        check(self.0.values().all(|group| group.uses == 0))
    }
}

pub(super) fn defined(tokens: &[u8], links: &Links<'_>, sheets: &[Sheet]) -> Result<String> {
    decode(tokens, Origin::Name, links, sheets)
}

fn take<'a>(rest: &mut &'a [u8], count: usize) -> Result<&'a [u8]> {
    let (data, tail) = rest.split_at_checked(count).ok_or(Error::InvalidPackage)?;
    *rest = tail;
    Ok(data)
}

fn address(row: u16, flags: u16, base: Origin, relative: bool) -> Result<String> {
    let mut row = row;
    let mut column = flags & 0x3fff;
    let col_relative = flags & 0x4000 != 0;
    let row_relative = flags & 0x8000 != 0;
    if relative {
        let Origin::Shared(r, c) = base else {
            return Err(Error::InvalidPackage);
        };
        if row_relative {
            row = r.wrapping_add(row);
        }
        if col_relative {
            let offset = ((column << 2) as i16) >> 2;
            check((-255..=255).contains(&offset))?;
            column = c.wrapping_add_signed(offset) & 255;
        }
    } else if matches!(base, Origin::Name) && (col_relative || row_relative) {
        return Err(Error::Unrepresentable);
    } else if matches!(base, Origin::Shared(..)) {
        check(!col_relative && !row_relative)?;
    }
    check(column <= 255)?;
    let mut label = crate::sheet::reference(u32::from(row), u32::from(column));
    if !row_relative {
        label.insert(
            label.bytes().take_while(u8::is_ascii_alphabetic).count(),
            '$',
        );
    }
    if !col_relative {
        label.insert(0, '$');
    }
    Ok(label)
}

fn reference(
    kind: u8,
    rest: &mut &[u8],
    base: Origin,
    links: &Links<'_>,
    sheets: &[Sheet],
) -> Result<String> {
    let mut text = if kind >= 0x3a {
        check(!matches!(base, Origin::Shared(..)))?;
        links.prefix(word(take(rest, 2)?, 0)?, sheets)?
    } else {
        check(!matches!(base, Origin::Name))?;
        String::new()
    };
    let area = kind & 1 == 1;
    let coords = take(rest, if area { 8 } else { 4 })?;
    if matches!(kind, 0x2a | 0x2b | 0x3c | 0x3d) {
        check(!matches!(base, Origin::Shared(..)))?;
        text.push_str("#REF!");
    } else {
        let relative = matches!(kind, 0x2c | 0x2d);
        text.push_str(&address(
            word(coords, 0)?,
            word(coords, if area { 4 } else { 2 })?,
            base,
            relative,
        )?);
        if area {
            text.push(':');
            text.push_str(&address(
                word(coords, 2)?,
                word(coords, 6)?,
                base,
                relative,
            )?);
        }
    }
    Ok(text)
}

struct Value {
    text: String,
    precedence: u8,
    depth: u8,
}

impl Value {
    fn atom(text: String) -> Self {
        Self {
            text,
            precedence: 12,
            depth: 0,
        }
    }

    fn bound(self, minimum: u8) -> Result<String> {
        check(!self.text.is_empty())?;
        if self.precedence < minimum {
            Ok(format!("({})", self.text))
        } else {
            Ok(self.text)
        }
    }
}

fn binary(kind: u8, stack: &mut Vec<Value>) -> Result<Value> {
    let (operator, precedence) = match kind {
        0x03 => ("+", 3),
        0x04 => ("-", 3),
        0x05 => ("*", 4),
        0x06 => ("/", 4),
        0x07 => ("^", 5),
        0x08 => ("&", 2),
        0x09 => ("<", 1),
        0x0a => ("<=", 1),
        0x0b => ("=", 1),
        0x0c => (">=", 1),
        0x0d => (">", 1),
        0x0e => ("<>", 1),
        0x0f => (" ", 9),
        0x10 => (",", 8),
        0x11 => (":", 10),
        _ => return Err(Error::InvalidPackage),
    };
    let right = stack.pop().ok_or(Error::InvalidPackage)?;
    let left = stack.pop().ok_or(Error::InvalidPackage)?;
    let depth = left.depth.max(right.depth);
    let mut text = left.bound(precedence)?;
    text.push_str(operator);
    text.push_str(&right.bound(precedence + 1)?);
    Ok(Value {
        text,
        precedence,
        depth,
    })
}

fn unary(kind: u8, mut value: Value) -> Result<Value> {
    let depth = value.depth;
    let (text, precedence) = match kind {
        0x12 => (format!("+{}", value.bound(7)?), 7),
        0x13 => (format!("-{}", value.bound(7)?), 7),
        0x14 => (format!("{}%", value.bound(6)?), 6),
        0x15 => {
            check(!value.text.is_empty())?;
            value.text.insert(0, '(');
            value.text.push(')');
            (value.text, 12)
        }
        _ => return Err(Error::InvalidPackage),
    };
    Ok(Value {
        text,
        precedence,
        depth,
    })
}

fn call(stack: &mut Vec<Value>, name: &str, count: usize) -> Result<Value> {
    let start = stack
        .len()
        .checked_sub(count)
        .ok_or(Error::InvalidPackage)?;
    let mut text = format!("{name}(");
    let mut depth = 1;
    for (index, argument) in stack.drain(start..).enumerate() {
        if index > 0 {
            text.push(',');
        }
        depth = depth.max(argument.depth + 1);
        if argument.precedence == 8 {
            text.push_str(&format!("({})", argument.text));
        } else {
            text.push_str(&argument.text);
        }
    }
    text.push(')');
    check(depth <= 8)?;
    Ok(Value {
        text,
        precedence: 12,
        depth,
    })
}

struct Branch {
    stack: usize,
    first: usize,
    end: Option<usize>,
    exits: usize,
}

fn decode(tokens: &[u8], base: Origin, links: &Links<'_>, sheets: &[Sheet]) -> Result<String> {
    let mut rest = tokens;
    let mut stack = Vec::new();
    let mut branches: Vec<Branch> = Vec::new();
    let mut size = tokens.len();
    check(size <= 1800)?;
    while !rest.is_empty() {
        let raw = take(&mut rest, 1)?[0];
        check(raw < 0x80)?;
        let kind = if raw < 0x20 { raw } else { 0x20 | (raw & 0x1f) };
        let value = match kind {
            0x03..=0x11 => binary(kind, &mut stack)?,
            0x12..=0x15 => unary(kind, stack.pop().ok_or(Error::InvalidPackage)?)?,
            0x16 => Value::atom(String::new()),
            0x17 => {
                let len = usize::from(take(&mut rest, 1)?[0]);
                let before = rest.len();
                let string = strings::characters(&mut rest, len)?;
                size += 1 + len * 2 - (before - rest.len());
                Value::atom(format!("\"{}\"", string.replace('"', "\"\"")))
            }
            0x19 => {
                let fields = take(&mut rest, 3)?;
                let at = tokens.len() - rest.len();
                let offset = usize::from(word(fields, 1)?);
                match fields[0] {
                    0x01 if at == 4 => continue,
                    0x02 => {
                        check(!stack.is_empty() && offset <= rest.len())?;
                        branches.push(Branch {
                            stack: stack.len(),
                            first: at + offset,
                            end: None,
                            exits: 0,
                        });
                        continue;
                    }
                    0x08 => {
                        let branch = branches.last_mut().ok_or(Error::InvalidPackage)?;
                        check(branch.exits < 2 && stack.len() == branch.stack + branch.exits + 1)?;
                        let end = at + offset + 1;
                        check(
                            end <= tokens.len()
                                && branch.end.map_or(at == branch.first, |old| old == end),
                        )?;
                        branch.end = Some(end);
                        branch.exits += 1;
                        continue;
                    }
                    0x10 => call(&mut stack, "SUM", 1)?,
                    0x40 | 0x41 => {
                        check(fields[1] <= 6)?;
                        continue;
                    }
                    _ => return Err(Error::Unsupported),
                }
            }
            0x1c => Value::atom(cells::error(take(&mut rest, 1)?[0])?.into()),
            0x1d => Value::atom(
                if cells::boolean(take(&mut rest, 1)?[0])? {
                    "TRUE"
                } else {
                    "FALSE"
                }
                .into(),
            ),
            0x1e => Value::atom(word(take(&mut rest, 2)?, 0)?.to_string()),
            0x1f => {
                let number =
                    cells::number(f64::from_le_bytes(super::field(take(&mut rest, 8)?, 0)?))?;
                Value::atom(number.to_string())
            }
            0x21 | 0x22 => {
                let supplied = if kind == 0x22 {
                    Some(usize::from(take(&mut rest, 1)?[0]))
                } else {
                    None
                };
                let id = word(take(&mut rest, 2)?, 0)?;
                let (name, count) = functions::function(id, supplied)?;
                if id == 1
                    && branches
                        .last()
                        .is_some_and(|b| b.end == Some(tokens.len() - rest.len()))
                {
                    let branch = branches.pop().ok_or(Error::InvalidPackage)?;
                    check(branch.exits + 1 == count && stack.len() == branch.stack + branch.exits)?;
                }
                call(&mut stack, name, count)?
            }
            0x23 => Value::atom(links.name(dword(take(&mut rest, 4)?, 0)?, sheets)?),
            0x24 | 0x25 | 0x2a..=0x2d | 0x3a..=0x3d => {
                size += match kind {
                    0x3d => 5,
                    k if k & 1 != 0 => 4,
                    _ => 2,
                };
                Value::atom(reference(kind, &mut rest, base, links, sheets)?)
            }
            _ => return Err(Error::Unsupported),
        };
        stack.push(value);
        check(stack.len() <= 40 && size <= 1800)?;
    }
    check(stack.len() == 1 && branches.is_empty())?;
    let result = stack.pop().ok_or(Error::InvalidPackage)?.bound(0)?;
    Ok(format!("={result}"))
}
