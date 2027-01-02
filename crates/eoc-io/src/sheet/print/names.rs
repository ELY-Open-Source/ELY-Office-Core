//! Local workbook names for printing, ISO/IEC 29500-1 §§18.2.5 and 18.17.6.5.
use std::borrow::Cow;
use std::collections::BTreeSet;

use eoc_model::{
    DefinedName, DiagnosticKind, Location, Model, Object, ObjectId, PrintArea, SheetPrintSettings,
    Tab,
};
use eoc_table::formula::{self, Binary, Endpoint, ExpressionKind, Target};
use roxmltree::Node;

use super::{child, children, number};
use crate::sheet::{COLUMNS, ROWS, decode_name, reference};
use crate::{Error, Result};

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum Name {
    Areas,
    Titles,
}

const NAMES: [Name; 2] = [Name::Areas, Name::Titles];

impl Name {
    fn key(self) -> &'static str {
        match self {
            Self::Areas => "_xlnm.Print_Area",
            Self::Titles => "_xlnm.Print_Titles",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        NAMES
            .into_iter()
            .find(|kind| kind.key().eq_ignore_ascii_case(raw))
    }

    fn assigned(self, options: &SheetPrintSettings) -> bool {
        match self {
            Self::Areas => !options.areas.is_empty(),
            Self::Titles => options.repeat_rows.is_some() || options.repeat_columns.is_some(),
        }
    }

    fn same(self, a: &SheetPrintSettings, b: &SheetPrintSettings) -> bool {
        match self {
            Self::Areas => a.areas == b.areas,
            Self::Titles => a.repeat_rows == b.repeat_rows && a.repeat_columns == b.repeat_columns,
        }
    }
}

fn options(model: &Model, id: ObjectId) -> Option<&SheetPrintSettings> {
    match model.object(id).ok()? {
        Object::Table(table) => Some(table.print_settings()),
        _ => None,
    }
}

pub(crate) fn owned(model: &Model, scope: Option<ObjectId>, name: &str) -> bool {
    Name::parse(name).is_some_and(|kind| {
        scope
            .and_then(|id| options(model, id))
            .is_some_and(|p| kind.assigned(p))
    })
}

// A comment in simple XML content can split a single reference into several DOM text nodes.
pub(in crate::sheet) fn text<'a>(item: Node<'a, '_>, name: &str) -> Result<Cow<'a, str>> {
    if Name::parse(name).is_none() || item.first_child() == item.last_child() {
        return item.text().map(Cow::Borrowed).ok_or(Error::InvalidXml);
    }
    let mut value = String::new();
    for node in item.children() {
        if node.is_element() {
            return Err(Error::InvalidXml);
        }
        if node.is_text() {
            value.push_str(node.text().ok_or(Error::InvalidXml)?);
        }
    }
    Ok(Cow::Owned(value))
}

pub(in crate::sheet) fn unchanged(before: &Model, after: &Model, id: ObjectId, name: &str) -> bool {
    let Some(kind) = Name::parse(name) else {
        return false;
    };
    options(before, id)
        .zip(options(after, id))
        .is_some_and(|(a, b)| kind.same(a, b))
        && before
            .sheet(id)
            .zip(after.sheet(id))
            .is_some_and(|(a, b)| a.name == b.name)
}

pub(in crate::sheet) fn changed(before: &Model, after: &Model) -> bool {
    let structural = before.order() != after.order();
    before.order().iter().chain(after.order()).any(|&id| {
        let a = options(before, id);
        let b = options(after, id);
        NAMES.into_iter().any(|kind| {
            (a.is_some_and(|p| kind.assigned(p)) || b.is_some_and(|p| kind.assigned(p)))
                && (structural || !unchanged(before, after, id, kind.key()))
        })
    })
}

fn absolute(point: Endpoint) -> bool {
    (point.row.is_none() || point.absolute_row) && (point.column.is_none() || point.absolute_column)
}

fn parse(kind: Name, raw: &str, title: &str, id: ObjectId) -> Option<SheetPrintSettings> {
    let parsed = formula::parse(raw).ok()?;
    if parsed.legacy_array()
        || parsed.nodes().iter().any(|n| {
            !matches!(
                n.kind,
                ExpressionKind::Reference(_)
                    | ExpressionKind::Group(_)
                    | ExpressionKind::Binary {
                        operator: Binary::Union,
                        ..
                    }
            )
        })
    {
        return None;
    }
    let mut result = SheetPrintSettings::default();
    let target = title.to_uppercase();
    for r in parsed.references() {
        if r.workbook.is_some()
            || r.end_sheet.is_some()
            || r.sheet.as_ref()?.to_uppercase() != target
        {
            return None;
        }
        let Target::Cells { first, last } = r.target else {
            return None;
        };
        if !absolute(first) || last.is_some_and(|p| !absolute(p)) {
            return None;
        }
        let range = r.range(id)?;
        let rows = range.first_row..range.first_row + range.row_count;
        let columns = range.first_column..range.first_column + range.column_count;
        match kind {
            Name::Areas => result.areas.push(PrintArea { rows, columns }),
            Name::Titles if first.column.is_none() && result.repeat_rows.is_none() => {
                result.repeat_rows = Some(rows);
            }
            Name::Titles if first.row.is_none() && result.repeat_columns.is_none() => {
                result.repeat_columns = Some(columns);
            }
            _ => return None,
        }
    }
    kind.assigned(&result).then_some(result)
}

pub(in crate::sheet) fn read(
    model: &mut Model,
    scope: Option<ObjectId>,
    name: &str,
    raw: &str,
    remaining: &mut usize,
) -> Result<bool> {
    let (Some(id), Some(kind)) = (scope, Name::parse(name)) else {
        return Ok(false);
    };
    let Some(sheet) = model.sheet(id) else {
        return Ok(false);
    };
    if owned(model, scope, name) {
        return Err(Error::InvalidXml);
    }
    let Some(parsed) = parse(kind, raw, &sheet.name, id) else {
        // Keep dynamic, foreign, and non-absolute names in the ordinary name collection.
        model.report(DiagnosticKind::UnknownLayoutOption, Location::Object(id))?;
        return Ok(false);
    };
    *remaining = remaining
        .checked_sub(std::mem::size_of_val(parsed.areas.as_slice()))
        .ok_or(Error::Limit)?;
    let Object::Table(t) = model.object(id)? else {
        return Err(Error::InvalidPackage);
    };
    let mut table = t.clone();
    let mut settings = table.print_settings().clone();
    match kind {
        Name::Areas => settings.areas = parsed.areas,
        Name::Titles => {
            settings.repeat_rows = parsed.repeat_rows;
            settings.repeat_columns = parsed.repeat_columns;
        }
    }
    table
        .set_print_settings(settings)
        .map_err(|_| Error::InvalidXml)?;
    model.replace(id, Object::Table(table))?;
    Ok(true)
}

fn column(c: u32) -> String {
    let mut label = reference(0, c);
    label.pop();
    label
}

fn rectangle(area: &PrintArea) -> String {
    let rows = &area.rows;
    let cols = &area.columns;
    if *cols == (0..COLUMNS) {
        format!("${}:${}", rows.start + 1, rows.end)
    } else if *rows == (0..ROWS) {
        format!("${}:${}", column(cols.start), column(cols.end - 1))
    } else {
        format!(
            "${}${}:${}${}",
            column(cols.start),
            rows.start + 1,
            column(cols.end - 1),
            rows.end
        )
    }
}

fn expression(kind: Name, settings: &SheetPrintSettings, title: &str) -> Result<String> {
    let mut formula = String::from("=");
    let prefix = formula::quote_sheet(title);
    let mut append = |range: String| -> Result<()> {
        if formula.len() > 1 {
            formula.push(',');
        }
        formula.push_str(&prefix);
        formula.push('!');
        formula.push_str(&range);
        // Limit allocation before the parser checks UTF-16 formula length.
        if formula.len() > 3 * 8192 {
            return Err(Error::Unrepresentable);
        }
        Ok(())
    };
    match kind {
        Name::Areas => {
            for area in &settings.areas {
                append(rectangle(area))?;
            }
        }
        Name::Titles => {
            if let Some(cols) = &settings.repeat_columns {
                append(format!("${}:${}", column(cols.start), column(cols.end - 1)))?;
            }
            if let Some(rows) = &settings.repeat_rows {
                append(format!("${}:${}", rows.start + 1, rows.end))?;
            }
        }
    }
    formula::parse(&formula).map_err(|_| Error::Unrepresentable)?;
    Ok(formula)
}

fn titles(root: Node<'_, '_>) -> Result<Vec<String>> {
    let list = child(root, "sheets")?.ok_or(Error::InvalidXml)?;
    children(list, "sheet")
        .map(|n| decode_name(n.attribute("name").ok_or(Error::InvalidXml)?))
        .collect()
}

pub(in crate::sheet) fn generated(model: &Model, root: Node<'_, '_>) -> Result<Vec<DefinedName>> {
    let names = titles(root)?;
    let mut result = Vec::new();
    let mut budget = crate::MAX_EXPANDED_BYTES;
    for &id in model.order() {
        let at = model.tab_index(id).ok_or(Error::Unrepresentable)?;
        let Some(settings) = options(model, id) else {
            continue;
        };
        for kind in NAMES.into_iter().filter(|k| k.assigned(settings)) {
            if model.defined_name(Some(id), kind.key()).is_some() {
                return Err(Error::Unrepresentable);
            }
            let title = names.get(at).ok_or(Error::Unrepresentable)?;
            let formula = expression(kind, settings, title)?;
            budget = budget
                .checked_sub(formula.len() + size_of::<DefinedName>())
                .ok_or(Error::Limit)?;
            result.push(DefinedName {
                sheet: Some(id),
                name: kind.key().into(),
                formula,
            });
        }
    }
    Ok(result)
}

pub(crate) fn verify(model: &Model, root: Node<'_, '_>) -> Result<()> {
    let names = titles(root)?;
    let mut expected = BTreeSet::new();
    for &id in model.order() {
        if let Some(settings) = options(model, id) {
            for kind in NAMES.into_iter().filter(|k| k.assigned(settings)) {
                expected.insert((id, kind));
            }
        }
    }
    if let Some(list) = child(root, "definedNames")? {
        for item in children(list, "definedName") {
            let Some(index) = item.attribute("localSheetId").map(number).transpose()? else {
                continue;
            };
            let name = decode_name(item.attribute("name").ok_or(Error::InvalidXml)?)?;
            let Some(kind) = Name::parse(&name) else {
                continue;
            };
            let at = index as usize;
            let id = match model.tabs().nth(at) {
                Some(Tab::Sheet(id)) => id,
                Some(Tab::Other(_)) => continue,
                None => return Err(Error::Unrepresentable),
            };
            let title = names.get(at).ok_or(Error::Unrepresentable)?;
            let formula = text(item, &name)?;
            if let Some(written) = parse(kind, &formula, title, id) {
                if !expected.remove(&(id, kind))
                    || model.defined_name(Some(id), &name).is_some()
                    || options(model, id).is_none_or(|s| !kind.same(s, &written))
                {
                    return Err(Error::Unrepresentable);
                }
            } else if model.defined_name(Some(id), &name).is_none() {
                return Err(Error::Unrepresentable);
            }
        }
    }
    if !expected.is_empty() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

pub(in crate::sheet) fn removable(item: Node<'_, '_>) -> bool {
    item.attributes().all(|a| {
        crate::xml::is_space(&a)
            || a.namespace().is_none() && matches!(a.name(), "name" | "localSheetId" | "hidden")
    }) && item.children().all(|n| n.is_text())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_do_not_turn_a_print_rectangle_into_a_single_cell() -> Result<()> {
        let input = "<definedName>Sheet1!$A$1<!--EOC-->:$C$9</definedName>";
        let xml = crate::xml::parse(input)?;
        let item = xml.root_element();
        assert_eq!(text(item, Name::Areas.key())?, "Sheet1!$A$1:$C$9");
        assert!(!removable(item));
        let nested = crate::xml::parse("<definedName>Sheet1!$A$1<ext/>:$C$9</definedName>")?;
        assert_eq!(
            text(nested.root_element(), Name::Areas.key()),
            Err(Error::InvalidXml)
        );
        Ok(())
    }
}
