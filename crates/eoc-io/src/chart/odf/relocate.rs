//! Names the cells of a chart anew after they moved or their worksheets got other names. Everything
//! else in its part stays as it is.
use eoc_model::{CellRange, Chart, ObjectId, Series};
use roxmltree::Node;

use super::{CHART, read_noted};
use crate::chart::{Notes, odf_reference, odf_sheet, parse_reference, split_sheet};
use crate::odf::TABLE;
use crate::xml::{Edits, escape, parse};
use crate::{Error, Result};

type Names<'a> = &'a [(ObjectId, &'a str)];

/// Where the cells of a chart stood and where they stand now.
pub(crate) struct Moves {
    pairs: Vec<(CellRange, CellRange)>,
}

fn ranges(series: &Series) -> Vec<CellRange> {
    let name = series.name_cell.map(|at| CellRange {
        table: at.table,
        first_row: at.row,
        first_column: at.column,
        row_count: 1,
        column_count: 1,
    });
    let errors = series.look.errors.iter().flat_map(|bars| bars.ranges());
    let cells = [series.values, series.categories, name];
    cells.into_iter().flatten().chain(errors).collect()
}

fn union(ranges: impl Iterator<Item = CellRange>) -> Option<CellRange> {
    ranges.map(Some).reduce(|all, next| {
        let (a, b) = (all?, next?);
        let row = a.first_row.min(b.first_row);
        let column = a.first_column.min(b.first_column);
        let bottom = (a.first_row + a.row_count).max(b.first_row + b.row_count);
        let right = (a.first_column + a.column_count).max(b.first_column + b.column_count);
        (a.table == b.table).then_some(CellRange {
            table: a.table,
            first_row: row,
            first_column: column,
            row_count: bottom - row,
            column_count: right - column,
        })
    })?
}

impl Moves {
    pub(crate) fn between(old: &Chart, new: &Chart) -> Result<Self> {
        let mut pairs = Vec::new();
        if old.series.len() != new.series.len() {
            return Err(Error::Unrepresentable);
        }
        for (old, new) in old.series.iter().zip(&new.series) {
            let (old, new) = (ranges(old), ranges(new));
            if old.len() != new.len() {
                return Err(Error::Unrepresentable);
            }
            pairs.extend(old.into_iter().zip(new));
        }
        Ok(Self { pairs })
    }

    /// One place of the chart, or the area around all of them.
    fn moved(&self, range: CellRange) -> Option<CellRange> {
        let mut same = self.pairs.iter().filter(|(old, _)| *old == range);
        if let Some(&(_, new)) = same.next() {
            return same.all(|pair| pair.1 == new).then_some(new);
        }
        if self.pairs.iter().all(|(old, new)| old == new) {
            return Some(range);
        }
        let all = union(self.pairs.iter().map(|pair| pair.0));
        (all == Some(range)).then(|| union(self.pairs.iter().map(|pair| pair.1)))?
    }

    /// The same address in its old form for the new place. None when it stays as it is.
    pub(crate) fn address(
        &self,
        text: &str,
        was: Names<'_>,
        now: Names<'_>,
    ) -> Result<Option<String>> {
        let old = parse_reference(text, was, true)?;
        let new = self.moved(old).ok_or(Error::Unrepresentable)?;
        let name = |names: Names<'_>, id| names.iter().find(|n| n.0 == id).map(|n| n.1.to_owned());
        let sheet = name(now, new.table).ok_or(Error::Unrepresentable)?;
        let before = name(was, old.table).ok_or(Error::Unrepresentable)?;
        if old == new && before == sheet {
            return Ok(None);
        }
        let (_, cells) = split_sheet(text, true)?;
        let full = odf_reference(new, now)?;
        let (_, fresh) = split_sheet(&full, true)?;
        let quoted = odf_sheet(&sheet);
        let mut fresh = fresh.to_owned();
        if !cells.contains('$') {
            fresh = fresh.replace('$', "");
        }
        // Some programs name the worksheet at both ends.
        if cells
            .split_once(':')
            .is_some_and(|(_, end)| !end.starts_with('.'))
        {
            fresh = fresh.replace(":.", &format!(":{quoted}."));
        }
        let stated = text.starts_with('$') && !before.starts_with('$');
        let fixed = if stated { "$" } else { "" };
        Ok(Some(format!("{fixed}{quoted}.{fresh}")))
    }

    /// The new places of all cells, each once.
    pub(crate) fn list(&self, now: Names<'_>) -> Result<String> {
        let mut found: Vec<String> = Vec::new();
        for (_, range) in &self.pairs {
            let text = odf_reference(*range, now)?;
            if !found.contains(&text) {
                found.push(text);
            }
        }
        Ok(found.join(" "))
    }
}

/// Takes the elements of points away that the series no longer has.
fn trim(series: Node<'_, '_>, count: u32, edits: &mut Edits) -> Result<()> {
    let mut first = 0u32;
    for point in series
        .children()
        .filter(|n| n.has_tag_name((CHART, "data-point")))
    {
        let repeated = point.attribute_node((CHART, "repeated"));
        let repeat = repeated.map_or(Ok(1), |attr| attr.value().parse::<u32>());
        let next = first
            .checked_add(repeat.map_err(|_| Error::InvalidXml)?)
            .ok_or(Error::Limit)?;
        if first >= count {
            edits.replace(point.range(), String::new());
        } else if let Some(attr) = repeated.filter(|_| next > count) {
            edits.replace(attr.range_value(), (count - first).to_string());
        }
        first = next;
    }
    Ok(())
}

/// The part of a chart for the same chart with other cells or other names of worksheets.
pub(crate) fn relocate(
    xml: &str,
    (old, was): (&Chart, Names<'_>),
    (new, now): (&Chart, Names<'_>),
) -> Result<String> {
    let moves = Moves::between(old, new)?;
    let tree = parse(xml)?;
    let mut edits = Edits::default();
    for node in tree.descendants().filter(|n| n.is_element()) {
        if let Some(text) = node.attribute((CHART, "values-cell-range-address")) {
            let now = moves.moved(parse_reference(text.trim(), was, true)?);
            let now = now.ok_or(Error::Unrepresentable)?;
            trim(node, now.row_count.max(now.column_count), &mut edits)?;
        }
        for attr in node.attributes() {
            let known = match attr.namespace() {
                Some(TABLE) => attr.name() == "cell-range-address",
                Some(CHART) => matches!(
                    attr.name(),
                    "values-cell-range-address"
                        | "label-cell-address"
                        | "error-upper-range"
                        | "error-lower-range"
                ),
                _ => false,
            };
            if !known || attr.value().trim().is_empty() {
                continue;
            }
            match moves.address(attr.value().trim(), was, now) {
                Ok(None) => {}
                Ok(Some(text)) => edits.replace(attr.range_value(), escape(&text)?),
                // The plot area only repeats what its series say.
                Err(_) if node.has_tag_name((CHART, "plot-area")) => {
                    edits.replace(attr.range(), String::new());
                }
                Err(error) => return Err(error),
            }
        }
    }
    let result = edits.apply(xml)?;
    if read_noted(&result, now, &Notes::default())? != *new {
        return Err(Error::Unrepresentable);
    }
    Ok(result)
}
