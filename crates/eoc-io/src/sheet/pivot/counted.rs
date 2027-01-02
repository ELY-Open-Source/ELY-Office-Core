//! ISO/IEC 29500-1 §18.10.1.18 and §18.3.1.17. What the conditional formats of a report count over.
use eoc_model::PivotCount;
use roxmltree::Node;

use super::{area, attr, child, children, look, number};
use crate::{Error, Result};

/// Rules that count over all of their cells are left out.
pub(super) fn read(node: Node<'_, '_>, budget: &mut usize) -> Result<Vec<PivotCount>> {
    let Some(list) = child(node, "conditionalFormats")? else {
        return Ok(Vec::new());
    };
    let place = child(node, "location")?.ok_or(Error::InvalidXml)?;
    let (rows, columns) = area(attr(place, "ref")?)?;
    let mut counts = Vec::new();
    for format in children(list, "conditionalFormat") {
        let by_rows = match format.attribute("type") {
            None | Some("none" | "all") => continue,
            Some("row") => true,
            Some("column") => false,
            Some(_) => return Err(Error::InvalidXml),
        };
        let (range, before, items, fields) = if by_rows {
            (&rows, "firstDataRow", "rowItems", "rowFields")
        } else {
            (&columns, "firstDataCol", "colItems", "colFields")
        };
        let before = place.attribute(before).map_or(Ok(0), number)?;
        let first = range.start.checked_add(before).ok_or(Error::InvalidXml)?;
        let count = range.end.checked_sub(first).ok_or(Error::InvalidXml)?;
        // How several values stacked on this axis are grouped is not measured.
        let stacked = look::fields(node, fields)?.contains(&None);
        let lines = (!stacked).then(|| look::lines(node, items, count, budget));
        counts.push(PivotCount {
            priority: number(attr(format, "priority")?)?,
            by_rows,
            first,
            lines: lines.transpose()?,
        });
    }
    Ok(counts)
}
