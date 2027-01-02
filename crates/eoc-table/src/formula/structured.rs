use super::{ErrorKind, Result, error};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Item {
    All,
    Data,
    Headers,
    Totals,
    ThisRow,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Structured {
    pub table: Option<String>,
    pub items: Vec<Item>,
    pub first_column: Option<String>,
    pub last_column: Option<String>,
}

impl Structured {
    /// The name in plain brackets, as in `[name]`.
    pub(crate) fn bracketed(&self) -> Option<&str> {
        let plain = self.table.is_none() && self.items.is_empty() && self.last_column.is_none();
        self.first_column.as_deref().filter(|_| plain)
    }

    pub(super) fn read(source: &str, start: usize, table: Option<String>) -> Result<(Self, usize)> {
        let mut result = Self {
            table,
            items: Vec::new(),
            first_column: None,
            last_column: None,
        };
        let body = spaces(source, start + 1);
        let current = source[body..].starts_with('@');
        if current {
            result.items.push(Item::ThisRow);
        }
        let mut pos = spaces(source, body + usize::from(current));
        if !source[pos..].starts_with('[') {
            if source[pos..].starts_with(']') && !current && body == start + 1 {
                return Ok((result, pos + 1));
            }
            let end = component_end(source, pos)?;
            result.push(&source[pos..end], pos, false)?;
            return Ok((result, end + 1));
        }

        let mut range = false;
        loop {
            if !source[pos..].starts_with('[') {
                return Err(error(ErrorKind::InvalidStructure, pos..pos));
            }
            let end = component_end(source, pos + 1)?;
            result.push(&source[pos + 1..end], pos + 1, range)?;
            pos = spaces(source, end + 1);
            match source.as_bytes().get(pos) {
                Some(b']') => return Ok((result, pos + 1)),
                Some(b',') if result.first_column.is_none() => (),
                Some(b':') if result.first_column.is_some() && !range => range = true,
                _ => return Err(error(ErrorKind::InvalidStructure, start..pos)),
            }
            pos = spaces(source, pos + 1);
        }
    }

    fn push(&mut self, text: &str, at: usize, range: bool) -> Result<()> {
        let invalid = || error(ErrorKind::InvalidStructure, at..at + text.len());
        if text.is_empty() || text.trim() != text {
            return Err(invalid());
        }
        if text.starts_with('#') {
            let item = match text.to_ascii_uppercase().as_str() {
                "#ALL" => Item::All,
                "#DATA" => Item::Data,
                "#HEADERS" => Item::Headers,
                "#TOTALS" => Item::Totals,
                "#THIS ROW" => Item::ThisRow,
                _ => return Err(invalid()),
            };
            if range
                || self.first_column.is_some()
                || !matches!(
                    (self.items.as_slice(), item),
                    ([], _) | ([Item::Headers], Item::Data) | ([Item::Data], Item::Totals)
                )
            {
                return Err(invalid());
            }
            self.items.push(item);
            return Ok(());
        }
        let mut column = String::new();
        let mut chars = text.chars();
        while let Some(ch) = chars.next() {
            match ch {
                '\'' => column.push(chars.next().ok_or_else(invalid)?),
                '@' | '#' => return Err(invalid()),
                _ => column.push(ch),
            }
        }
        if range {
            self.last_column = Some(column);
        } else {
            self.first_column = Some(column);
        }
        Ok(())
    }
}

fn spaces(source: &str, at: usize) -> usize {
    source.len() - source[at..].trim_start_matches(' ').len()
}

fn component_end(source: &str, at: usize) -> Result<usize> {
    let mut chars = source[at..].char_indices();
    while let Some((offset, c)) = chars.next() {
        let pos = at + offset;
        match c {
            ']' => return Ok(pos),
            '[' => return Err(error(ErrorKind::InvalidStructure, pos..pos + 1)),
            '\'' if !matches!(chars.next(), Some((_, '\'' | '[' | ']' | '#' | '@'))) => {
                return Err(error(ErrorKind::InvalidStructure, pos..pos + 1));
            }
            _ => (),
        }
    }
    Err(error(ErrorKind::InvalidStructure, at..source.len()))
}
