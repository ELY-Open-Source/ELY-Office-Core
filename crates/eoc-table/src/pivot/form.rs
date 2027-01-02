//! Excel report layouts, ECMA-376 Part 1 §§18.10.1.49, 18.10.1.69, 18.10.1.73.
use std::sync::atomic::AtomicBool;

use eoc_model::{
    CalculatedValue as Value, PivotCache, PivotField, PivotForm, PivotFunction, PivotItem,
    PivotLayout, PivotMeasure, PivotReport,
};

use crate::format::{DateSystem, Locale, NumberFormat};

use super::report::Report;
use super::{AxisItem, ItemKind, Result, cancelled, unstacked};

/// Where the parts of a report layout stand, relative to its first cell.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Frame {
    /// The first row below the report filters.
    pub top: u32,
    pub header_rows: u32,
    /// The label column of each row field.
    pub label_columns: Vec<u32>,
}

impl Frame {
    /// With values on an axis the columns are those of the `unstacked` layout.
    pub fn new(layout: &PivotLayout, report: &PivotReport) -> Self {
        if let Some(layout) = unstacked(layout) {
            return Self::new(&layout, report);
        }
        let pages = layout.page_size().0;
        let several = layout.values.len() > 1;
        let header_rows = if layout.columns.is_empty() {
            1 + u32::from(several && report.values_row)
        } else {
            layout.columns.len() as u32 + 1 + u32::from(several)
        };
        let mut column = 0;
        let mut label_columns = Vec::new();
        for (i, _) in layout.rows.iter().enumerate() {
            if i > 0 && layout.rows[i - 1].form != PivotForm::Compact {
                column += 1;
            }
            label_columns.push(column);
        }
        Self {
            // An empty row separates the filters from the body.
            top: pages + u32::from(pages > 0),
            header_rows,
            label_columns,
        }
    }

    pub fn first_data_row(&self) -> u32 {
        self.top + self.header_rows
    }

    pub fn first_data_column(&self) -> u32 {
        self.label_columns.last().map_or(0, |column| column + 1)
    }
}

/// How many leading keys an item shares with the one before it.
pub fn repeated(items: &[AxisItem], index: usize) -> usize {
    let path = &items[index].path;
    let shared = index.checked_sub(1).map_or(0, |i| {
        let before = &items[i].path;
        path.iter().zip(before).take_while(|(a, b)| a == b).count()
    });
    shared.min(path.len().saturating_sub(1))
}

/// The text a label shows for an item, also inside a subtotal label.
pub fn label_text(item: &PivotItem, field: &PivotField, report: &PivotReport) -> String {
    if let Some(caption) = field.caption(item) {
        return caption.to_owned();
    }
    let system = if report.excel1904 {
        DateSystem::Excel1904
    } else {
        DateSystem::Excel1900
    };
    let value = item.value();
    if let (Value::Number(_), Some(code)) = (&value, &field.format)
        && let Ok(format) = NumberFormat::parse(code)
        && let Ok(shown) = format.render(&value, Locale::default(), system)
    {
        return shown.text;
    }
    match value {
        Value::Text(s) | Value::Error(s) => s,
        Value::Number(n) => n.to_string(),
        Value::Boolean(b) => b.to_string().to_uppercase(),
        Value::Blank => report.blank.clone().unwrap_or_default(),
    }
}

/// The English word for a chosen subtotal.
pub fn function_word(function: PivotFunction) -> &'static str {
    match function {
        PivotFunction::Sum => "Sum",
        PivotFunction::Count | PivotFunction::CountNumbers => "Count",
        PivotFunction::Average => "Average",
        PivotFunction::Min => "Min",
        PivotFunction::Max => "Max",
        PivotFunction::Product => "Product",
        PivotFunction::StdDev => "StdDev",
        PivotFunction::StdDevP => "StdDevp",
        PivotFunction::Variance => "Var",
        PivotFunction::VarianceP => "Varp",
    }
}

struct Writer<'a> {
    out: &'a mut Report,
    layout: &'a PivotLayout,
    /// The values, also when the layout has them as a field.
    values: &'a [PivotMeasure],
    texts: &'a PivotReport,
    names: &'a [String],
    budget: &'a mut usize,
}

impl Writer<'_> {
    fn put(&mut self, row: u32, column: u32, value: Value) -> Result<()> {
        if column < self.out.range.column_count {
            self.out
                .put(row as usize, column as usize, value, self.budget)?;
        }
        Ok(())
    }

    /// The format of a label, whether the cell has a text or not.
    fn format(&mut self, row: u32, column: u32, field: &PivotField) {
        if let Some(code) = &field.format {
            self.out.labels.insert((row, column), code.clone());
        }
    }

    fn text(&mut self, row: u32, column: u32, text: Option<&str>) -> Result<()> {
        match text.filter(|text| !text.is_empty()) {
            Some(text) => self.put(row, column, Value::Text(text.into())),
            None => Ok(()),
        }
    }

    fn item(&mut self, at: (u32, u32), item: &PivotItem, field: &PivotField) -> Result<()> {
        let (row, column) = at;
        if let Some(caption) = field.caption(item) {
            self.text(row, column, Some(caption))
        } else if item.is_blank() {
            self.text(row, column, self.texts.blank.as_deref())
        } else {
            self.put(row, column, item.value())
        }
    }

    fn subtotal(&self, item: &PivotItem, field: &PivotField) -> String {
        let label = label_text(item, field, self.texts);
        if let Some(caption) = &field.subtotal_caption {
            return caption.replace('?', &label);
        }
        match &self.texts.subtotal {
            Some([before, after]) => format!("{before}{label}{after}"),
            None => label,
        }
    }

    /// The label of a total that holds one of several values.
    fn total(&self, item: &AxisItem, field: Option<&PivotField>) -> Option<String> {
        if let (Some(function), Some(key), Some(field)) = (item.function, item.path.last(), field) {
            let label = label_text(key, field, self.texts);
            return Some(format!("{label} {}", self.chosen(function, item.value)));
        }
        let caption = &self.values.get(item.value? as usize)?.caption;
        if let (Some(key), Some(field)) = (item.path.last(), field) {
            return Some(format!("{} {caption}", label_text(key, field, self.texts)));
        }
        let mut known = self.texts.totals.iter();
        let known = known.find(|(name, _)| name == caption);
        let text = known.map(|(_, text)| text.clone());
        text.or_else(|| Some(format!("{} {caption}", self.grand_total()?)))
    }

    /// What follows the item in the label of a chosen subtotal.
    fn chosen(&self, function: PivotFunction, value: Option<u32>) -> String {
        let mut words = self.texts.functions.iter();
        let word = words.find(|(own, _)| *own == function);
        let word = word.map_or(function_word(function), |(_, word)| word);
        let Some(place) = value else {
            return word.to_owned();
        };
        let mut known = self.texts.stacked.iter();
        if let Some((.., text)) = known.find(|own| (own.0, own.1) == (function, place)) {
            return text.clone();
        }
        // A calculated field has no name among those of the source.
        let value = self.values.get(place as usize);
        let name = value.and_then(|value| self.names.get(value.field as usize));
        let name = name.or(value.map(|value| &value.caption));
        format!("{word} of {}", name.map_or("", String::as_str))
    }

    fn grand_total(&self) -> Option<&str> {
        let layout = self.layout;
        layout
            .grand_total_caption
            .as_deref()
            .or(self.texts.grand_total.as_deref())
    }

    fn pages(&mut self, names: &[String]) -> Result<()> {
        let places = self.layout.page_places();
        for (field, (row, column)) in self.layout.pages.iter().zip(places) {
            self.text(row, column, Some(field.title(names)))?;
            self.format(row, column + 1, field);
            match field.include.as_deref() {
                None => self.text(row, column + 1, self.texts.all.as_deref())?,
                Some([item]) => self.item((row, column + 1), item, field)?,
                Some(_) => self.text(row, column + 1, self.texts.several.as_deref())?,
            }
        }
        Ok(())
    }

    fn stacked(&self) -> bool {
        self.values.len() > self.layout.values.len()
    }

    fn headings(&mut self, frame: &Frame, names: &[String]) -> Result<()> {
        let layout = self.layout;
        let last = frame.first_data_row() - 1;
        let first = frame.first_data_column();
        let mut previous = None;
        for (field, &column) in layout.rows.iter().zip(&frame.label_columns) {
            if previous.replace(column) == Some(column) {
                continue;
            }
            let alone = layout.rows.len() == 1 && field.field as usize + 1 == names.len();
            let caption = if field.form == PivotForm::Compact && !(alone && self.stacked()) {
                self.texts.rows.as_deref()
            } else {
                Some(field.title(names))
            };
            self.text(last, column, caption)?;
        }
        let Some(outer) = layout.columns.first() else {
            if frame.header_rows > 1 {
                self.text(frame.top, first, self.texts.values.as_deref())?;
            }
            return Ok(());
        };
        if let [value] = layout.values.as_slice() {
            self.text(frame.top, 0, Some(&value.caption))?;
        }
        if outer.form == PivotForm::Compact {
            return self.text(frame.top, first, self.texts.columns.as_deref());
        }
        for (i, field) in layout.columns.iter().enumerate() {
            let name = field.title(names);
            self.text(frame.top, first + i as u32, Some(name))?;
        }
        if layout.values.len() > 1 {
            let column = first + layout.columns.len() as u32;
            self.text(frame.top, column, self.texts.values.as_deref())?;
        }
        Ok(())
    }

    fn columns(&mut self, frame: &Frame, items: &[AxisItem]) -> Result<()> {
        let layout = self.layout;
        let last = frame.first_data_row() - 1;
        let several = layout.values.len() > 1;
        for (j, item) in items.iter().enumerate() {
            let left = frame.first_data_column() + (j * layout.values.len()) as u32;
            for (k, measure) in layout.values.iter().enumerate() {
                let column = left + k as u32;
                let caption = Some(measure.caption.as_str());
                match item.kind {
                    ItemKind::Detail | ItemKind::Heading => {
                        if several || layout.columns.is_empty() {
                            self.text(last, column, caption)?;
                        }
                    }
                    ItemKind::Subtotal if several => {
                        let row = frame.top + item.path.len() as u32;
                        let field = &layout.columns[item.path.len() - 1];
                        let label = label_text(&item.path[item.path.len() - 1], field, self.texts);
                        self.format(row, column, field);
                        let text = format!("{label} {}", measure.caption);
                        self.text(row, column, Some(&text))?;
                    }
                    ItemKind::Subtotal | ItemKind::Across => {
                        let level = self.level(item, &layout.columns);
                        let row = frame.top + 1 + level as u32;
                        let field = &layout.columns[level];
                        let text = self.total(item, Some(field));
                        let text = text.unwrap_or_else(|| {
                            self.subtotal(&item.path[item.path.len() - 1], field)
                        });
                        self.format(row, column, field);
                        self.text(row, column, Some(&text))?;
                    }
                    ItemKind::GrandTotal => {
                        if let Some(outer) = layout.columns.first() {
                            self.format(frame.top + 1, column, outer);
                        }
                        let totals = &self.texts.totals;
                        let known = totals.iter().find(|(name, _)| *name == measure.caption);
                        if let Some((_, text)) = known.filter(|_| several) {
                            self.text(frame.top + 1, column, Some(text))?;
                        } else {
                            let text = self.total(item, None);
                            let text = text.or_else(|| self.grand_total().map(str::to_owned));
                            self.text(frame.top + 1, column, text.as_deref())?;
                            if several {
                                self.text(last, column, caption)?;
                            }
                        }
                    }
                }
            }
            if item.kind == ItemKind::Detail {
                for (level, key) in item.path.iter().enumerate().skip(repeated(items, j)) {
                    let row = frame.top + 1 + level as u32;
                    self.item((row, left), key, &layout.columns[level])?;
                    self.format(row, left, &layout.columns[level]);
                }
            }
        }
        Ok(())
    }

    /// The field that the last item of a total belongs to.
    fn level(&self, item: &AxisItem, fields: &[PivotField]) -> usize {
        if item.kind == ItemKind::Across {
            fields.len() - 1
        } else {
            item.path.len() - 1
        }
    }

    /// Labels that share a column are set in by their level.
    fn indent(&mut self, row: u32, frame: &Frame, level: usize) {
        // Without row fields the only line has no label.
        let form = self.layout.rows.get(level).map(|field| field.form);
        if form == Some(PivotForm::Compact) {
            let column = frame.label_columns[level];
            let above = frame.label_columns[..level].iter();
            let step = above.filter(|other| **other == column).count() as u32;
            self.out.indents.insert((row, column), step);
        }
    }

    /// Labels that an earlier line has shown already.
    fn repeat(&mut self, row: u32, frame: &Frame, path: &[PivotItem]) -> Result<()> {
        let fields = self.layout.rows.iter().zip(&frame.label_columns);
        for (key, (field, &column)) in path.iter().zip(fields) {
            if field.repeat && field.form != PivotForm::Compact {
                self.item((row, column), key, field)?;
            }
        }
        Ok(())
    }

    fn rows(&mut self, frame: &Frame, items: &[AxisItem], stop: &AtomicBool) -> Result<()> {
        for (i, item) in items.iter().enumerate() {
            if i.is_multiple_of(1024) {
                cancelled(stop)?;
            }
            let row = frame.first_data_row() + i as u32;
            match item.kind {
                ItemKind::GrandTotal => {
                    let text = self.total(item, None);
                    let text = text.or_else(|| self.grand_total().map(str::to_owned));
                    self.text(row, 0, text.as_deref())?;
                    self.format(row, 0, &self.layout.rows[0]);
                    self.indent(row, frame, 0);
                }
                ItemKind::Subtotal | ItemKind::Across => {
                    let level = self.level(item, &self.layout.rows);
                    let field = &self.layout.rows[level];
                    let text = self.total(item, Some(field));
                    let text = text.unwrap_or_else(|| self.subtotal(&item.path[level], field));
                    self.text(row, frame.label_columns[level], Some(&text))?;
                    self.format(row, frame.label_columns[level], field);
                    if item.kind == ItemKind::Subtotal {
                        self.repeat(row, frame, &item.path[..level])?;
                    }
                    self.indent(row, frame, level);
                }
                ItemKind::Detail | ItemKind::Heading => {
                    let labels = item.path.iter().zip(&frame.label_columns);
                    let labels = labels.zip(&self.layout.rows);
                    self.indent(row, frame, item.path.len().saturating_sub(1));
                    self.repeat(row, frame, &item.path[..repeated(items, i)])?;
                    for ((key, &column), field) in labels.skip(repeated(items, i)) {
                        self.item((row, column), key, field)?;
                        self.format(row, column, field);
                    }
                }
            }
        }
        Ok(())
    }
}

pub(super) fn labels(
    out: &mut Report,
    layout: &PivotLayout,
    texts: &PivotReport,
    cache: &PivotCache,
    budget: &mut usize,
    stop: &AtomicBool,
) -> Result<()> {
    let frame = Frame::new(layout, texts);
    let mut names = cache.fields().to_vec();
    let opened = unstacked(layout);
    if opened.is_some() {
        names.push(texts.values.clone().unwrap_or_default());
    }
    let rows = std::mem::take(&mut out.rows);
    let columns = std::mem::take(&mut out.columns);
    let mut writer = Writer {
        out,
        layout: opened.as_ref().unwrap_or(layout),
        values: &layout.values,
        texts,
        names: &names,
        budget,
    };
    writer.pages(&names)?;
    writer.headings(&frame, &names)?;
    writer.columns(&frame, &columns)?;
    writer.rows(&frame, &rows, stop)?;
    out.rows = rows;
    out.columns = columns;
    Ok(())
}
