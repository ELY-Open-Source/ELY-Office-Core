//! ODF 1.2 Part 1 §19.910.3 and ODF 1.3/1.4 Part 3 §19.916.3 identify the local data source.
mod restyle;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::sync::Arc;

use eoc_model::{
    Cell, CellAddress, CellRange, Chart, ChartKind, DiagnosticKind, Document, Location, Model,
    Object, ObjectId, Snapshot, Table,
};
use roxmltree::Node;

use super::cache::{COLUMN_REPEAT, ROW_REPEAT, cells};
use super::look::styles;
use super::plain::plain;
use super::{CHART, Plot, check, lost, read, required, rules, single, turn, write as encode};
use crate::chart::{Notes, odf_reference, parse_reference};
use crate::odf::{OFFICE, SVG, TABLE, TEXT, XLINK, paragraph, read_text, set_text, sheet};
use crate::sheet::{COLUMNS, ROWS, region};
use crate::xml::{Edits, escape, parse};
use crate::{Error, MAX_EXPANDED_BYTES, OdfVersion, Result};

struct Source<'a, 'i> {
    chart: Node<'a, 'i>,
    plot: Node<'a, 'i>,
    table: Node<'a, 'i>,
    name: &'a str,
    version: OdfVersion,
}

impl<'a, 'i> Source<'a, 'i> {
    fn new(root: Node<'a, 'i>) -> Result<Self> {
        let version = read::version(root)?;
        let body = required(root, OFFICE, "body")?;
        let object = required(body, OFFICE, "chart")?;
        let chart = required(object, CHART, "chart")?;
        if !matches!(chart.attribute((XLINK, "href")), None | Some("."))
            || body
                .children()
                .filter(Node::is_element)
                .any(|n| n != object)
            || object
                .children()
                .filter(Node::is_element)
                .any(|n| n != chart)
        {
            return Err(Error::Unsupported);
        }
        let plot = required(chart, CHART, "plot-area")?;
        let table = required(chart, TABLE, "table")?;
        let name = table
            .attribute((TABLE, "name"))
            .filter(|s| !s.is_empty())
            .ok_or(Error::InvalidXml)?;
        Ok(Self {
            chart,
            plot,
            table,
            name,
            version,
        })
    }

    fn bind(&self, sheet: ObjectId, table: &Table, notes: &Notes) -> Result<Chart> {
        let sheets = [(sheet, self.name)];
        let mut chart = read::read_source(self.chart.document(), &sheets, false, notes)?;
        let labels = self
            .plot
            .attribute((CHART, "data-source-has-labels"))
            .unwrap_or("none");
        if !matches!(labels, "none" | "row" | "column" | "both") {
            return Err(Error::InvalidXml);
        }
        if let Some(text) = self.plot.attribute((TABLE, "cell-range-address")) {
            check_range(parse_reference(text, &sheets, true)?, table)?;
        }
        let mut budget = MAX_EXPANDED_BYTES;
        for series in &mut chart.series {
            check_range(series.values.ok_or(Error::InvalidRange)?, table)?;
            if let Some(range) = series.categories {
                check_range(range, table)?;
            } else if matches!(labels, "column" | "both") {
                return Err(Error::Unsupported);
            }
            // Only an explicit label address binds a series name to a local cell.
            if let Some(addr) = series.name_cell {
                check_range(cell_range(addr), table)?;
                if let Some(cell) = table.cell(addr.row, addr.column) {
                    budget = budget.checked_sub(cell.text.len()).ok_or(Error::Limit)?;
                    series.name.clone_from(&cell.text);
                }
            } else if matches!(labels, "row" | "both") {
                return Err(Error::Unsupported);
            }
        }
        Ok(chart)
    }
}

fn cell_range(cell: CellAddress) -> CellRange {
    region(
        cell.table,
        cell.row..cell.row + 1,
        cell.column..cell.column + 1,
    )
}

fn check_range(range: CellRange, table: &Table) -> Result<()> {
    if range
        .first_row
        .checked_add(range.row_count)
        .is_none_or(|n| n > table.rows())
        || range
            .first_column
            .checked_add(range.column_count)
            .is_none_or(|n| n > table.columns())
    {
        return Err(Error::InvalidRange);
    }
    Ok(())
}

fn rows<'a, 'i>(table: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    table
        .descendants()
        .filter(|n| n.has_tag_name((TABLE, "table-row")))
}

fn check_group(node: Node<'_, '_>, allowed: &[&str]) -> Result<()> {
    if node.children().filter(Node::is_element).any(|child| {
        child.tag_name().namespace() != Some(TABLE) || !allowed.contains(&child.tag_name().name())
    }) {
        return Err(Error::Unsupported);
    }
    Ok(())
}

fn dimensions(table: Node<'_, '_>) -> Result<(u32, u32)> {
    check_group(
        table,
        &[
            "table-header-columns",
            "table-columns",
            "table-column",
            "table-header-rows",
            "table-rows",
            "table-row",
        ],
    )?;
    for child in table.children().filter(Node::is_element) {
        match child.tag_name().name() {
            "table-header-columns" | "table-columns" => check_group(child, &["table-column"])?,
            "table-header-rows" | "table-rows" => check_group(child, &["table-row"])?,
            _ => {}
        }
    }
    let mut height = 0;
    let mut width = 0;
    for n in table.descendants().filter(Node::is_element) {
        for key in ["protected", "protect"] {
            match n.attribute((TABLE, key)).map(str::trim) {
                None | Some("0" | "false") => {}
                Some("1" | "true") => return Err(Error::Unsupported),
                _ => return Err(Error::InvalidXml),
            }
        }
        if n.has_attribute((TABLE, "formula")) || n.has_attribute((TABLE, "protection-key")) {
            return Err(Error::Unsupported);
        }
        match (n.tag_name().namespace(), n.tag_name().name()) {
            (Some(TABLE), "table-column") => {
                if n.first_element_child().is_some() {
                    return Err(Error::Unsupported);
                }
                sheet::extent(n, COLUMN_REPEAT, &mut width, COLUMNS)?;
            }
            (Some(TABLE), "table-cell") => {
                if n.attributes()
                    .any(|a| a.namespace() == Some(TABLE) && a.name().ends_with("-spanned"))
                    || n.children()
                        .filter(Node::is_element)
                        .any(|p| !p.has_tag_name((TEXT, "p")))
                    || n.children()
                        .filter(Node::is_text)
                        .any(|t| t.text().is_some_and(|s| !s.trim().is_empty()))
                {
                    return Err(Error::Unsupported);
                }
            }
            (
                Some(TABLE),
                "table-row"
                | "table-rows"
                | "table-header-rows"
                | "table-columns"
                | "table-header-columns",
            ) => {}
            (Some(TEXT), "p" | "span") => {
                if n.children().filter(Node::is_element).any(|child| {
                    child.tag_name().namespace() != Some(TEXT)
                        || !matches!(child.tag_name().name(), "span" | "s" | "tab" | "line-break")
                }) {
                    return Err(Error::Unsupported);
                }
            }
            (Some(TEXT), "s" | "tab" | "line-break") if !n.has_children() => {}
            _ if n == table => {}
            _ => return Err(Error::Unsupported),
        }
    }
    for row in rows(table) {
        sheet::extent(row, ROW_REPEAT, &mut height, ROWS)?;
        let cells = cells(row)?;
        width = width.max(cells.last().map_or(0, |(span, _)| span.end));
    }
    if height == 0 || width == 0 {
        return Err(Error::InvalidRange);
    }
    Ok((height, width))
}

fn numeric(text: &str) -> bool {
    text.trim().parse::<f64>().is_ok_and(f64::is_finite)
}

fn value(cell: Node<'_, '_>, limit: usize) -> Result<Option<String>> {
    let kind = cell.attribute((OFFICE, "value-type"));
    let p = single(cell, TEXT, "p")?;
    let (key, attr) = match kind {
        Some("float") => {
            let n = cell.attribute((OFFICE, "value")).ok_or(Error::InvalidXml)?;
            if !numeric(n) {
                return Err(Error::InvalidXml);
            }
            ("value", Some(n))
        }
        None | Some("string") => ("string-value", cell.attribute((OFFICE, "string-value"))),
        _ => return Err(Error::Unsupported),
    };
    if cell
        .attributes()
        .any(|a| a.namespace() == Some(OFFICE) && a.name() != "value-type" && a.name() != key)
    {
        return Err(Error::Unsupported);
    }
    let text = if let Some(raw) = attr {
        if raw.len() > limit {
            return Err(Error::Limit);
        }
        raw.to_owned()
    } else if let Some(p) = p {
        read_text(p, limit)?
    } else {
        String::new()
    };
    if text.is_empty() && kind.is_none() && attr.is_none() {
        return Ok(None);
    }
    if text.starts_with('=') {
        return Err(Error::Unsupported);
    }
    Ok(Some(text))
}

fn read_table(node: Node<'_, '_>) -> Result<Table> {
    let (height, width) = dimensions(node)?;
    let mut table = Table::new(height, width)?;
    let mut next = 0;
    let mut budget = MAX_EXPANDED_BYTES;
    for row in rows(node) {
        let vertical = sheet::extent(row, ROW_REPEAT, &mut next, ROWS)?;
        for (columns, cell) in cells(row)? {
            let count = vertical
                .len()
                .checked_mul(columns.len())
                .ok_or(Error::Limit)?;
            let limit = (budget / count).saturating_sub(size_of::<Cell>());
            let Some(text) = value(cell, limit)? else {
                continue;
            };
            let bytes = (text.len() + size_of::<Cell>())
                .checked_mul(count)
                .ok_or(Error::Limit)?;
            budget = budget.checked_sub(bytes).ok_or(Error::Limit)?;
            for r in vertical.clone() {
                for c in columns.clone() {
                    table.set(
                        r,
                        c,
                        Cell {
                            text: text.clone(),
                            ..Cell::default()
                        },
                    )?;
                }
            }
        }
    }
    Ok(table)
}

/// With the name of its part, the document reports the places that lack some settings.
pub(crate) fn open(xml: &str, part: Option<&str>, notes: &Notes) -> Result<(Document, ObjectId)> {
    let tree = parse(xml)?;
    let source = Source::new(tree.root_element())?;
    let mut model = Model::default();
    let sheet = model.insert(Object::Table(read_table(source.table)?))?;
    let Object::Table(table) = model.object(sheet)? else {
        return Err(Error::InvalidPackage);
    };
    let chart = source.bind(sheet, table, notes)?;
    let id = model.insert(Object::Chart(chart))?;
    model.limit_charts(rules(source.version));
    if let Some(part) = part {
        let part: Arc<str> = part.into();
        for bytes in notes.visible() {
            let place = Location::Source {
                part: part.clone(),
                bytes,
                object: Some(id),
            };
            model.report(DiagnosticKind::UnknownLayoutOption, place)?;
        }
    }
    let document = Document::new(model)?;
    document.snapshot()?.chart_data(id)?;
    Ok((document, id))
}

fn attributes(
    node: Node<'_, '_>,
    namespace: &str,
    updates: &[(&str, Option<&str>)],
    edits: &mut Edits,
) -> Result<()> {
    let mut addition = String::new();
    for &(name, value) in updates {
        let attr = node.attribute_node((namespace, name));
        if attr.map(|a| a.value()) == value {
            continue;
        }
        match (attr, value) {
            (Some(a), Some(v)) => edits.replace(a.range_value(), escape(v)?),
            (Some(a), None) => edits.replace(a.range(), String::new()),
            (None, Some(v)) => {
                let prefix = node
                    .lookup_prefix(namespace)
                    .ok_or(Error::Unrepresentable)?;
                addition.push_str(&format!(r#" {prefix}:{name}="{}""#, escape(v)?));
            }
            (None, None) => {}
        }
    }
    if !addition.is_empty() {
        let span = node.range();
        let pos = span.start
            + node.document().input_text()[span]
                .find([' ', '\n', '\r', '\t', '>', '/'])
                .ok_or(Error::InvalidXml)?;
        edits.replace(pos..pos, addition);
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Update<'a> {
    text: Option<&'a str>,
    number: bool,
}

type Changes<'a> = BTreeMap<u32, BTreeMap<u32, Update<'a>>>;

fn changes<'a>(old: &Table, new: &'a Table, chart: &Chart) -> Result<Changes<'a>> {
    if old.rows() != new.rows() || old.columns() != new.columns() {
        return Err(Error::Unrepresentable);
    }
    let mut changed = Changes::new();
    let mut remaining = MAX_EXPANDED_BYTES;
    for ((r, c), cell) in new.cells() {
        if cell.style.is_some()
            || cell.row_span != 1
            || cell.column_span != 1
            || cell.text.starts_with('=')
        {
            return Err(Error::Unrepresentable);
        }
        remaining = remaining
            .checked_sub(cell.text.len() + size_of::<Cell>())
            .ok_or(Error::Limit)?;
        if old.cell(r, c) != Some(cell) {
            changed.entry(r).or_default().insert(
                c,
                Update {
                    text: Some(&cell.text),
                    number: false,
                },
            );
        }
    }
    for ((r, c), _) in old.cells() {
        if new.cell(r, c).is_none() {
            changed.entry(r).or_default().insert(
                c,
                Update {
                    text: None,
                    number: false,
                },
            );
        }
    }
    for item in &chart.series {
        let x = item.categories.filter(|_| item.kind == ChartKind::Scatter);
        for range in [item.values, x].into_iter().flatten() {
            let rows = range.first_row..range.first_row + range.row_count;
            let cols = range.first_column..range.first_column + range.column_count;
            for (_, row) in changed.range_mut(rows) {
                for (_, update) in row.range_mut(cols.clone()) {
                    update.number = true;
                }
            }
        }
    }
    Ok(changed)
}

fn patch_cell(node: Node<'_, '_>, update: Update<'_>, edits: &mut Edits) -> Result<()> {
    let was_float = node.attribute((OFFICE, "value-type")) == Some("float");
    let number = update
        .text
        .is_some_and(|s| !s.is_empty() && (update.number || was_float && numeric(s)));
    if !was_float && !number {
        return sheet::edit_cell(node, update.text, edits);
    }
    let kind = update.text.map(|_| if number { "float" } else { "string" });
    let value = update.text.filter(|_| number);
    attributes(
        node,
        OFFICE,
        &[
            ("value-type", kind),
            ("value", value),
            ("string-value", None),
        ],
        edits,
    )?;
    if let Some(p) = single(node, TEXT, "p")? {
        set_text(p, update.text.unwrap_or_default(), edits)?;
    } else if let Some(text) = update.text {
        edits.append(node, paragraph(text)?)?;
    }
    Ok(())
}

fn patch_row(
    row: Node<'_, '_>,
    updates: &BTreeMap<u32, Update<'_>>,
    edits: &mut Edits,
) -> Result<()> {
    let mut next = 0;
    for (span, cell) in cells(row)? {
        next = span.end;
        sheet::split(
            cell,
            COLUMN_REPEAT,
            span,
            updates,
            edits,
            |update, edits| patch_cell(cell, *update, edits),
        )?;
    }
    let mut tail = String::new();
    for (&col, update) in updates.range(next..) {
        if col > next {
            let gap = col - next;
            tail.push_str(&format!(
                r#"<table:table-cell xmlns:table="{TABLE}" table:number-columns-repeated="{gap}"/>"#
            ));
        }
        let text = update.text.ok_or(Error::Unrepresentable)?;
        let attrs = if update.number && !text.is_empty() {
            format!(
                r#"office:value-type="float" office:value="{}""#,
                escape(text)?
            )
        } else {
            r#"office:value-type="string""#.into()
        };
        let p = paragraph(text)?;
        tail.push_str(&format!(r#"<table:table-cell xmlns:table="{TABLE}" xmlns:office="{OFFICE}" {attrs}>{p}</table:table-cell>"#));
        if tail.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        next = col + 1;
    }
    if !tail.is_empty() {
        edits.append(row, tail)?;
    }
    Ok(())
}

fn patch_table(table: Node<'_, '_>, updates: &Changes<'_>, edits: &mut Edits) -> Result<()> {
    if updates.is_empty() {
        return Ok(());
    }
    let mut next = 0;
    for row in rows(table) {
        let span = sheet::extent(row, ROW_REPEAT, &mut next, ROWS)?;
        sheet::split(row, ROW_REPEAT, span, updates, edits, |changed, edits| {
            patch_row(row, changed, edits)
        })?;
    }
    Ok(())
}

fn insert_first(parent: Node<'_, '_>, xml: String, edits: &mut Edits) -> Result<()> {
    if let Some(first) = parent.first_element_child() {
        let at = first.range().start;
        edits.replace(at..at, xml);
        Ok(())
    } else {
        edits.append(parent, xml)
    }
}

fn title_xml(value: &str, style: &str) -> Result<String> {
    let p = paragraph(value)?;
    Ok(format!(
        r#"<chart:title xmlns:chart="{CHART}"{style}>{p}</chart:title>"#
    ))
}

/// `style` names the formatting of a title that is not there yet.
fn title(node: Node<'_, '_>, [old, new]: [&str; 2], style: &str, edits: &mut Edits) -> Result<()> {
    if old == new {
        return Ok(());
    }
    if let Some(title) = single(node, CHART, "title")? {
        return match single(title, TEXT, "p")? {
            Some(p) => set_text(p, new, edits),
            None => edits.append(title, paragraph(new)?),
        };
    }
    insert_first(node, title_xml(new, style)?, edits)
}

fn remove_simple(node: Node<'_, '_>, namespace: &str, key: &str, edits: &mut Edits) -> Result<()> {
    if node
        .attributes()
        .any(|a| a.namespace() != Some(namespace) || a.name() != key)
        || node
            .children()
            .any(|n| !n.is_text() || n.text().is_some_and(|t| !t.trim().is_empty()))
    {
        return Err(Error::Unrepresentable);
    }
    edits.replace(node.range(), String::new());
    Ok(())
}

fn reference_xml(key: &str, address: &str) -> String {
    format!(
        r#"<chart:{key} xmlns:chart="{CHART}" xmlns:table="{TABLE}" table:cell-range-address="{address}"/>"#
    )
}

fn reference_node(
    parent: Node<'_, '_>,
    key: &str,
    sheets: &[(ObjectId, &str)],
    range: Option<CellRange>,
    edits: &mut Edits,
) -> Result<()> {
    let existing = single(parent, CHART, key)?;
    let Some(range) = range else {
        if let Some(node) = existing {
            remove_simple(node, TABLE, "cell-range-address", edits)?;
        }
        return Ok(());
    };
    let address = encode::address(range, sheets)?;
    if let Some(node) = existing {
        let attr = node
            .attribute_node((TABLE, "cell-range-address"))
            .ok_or(Error::Unrepresentable)?;
        edits.replace(attr.range_value(), address);
    } else {
        let xml = reference_xml(key, &address);
        if key == "domain" {
            insert_first(parent, xml, edits)?;
        } else if let Some(grid) = parent.children().find(|n| n.has_tag_name((CHART, "grid"))) {
            let at = grid.range().start;
            edits.replace(at..at, xml);
        } else {
            edits.append(parent, xml)?;
        }
    }
    Ok(())
}

fn set_class(node: Node<'_, '_>, class: &str, edits: &mut Edits) -> Result<()> {
    let prefix = node.lookup_prefix(CHART).ok_or(Error::Unrepresentable)?;
    let name = format!("{prefix}:{class}");
    attributes(node, CHART, &[("class", Some(&name))], edits)
}

const LEGEND_PLACE: [&str; 4] = ["x", "y", "width", "height"];

/// A legend whose settings are all known goes as a whole.
fn remove_legend(node: Node<'_, '_>, edits: &mut Edits) -> Result<()> {
    let known = |a: roxmltree::Attribute<'_, '_>| match a.namespace() {
        Some(CHART) => matches!(a.name(), "legend-position" | "legend-align" | "style-name"),
        Some(SVG) => LEGEND_PLACE.contains(&a.name()),
        _ => false,
    };
    if !node.attributes().all(known) || node.first_element_child().is_some() {
        return Err(Error::Unrepresentable);
    }
    edits.replace(node.range(), String::new());
    Ok(())
}

impl Source<'_, '_> {
    fn patch_axes(
        &self,
        sheet: ObjectId,
        (old, chart): (&Chart, &Chart),
        names: &encode::Names<'_>,
        edits: &mut Edits,
    ) -> Result<()> {
        let before = Plot::from_chart(old, self.version).map_err(|_| Error::Unsupported)?;
        let after = Plot::from_chart(chart, self.version).map_err(|loss| lost(sheet, loss))?;
        if before.horizontal != after.horizontal {
            return Err(Error::Unrepresentable);
        }
        let axes = || {
            self.plot
                .children()
                .filter(|n| n.has_tag_name((CHART, "axis")))
                .filter(|n| n.attribute((CHART, "dimension")) != Some("z"))
        };
        let shared = axes()
            .filter(|n| n.attribute((CHART, "dimension")) == Some("x"))
            .count()
            == 1;
        let mut counts = [0; 2];
        for node in axes() {
            let x = node.attribute((CHART, "dimension")) == Some("x");
            let count = &mut counts[usize::from(!x)];
            let index = *count;
            *count += 1;
            let key = format!("T{}{}", if x { "X" } else { "Y" }, ["", "2"][index.min(1)]);
            let style = names.style(&key);
            let (a, b) = if index == 0 {
                (&old.primary, &chart.primary)
            } else {
                (&old.secondary, &chart.secondary)
            };
            let (old_x, old_y) = encode::logical(a, before.horizontal);
            let (new_x, new_y) = encode::logical(b, before.horizontal);
            if x {
                let categories = |plot: &Plot| {
                    if shared {
                        plot.categories[0].or(plot.categories[1])
                    } else {
                        plot.categories[index]
                    }
                };
                let sheets = [(sheet, self.name)];
                let next = categories(&after);
                if node.first_element_child().is_none()
                    && !new_x.title.is_empty()
                    && let Some(range) = next
                {
                    let mut xml = title_xml(&new_x.title, &style)?;
                    xml.push_str(&reference_xml(
                        "categories",
                        &encode::address(range, &sheets)?,
                    ));
                    edits.append(node, xml)?;
                    continue;
                }
                title(node, [&old_x.title, &new_x.title], &style, edits)?;
                if categories(&before) != next {
                    reference_node(node, "categories", &sheets, next, edits)?;
                }
            } else {
                title(node, [&old_y.title, &new_y.title], &style, edits)?;
            }
        }
        Ok(())
    }

    fn patch_series(
        &self,
        sheet: ObjectId,
        (old, chart): (&Chart, &Chart),
        edits: &mut Edits,
    ) -> Result<()> {
        let sheets = [(sheet, self.name)];
        let class_changed = old.series[0].kind != chart.series[0].kind;
        if class_changed {
            set_class(self.chart, encode::whole(chart.series[0].kind), edits)?;
        }
        let nodes = self
            .plot
            .children()
            .filter(|n| n.has_tag_name((CHART, "series")));
        let mut previous_domain = None;
        for ((node, a), b) in nodes.zip(&old.series).zip(&chart.series) {
            if a.kind != b.kind || class_changed && !node.has_attribute((CHART, "class")) {
                set_class(node, encode::class(b.kind), edits)?;
            }
            if a.values != b.values {
                let attr = node
                    .attribute_node((CHART, "values-cell-range-address"))
                    .ok_or(Error::Unrepresentable)?;
                edits.replace(
                    attr.range_value(),
                    encode::address(b.values.ok_or(Error::Unrepresentable)?, &sheets)?,
                );
            }
            if a.name_cell != b.name_cell {
                let name = b
                    .name_cell
                    .map(|cell| odf_reference(cell_range(cell), &sheets))
                    .transpose()?;
                attributes(
                    node,
                    CHART,
                    &[("label-cell-address", name.as_deref())],
                    edits,
                )?;
            }
            let explicit = single(node, CHART, "domain")?.is_some();
            if b.kind == ChartKind::Scatter {
                if (explicit && a.categories != b.categories)
                    || (!explicit && previous_domain != b.categories)
                {
                    reference_node(node, "domain", &sheets, b.categories, edits)?;
                }
                previous_domain = b.categories;
            } else if explicit {
                reference_node(node, "domain", &sheets, None, edits)?;
            }
        }
        Ok(())
    }

    fn patch_title(
        &self,
        (old, new): (&Chart, &Chart),
        style: &str,
        edits: &mut Edits,
    ) -> Result<()> {
        match (old.look.title.automatic, new.look.title.automatic) {
            (false, false) => title(self.chart, [&old.title, &new.title], style, edits),
            (true, true) => Ok(()),
            (false, true) => match single(self.chart, CHART, "title")? {
                Some(node) => {
                    edits.replace(required(node, TEXT, "p")?.range(), String::new());
                    Ok(())
                }
                None => insert_first(self.chart, encode::automatic_title(style), edits),
            },
            (true, false) if new.title.is_empty() => {
                let node = required(self.chart, CHART, "title")?;
                edits.replace(node.range(), String::new());
                Ok(())
            }
            (true, false) => title(self.chart, ["", &new.title], style, edits),
        }
    }

    fn patch_chart(
        &self,
        sheet: ObjectId,
        (old, chart): (&Chart, &Chart),
        names: &encode::Names<'_>,
        edits: &mut Edits,
    ) -> Result<()> {
        if old.series.len() != chart.series.len() {
            return Err(Error::Unrepresentable);
        }
        self.patch_title((old, chart), &names.style("T"), edits)?;
        if old.legend != chart.legend {
            match (
                single(self.chart, CHART, "legend")?,
                chart.legend.map(encode::position),
            ) {
                (Some(node), Some(pos)) => {
                    attributes(node, CHART, &[("legend-position", Some(pos))], edits)?;
                    // A stored place would keep the legend where it was.
                    let place = LEGEND_PLACE.map(|name| (name, None));
                    attributes(node, SVG, &place, edits)?;
                }
                (None, Some(pos)) => {
                    let at = self.plot.range().start;
                    edits.replace(
                        at..at,
                        format!(
                            r#"<chart:legend xmlns:chart="{CHART}" chart:legend-position="{pos}"{}/>"#,
                            names.style("L")
                        ),
                    );
                }
                (Some(node), None) => remove_legend(node, edits)?,
                _ => return Err(Error::InvalidXml),
            }
        }
        self.patch_axes(sheet, (old, chart), names, edits)?;
        self.patch_series(sheet, (old, chart), edits)
    }
}

pub(crate) fn write(original: &str, snapshot: &Snapshot, id: ObjectId) -> Result<String> {
    let model = snapshot.model();
    model.check_save()?;
    let &[sheet, chart_id] = model.order() else {
        return Err(Error::Unrepresentable);
    };
    if chart_id != id
        || model.object_style(id)?.is_some()
        || model.object_style(sheet)?.is_some()
        || model.style_ids().next().is_some()
        || model.comments().next().is_some()
        || model.theme().is_some()
        || !model.slides().is_empty()
        || snapshot.recalculate_on_load().is_some()
        || snapshot.calculated_cells().next().is_some()
    {
        return Err(Error::Unrepresentable);
    }
    let (Object::Table(table), Object::Chart(chart)) = (model.object(sheet)?, model.object(id)?)
    else {
        return Err(Error::Unrepresentable);
    };
    let data = snapshot.chart_data(id)?;
    let tree = parse(original)?;
    let mut source = Source::new(tree.root_element())?;
    let old_table = read_table(source.table)?;
    let old = source.bind(sheet, &old_table, &Notes::default())?;
    check(id, Some(&old), chart, None, source.version)?;
    // A file may hold settings of a later version already, and the rest of it can still change.
    if Plot::from_chart(&old, source.version).is_err() {
        source.version = OdfVersion::V1_4;
    }
    let mut expected = if *chart == old {
        chart.clone()
    } else {
        plain(chart, None)
    };
    let mut edits = Edits::default();
    let mut fresh = BTreeMap::new();
    let (mut was, mut now) = (old.clone(), expected.clone());
    turn(&mut was);
    turn(&mut now);
    if expected != old && expected.series.len() == old.series.len() {
        let before = Plot::from_chart(&was, source.version).map_err(|_| Error::Unsupported)?;
        let after = Plot::from_chart(&now, source.version).map_err(|loss| lost(id, loss))?;
        let sheets = [(sheet, source.name)];
        fresh = source.restyle(
            &now,
            before.horizontal,
            &styles(&was, &before, source.version, &sheets).map_err(|stop| stop.on(id))?,
            &styles(&now, &after, source.version, &sheets).map_err(|stop| stop.on(id))?,
            &mut edits,
        )?;
        source.patch_parts(&was, &now, before.horizontal, &fresh, &mut edits)?;
    }
    source.patch_chart(sheet, (&was, &now), &encode::Names(&fresh), &mut edits)?;
    for ((series, prior), column) in expected.series.iter_mut().zip(&old.series).zip(data.series) {
        if series.name_cell.is_some() {
            if series.name != prior.name && series.name != column.name {
                return Err(Error::Unrepresentable);
            }
            series.name = column.name;
        }
    }
    let updates = changes(&old_table, table, chart)?;
    if old == expected && updates.is_empty() {
        return Ok(original.to_owned());
    }
    patch_table(source.table, &updates, &mut edits)?;
    let output = edits.apply(original)?;
    let tree = parse(&output)?;
    let updated = Source::new(tree.root_element())?;
    let saved = read_table(updated.table)?;
    if &saved != table || updated.bind(sheet, &saved, &Notes::default())? != expected {
        return Err(Error::Unrepresentable);
    }
    Ok(output)
}
