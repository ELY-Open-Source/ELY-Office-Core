//! The texts of a report exist only in its cells, where Excel wrote them in the user's language.
use eoc_model::{
    CellRange, CellValue, PivotAxis, PivotForm, PivotFunction, PivotItem, PivotLayout, PivotReport,
    PivotStack, Table,
};
use eoc_table::pivot::{Frame, label_text, unstacked};
use roxmltree::Node;

use super::layout::{EVERY, SUBTOTALS};
use super::{child, children, number};
use crate::{Error, Result};

pub(super) type Keys = Vec<Vec<Option<PivotItem>>>;

pub(super) struct Line {
    pub kind: Kind,
    pub path: Vec<PivotItem>,
    /// The chosen function of a subtotal.
    pub function: Option<PivotFunction>,
    /// The number of the value that the line belongs to.
    pub value: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Data,
    Subtotal,
    /// A chosen subtotal of the innermost field over all items outside it.
    Across,
    Grand,
}

/// A word that no cell shows yet is known only when the others are the English ones.
fn complete(report: &mut PivotReport, caption: Option<&str>) {
    let english = [
        (report.grand_total.as_deref().or(caption), "Grand Total"),
        (report.rows.as_deref(), "Row Labels"),
        (report.columns.as_deref(), "Column Labels"),
    ];
    if !english.iter().any(|(own, word)| *own == Some(*word)) {
        return;
    }
    let word = |own: &mut Option<String>, word: &str| {
        own.get_or_insert_with(|| word.to_owned());
    };
    word(&mut report.blank, "(blank)");
    word(&mut report.all, "(All)");
    word(&mut report.several, "(Multiple Items)");
    report
        .subtotal
        .get_or_insert_with(|| [String::new(), " Total".to_owned()]);
}

/// Resolves the stored lines of one axis. The data layout field at the end adds no key.
pub(super) fn lines(root: Node<'_, '_>, name: &'static str, keys: &Keys) -> Result<Vec<Line>> {
    let Some(list) = child(root, name)? else {
        return Ok(Vec::new());
    };
    let mut path = Vec::<usize>::new();
    let mut result = Vec::new();
    for item in children(list, "i") {
        let (mut kind, function) = match item.attribute("t").unwrap_or("data") {
            "data" => (Kind::Data, None),
            "default" => (Kind::Subtotal, None),
            "grand" => (Kind::Grand, None),
            name => {
                let mut known = SUBTOTALS.iter();
                let found = known.find(|(.., own)| *own == name);
                (Kind::Subtotal, Some(found.ok_or(Error::Unsupported)?.0))
            }
        };
        path.truncate(item.attribute("r").map(number).transpose()?.unwrap_or(0) as usize);
        for member in children(item, "x") {
            path.push(member.attribute("v").map(number).transpose()?.unwrap_or(0) as usize);
        }
        let mut resolved = Vec::new();
        let outer = path.iter().take_while(|index| **index == EVERY as usize);
        let outer = outer.count();
        if outer > 0 {
            if function.is_none() || outer + 1 != path.len() || path.len() != keys.len() {
                return Err(Error::Unsupported);
            }
            kind = Kind::Across;
        }
        if kind != Kind::Grand {
            for (&index, keys) in path.iter().zip(keys).skip(outer) {
                let key = keys.get(index).and_then(Option::as_ref);
                resolved.push(key.ok_or(Error::InvalidXml)?.clone());
            }
        }
        result.push(Line {
            kind,
            path: resolved,
            function,
            value: item.attribute("i").map(number).transpose()?.unwrap_or(0) as usize,
        });
    }
    Ok(result)
}

struct Sheet<'a> {
    table: &'a Table,
    output: CellRange,
}

impl Sheet<'_> {
    fn text(&self, row: u32, column: u32) -> Option<String> {
        if row >= self.output.row_count || column >= self.output.column_count {
            return None;
        }
        let at = (
            self.output.first_row + row,
            self.output.first_column + column,
        );
        match self.table.value(at.0, at.1) {
            CellValue::Text(s) if !s.trim().is_empty() => Some(s),
            _ => None,
        }
    }
}

/// The words of chosen subtotals, which stand behind the item.
fn words(
    sheet: &Sheet<'_>,
    layout: &PivotLayout,
    report: &mut PivotReport,
    frame: &Frame,
    lines: [&[Line]; 2],
    stack: Option<PivotStack>,
) {
    for (axis, lines) in lines.into_iter().enumerate() {
        let fields = if axis == 0 {
            &layout.rows
        } else {
            &layout.columns
        };
        for (index, line) in lines.iter().enumerate() {
            let (Some(function), Some(item)) = (line.function, line.path.last()) else {
                continue;
            };
            let level = match line.kind {
                Kind::Across => fields.len() - 1,
                _ => line.path.len() - 1,
            };
            let Some(field) = fields.get(level) else {
                continue;
            };
            let text = if axis == 0 {
                sheet.text(
                    frame.first_data_row() + index as u32,
                    frame.label_columns[level],
                )
            } else {
                let column = frame.first_data_column() + index as u32;
                sheet.text(frame.top + 1 + level as u32, column)
            };
            let label = label_text(item, field, report);
            let word = text.as_deref().and_then(|text| text.strip_prefix(&label));
            let word = word.map(str::trim).filter(|word| !word.is_empty());
            let Some(word) = word.map(str::to_owned) else {
                continue;
            };
            // A field outside stacked values has one such line for each of them.
            let outside = stack.is_some_and(|stack| {
                (stack.axis == PivotAxis::Rows) == (axis == 0) && level < stack.position as usize
            });
            let value = line.value as u32;
            if outside {
                let known =
                    |own: &(PivotFunction, u32, String)| (own.0, own.1) == (function, value);
                if !report.stacked.iter().any(known) {
                    report.stacked.push((function, value, word));
                }
            } else if !report.functions.iter().any(|(own, _)| *own == function) {
                report.functions.push((function, word));
            }
        }
    }
}

pub(super) fn texts(
    layout: &PivotLayout,
    report: &mut PivotReport,
    table: &Table,
    output: CellRange,
    rows: &[Line],
    columns: &[Line],
) {
    let sheet = Sheet { table, output };
    let (stack, values) = (layout.stack(), &layout.values);
    let opened = unstacked(layout);
    let layout = opened.as_ref().unwrap_or(layout);
    let frame = Frame::new(layout, report);
    let (top, left) = (frame.first_data_row(), frame.first_data_column());
    let several = layout.values.len() > 1;
    for (page, (row, column)) in layout.pages.iter().zip(layout.page_places()) {
        match page.include.as_deref() {
            None => report.all = report.all.take().or_else(|| sheet.text(row, column + 1)),
            Some([_]) => {}
            Some(_) => {
                report.several = report
                    .several
                    .take()
                    .or_else(|| sheet.text(row, column + 1));
            }
        }
    }
    let compact = layout
        .rows
        .iter()
        .position(|f| f.form == PivotForm::Compact);
    report.rows = compact.and_then(|i| sheet.text(top - 1, frame.label_columns[i]));
    if let Some(stack) = stack {
        let place = stack.position;
        let heading = match stack.axis {
            PivotAxis::Rows if stack.form != PivotForm::Compact || layout.rows.len() == 1 => {
                sheet.text(top - 1, frame.label_columns[place as usize])
            }
            PivotAxis::Columns if stack.form != PivotForm::Compact => {
                sheet.text(frame.top, left + place)
            }
            _ => None,
        };
        if layout.rows.len() == 1 && stack.axis == PivotAxis::Rows {
            report.rows = None;
        }
        report.values = heading;
        // Totals of one value have a label with its name, which tells nothing about other totals.
        let lines = if stack.axis == PivotAxis::Rows {
            rows
        } else {
            columns
        };
        for (i, line) in lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.kind == Kind::Grand)
        {
            let text = match stack.axis {
                PivotAxis::Rows => sheet.text(top + i as u32, 0),
                _ => sheet.text(frame.top + 1, left + i as u32),
            };
            if let (Some(value), Some(text)) = (values.get(line.value), text) {
                report.totals.push((value.caption.clone(), text));
            }
        }
    }
    let named = |axis: PivotAxis, line: &Line| {
        stack.is_some_and(|stack| {
            let outer = line.path.len() <= stack.position as usize;
            stack.axis == axis && line.kind != Kind::Data && outer
        })
    };
    match layout.columns.first() {
        Some(outer) if outer.form == PivotForm::Compact => {
            report.columns = sheet.text(frame.top, left);
        }
        Some(_) if several => {
            report.values = sheet.text(frame.top, left + layout.columns.len() as u32);
        }
        None if report.values_row => report.values = sheet.text(frame.top, left),
        _ => {}
    }
    words(&sheet, layout, report, &frame, [rows, columns], stack);
    let mut labels = Vec::new();
    let field = |rows: bool, line: &Line| {
        let fields = if rows { &layout.rows } else { &layout.columns };
        line.path.len().checked_sub(1).and_then(|i| fields.get(i))
    };
    for (i, line) in rows.iter().enumerate() {
        if line.function.is_some() || named(PivotAxis::Rows, line) {
            continue;
        }
        let column = match line.path.len() {
            0 => 0,
            depth => frame.label_columns[depth - 1],
        };
        labels.push((line, field(true, line), sheet.text(top + i as u32, column)));
    }
    if !layout.columns.is_empty() {
        for (j, line) in columns.iter().enumerate() {
            if line.function.is_some() || named(PivotAxis::Columns, line) {
                continue;
            }
            let row = frame.top + line.path.len().max(1) as u32;
            let text = sheet.text(row, left + j as u32);
            if !several || line.kind == Kind::Data {
                labels.push((line, field(false, line), text));
            } else if line.kind == Kind::Grand
                && let Some(text) = text
                && let Some(measure) = layout.values.get(report.totals.len())
            {
                report.totals.push((measure.caption.clone(), text));
            }
        }
    }
    for (line, field, text) in labels {
        let Some(text) = text else { continue };
        match (line.kind, line.path.last()) {
            (Kind::Grand, _) => {
                if layout.grand_total_caption.is_none() && report.grand_total.is_none() {
                    report.grand_total = Some(text);
                }
            }
            (Kind::Data, Some(item))
                if item.is_blank() && field.is_none_or(|own| own.caption(item).is_none()) =>
            {
                report.blank.get_or_insert(text);
            }
            (Kind::Subtotal, Some(item)) if report.subtotal.is_none() => {
                let Some(field) = field.filter(|own| own.subtotal_caption.is_none()) else {
                    continue;
                };
                let label = label_text(item, field, report);
                report.subtotal = text
                    .split_once(label.as_str())
                    .filter(|_| !label.is_empty())
                    .map(|(before, after)| [before.to_owned(), after.to_owned()]);
            }
            _ => {}
        }
    }
    complete(report, layout.grand_total_caption.as_deref());
}
