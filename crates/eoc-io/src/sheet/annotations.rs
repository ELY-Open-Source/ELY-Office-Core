//! Source-bound worksheet rules and sparkline references.
mod copy;
mod differential;
mod native;
mod read;
mod spark;
mod write;

use crate::{Error, Result, xml};
pub(super) use differential::Differentials;
use eoc_model::{
    AnnotationOrigin, CellAddress, CellRange, DiagnosticKind, Location, Model, Object, ObjectId,
    RuleDrawing, RuleKind, RuleSettings, SheetAnnotations, SheetRule, Sparkline, Table,
};
use eoc_table::formula;
use roxmltree::Node;
use std::ops::Range;

use super::typed::{formula_xml, stored_formula};
use super::{area, child, children, reference, region};

const X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
const XM: &str = "http://schemas.microsoft.com/office/excel/2006/main";
// MS-XLSX 2.2.4.12 identifies the payload of each worksheet extension.
// Excel passes over an identifier in other letters, so these are written as it writes them.
const EXTENSIONS: [(&str, &str); 3] = [
    (
        "{78C0D931-6437-407d-A8EE-F0AAD7539E65}",
        "conditionalFormattings",
    ),
    ("{CCE6A557-97BC-4b89-ADB6-D9C93CAAB3DF}", "dataValidations"),
    ("{05C60535-1F16-4fd2-B633-F4F36F0B64E0}", "sparklineGroups"),
];

struct Slot {
    bytes: Range<usize>,
    raw: String,
}

struct Rule<'a, 'i> {
    node: Node<'a, 'i>,
    settings: RuleSettings,
    origin: AnnotationOrigin,
    formulas: Vec<Slot>,
}

struct Scope<'a, 'i> {
    node: Node<'a, 'i>,
    ranges: Slot,
    kind: RuleKind,
    rules: Vec<Rule<'a, 'i>>,
}

struct Line<'a, 'i> {
    node: Node<'a, 'i>,
    value: Sparkline,
    data: Slot,
    target: Slot,
}

#[derive(Default)]
struct Source<'a, 'i> {
    value: SheetAnnotations,
    scopes: Vec<Scope<'a, 'i>>,
    lines: Vec<Line<'a, 'i>>,
    sections: Vec<Range<usize>>,
}

fn table(model: &Model, id: ObjectId) -> Result<&Table> {
    let Object::Table(table) = model.object(id)? else {
        return Err(Error::Unrepresentable);
    };
    Ok(table)
}

fn relative(formula: &str, origin: CellRange, next: CellRange) -> Result<String> {
    if origin.first_row == next.first_row && origin.first_column == next.first_column {
        return Ok(formula.to_owned());
    }
    formula::shift(
        formula,
        i64::from(next.first_row) - i64::from(origin.first_row),
        i64::from(next.first_column) - i64::from(origin.first_column),
    )
    .map_err(|_| Error::Unrepresentable)
}

fn extension(node: Node<'_, '_>) -> Option<&'static str> {
    let uri = node.attribute("uri")?;
    EXTENSIONS
        .iter()
        .find_map(|&(key, name)| uri.eq_ignore_ascii_case(key).then_some(name))
}

/// An extension of a worksheet with the groups of its sparklines.
pub(crate) fn holds_sparklines(ext: Node<'_, '_>) -> bool {
    ext.tag_name().name() == "ext" && extension(ext) == Some("sparklineGroups")
}

pub(super) fn present(sheet: Node<'_, '_>) -> bool {
    sheet.children().filter(Node::is_element).any(|n| {
        let name = n.tag_name().name();
        matches!(name, "conditionalFormatting" | "dataValidations")
            || (matches!(name, "extLst" | "AlternateContent")
                && n.descendants().filter(Node::is_element).any(|x| {
                    extension(x).is_some()
                        || matches!(
                            x.tag_name().name(),
                            "dataValidations" | "conditionalFormatting" | "sparklineGroups"
                        )
                }))
    })
}

pub(super) fn read(
    model: &mut Model,
    id: ObjectId,
    (path, bytes): (&str, Range<usize>),
    sheet: Node<'_, '_>,
    remaining: &mut usize,
    styles: &Differentials,
    complete: bool,
) -> Result<()> {
    let result = read::scan(model, id, sheet, remaining, Some(styles));
    match result {
        Err(Error::Incomplete) if !complete => {
            model.report(DiagnosticKind::UnresolvedDependency, Location::Object(id))?;
        }
        Ok(source) => {
            if !source.value.is_empty() {
                let mut updated = table(model, id)?.clone();
                updated
                    .set_annotations(source.value)
                    .map_err(|_| Error::InvalidXml)?;
                model.replace(id, Object::Table(updated))?;
            }
        }
        Err(Error::Unsupported | Error::Unrepresentable | Error::Incomplete) => {
            // A named or external source may depend on any sheet. Preserve the unchanged package.
            model.report(DiagnosticKind::UnsupportedObject, Location::Document)?;
            model.report(
                DiagnosticKind::UnsupportedObject,
                Location::Source {
                    part: path.into(),
                    bytes,
                    object: Some(id),
                },
            )?;
        }
        Err(error) => return Err(error),
    }
    Ok(())
}

fn verified<'a, 'i>(
    model: &Model,
    id: ObjectId,
    sheet: Node<'a, 'i>,
    styles: Option<&Differentials>,
) -> Result<Source<'a, 'i>> {
    let mut budget = crate::MAX_EXPANDED_BYTES;
    let source = read::scan(model, id, sheet, &mut budget, styles).map_err(|e| match e {
        Error::Limit => Error::Limit,
        _ => Error::Unrepresentable,
    })?;
    let original = table(model, id)?.annotations();
    if original.sparklines != source.value.sparklines
        || original.rules.len() != source.value.rules.len()
        || original
            .rules
            .iter()
            .zip(&source.value.rules)
            .any(|(a, b)| {
                a.origin != b.origin
                    || a.kind != b.kind
                    || a.range != b.range
                    || a.formulas != b.formulas
                    || styles.is_some() && a.settings != b.settings
            })
    {
        return Err(Error::Unrepresentable);
    }
    Ok(source)
}

pub(super) fn renamed(before: &Model, after: &Model, table: &Table) -> bool {
    table.annotations().sparklines.iter().any(|line| {
        let id = line.source.table;
        before.sheet(id).map(|s| &s.name) != after.sheet(id).map(|s| &s.name)
    })
}

fn sheet_names(rule: &SheetRule, mut visit: impl FnMut(&str) -> Result<()>) -> Result<()> {
    for raw in &rule.formulas {
        if !raw.contains('!') {
            continue;
        }
        let formula = formula::parse(raw).map_err(|_| Error::Unrepresentable)?;
        for r in formula.references() {
            if r.workbook.is_some() {
                return Err(Error::Unrepresentable);
            }
            for name in [r.sheet.as_deref(), r.end_sheet.as_deref()]
                .into_iter()
                .flatten()
            {
                visit(name)?;
            }
        }
    }
    Ok(())
}

// A removed or renamed title must not silently bind to another sheet with the former name.
pub(super) fn bindings(before: &Model, after: &Model) -> Result<()> {
    let mut names = std::collections::BTreeMap::<_, std::collections::BTreeSet<String>>::new();
    for &id in before.order() {
        if before.sheet(id).is_none() {
            continue;
        }
        for rule in &table(before, id)?.annotations().rules {
            let origin = rule.origin.ok_or(Error::Unrepresentable)?;
            let previous = names.entry(origin).or_default();
            sheet_names(rule, |name| {
                previous.insert(name.to_uppercase());
                Ok(())
            })?;
        }
    }
    for &id in after.order() {
        if after.sheet(id).is_none() {
            continue;
        }
        for rule in &table(after, id)?.annotations().rules {
            let Some(origin) = rule.origin else {
                sheet_names(rule, |name| {
                    after
                        .sheet_by_name(name)
                        .map(|_| ())
                        .ok_or(Error::Unrepresentable)
                })?;
                continue;
            };
            let original = names.get(&origin).ok_or(Error::Unrepresentable)?;
            sheet_names(rule, |name| {
                let target = after.sheet_by_name(name);
                if original.contains(&name.to_uppercase()) {
                    if target != before.sheet_by_name(name) {
                        return Err(Error::Unrepresentable);
                    }
                } else if target.is_none() {
                    return Err(Error::Unrepresentable);
                }
                Ok(())
            })?;
        }
    }
    Ok(())
}

pub(super) fn convert(
    model: &Model,
    id: ObjectId,
    xml: String,
    styles: &Differentials,
) -> Result<String> {
    let data = table(model, id)?.annotations();
    let mut target = data.clone();
    target.sparklines.clear();
    if target.is_empty() {
        return Ok(xml);
    }
    // A data bar is written anew with the part that completes it.
    let bars: Vec<_> = target.rules.iter().filter(|rule| {
        matches!(&rule.settings, RuleSettings::Drawn(drawn) if matches!(drawn.drawing, RuleDrawing::Bar(_)))
    }).map(|rule| rule.range).collect();
    target
        .rules
        .retain(|rule| !(rule.settings.is_extension() && bars.contains(&rule.range)));
    for rule in &mut target.rules {
        if matches!(rule.settings, RuleSettings::Preserved { .. }) || rule.settings.is_extension() {
            return Err(Error::Unrepresentable);
        }
        sheet_names(rule, |name| {
            model
                .sheet_by_name(name)
                .map(|_| ())
                .ok_or(Error::Unrepresentable)
        })?;
        // Source rule positions belong to a different package and cannot be used as XML donors.
        rule.origin = None;
    }
    let xml = native::add(xml, &target, styles)?;
    write::verify(model, id, &xml, &native::completed(&target), styles)?;
    Ok(xml)
}

pub(super) fn write<'a>(
    before: &Model,
    after: &Model,
    source_id: Option<ObjectId>,
    id: ObjectId,
    xml: String,
    original: impl Fn(ObjectId) -> Result<&'a str>,
    styles: &Differentials,
) -> Result<String> {
    let new = table(after, id)?;
    if let Some(source) = source_id {
        if table(before, source)?.annotations() == new.annotations() && !renamed(before, after, new)
        {
            return Ok(xml);
        }
    } else if new.annotations().is_empty() {
        return Ok(xml);
    }
    xml::blocks::in_frame(xml, |xml| {
        let document = xml::parse(&xml)?;
        let source = match source_id {
            Some(source) => verified(before, source, document.root_element(), Some(styles))?,
            None => Source::default(),
        };
        write::patch(source, before, after, id, &xml, original, styles)
    })
}
