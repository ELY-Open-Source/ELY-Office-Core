//! Cells formatted by hand: format and pivotArea, ECMA-376 Part 1 §§18.3.1.68, 18.10.1.35.
use eoc_model::{PivotItem, PivotLayout, PivotPaint, PivotRegion};
use roxmltree::Node;

use super::{Bound, attr, child, children, count, flag, index, known, limits, number};
use crate::{Error, Result};

/// The field number that stands for the values.
pub(super) const VALUES: u32 = 4_294_967_294;

fn item(bound: &Bound, pivots: &[Node<'_, '_>], slot: usize, place: usize) -> Result<PivotItem> {
    let items = child(*pivots.get(slot).ok_or(Error::InvalidXml)?, "items")?;
    let stored = children(items.ok_or(Error::Unsupported)?, "item").nth(place);
    let stored = stored.filter(|item| item.attribute("t").is_none_or(|t| t == "data"));
    let key = index(stored.ok_or(Error::Unsupported)?, "x")?;
    let keys = bound.fields[slot].items();
    Ok(keys.get(key).ok_or(Error::InvalidXml)?.clone())
}

pub(super) fn read(
    list: Node<'_, '_>,
    bound: &Bound,
    pivots: &[Node<'_, '_>],
    layout: &PivotLayout,
) -> Result<Vec<PivotPaint>> {
    known(list, &["count"], &["format"])?;
    let mut result = Vec::new();
    for (place, format) in children(list, "format").enumerate() {
        known(format, &["dxfId"], &["pivotArea"])?;
        let area = child(format, "pivotArea")?.ok_or(Error::InvalidXml)?;
        known(
            area,
            &[
                "type",
                "field",
                "axis",
                "dataOnly",
                "labelOnly",
                "grandRow",
                "grandCol",
                "outline",
                "fieldPosition",
                "collapsedLevelsAreSubtotals",
            ],
            &["references"],
        )?;
        let on = |name: &str, default| Ok::<_, Error>(flag(area, name)?.unwrap_or(default));
        let labels_only = on("labelOnly", false)?;
        let region = match area.attribute("type").unwrap_or("normal") {
            "all" => PivotRegion::All,
            "origin" => PivotRegion::Origin,
            "topRight" => PivotRegion::TopRight,
            "button" => {
                let field = number(attr(area, "field")?)?;
                PivotRegion::Button(limits::key(bound, field as usize)?)
            }
            "normal" => PivotRegion::Cells,
            _ => return Err(Error::Unsupported),
        };
        let mut paint = PivotPaint {
            place: place as u32,
            region,
            labels: labels_only || !on("dataOnly", true)?,
            values: !labels_only,
            grand_row: on("grandRow", false)?,
            grand_column: on("grandCol", false)?,
            picks: Vec::new(),
            measures: Vec::new(),
        };
        if let Some(references) = child(area, "references")? {
            known(references, &["count"], &["reference"])?;
            for reference in children(references, "reference") {
                known(reference, &["field", "count", "selected"], &["x"])?;
                let places = children(reference, "x")
                    .map(|x| {
                        known(x, &["v"], &[])?;
                        Ok(x.attribute("v").map(number).transpose()?.unwrap_or(0) as usize)
                    })
                    .collect::<Result<Vec<_>>>()?;
                count(reference, places.len())?;
                let field = number(attr(reference, "field")?)?;
                if field == VALUES {
                    paint.measures = places.into_iter().map(|place| place as u32).collect();
                    continue;
                }
                let slot = field as usize;
                let items = places
                    .into_iter()
                    .map(|place| item(bound, pivots, slot, place));
                let key = limits::key(bound, slot)?;
                // Without outlines the lines inside an item may belong to it. That is not measured.
                let inner = [&layout.rows, &layout.columns].into_iter().any(|fields| {
                    let own = |f: &eoc_model::PivotField| {
                        f.field == key.field && f.name() == key.name.as_deref()
                    };
                    fields
                        .iter()
                        .position(own)
                        .is_some_and(|at| at + 1 < fields.len())
                });
                if inner && paint.values && !on("outline", true)? {
                    return Err(Error::Unsupported);
                }
                paint.picks.push((key, items.collect::<Result<_>>()?));
            }
        }
        // The headings of several values have labels of their own.
        if paint.labels && !paint.measures.is_empty() {
            return Err(Error::Unsupported);
        }
        result.push(paint);
    }
    count(list, result.len())?;
    Ok(result)
}
