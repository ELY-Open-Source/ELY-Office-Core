//! The texts of a report exist only in its cells, where Excel wrote them in the user's language.
use eoc_model::{CellRange, CellValue, PivotForm, PivotItem, PivotLayout, PivotReport, Table};
use eoc_table::pivot::{Frame, label_text};
use roxmltree::Node;

use super::{child, children, number};
use crate::{Error, Result};

pub(super) type Keys = Vec<Vec<Option<PivotItem>>>;

pub(super) struct Line {
    pub kind: Kind,
    pub path: Vec<PivotItem>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Data,
    Subtotal,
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
        let kind = match item.attribute("t").unwrap_or("data") {
            "data" => Kind::Data,
            "default" => Kind::Subtotal,
            "grand" => Kind::Grand,
            _ => return Err(Error::Unsupported),
        };
        path.truncate(item.attribute("r").map(number).transpose()?.unwrap_or(0) as usize);
        for member in children(item, "x") {
            path.push(member.attribute("v").map(number).transpose()?.unwrap_or(0) as usize);
        }
        let mut resolved = Vec::new();
        if kind != Kind::Grand {
            for (&index, keys) in path.iter().zip(keys) {
                let key = keys.get(index).and_then(Option::as_ref);
                resolved.push(key.ok_or(Error::InvalidXml)?.clone());
            }
        }
        result.push(Line {
            kind,
            path: resolved,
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

pub(super) fn texts(
    layout: &PivotLayout,
    report: &mut PivotReport,
    table: &Table,
    output: CellRange,
    rows: &[Line],
    columns: &[Line],
) {
    let sheet = Sheet { table, output };
    let frame = Frame::new(layout, report);
    let (top, left) = (frame.first_data_row(), frame.first_data_column());
    let several = layout.values.len() > 1;
    for (i, page) in layout.pages.iter().enumerate() {
        match page.include.as_deref() {
            None => report.all = report.all.take().or_else(|| sheet.text(i as u32, 1)),
            Some([_]) => {}
            Some(_) => report.several = report.several.take().or_else(|| sheet.text(i as u32, 1)),
        }
    }
    let compact = layout
        .rows
        .iter()
        .position(|f| f.form == PivotForm::Compact);
    report.rows = compact.and_then(|i| sheet.text(top - 1, frame.label_columns[i]));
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
    let mut labels = Vec::new();
    let field = |rows: bool, line: &Line| {
        let fields = if rows { &layout.rows } else { &layout.columns };
        line.path.len().checked_sub(1).and_then(|i| fields.get(i))
    };
    for (i, line) in rows.iter().enumerate() {
        let column = match line.path.len() {
            0 => 0,
            depth => frame.label_columns[depth - 1],
        };
        labels.push((line, field(true, line), sheet.text(top + i as u32, column)));
    }
    if !layout.columns.is_empty() {
        for (j, line) in columns.iter().enumerate() {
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
            (Kind::Data, Some(item)) if item.is_blank() => {
                report.blank.get_or_insert(text);
            }
            (Kind::Subtotal, Some(item)) if report.subtotal.is_none() => {
                let Some(field) = field else { continue };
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
