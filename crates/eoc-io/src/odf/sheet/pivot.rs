//! ODF Part 3 §9.6. A data pilot stores its layout and materialized cells, not source records.
mod encode;
mod fields;
mod groups;
mod write;

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use eoc_model::{
    CellAddress, CellRange, CellValue, DiagnosticKind, Location, Model, Object, ObjectId,
    PivotCache, PivotFunction, PivotLayout, PivotTable, Table,
};
use eoc_table::format::DateSystem;
use roxmltree::Node;

use super::{OFFICE, TABLE, dates};
use crate::{Error, Result, chart};
pub(in crate::odf) use write::{convert, write};

const LIST: &str = "data-pilot-tables";
const PILOT: &str = "data-pilot-table";
const FIELD: &str = "data-pilot-field";
const LEVEL: &str = "data-pilot-level";
const GROUPS: &str = "data-pilot-groups";
const SOURCE: &str = "source-cell-range";
const FUNCTIONS: [(PivotFunction, &str); 11] = [
    (PivotFunction::Sum, "sum"),
    (PivotFunction::Count, "count"),
    (PivotFunction::CountNumbers, "countnums"),
    (PivotFunction::Average, "average"),
    (PivotFunction::Min, "min"),
    (PivotFunction::Max, "max"),
    (PivotFunction::Product, "product"),
    (PivotFunction::StdDev, "stdev"),
    (PivotFunction::StdDevP, "stdevp"),
    (PivotFunction::Variance, "var"),
    (PivotFunction::VarianceP, "varp"),
];

fn one<'a, 'i>(node: Node<'a, 'i>, key: &str) -> Result<Option<Node<'a, 'i>>> {
    let mut entries = node.children().filter(|n| n.has_tag_name((TABLE, key)));
    let first = entries.next();
    if entries.next().is_some() {
        return Err(Error::InvalidXml);
    }
    Ok(first)
}

fn attr<'a>(node: Node<'a, '_>, key: &str) -> Result<&'a str> {
    node.attribute((TABLE, key)).ok_or(Error::InvalidXml)
}

fn flag(node: Node<'_, '_>, key: &str, default: bool) -> Result<bool> {
    match node.attribute((TABLE, key)) {
        None => Ok(default),
        Some("true" | "1") => Ok(true),
        Some("false" | "0") => Ok(false),
        _ => Err(Error::InvalidXml),
    }
}

fn known(node: Node<'_, '_>, attrs: &[&str], children: &[&str]) -> Result<()> {
    if node
        .attributes()
        .any(|a| a.namespace() != Some(TABLE) || !attrs.contains(&a.name()))
        || node.children().any(|n| {
            if n.is_element() {
                n.tag_name().namespace() != Some(TABLE) || !children.contains(&n.tag_name().name())
            } else {
                !n.is_text() || n.text().is_none_or(|s| !s.trim().is_empty())
            }
        })
    {
        return Err(Error::Unsupported);
    }
    Ok(())
}

fn spend(budget: &mut usize, n: usize) -> Result<()> {
    *budget = budget.checked_sub(n).ok_or(Error::Limit)?;
    Ok(())
}

fn sheet(model: &Model, id: ObjectId) -> Result<&Table> {
    let Object::Table(table) = model.object(id)? else {
        return Err(Error::InvalidRange);
    };
    Ok(table)
}

fn anchor(range: CellRange) -> CellAddress {
    CellAddress {
        table: range.table,
        row: range.first_row,
        column: range.first_column,
    }
}

fn headings(table: &Table, source: CellRange, budget: &mut usize) -> Result<PivotCache> {
    let mut fields = Vec::new();
    for column in 0..source.column_count {
        let s = match table.value(source.first_row, source.first_column + column) {
            CellValue::Text(s) => s,
            CellValue::Boolean(b) => (if b { "TRUE" } else { "FALSE" }).into(),
            CellValue::Number(n) if n.is_finite() => n.to_string(),
            _ => return Err(Error::Unsupported),
        };
        spend(budget, size_of::<String>() + s.len())?;
        fields.push(s);
    }
    PivotCache::unavailable(fields).map_err(|_| Error::Unsupported)
}

struct Book<'a> {
    model: &'a Model,
    sheets: Vec<(ObjectId, &'a str)>,
    system: DateSystem,
    legacy: bool,
}

impl<'a> Book<'a> {
    fn new(model: &'a Model, body: Node<'_, '_>) -> Result<Self> {
        let root = body.document().root_element();
        let sheets = model
            .order()
            .iter()
            .filter_map(|&id| model.sheet(id).map(|s| (id, s.name.as_str())))
            .collect();
        Ok(Self {
            model,
            sheets,
            system: dates::epoch(root)?,
            legacy: root.attribute((OFFICE, "version")) == Some("1.2"),
        })
    }

    fn range(&self, value: &str) -> Result<CellRange> {
        let (name, _) = chart::split_sheet(value, true)?;
        if !self.sheets.iter().any(|(_, title)| *title == name) {
            return Err(Error::Incomplete);
        }
        let area = chart::parse_reference(value, &self.sheets, true)?;
        if !area.fits(sheet(self.model, area.table)?) {
            return Err(Error::InvalidRange);
        }
        Ok(area)
    }

    fn read(
        &self,
        node: Node<'_, '_>,
        output: CellRange,
        budget: &mut usize,
    ) -> Result<PivotTable> {
        known(
            node,
            &[
                "name",
                "application-data",
                "target-range-address",
                "grand-total",
                "buttons",
                "ignore-empty-rows",
                "identify-categories",
                "show-filter-button",
                "drill-down-on-double-click",
            ],
            &[SOURCE, FIELD],
        )?;
        if flag(node, "ignore-empty-rows", false)? || flag(node, "identify-categories", false)? {
            return Err(Error::Unsupported);
        }
        spend(budget, node.range().len())?;
        let origin = one(node, SOURCE)?.ok_or(Error::Unsupported)?;
        known(origin, &["cell-range-address"], &[])?;
        let source = self.range(attr(origin, "cell-range-address")?)?;
        let table = sheet(self.model, source.table)?;
        let cache = headings(table, source, budget)?;
        let mut layout = PivotLayout::new(attr(node, "name")?, source, anchor(output));
        let totals = node.attribute((TABLE, "grand-total")).unwrap_or("both");
        if !matches!(totals, "row" | "column" | "both" | "none") {
            return Err(Error::InvalidXml);
        }
        layout.row_grand_totals = matches!(totals, "both" | "row");
        layout.column_grand_totals = matches!(totals, "both" | "column");
        fields::read(self, node, output, &cache, &mut layout, budget)?;
        layout.validate().map_err(|_| Error::Unsupported)?;
        // The filters may be wider than a table without column fields.
        let body_columns = if layout.columns.is_empty() && !layout.tight {
            let (_, labels) = layout.plain_headings();
            let columns = labels + layout.values.len() as u32;
            columns.clamp(1, output.column_count)
        } else {
            output.column_count
        };
        Ok(PivotTable {
            layout,
            output,
            body_columns,
            cache: Arc::new(cache),
        })
    }
}

pub(in crate::odf) fn read(
    body: Node<'_, '_>,
    model: &mut Model,
    loaded: &[ObjectId],
    remaining: &mut usize,
) -> Result<()> {
    let Some(list) = one(body, LIST)? else {
        return Ok(());
    };
    let book = Book::new(model, body)?;
    let mut reports = BTreeMap::<_, Vec<_>>::new();
    let mut diagnostics = Vec::new();
    let mut names = HashSet::new();
    for node in list.children().filter(|n| n.has_tag_name((TABLE, PILOT))) {
        let target = attr(node, "target-range-address")?;
        let area = match book.range(target) {
            Ok(range) => range,
            Err(Error::Incomplete) => continue,
            Err(e) => return Err(e),
        };
        if !names.insert(attr(node, "name")?.to_lowercase()) {
            return Err(Error::InvalidXml);
        }
        if !loaded.contains(&area.table) {
            continue;
        }
        match book.read(node, area, remaining) {
            Ok(report) => reports.entry(area.table).or_default().push(report),
            Err(Error::Unsupported) => diagnostics.push((DiagnosticKind::UnsupportedObject, area)),
            Err(Error::Incomplete) => {
                diagnostics.push((DiagnosticKind::UnresolvedDependency, area))
            }
            Err(e) => return Err(e),
        }
    }
    for (kind, range) in diagnostics {
        model.report(kind, Location::Cells(range))?;
    }
    for (id, pivots) in reports {
        let mut next = sheet(model, id)?.clone();
        next.set_pivots(pivots)?;
        model.replace(id, Object::Table(next))?;
    }
    Ok(())
}
