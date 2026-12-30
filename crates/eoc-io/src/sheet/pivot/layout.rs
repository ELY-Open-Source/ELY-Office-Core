use eoc_model::{CellRange, PivotField, PivotFunction as Function, PivotLayout, PivotMeasure};
use roxmltree::Node;

use super::{
    Bound, attr, child, children, count, decode_name, fields, flag, index, known, number, origin,
    spend,
};
use crate::{Error, Result};

const FUNCTIONS: [(Function, &str); 11] = [
    (Function::Sum, "sum"),
    (Function::Count, "count"),
    (Function::CountNumbers, "countNums"),
    (Function::Average, "average"),
    (Function::Min, "min"),
    (Function::Max, "max"),
    (Function::Product, "product"),
    (Function::StdDev, "stdDev"),
    (Function::StdDevP, "stdDevP"),
    (Function::Variance, "var"),
    (Function::VarianceP, "varP"),
];

pub(super) fn name(f: Function) -> &'static str {
    FUNCTIONS.iter().find(|(a, _)| *a == f).unwrap().1
}

fn measure(field: Node<'_, '_>, bound: &Bound) -> Result<PivotMeasure> {
    known(
        field,
        &[
            "name",
            "fld",
            "subtotal",
            "showDataAs",
            "baseField",
            "baseItem",
            "numFmtId",
        ],
        &[],
    )?;
    if field.attribute("showDataAs").is_some_and(|s| s != "normal")
        || field.attribute("numFmtId").is_some_and(|s| s != "0")
    {
        return Err(Error::Unsupported);
    }
    let id = index(field, "fld")?;
    let default = bound.cache.fields().get(id).ok_or(Error::Unsupported)?;
    let kind = field.attribute("subtotal").unwrap_or("sum");
    let function = FUNCTIONS
        .iter()
        .find(|(_, s)| *s == kind)
        .ok_or(Error::InvalidXml)?
        .0;
    let caption = field
        .attribute("name")
        .map(decode_name)
        .transpose()?
        .unwrap_or_else(|| default.clone());
    Ok(PivotMeasure {
        field: id as u32,
        function,
        caption,
    })
}

fn item_count(field: Node<'_, '_>) -> Result<usize> {
    Ok(child(field, "items")?.map_or(0, |list| children(list, "item").count()))
}

fn check_items(
    root: Node<'_, '_>,
    key: &'static str,
    limits: &[usize],
    measures: usize,
) -> Result<()> {
    let Some(list) = child(root, key)? else {
        return Ok(());
    };
    known(list, &["count"], &["i"])?;
    let mut length = 0;
    for item in children(list, "i") {
        known(item, &["r", "i", "t"], &["x"])?;
        let repeat = item.attribute("r").map(number).transpose()?.unwrap_or(0) as usize;
        let measure = item.attribute("i").map(number).transpose()?.unwrap_or(0) as usize;
        if (length == 0 && repeat != 0) || repeat > limits.len() || measure >= measures.max(1) {
            return Err(Error::InvalidXml);
        }
        let kind = item.attribute("t").unwrap_or("data");
        if !matches!(kind, "data" | "default" | "grand" | "blank") {
            return Err(Error::Unsupported);
        }
        for (i, member) in children(item, "x").enumerate() {
            known(member, &["v"], &[])?;
            let index = member.attribute("v").map(number).transpose()?.unwrap_or(0) as usize;
            if kind == "data" && index >= limits.get(i + repeat).copied().unwrap_or(1).max(1) {
                return Err(Error::InvalidXml);
            }
        }
        length += 1;
    }
    count(list, length)
}

fn axis(
    root: Node<'_, '_>,
    key: &'static str,
    source: &[Node<'_, '_>],
    bound: &Bound,
    measures: usize,
    budget: &mut usize,
) -> Result<Vec<PivotField>> {
    let (name, items, element) = match key {
        "rowFields" => ("axisRow", "rowItems", "field"),
        "colFields" => ("axisCol", "colItems", "field"),
        _ => ("axisPage", "", "pageField"),
    };
    let mut fields = Vec::new();
    let mut limits = Vec::new();
    let mut data = false;
    if let Some(list) = child(root, key)? {
        known(list, &["count"], &[element])?;
        let mut positions = 0;
        for node in children(list, element) {
            if data {
                return Err(Error::Unsupported);
            }
            positions += 1;
            let (id, selected) = if element == "field" {
                known(node, &["x"], &[])?;
                if node.attribute("x") == Some("-2") {
                    if key != "colFields" || measures == 0 {
                        return Err(Error::Unsupported);
                    }
                    data = true;
                    limits.push(measures);
                    continue;
                }
                (index(node, "x")?, None)
            } else {
                known(node, &["fld", "hier", "item"], &[])?;
                (
                    index(node, "fld")?,
                    node.attribute("item")
                        .map(number)
                        .transpose()?
                        .map(|n| n as usize),
                )
            };
            let pivot = *source.get(id).ok_or(Error::InvalidXml)?;
            limits.push(item_count(pivot)?);
            fields.push(fields::field(
                pivot,
                &bound.fields[id],
                name,
                selected,
                budget,
            )?);
        }
        count(list, positions)?;
    }
    if !items.is_empty() {
        check_items(root, items, &limits, measures)?;
    }
    if key == "colFields" && measures > 1 && !data {
        return Err(Error::Unsupported);
    }
    Ok(fields)
}

pub(super) fn read(
    node: Node<'_, '_>,
    output: CellRange,
    bound: &Bound,
    budget: &mut usize,
) -> Result<PivotLayout> {
    known(
        node,
        &[
            "name",
            "cacheId",
            "dataCaption",
            "grandTotalCaption",
            "rowGrandTotals",
            "colGrandTotals",
            "compact",
            "compactData",
            "dataOnRows",
            "dataPosition",
            "outline",
            "outlineData",
            "multipleFieldFilters",
            "createdVersion",
            "updatedVersion",
            "minRefreshableVersion",
        ],
        &[
            "location",
            "pivotFields",
            "rowFields",
            "rowItems",
            "colFields",
            "colItems",
            "pageFields",
            "dataFields",
        ],
    )?;
    if flag(node, "dataOnRows")? == Some(true) {
        return Err(Error::Unsupported);
    }
    spend(budget, node.range().len())?;
    let mut layout = PivotLayout::new(
        decode_name(attr(node, "name")?)?,
        bound.source,
        origin(output),
    );
    layout.row_grand_totals = flag(node, "rowGrandTotals")?.unwrap_or(true);
    layout.column_grand_totals = flag(node, "colGrandTotals")?.unwrap_or(true);
    layout.grand_total_caption = node
        .attribute("grandTotalCaption")
        .map(decode_name)
        .transpose()?;
    let list = child(node, "pivotFields")?.ok_or(Error::Unsupported)?;
    known(list, &["count"], &["pivotField"])?;
    let pivots = children(list, "pivotField").collect::<Vec<_>>();
    count(list, pivots.len())?;
    if pivots.len() != bound.fields.len() {
        return Err(Error::InvalidXml);
    }
    for &pivot in &pivots {
        known(
            pivot,
            &[
                "axis",
                "dataField",
                "defaultSubtotal",
                "compact",
                "outline",
                "showAll",
                "multipleItemSelectionAllowed",
                "includeNewItemsInFilter",
            ],
            &["items"],
        )?;
    }
    if let Some(list) = child(node, "dataFields")? {
        known(list, &["count"], &["dataField"])?;
        for value in children(list, "dataField") {
            layout.values.push(measure(value, bound)?);
        }
        count(list, layout.values.len())?;
    }
    let n = layout.values.len();
    layout.rows = axis(node, "rowFields", &pivots, bound, n, budget)?;
    layout.columns = axis(node, "colFields", &pivots, bound, n, budget)?;
    layout.pages = axis(node, "pageFields", &pivots, bound, n, budget)?;
    let location = child(node, "location")?.ok_or(Error::InvalidXml)?;
    known(
        location,
        &[
            "ref",
            "firstHeaderRow",
            "firstDataRow",
            "firstDataCol",
            "rowPageCount",
            "colPageCount",
        ],
        &[],
    )?;
    if location
        .attribute("rowPageCount")
        .map(number)
        .transpose()?
        .unwrap_or(0) as usize
        != layout.pages.len()
        || location
            .attribute("colPageCount")
            .map(number)
            .transpose()?
            .is_some_and(|n| n > 1)
        || index(location, "firstDataRow")? != layout.columns.len() + 1
        || index(location, "firstDataCol")? != layout.rows.len()
    {
        return Err(Error::Unsupported);
    }
    layout.validate().map_err(|_| Error::Unsupported)?;
    Ok(layout)
}
