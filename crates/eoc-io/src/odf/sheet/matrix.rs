//! ODF 1.2 §§19.679–680, 1.3/1.4 Part 3 §§19.683–684. A matrix has one formula and two spans.
mod write;
pub(super) use write::{plans, remove_spans, write_sheet};

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{
    CalculatedValue, CellAddress, CellValue, DateSystem, FormulaKind, FormulaRegion, Table,
};
use eoc_table::formula::{self, ExpressionKind, Unary};
use roxmltree::Node;

use super::{
    COLUMN_REPEAT, COLUMNS, OFFICE, ROW_GROUPS, ROW_REPEAT, ROWS, TABLE, TEXT, axis, cache,
    can_split, cells, extent, positive, protected, typed,
};
use crate::{Error, Result};

pub(super) const HEIGHT: &str = "number-matrix-rows-spanned";
const WIDTH: &str = "number-matrix-columns-spanned";

type Cached = ((u32, u32), CalculatedValue);

struct Candidate {
    region: FormulaRegion,
    cached: Vec<Cached>,
    supported: bool,
}

// The spans record the saved size. Only a known dynamic producer at the root implies resizing.
pub(crate) fn kind(source: &str) -> Result<FormulaKind> {
    let parsed = formula::parse(source).map_err(|_| Error::Unrepresentable)?;
    let mut root = parsed.root();
    loop {
        let kind = match &parsed.nodes()[root].kind {
            ExpressionKind::Group(inner) => {
                root = *inner;
                continue;
            }
            ExpressionKind::Unary {
                operator: Unary::Spill,
                ..
            } => FormulaKind::Dynamic,
            ExpressionKind::Call { name, .. } => {
                let upper = name.to_ascii_uppercase();
                let bare = upper.strip_prefix("_XLFN.").unwrap_or(&upper);
                let bare = bare.strip_prefix("_XLWS.").unwrap_or(bare);
                match bare.strip_prefix("COM.MICROSOFT.").unwrap_or(bare) {
                    "SEQUENCE" | "FILTER" | "SORT" | "SORTBY" | "UNIQUE" | "TAKE" => {
                        FormulaKind::Dynamic
                    }
                    "MULTIPLE.OPERATIONS" | "TABLE" => return Err(Error::Unrepresentable),
                    _ => FormulaKind::Array,
                }
            }
            _ => FormulaKind::Array,
        };
        return Ok(kind);
    }
}

/// What a matrix is to this workbook. One cell with one value takes typing like any other formula.
pub(crate) fn role(source: &str, one: bool) -> Result<FormulaKind> {
    let found = kind(source)?;
    if one && found == FormulaKind::Array {
        let parsed = formula::parse(source).map_err(|_| Error::Unrepresentable)?;
        if parsed.gives_one_value() {
            return Ok(FormulaKind::Dynamic);
        }
    }
    Ok(found)
}

/// A formula that spills is stored as a matrix, which the next reader may take for a fixed one.
pub(crate) fn fits(source: &str, known: &FormulaKind) -> Result<bool> {
    let found = kind(source)?;
    Ok(found == *known || found == FormulaKind::Array && *known == FormulaKind::Dynamic)
}

pub(crate) fn is_one(cell: Node<'_, '_>) -> Result<bool> {
    Ok(present(cell) && positive(cell, HEIGHT)? == 1 && positive(cell, WIDTH)? == 1)
}

pub(crate) fn present(cell: Node<'_, '_>) -> bool {
    cell.has_attribute((TABLE, HEIGHT)) || cell.has_attribute((TABLE, WIDTH))
}

pub(super) fn safe(cell: Node<'_, '_>, anchor: bool) -> Result<bool> {
    Ok(!cell.has_attribute((TABLE, "number-columns-spanned"))
        && !cell.has_attribute((TABLE, "number-rows-spanned"))
        && safe_content(cell, anchor)?)
}

/// Like `safe`, but the cell may be merged, as a matrix of one cell can be.
fn safe_content(cell: Node<'_, '_>, anchor: bool) -> Result<bool> {
    if !cell.has_tag_name((TABLE, "table-cell"))
        || protected(cell)?
        || cell.has_attribute((TABLE, "formula")) != anchor
        || !anchor && present(cell)
        || !cache::plain_content(cell)
    {
        return Ok(false);
    }
    let key = match cell.attribute((OFFICE, "value-type")) {
        Some("float") => Some("value"),
        Some("boolean") => Some("boolean-value"),
        Some("date") => Some("date-value"),
        Some("time") => Some("time-value"),
        Some("string") => Some("string-value"),
        Some("error") if typed::errors(cell) => Some("error"),
        Some("void") | None => {
            if cell
                .children()
                .any(|c| c.has_tag_name((TEXT, "p")) && c.has_children())
            {
                return Ok(false);
            }
            None
        }
        _ => return Ok(false),
    };
    Ok(cell.attributes().all(|attr| match attr.namespace() {
        Some(OFFICE) => attr.name() == "value-type" || Some(attr.name()) == key,
        Some(TABLE) => true,
        _ => !matches!(attr.name(), "formula" | "value-type" | HEIGHT | WIDTH),
    }))
}

fn save(
    area: &mut Candidate,
    cell: Node<'_, '_>,
    rows: Range<u32>,
    columns: Range<u32>,
    remaining: &mut usize,
    system: DateSystem,
) -> Result<()> {
    if !area.supported {
        return Ok(());
    }
    let value = match cache::stored(cell, system) {
        Ok(Some(value)) => value,
        Ok(None) => return Ok(()),
        Err(Error::Unsupported) => {
            area.supported = false;
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    let size = match &value {
        CalculatedValue::Text(s) | CalculatedValue::Error(s) => s.len(),
        _ => 0,
    };
    let count = rows.len().checked_mul(columns.len()).ok_or(Error::Limit)?;
    let bytes = count
        .checked_mul(size_of::<Cached>() + size_of::<CellAddress>() + size)
        .ok_or(Error::Limit)?;
    *remaining = remaining.checked_sub(bytes).ok_or(Error::Limit)?;
    area.cached.try_reserve(count).map_err(|_| Error::Limit)?;
    for r in rows {
        for c in columns.clone() {
            area.cached.push(((r, c), value.clone()));
        }
    }
    Ok(())
}

fn end(first: u32, length: u32, limit: u32) -> Result<u32> {
    first
        .checked_add(length)
        .filter(|&last| last <= limit)
        .ok_or(Error::Limit)
}

/// The cells whose formula keeps its form: those of matrices, also where the model does not hold them as such, and links
/// to other programs.
pub(crate) fn anchors(sheet: Node<'_, '_>) -> Result<BTreeSet<(u32, u32)>> {
    let mut found = BTreeSet::new();
    let mut next = 0;
    for row in axis(sheet, "table-row", ROW_GROUPS) {
        let rows = extent(row, ROW_REPEAT, &mut next, ROWS)?;
        let mut column = 0;
        for cell in cells(row) {
            let columns = extent(cell, COLUMN_REPEAT, &mut column, COLUMNS)?;
            let formula = cell.attribute((TABLE, "formula"));
            if formula.is_some_and(|text| present(cell) || text.contains("DDE(")) {
                found.extend(
                    rows.clone()
                        .flat_map(|row| columns.clone().map(move |column| (row, column))),
                );
            }
        }
    }
    Ok(found)
}

// Sweep row runs and retain only stored member results. Implicit empty cells stay sparse.
pub(super) fn read(
    sheet: Node<'_, '_>,
    table: &mut Table,
    remaining: &mut usize,
    system: DateSystem,
) -> Result<Vec<Cached>> {
    if !sheet
        .descendants()
        .any(|n| n.has_attribute((TABLE, HEIGHT)))
    {
        return Ok(Vec::new());
    }
    let mut candidates = Vec::<Candidate>::new();
    let mut active = BTreeMap::<u32, usize>::new();
    let mut ends = BTreeSet::<(u32, u32)>::new();
    let mut next = 0;
    for row in axis(sheet, "table-row", ROW_GROUPS) {
        let rows = extent(row, ROW_REPEAT, &mut next, ROWS)?;
        while let Some(&(end, start)) = ends.first()
            && end <= rows.start
        {
            active.remove(&start);
            ends.pop_first();
        }
        let mut col = 0;
        for node in cells(row) {
            let cols = extent(node, COLUMN_REPEAT, &mut col, COLUMNS)?;
            if node.has_attribute((TABLE, HEIGHT))
                && node.has_attribute((TABLE, WIDTH))
                && rows.len() == 1
                && cols.len() == 1
                && let Some(source) = table.formula(rows.start, cols.start)
                && (safe(node, true)? || is_one(node)? && safe_content(node, true)?)
                && let Ok(kind) = role(source, is_one(node)?)
            {
                let region = FormulaRegion {
                    rows: rows.start..end(rows.start, positive(node, HEIGHT)?, ROWS)?,
                    columns: cols.start..end(cols.start, positive(node, WIDTH)?, COLUMNS)?,
                    kind,
                };
                if active
                    .range(..region.columns.end)
                    .next_back()
                    .is_some_and(|(_, &i)| candidates[i].region.columns.end > cols.start)
                {
                    return Err(Error::InvalidPackage);
                }
                *remaining = remaining
                    .checked_sub(size_of::<Candidate>() + size_of::<FormulaRegion>())
                    .ok_or(Error::Limit)?;
                active.insert(cols.start, candidates.len());
                ends.insert((region.rows.end, cols.start));
                let mut area = Candidate {
                    region,
                    cached: Vec::new(),
                    supported: true,
                };
                save(&mut area, node, rows.clone(), cols, remaining, system)?;
                candidates.push(area);
                continue;
            }
            let first = active
                .range(..=cols.start)
                .next_back()
                .map_or(cols.start, |(&first, _)| first);
            for &i in active.range(first..cols.end).map(|(_, i)| i) {
                let area = &mut candidates[i];
                if area.region.columns.end <= cols.start || !area.supported {
                    continue;
                }
                if !safe(node, false)?
                    || cols.len() > 1 && !can_split(node)
                    || rows.len() > 1 && !can_split(row)
                {
                    area.supported = false;
                    continue;
                }
                let rr = rows.start..rows.end.min(area.region.rows.end);
                let cc = cols.start.max(area.region.columns.start)
                    ..cols.end.min(area.region.columns.end);
                save(area, node, rr, cc, remaining, system)?;
            }
        }
    }
    let mut regions = Vec::new();
    let mut cached = Vec::new();
    for mut area in candidates.into_iter().filter(|a| a.supported) {
        for &((r, c), _) in &area.cached {
            if (r, c) != area.region.anchor() {
                table.set_value(r, c, CellValue::Blank)?;
            }
        }
        cached.append(&mut area.cached);
        regions.push(area.region);
    }
    table.set_formula_regions(regions)?;
    Ok(cached)
}
