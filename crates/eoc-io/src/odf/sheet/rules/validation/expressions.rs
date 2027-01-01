use std::collections::BTreeMap;

use eoc_model::CellRange;
use eoc_table::formula::{self, Endpoint, ExpressionKind, Target};
use roxmltree::Node;

use super::OF;
use crate::{Error, Result};

/// The sheet titles of the document. A base cell may name a sheet that is not loaded yet.
#[derive(Default)]
pub(in crate::odf::sheet::rules) struct Titles<'a>(BTreeMap<String, &'a str>);

impl<'a> Titles<'a> {
    pub(in crate::odf::sheet::rules) fn new(names: impl Iterator<Item = &'a str>) -> Self {
        let mut titles = Self::default();
        for name in names.filter(|name| !name.is_empty()) {
            titles.0.entry(name.to_uppercase()).or_insert(name);
        }
        titles
    }
}

// ODF Part 3 §§19.468, 19.590. Missing "$" markers on the base do not make it relative.
pub(super) struct Base(Option<(i64, i64)>);

impl Base {
    pub(super) fn new(
        node: Node<'_, '_>,
        ns: &str,
        range: CellRange,
        titles: &Titles<'_>,
    ) -> Result<Self> {
        let Some(raw) = node.attribute((ns, "base-cell-address")) else {
            return Ok(Self(None));
        };
        let (sheet, point) =
            crate::chart::split_sheet(raw, true).map_err(|_| Error::Unrepresentable)?;
        if point.contains(':') {
            return Err(Error::Unrepresentable);
        }
        let title = titles
            .0
            .get(&sheet.to_uppercase())
            .ok_or(Error::Unrepresentable)?;
        let cell = crate::chart::parse_reference(raw, &[(range.table, title)], true)
            .map_err(|_| Error::Unrepresentable)?;
        Ok(Self(Some((
            i64::from(range.first_row) - i64::from(cell.first_row),
            i64::from(range.first_column) - i64::from(cell.first_column),
        ))))
    }

    pub(super) fn formula(&self, source: &str) -> Result<String> {
        let body = source.trim();
        if body.is_empty() || body.starts_with('=') || body.starts_with("of:=") {
            return Err(Error::Unrepresentable);
        }
        let value = formula::from_open_formula(body).map_err(|_| Error::Unrepresentable)?;
        let parsed = formula::parse(&value).map_err(|_| Error::Unrepresentable)?;
        let relative = |p: Endpoint| {
            p.row.is_some() && !p.absolute_row || p.column.is_some() && !p.absolute_column
        };
        for reference in parsed.references() {
            if reference.workbook.is_some() {
                return Err(Error::Unrepresentable);
            }
            if self.0.is_none()
                && let Target::Cells { first, last } = reference.target
                && (relative(first) || last.is_some_and(relative))
            {
                return Err(Error::Unrepresentable);
            }
        }
        let Some((rows, cols)) = self.0 else {
            return Ok(value);
        };
        if rows == 0 && cols == 0 {
            return Ok(value);
        }
        let shifted = parsed
            .shifted(rows, cols)
            .map_err(|_| Error::Unrepresentable)?;
        // Shifting an out-of-bounds cell normally emits #REF!, which cannot serve as the next base.
        if shifted != value
            && formula::parse(&shifted)
                .map_err(|_| Error::Unrepresentable)?
                .references()
                .len()
                != parsed.references().len()
        {
            return Err(Error::Unrepresentable);
        }
        Ok(shifted)
    }

    pub(super) fn list(&self, source: &str) -> Result<String> {
        let parts = arguments(source, false)?;
        if parts.len() == 1 {
            let body = self.formula(parts[0])?;
            let parsed = formula::parse(&body).map_err(|_| Error::Unrepresentable)?;
            if let ExpressionKind::Text(text) = &parsed.nodes()[parsed.root()].kind
                && text.contains(',')
            {
                return Err(Error::Unrepresentable);
            }
            return Ok(body);
        }
        let mut items = Vec::with_capacity(parts.len());
        for part in parts {
            let body = self.formula(part)?;
            let parsed = formula::parse(&body).map_err(|_| Error::Unrepresentable)?;
            let ExpressionKind::Text(text) = &parsed.nodes()[parsed.root()].kind else {
                return Err(Error::Unrepresentable);
            };
            if text.contains(',') {
                return Err(Error::Unrepresentable);
            }
            items.push(text.replace('"', r#""""#));
        }
        let list = format!("=\"{}\"", items.join(","));
        formula::parse(&list).map_err(|_| Error::Unrepresentable)?;
        Ok(list)
    }
}

pub(super) fn body<'a>(node: Node<'_, '_>, raw: &'a str) -> Result<&'a str> {
    let raw = raw.trim();
    let value = if let Some((prefix, rest)) = raw.split_once(':')
        && !prefix.contains(['(', '[', '\'', '"'])
    {
        if node.lookup_namespace_uri(Some(prefix)) != Some(OF) {
            return Err(Error::Unrepresentable);
        }
        rest.trim()
    } else {
        raw
    };
    if value.len() > 128 * 1024 {
        return Err(Error::Unrepresentable);
    }
    Ok(value)
}

// Separators inside nested functions, quoted names, strings, arrays and references belong to OpenFormula.
pub(super) fn arguments(source: &str, pair: bool) -> Result<Vec<&str>> {
    let mut values = Vec::new();
    let mut start = 0;
    let mut quoted = None;
    let mut stack = Vec::new();
    for (index, c) in source.char_indices() {
        if let Some(mark) = quoted {
            if c == mark {
                quoted = None;
            }
            continue;
        }
        match c {
            '\'' | '"' => quoted = Some(c),
            '(' => stack.push(')'),
            '[' => stack.push(']'),
            '{' => stack.push('}'),
            ')' | ']' | '}' => {
                if stack.pop() != Some(c) {
                    return Err(Error::Unrepresentable);
                }
            }
            ';' | ',' if stack.is_empty() && (pair || c == ';') => {
                if values.len() >= 8191 || pair && !values.is_empty() {
                    return Err(Error::Unrepresentable);
                }
                values.push(source[start..index].trim());
                start = index + 1;
            }
            _ => {}
        }
    }
    if !stack.is_empty() || quoted.is_some() || pair && values.len() != 1 {
        return Err(Error::Unrepresentable);
    }
    values.push(source[start..].trim());
    Ok(values)
}

pub(super) fn open(value: &str) -> Result<String> {
    let parsed = formula::parse(value).map_err(|_| Error::Unrepresentable)?;
    if parsed.references().iter().any(|r| r.workbook.is_some()) {
        return Err(Error::Unrepresentable);
    }
    let raw = formula::to_open_formula(value).map_err(|_| Error::Unrepresentable)?;
    Ok(raw
        .strip_prefix("of:=")
        .ok_or(Error::Unrepresentable)?
        .to_owned())
}

pub(super) fn open_list(value: &str) -> Result<String> {
    let parsed = formula::parse(value).map_err(|_| Error::Unrepresentable)?;
    if let ExpressionKind::Text(text) = &parsed.nodes()[parsed.root()].kind {
        return Ok(text
            .split(',')
            .map(|entry| format!("\"{}\"", entry.replace('"', r#""""#)))
            .collect::<Vec<_>>()
            .join(";"));
    }
    open(value)
}
