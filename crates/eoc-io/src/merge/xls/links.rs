//! MS-XLS §§2.4.106, 2.4.150, 2.4.271, 2.5.198 and 2.5.344.
use std::collections::BTreeSet;

use super::{CONTINUE, Error, Records, Result, Sheet, charge, check, formula, strings, word};

struct Definition<'a> {
    scope: Option<usize>,
    name: String,
    tokens: &'a [u8],
}

#[derive(Default)]
pub(super) struct Links<'a> {
    sources: Vec<bool>,
    targets: Vec<(u16, i16, i16)>,
    definitions: Vec<Definition<'a>>,
}

fn builtin(raw: &str) -> Result<String> {
    const BUILTINS: [&str; 14] = [
        "Consolidate_Area",
        "Auto_Open",
        "Auto_Close",
        "Extract",
        "Database",
        "Criteria",
        "Print_Area",
        "Print_Titles",
        "Recorder",
        "Data_Form",
        "Auto_Activate",
        "Auto_Deactivate",
        "Sheet_Title",
        "_FilterDatabase",
    ];
    let index = if let [index] = raw.as_bytes() {
        usize::from(*index)
    } else {
        BUILTINS
            .iter()
            .position(|&name| name.eq_ignore_ascii_case(raw))
            .ok_or(Error::InvalidPackage)?
    };
    if matches!(index, 1 | 2 | 10 | 11) {
        return Err(Error::Unsupported);
    }
    Ok(format!(
        "_xlnm.{}",
        BUILTINS.get(index).ok_or(Error::InvalidPackage)?
    ))
}

fn valid_name(name: &str) -> bool {
    let mut letters = name.chars();
    let start = |c: char| c == '_' || c == '\\' || c.is_alphabetic();
    if !letters.next().is_some_and(start)
        || !letters.all(|c| start(c) || c.is_numeric() || matches!(c, '.' | '?' | '\u{61f}'))
    {
        return false;
    }
    let upper = name.to_ascii_uppercase();
    let row = |s: &str| s.parse::<u32>().is_ok_and(|n| (1..=65536).contains(&n));
    let column = |s: &str| s.parse::<u32>().is_ok_and(|n| (1..=256).contains(&n));
    if matches!(upper.as_str(), "TRUE" | "FALSE")
        || upper
            .strip_prefix('R')
            .and_then(|s| s.split_once('C'))
            .is_some_and(|(r, c)| row(r) && column(c))
        || upper
            .strip_prefix('C')
            .and_then(|s| s.split_once('R'))
            .is_some_and(|(c, r)| row(r) && column(c))
    {
        return false;
    }
    let n = upper.bytes().take_while(u8::is_ascii_uppercase).count();
    !((n == 1 || n == 2 && &upper[..n] <= "IV") && row(&upper[n..]))
}

fn definition(data: &[u8]) -> Result<Definition<'_>> {
    let flags = word(data, 0)?;
    if flags & 0x000e != 0 {
        return Err(Error::Unsupported);
    }
    let size = usize::from(word(data, 4)?);
    let scope = usize::from(word(data, 8)?).checked_sub(1);
    let mut tail = data.get(14..).ok_or(Error::InvalidPackage)?;
    let mut name = strings::characters(&mut tail, usize::from(data[3]))?;
    if flags & 0x20 != 0 {
        name = builtin(&name)?;
    } else {
        check(valid_name(&name))?;
    }
    check(size > 0 && tail.len() >= size)?;
    if tail.len() != size {
        return Err(Error::Unsupported);
    }
    Ok(Definition {
        scope,
        name,
        tokens: tail,
    })
}

fn quoted(name: &str) -> String {
    format!("{}!", eoc_table::formula::quote_sheet(name))
}

impl<'a> Links<'a> {
    pub(super) fn record(
        &mut self,
        kind: u16,
        data: &'a [u8],
        records: &mut Records<'a>,
        remaining: &mut usize,
    ) -> Result<()> {
        match kind {
            0x01ae => {
                let internal = match word(data, 2)? {
                    0x0401 => {
                        check(data.len() == 4)?;
                        true
                    }
                    1 => {
                        let mut rest = &data[4..];
                        let path = strings::characters(&mut rest, 1)?;
                        if path != "\0" && path != " " {
                            return Err(Error::Unsupported);
                        }
                        check(rest.is_empty())?;
                        false
                    }
                    0x3a01 | 2..=255 => return Err(Error::Unsupported),
                    _ => return Err(Error::InvalidPackage),
                };
                charge(remaining, size_of::<bool>())?;
                self.sources.push(internal);
            }
            0x0017 => {
                let count = usize::from(word(data, 0)?);
                charge(remaining, count * size_of::<(u16, i16, i16)>())?;
                let mut tail = &data[2..];
                for _ in 0..count {
                    if tail.is_empty() {
                        let (next, more) = records.read()?;
                        check(next == CONTINUE)?;
                        tail = more;
                    }
                    let source = word(tail, 0)?;
                    let first = word(tail, 2)? as i16;
                    let last = word(tail, 4)? as i16;
                    self.targets.push((source, first, last));
                    tail = &tail[6..];
                }
                check(tail.is_empty())?;
            }
            0x0018 => {
                let entry = definition(data)?;
                charge(remaining, size_of::<Definition>() + entry.name.len())?;
                self.definitions.push(entry);
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn validate(&self, sheets: &[Sheet]) -> Result<()> {
        for &(source, first, last) in &self.targets {
            let internal = *self
                .sources
                .get(usize::from(source))
                .ok_or(Error::InvalidPackage)?;
            check(internal || first == -2 && last == -2)?;
            check((first == -2) == (last == -2))?;
            for at in [first, last] {
                check((-2..0).contains(&at) || (at as usize) < sheets.len())?;
            }
        }
        let mut unique = BTreeSet::new();
        for name in &self.definitions {
            check(name.scope.is_none_or(|i| i < sheets.len()))?;
            check(unique.insert((name.scope, name.name.to_uppercase())))?;
        }
        Ok(())
    }

    pub(super) fn prefix(&self, index: u16, sheets: &[Sheet]) -> Result<String> {
        let &(source, first, last) = self
            .targets
            .get(usize::from(index))
            .ok_or(Error::InvalidPackage)?;
        if !self.sources[usize::from(source)] && first == -2 && last == -2 {
            return Ok(String::new());
        }
        if first < 0 || last < 0 {
            return Err(Error::Unrepresentable);
        }
        let from = &sheets[first as usize].name;
        if first == last {
            Ok(quoted(from))
        } else {
            Ok(quoted(&format!("{}:{}", from, sheets[last as usize].name)))
        }
    }

    pub(super) fn name(&self, index: u32, sheets: &[Sheet]) -> Result<String> {
        let id = index.checked_sub(1).ok_or(Error::InvalidPackage)?;
        let defined = self
            .definitions
            .get(id as usize)
            .ok_or(Error::InvalidPackage)?;
        if let Some(scope) = defined.scope {
            return Ok(quoted(&sheets[scope].name) + &defined.name);
        }
        Ok(defined.name.clone())
    }

    pub(super) fn names(
        &self,
        sheets: &[Sheet],
        remaining: &mut usize,
    ) -> Result<Vec<(Option<usize>, String, String)>> {
        let mut result = Vec::new();
        for entry in &self.definitions {
            let expression = formula::defined(entry.tokens, self, sheets)?;
            charge(
                remaining,
                size_of::<(Option<usize>, String, String)>() + entry.name.len() + expression.len(),
            )?;
            result.push((entry.scope, entry.name.clone(), expression));
        }
        Ok(result)
    }
}
