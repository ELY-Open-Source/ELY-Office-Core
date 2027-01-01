mod check;
pub(crate) use check::verify;
mod conditional;
pub(super) mod scales;
mod validation;
mod write;

use std::collections::BTreeMap;
use std::ops::Range;

use eoc_model::{
    AnnotationOrigin, CellRange, Model, Object, ObjectId, RuleKind, RuleSettings, SheetRule, Table,
};
use roxmltree::Node;

use super::grid::styles::Catalog;
use super::{
    COLUMN_GROUPS, COLUMN_REPEAT, COLUMNS, ROW_GROUPS, ROW_REPEAT, ROWS, TABLE, append, axis,
    cells, extent,
};
use crate::odf::{STYLE, units};
use crate::{DocumentApp, Error, Result};
use validation::Titles;
pub(super) use write::{Bindings, Writer};

const VALIDATION: &str = "content-validation-name";
const DEFAULT: &str = "default-cell-style-name";

fn table(model: &Model, id: ObjectId) -> Result<&Table> {
    match model.object(id)? {
        Object::Table(sheet) => Ok(sheet),
        _ => Err(Error::InvalidPackage),
    }
}

fn definitions<'a, 'i>(body: Node<'a, 'i>) -> Result<Option<Node<'a, 'i>>> {
    let mut list = body
        .children()
        .filter(|n| n.has_tag_name((TABLE, "content-validations")));
    let group = list.next();
    if list.next().is_some() {
        return Err(Error::InvalidPackage);
    }
    Ok(group)
}

pub(in crate::odf) struct Reader<'a, 'i> {
    validations: BTreeMap<&'a str, Node<'a, 'i>>,
    catalog: &'a Catalog<'a, 'i>,
    titles: Titles<'a>,
}

#[derive(Default)]
struct Blocks<'a, 'i> {
    groups: Vec<(Node<'a, 'i>, Vec<CellRange>)>,
    indices: std::collections::HashMap<Node<'a, 'i>, usize>,
}

impl<'a, 'i> Blocks<'a, 'i> {
    fn push(&mut self, node: Node<'a, 'i>, range: CellRange, remaining: &mut usize) -> Result<()> {
        *remaining = remaining
            .checked_sub(size_of::<CellRange>())
            .ok_or(Error::Limit)?;
        let index = *self.indices.entry(node).or_insert_with(|| {
            self.groups.push((node, Vec::new()));
            self.groups.len() - 1
        });
        let ranges = &mut self.groups[index].1;
        if let Some(last) = ranges.last_mut()
            && last.first_row == range.first_row
            && last.row_count == range.row_count
            && last.first_column + last.column_count == range.first_column
        {
            last.column_count += range.column_count;
            return Ok(());
        }
        ranges.push(range);
        Ok(())
    }

    fn coalesce(&mut self) {
        for (_, ranges) in &mut self.groups {
            ranges.sort_unstable_by_key(|r| (r.first_column, r.column_count, r.first_row));
            ranges.dedup_by(|next, last| {
                if next.first_column == last.first_column
                    && next.column_count == last.column_count
                    && last.first_row + last.row_count == next.first_row
                {
                    last.row_count += next.row_count;
                    true
                } else {
                    false
                }
            });
        }
    }
}

impl<'a, 'i> Reader<'a, 'i> {
    pub(in crate::odf) fn new(
        body: Node<'a, 'i>,
        grid: &'a super::grid::Reader<'a, 'i>,
    ) -> Result<Self> {
        let mut validations = BTreeMap::new();
        if let Some(group) = definitions(body)? {
            for tag in group
                .children()
                .filter(|n| n.has_tag_name((TABLE, "content-validation")))
            {
                let name = tag
                    .attribute((TABLE, "name"))
                    .filter(|n| !n.is_empty())
                    .ok_or(Error::InvalidPackage)?;
                if validations.insert(name, tag).is_some() {
                    return Err(Error::InvalidPackage);
                }
            }
        }
        Ok(Self {
            validations,
            catalog: &grid.catalog,
            titles: Titles::new(
                units(body, DocumentApp::Table)
                    .filter_map(|sheet| sheet.attribute((TABLE, "name"))),
            ),
        })
    }

    pub(in crate::odf) fn read(
        &self,
        sheet: Node<'a, 'i>,
        model: &mut Model,
        id: ObjectId,
        remaining: &mut usize,
    ) -> Result<()> {
        let rules = self.rules(sheet, model, id, remaining)?;
        if rules.is_empty() {
            return Ok(());
        }
        let mut updated = table(model, id)?.clone();
        let mut data = updated.annotations().clone();
        data.rules = rules;
        updated.set_annotations(data)?;
        model.replace(id, Object::Table(updated))?;
        Ok(())
    }

    pub(super) fn rules(
        &self,
        sheet: Node<'a, 'i>,
        model: &Model,
        id: ObjectId,
        remaining: &mut usize,
    ) -> Result<Vec<SheetRule>> {
        let mut validations = Blocks::default();
        let mut styles = Blocks::default();
        let mut work = crate::MAX_EXPANDED_BYTES;
        let mut defaults = BTreeMap::new();
        let mut next = 0;
        for column in
            axis(sheet, "table-column", COLUMN_GROUPS).take_while(|_| self.catalog.has_maps)
        {
            let span = extent(column, COLUMN_REPEAT, &mut next, COLUMNS)?;
            defaults.insert(span.start, column.attribute((TABLE, DEFAULT)));
        }
        defaults.insert(next, None);
        let mut next = 0;
        for row in axis(sheet, "table-row", ROW_GROUPS) {
            let rows = extent(row, ROW_REPEAT, &mut next, ROWS)?;
            let mut at = 0;
            for cell in cells(row) {
                let cols = extent(cell, COLUMN_REPEAT, &mut at, COLUMNS)?;
                let range = |columns: Range<u32>| CellRange {
                    table: id,
                    first_row: rows.start,
                    row_count: rows.end - rows.start,
                    first_column: columns.start,
                    column_count: columns.end - columns.start,
                };
                if let Some(name) = cell.attribute((TABLE, VALIDATION)) {
                    let node = *self.validations.get(name).ok_or(Error::InvalidPackage)?;
                    validations.push(node, range(cols.clone()), remaining)?;
                }
                if !self.catalog.has_maps {
                    continue;
                }
                if let Some(name) = cell
                    .attribute((TABLE, "style-name"))
                    .or_else(|| row.attribute((TABLE, DEFAULT)))
                {
                    if let Some(style) = self.catalog.mapped(Some(name))? {
                        styles.push(style, range(cols), remaining)?;
                    }
                } else {
                    let mut start = cols.start;
                    let mut name = defaults
                        .range(..=start)
                        .next_back()
                        .and_then(|(_, name)| *name);
                    for (&end, &next) in defaults
                        .range(start + 1..cols.end)
                        .chain(std::iter::once((&cols.end, &None)))
                    {
                        work = work.checked_sub(1).ok_or(Error::Limit)?;
                        if let Some(style) = self.catalog.mapped(name)? {
                            styles.push(style, range(start..end), remaining)?;
                        }
                        start = end;
                        name = next;
                    }
                }
            }
        }
        let mut rules = Vec::new();
        let mut index = 0u32;
        let mut priority = 0u32;
        let mut load = |node: Node<'_, '_>, ranges: &[CellRange], kind: RuleKind| -> Result<()> {
            let origin = Some(AnnotationOrigin { sheet: id, index });
            index = index.checked_add(1).ok_or(Error::Limit)?;
            if kind == RuleKind::ConditionalFormat {
                priority = priority.checked_add(1).ok_or(Error::Limit)?;
            }
            for &range in ranges {
                *remaining = remaining
                    .checked_sub(size_of::<SheetRule>() + node.range().len())
                    .ok_or(Error::Limit)?;
                let decoded = match kind {
                    RuleKind::Validation => validation::read(node, range, &self.titles),
                    RuleKind::ConditionalFormat => {
                        conditional::read(node, range, &self.titles, priority, self.catalog)
                    }
                };
                let mut rule = match decoded {
                    Ok(rule) => rule,
                    Err(Error::Unrepresentable | Error::Unsupported) => SheetRule {
                        kind,
                        origin,
                        range,
                        formulas: Vec::new(),
                        settings: RuleSettings::default(),
                    },
                    Err(error) => return Err(error),
                };
                rule.origin = origin;
                rules.push(rule);
            }
            Ok(())
        };
        validations.coalesce();
        styles.coalesce();
        for (node, ranges) in validations.groups {
            load(node, &ranges, RuleKind::Validation)?;
        }
        for (style, ranges) in styles.groups {
            for map in style.children().filter(|n| n.has_tag_name((STYLE, "map"))) {
                load(map, &ranges, RuleKind::ConditionalFormat)?;
            }
        }
        for mut rule in scales::read(sheet, model, id, remaining)? {
            rule.origin = Some(AnnotationOrigin { sheet: id, index });
            index = index.checked_add(1).ok_or(Error::Limit)?;
            if let RuleSettings::Conditional(c) = &mut rule.settings {
                priority = priority.checked_add(1).ok_or(Error::Limit)?;
                c.priority = priority;
            }
            rules.push(rule);
        }
        Ok(rules)
    }
}
