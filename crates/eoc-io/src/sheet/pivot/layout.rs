use eoc_model::{
    CellRange, PivotField, PivotForm, PivotFunction as Function, PivotLayout, PivotMeasure,
    PivotReport, Table,
};
use eoc_table::format::DateSystem;
use eoc_table::pivot::Frame;
use roxmltree::Node;

use super::{
    Bound, attr, child, children, count, decode_name, excel, extension, fields, filters, flag,
    harvest, index, known, limits, number, origin, painted, show, spend,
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
    (Function::StdDevP, "stdDevp"),
    (Function::Variance, "var"),
    (Function::VarianceP, "varp"),
];

pub(super) fn name(f: Function) -> &'static str {
    FUNCTIONS.iter().find(|(a, _)| *a == f).unwrap().1
}

// Settings of the user interface and of formatting, which a refresh carries over.
const TABLE_NOTES: &[&str] = &[
    "applyNumberFormats",
    "applyBorderFormats",
    "applyFontFormats",
    "applyPatternFormats",
    "applyAlignmentFormats",
    "applyWidthHeightFormats",
    "autoFormatId",
    "useAutoFormatting",
    "preserveFormatting",
    "itemPrintTitles",
    "fieldPrintTitles",
    "indent",
    "showDrill",
    "printDrill",
    "showMemberPropertyTips",
    "showDataTips",
    "enableDrill",
    "enableFieldProperties",
    "enableWizard",
    "fieldListSortAscending",
    "editData",
    "disableFieldList",
    "showCalcMbrs",
    "showDropZones",
    "showItems",
    "showMultipleLabel",
    "customListSort",
    "asteriskTotals",
    "tag",
    "published",
    "immersive",
    "chartFormat",
    "pageStyle",
    "pivotTableStyle",
    "vacatedStyle",
    "rowHeaderCaption",
    "colHeaderCaption",
];

const FIELD_NOTES: &[&str] = &[
    "showDropDowns",
    "dragToRow",
    "dragToCol",
    "dragToPage",
    "dragToData",
    "dragOff",
    "topAutoShow",
    "itemPageCount",
    "insertPageBreak",
    "nonAutoSortDefault",
    "sortType",
    "subtotalTop",
    "numFmtId",
];

// Settings that change the cells of a report. Only the listed value is understood.
const TABLE_RULES: &[(&str, bool)] = &[
    ("dataOnRows", false),
    ("mergeItem", false),
    ("gridDropZones", false),
    ("showEmptyRow", false),
    ("showEmptyCol", false),
    ("showError", false),
    ("subtotalHiddenItems", false),
    ("pageOverThenDown", false),
    ("showMissing", true),
    ("showHeaders", true),
];

const FIELD_RULES: &[(&str, bool)] = &[("insertBlankRow", false), ("autoShow", false)];

fn settings(
    node: Node<'_, '_>,
    names: &[&'static str],
    notes: &[&'static str],
    rules: &[(&'static str, bool)],
    elements: &[&str],
) -> Result<()> {
    let mut all = [names, notes].concat();
    all.extend(rules.iter().map(|&(name, _)| name));
    known(node, &all, elements)?;
    for &(name, value) in rules {
        if flag(node, name)?.is_some_and(|stored| stored != value) {
            return Err(Error::Unsupported);
        }
    }
    Ok(())
}

fn measure(
    field: Node<'_, '_>,
    bound: &Bound,
    pivots: &[Node<'_, '_>],
    formats: &show::Formats,
) -> Result<PivotMeasure> {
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
        &["extLst"],
    )?;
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
    let format = field.attribute("numFmtId").map(number).transpose()?;
    Ok(PivotMeasure {
        show: show::read(field, bound, pivots)?,
        format: formats.code(format.unwrap_or(0))?,
        ..PivotMeasure::new(id as u32, function, caption)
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
    (excel, formats): (bool, &show::Formats),
    budget: &mut usize,
) -> Result<(Vec<PivotField>, harvest::Keys)> {
    let (name, items, element) = match key {
        "rowFields" => ("axisRow", "rowItems", "field"),
        "colFields" => ("axisCol", "colItems", "field"),
        _ => ("axisPage", "", "pageField"),
    };
    let mut fields = Vec::new();
    let mut keys = Vec::new();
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
            if excel && name != "axisPage" && flag(pivot, "showAll")? != Some(false) {
                return Err(Error::Unsupported);
            }
            let style = (excel, formats);
            let (field, items) =
                fields::field(pivot, &bound.fields[id], name, selected, style, budget)?;
            fields.push(field);
            keys.push(items);
        }
        count(list, positions)?;
    }
    if !items.is_empty() {
        check_items(root, items, &limits, measures)?;
    }
    if key == "colFields" && measures > 1 && !data {
        return Err(Error::Unsupported);
    }
    Ok((fields, keys))
}

pub(super) fn read(
    node: Node<'_, '_>,
    output: CellRange,
    bound: &Bound,
    sheet: &Table,
    formats: &show::Formats,
    budget: &mut usize,
) -> Result<PivotLayout> {
    let excel = excel(node);
    settings(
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
            "dataPosition",
            "outline",
            "outlineData",
            "multipleFieldFilters",
            "createdVersion",
            "updatedVersion",
            "minRefreshableVersion",
        ],
        TABLE_NOTES,
        TABLE_RULES,
        &[
            "location",
            "pivotFields",
            "rowFields",
            "rowItems",
            "colFields",
            "colItems",
            "pageFields",
            "dataFields",
            "formats",
            "chartFormats",
            "pivotTableStyleInfo",
            "filters",
            "extLst",
        ],
    )?;
    if let Some(list) = child(node, "extLst")? {
        extension::check(list)?;
    }
    spend(budget, node.range().len())?;
    let mut layout = PivotLayout::new(
        decode_name(attr(node, "name")?)?,
        bound.source,
        origin(output),
    );
    layout.source_name.clone_from(&bound.source_name);
    // Excel stores its "grand totals for rows", the last column, under the name of the columns.
    layout.row_grand_totals = flag(node, "colGrandTotals")?.unwrap_or(true);
    layout.column_grand_totals = flag(node, "rowGrandTotals")?.unwrap_or(true);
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
        settings(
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
                "measureFilter",
            ],
            FIELD_NOTES,
            FIELD_RULES,
            &["items", "autoSortScope", "extLst"],
        )?;
    }
    if let Some(list) = child(node, "dataFields")? {
        known(list, &["count"], &["dataField"])?;
        for value in children(list, "dataField") {
            layout.values.push(measure(value, bound, &pivots, formats)?);
        }
        count(list, layout.values.len())?;
    }
    let n = layout.values.len();
    let style = (excel, formats);
    let (rows, row_keys) = axis(node, "rowFields", &pivots, bound, n, style, budget)?;
    let (columns, column_keys) = axis(node, "colFields", &pivots, bound, n, style, budget)?;
    layout.rows = rows;
    layout.columns = columns;
    layout.pages = axis(node, "pageFields", &pivots, bound, n, style, budget)?.0;
    filters::read(node, &pivots, bound, style, &mut layout, budget)?;
    for (slot, &pivot) in pivots.iter().enumerate() {
        let by = limits::sorted(pivot, bound, &pivots)?;
        let repeat = extension::repeats(pivot)?;
        if by.is_some() || repeat {
            let key = limits::key(bound, slot)?;
            let axes = layout.rows.iter_mut().chain(&mut layout.columns);
            let own = |field: &&mut PivotField| {
                field.field == key.field && field.name() == key.name.as_deref()
            };
            // Without an axis there is nothing to sort.
            if let Some(field) = axes.into_iter().find(own) {
                (field.by, field.repeat) = (by, repeat);
            }
        }
    }
    // Whether the labels of columns repeat in the same way is not known.
    let repeated = |f: &PivotField| f.repeat && f.form != PivotForm::Compact;
    if layout.columns.len() > 1 && layout.columns.iter().any(repeated) {
        return Err(Error::Unsupported);
    }
    if let Some(list) = child(node, "formats")? {
        layout.painted = painted::read(list, bound, &pivots, &layout)?;
    }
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
    {
        return Err(Error::Unsupported);
    }
    let first = [
        index(location, "firstDataRow")?,
        index(location, "firstDataCol")?,
    ];
    if excel {
        let mut report = PivotReport {
            excel1904: formats.system == DateSystem::Excel1904,
            values_row: n > 1 && layout.columns.is_empty() && first[0] == 2,
            ..PivotReport::default()
        };
        let frame = Frame::new(&layout, &report);
        let rows = harvest::lines(node, "rowItems", &row_keys)?;
        let columns = harvest::lines(node, "colItems", &column_keys)?;
        let size = [
            frame.first_data_row() as usize + rows.len(),
            (frame.first_data_column() as usize + columns.len())
                .max(1 + usize::from(!layout.pages.is_empty())),
        ];
        // A report whose cells do not follow the rules is kept as it is.
        if first != [frame.header_rows, frame.first_data_column()].map(|n| n as usize)
            || size != [output.row_count, output.column_count].map(|n| n as usize)
        {
            return Err(Error::Unsupported);
        }
        harvest::texts(&layout, &mut report, sheet, output, &rows, &columns);
        layout.report = Some(report);
    } else if first != [layout.columns.len() + 1, layout.rows.len()] {
        return Err(Error::Unsupported);
    }
    layout.validate().map_err(|_| Error::Unsupported)?;
    Ok(layout)
}
