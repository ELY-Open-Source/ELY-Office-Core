use eoc_model::{
    CalculatedValue, CellRange, PivotAxis, PivotField, PivotForm, PivotFunction as Function,
    PivotItem, PivotLayout, PivotMeasure, PivotReport, PivotStack, Table,
};
use eoc_table::format::DateSystem;
use eoc_table::pivot::Frame;
use roxmltree::Node;

use super::{
    Bound, attr, child, children, count, decode_name, excel, extension, fields, filters, flag,
    harvest, index, known, limits, number, origin, painted, show, spaced, spend,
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

/// The attribute of a field and the kind of a line for each chosen subtotal.
pub(super) const SUBTOTALS: [(Function, &str, &str); 11] = [
    (Function::Sum, "sumSubtotal", "sum"),
    (Function::Count, "countASubtotal", "countA"),
    (Function::Average, "avgSubtotal", "avg"),
    (Function::Max, "maxSubtotal", "max"),
    (Function::Min, "minSubtotal", "min"),
    (Function::Product, "productSubtotal", "product"),
    (Function::CountNumbers, "countSubtotal", "count"),
    (Function::StdDev, "stdDevSubtotal", "stdDev"),
    (Function::StdDevP, "stdDevPSubtotal", "stdDevP"),
    (Function::Variance, "varSubtotal", "var"),
    (Function::VarianceP, "varPSubtotal", "varP"),
];

/// Stands for all items of a field outside the innermost one.
pub(super) const EVERY: u32 = 1_048_832;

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
    ("mergeItem", false),
    ("gridDropZones", false),
    ("showEmptyRow", false),
    ("showEmptyCol", false),
    ("showError", false),
    ("subtotalHiddenItems", false),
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
    let mut id = index(field, "fld")?;
    let own = bound
        .fields
        .get(id)
        .and_then(|field| field.formula.as_ref());
    let default = if let Some(own) = own {
        let before = bound.fields[..id].iter().filter(|field| field.made());
        id = bound.cache.fields().len() + before.count();
        &own.name
    } else {
        bound.cache.fields().get(id).ok_or(Error::Unsupported)?
    };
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
        let chosen = SUBTOTALS.iter().any(|(.., name)| *name == kind);
        if !chosen && !matches!(kind, "data" | "default" | "grand" | "blank") {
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

/// The fields of an axis, the keys of their items, and the place of the values among them.
type Axis = (Vec<PivotField>, harvest::Keys, Option<usize>);

fn axis(
    root: Node<'_, '_>,
    key: &'static str,
    source: &[Node<'_, '_>],
    bound: &Bound,
    measures: usize,
    (excel, formats): (bool, &show::Formats),
    budget: &mut usize,
) -> Result<Axis> {
    let (name, items, element) = match key {
        "rowFields" => ("axisRow", "rowItems", "field"),
        "colFields" => ("axisCol", "colItems", "field"),
        _ => ("axisPage", "", "pageField"),
    };
    let mut fields = Vec::new();
    let mut keys = Vec::new();
    let mut limits = Vec::new();
    let mut data = None;
    if let Some(list) = child(root, key)? {
        known(list, &["count"], &[element])?;
        let mut positions = 0;
        for node in children(list, element) {
            positions += 1;
            let (id, selected) = if element == "field" {
                known(node, &["x"], &[])?;
                if node.attribute("x") == Some("-2") {
                    if measures == 0 || data.is_some() {
                        return Err(Error::Unsupported);
                    }
                    data = Some(fields.len());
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
    Ok((fields, keys, data))
}

/// Whether a plain report without values lists the totals that Excel shows there.
fn totals(node: Node<'_, '_>, layout: &PivotLayout) -> Result<bool> {
    if !layout.values.is_empty() {
        return Ok(true);
    }
    for (items, fields, wanted) in [
        ("rowItems", &layout.rows, layout.column_grand_totals),
        ("colItems", &layout.columns, layout.row_grand_totals),
    ] {
        let Some(list) = child(node, items)?.filter(|_| wanted && !fields.is_empty()) else {
            continue;
        };
        if !children(list, "i").any(|item| item.attribute("t") == Some("grand")) {
            return Ok(false);
        }
    }
    Ok(true)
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
            "dataOnRows",
            "pageWrap",
            "pageOverThenDown",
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
    layout.width = bound.cache.fields().len() as u32;
    layout.source_name.clone_from(&bound.source_name);
    layout.lost.clone_from(&bound.lost);
    if layout.lost.is_some() {
        layout.source.table = output.table;
    }
    let made = bound
        .fields
        .iter()
        .filter_map(|field| field.formula.clone());
    layout.calculated = made.collect();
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
        let mut names = vec![
            "axis",
            "dataField",
            "defaultSubtotal",
            "compact",
            "outline",
            "showAll",
            "multipleItemSelectionAllowed",
            "includeNewItemsInFilter",
            "measureFilter",
            "name",
            "subtotalCaption",
        ];
        names.extend(SUBTOTALS.iter().map(|(_, name, _)| *name));
        settings(
            pivot,
            &names,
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
    let (rows, mut row_keys, above) = axis(node, "rowFields", &pivots, bound, n, style, budget)?;
    let (columns, mut column_keys, beside) =
        axis(node, "colFields", &pivots, bound, n, style, budget)?;
    layout.rows = rows;
    layout.columns = columns;
    let place = match (above, beside) {
        (Some(place), None) => Some((PivotAxis::Rows, place, &mut row_keys)),
        (None, Some(place)) if place < layout.columns.len() => {
            Some((PivotAxis::Columns, place, &mut column_keys))
        }
        (None, Some(_)) => None,
        (None, None) if n < 2 => None,
        _ => return Err(Error::Unsupported),
    };
    if let Some((axis, place, keys)) = place {
        if !excel || n < 2 {
            return Err(Error::Unsupported);
        }
        let compact = flag(node, "compactData")?.unwrap_or(true);
        let outline = flag(node, "outlineData")?.unwrap_or(false);
        let captions = layout.values.iter().map(|value| {
            let item = PivotItem::try_from(CalculatedValue::Text(value.caption.clone()));
            item.map(Some).map_err(|_| Error::Unsupported)
        });
        keys.insert(place, captions.collect::<Result<_>>()?);
        layout.stack = Some(PivotStack {
            axis,
            position: place as u32,
            form: match (compact, outline) {
                (true, _) => PivotForm::Compact,
                (false, true) => PivotForm::Outline,
                (false, false) => PivotForm::Tabular,
            },
        });
    }
    layout.pages = axis(node, "pageFields", &pivots, bound, n, style, budget)?.0;
    layout.page_wrap = node
        .attribute("pageWrap")
        .map(number)
        .transpose()?
        .unwrap_or(0);
    layout.pages_across = flag(node, "pageOverThenDown")? == Some(true);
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
        // Which cells these looks reach between stacked values is not measured.
        let chosen = layout.placed().any(|field| !field.totals.is_empty());
        if layout.stack.is_some() || chosen {
            return Err(Error::Unsupported);
        }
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
    let amount = |name| location.attribute(name).map(number).transpose();
    let size = (
        amount("rowPageCount")?.unwrap_or(0),
        amount("colPageCount")?.unwrap_or(1),
    );
    let (rows, columns) = layout.page_size();
    if size != (rows, columns.max(1)) {
        return Err(Error::Unsupported);
    }
    let first = [
        index(location, "firstDataRow")?,
        index(location, "firstDataCol")?,
    ];
    if excel {
        let mut report = PivotReport {
            excel1904: formats.system == DateSystem::Excel1904,
            values_row: n > 1
                && layout.stack.is_none()
                && layout.columns.is_empty()
                && first[0] == 2,
            ..PivotReport::default()
        };
        let frame = Frame::new(&layout, &report);
        let rows = harvest::lines(node, "rowItems", &row_keys)?;
        let columns = harvest::lines(node, "colItems", &column_keys)?;
        let size = [
            frame.first_data_row() as usize + rows.len(),
            (frame.first_data_column() as usize + columns.len()).max(layout.page_width() as usize),
        ];
        // A report whose cells do not follow the rules is kept as it is.
        if first != [frame.header_rows, frame.first_data_column()].map(|n| n as usize)
            || size != [output.row_count, output.column_count].map(|n| n as usize)
        {
            return Err(Error::Unsupported);
        }
        harvest::texts(&layout, &mut report, sheet, output, &rows, &columns);
        layout.report = Some(report);
    } else {
        let size = |layout: &PivotLayout| {
            let (rows, columns) = layout.plain_headings();
            first == [rows as usize, columns as usize]
        };
        layout.tight = rows > 0 && !spaced(node) || !size(&layout) || !totals(node, &layout)?;
        if !size(&layout) || layout.tight && rows > 0 && spaced(node) {
            return Err(Error::Unsupported);
        }
    }
    layout.validate().map_err(|_| Error::Unsupported)?;
    Ok(layout)
}
