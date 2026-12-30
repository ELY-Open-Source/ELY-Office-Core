use std::collections::BTreeMap;

use roxmltree::Node;

use super::properties::{container, leaf};
use crate::word::sections::{measure, one};
use crate::{Error, MAX_EXPANDED_BYTES, Result, xml};

pub(super) fn span(pr: Option<Node<'_, '_>>, w: &str) -> Result<u32> {
    let Some(pr) = pr else { return Ok(1) };
    let Some(node) = leaf(pr, w, "gridSpan", &["val"])? else {
        return Ok(1);
    };
    let count: u32 = node
        .attribute((w, "val"))
        .ok_or(Error::InvalidPackage)?
        .trim_ascii()
        .parse()
        .map_err(|_| Error::InvalidPackage)?;
    if count == 0 {
        return Err(Error::InvalidPackage);
    }
    Ok(count)
}

pub(super) fn columns(first: Node<'_, '_>, w: &str) -> Result<u32> {
    let mut columns = 0u32;
    for tc in xml::children(first).filter(|n| n.has_tag_name((w, "tc"))) {
        let width = span(one(tc, w, "tcPr")?, w)?;
        columns = columns.checked_add(width).ok_or(Error::Limit)?;
    }
    if columns == 0 {
        return Err(Error::InvalidPackage);
    }
    if columns as usize > MAX_EXPANDED_BYTES / "<w:gridCol/>".len() {
        return Err(Error::Limit);
    }
    Ok(columns)
}

pub(super) fn width(pr: Node<'_, '_>, w: &str, name: &str) -> Result<Option<u32>> {
    let Some(node) = leaf(pr, w, name, &["type", "w"])? else {
        return Ok(None);
    };
    let raw = node.attribute((w, "w"));
    if raw.is_some_and(|s| s.trim_ascii().ends_with('%')) {
        return Err(Error::Unsupported);
    }
    match node.attribute((w, "type")).unwrap_or("dxa") {
        "auto" | "nil" => Ok(None),
        "dxa" => {
            let size = measure(raw, 0u32)?;
            Ok((size > 0).then_some(size))
        }
        "pct" => Err(Error::Unsupported),
        _ => Err(Error::InvalidPackage),
    }
}

// The model has one width per grid column. Conflicting preferred widths need the original markup.
pub(super) struct Grid {
    pub columns: u32,
    widths: Vec<u32>,
    hints: BTreeMap<(u32, u32), u32>,
}

impl Grid {
    pub fn read(
        node: Node<'_, '_>,
        pr: Option<Node<'_, '_>>,
        w: &str,
        columns: u32,
    ) -> Result<Self> {
        let mut widths = Vec::new();
        if let Some(grid) = one(node, w, "tblGrid")? {
            container(grid, w, &["gridCol"])?;
            for column in xml::children(grid).filter(Node::is_element) {
                super::properties::attributes(column, w, &["w"])?;
                widths.try_reserve(1).map_err(|_| Error::Limit)?;
                widths.push(measure(column.attribute((w, "w")), 0u32)?);
            }
            if widths.len() > columns as usize {
                return Err(Error::Unsupported);
            }
        }
        let mut grid = Self {
            columns,
            widths,
            hints: BTreeMap::new(),
        };
        if let Some(pr) = pr {
            grid.record(0, columns, width(pr, w, "tblW")?)?;
        }
        Ok(grid)
    }

    pub fn record(&mut self, column: u32, count: u32, width: Option<u32>) -> Result<()> {
        let end = column.checked_add(count).ok_or(Error::Limit)?;
        if end > self.columns {
            return Err(Error::Unsupported);
        }
        if let Some(width) = width
            && self
                .hints
                .insert((column, end), width)
                .is_some_and(|old| old != width)
        {
            return Err(Error::Unsupported);
        }
        Ok(())
    }

    pub fn finish(mut self) -> Result<Vec<u32>> {
        if self.hints.is_empty() && self.widths.iter().all(|&n| n == 0) {
            return Ok(Vec::new());
        }
        let mut sum = vec![0u64];
        for i in 0..self.columns {
            let old = self.widths.get(i as usize).copied().unwrap_or_default();
            let width = if old != 0 {
                old
            } else {
                *self.hints.get(&(i, i + 1)).ok_or(Error::Unsupported)?
            };
            if let Some(slot) = self.widths.get_mut(i as usize) {
                *slot = width;
            } else {
                self.widths.push(width);
            }
            sum.push(sum[i as usize] + u64::from(width));
        }
        for ((start, end), hint) in self.hints {
            if sum[end as usize] - sum[start as usize] != u64::from(hint) {
                return Err(Error::Unsupported);
            }
        }
        Ok(self.widths)
    }
}
