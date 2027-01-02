//! Worksheet cells from the values, formats and looks that spreadsheets write into their tables.

use std::collections::HashMap;
use std::sync::Arc;

use eoc_model::{
    Alignment, BorderLine, BorderStyle, CalculatedValue, Cell, CellAddress, CellAlignment,
    CellBorder, CellBorders, CellFill, CellHorizontal, CellLayout, CellLook, CellRange, CellValue,
    CellVertical, Clip, ClipContent, ClipPart, Document, Format, LineStyle, Location, Model,
    Object, ObjectId, Snapshot, Style, StyleId, Table, TableLayout, VerticalAlign,
};
use eoc_table::format::{Culture, NumberFormat, text_number};
use eoc_table::grid::shown_text;

use super::blocks::cell_format;
use super::build::PlacedCell;
use crate::{ConversionDifference, ConversionEffect, ConversionSubject, Error, Result};

/// The value of a cell as the fragment states it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Stated {
    /// Only the shown text.
    #[default]
    Shown,
    Text,
    Number(f64),
    Boolean(bool),
    /// The shown text is a logical value or an error.
    Mark,
}

#[derive(Clone, Debug, Default)]
pub(super) struct SheetCell {
    pub value: Stated,
    pub format: Option<String>,
    pub wrap: bool,
    /// The text runs over its neighbors without a merge.
    pub unmerged: bool,
    /// Degrees counterclockwise.
    pub rotation: i16,
}

/// What could not be taken over as it was.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Placed {
    /// The value comes from rounded text.
    pub rounded: bool,
    /// The number format is not one that this program knows.
    pub unformatted: bool,
    /// The column was too narrow for the value, of which nothing is left.
    pub covered: bool,
}

pub(super) struct Spreadsheet {
    culture: Culture,
    /// The separators of decimals and groups in the shown text.
    separators: Option<(char, char)>,
    styles: HashMap<String, StyleId>,
    look: Arc<CellLook>,
}

impl Spreadsheet {
    pub(super) fn new(culture: Culture) -> Self {
        Self {
            culture,
            separators: None,
            styles: HashMap::new(),
            look: Arc::default(),
        }
    }

    pub(super) fn separate(&mut self, decimal: char, group: char) {
        self.separators = Some((decimal, group));
    }

    /// Cells with one format share its style.
    pub(super) fn style(&mut self, model: &mut Model, format: Format) -> Result<Option<StyleId>> {
        if format == Format::default() {
            return Ok(None);
        }
        let key = format!("{format:?}");
        if let Some(id) = self.styles.get(&key) {
            return Ok(Some(*id));
        }
        let id = model.insert_style(Style {
            parent: None,
            format,
        })?;
        self.styles.insert(key, id);
        Ok(Some(id))
    }

    pub(super) fn place(
        &mut self,
        table: &mut Table,
        cell: PlacedCell,
        text: String,
        style: Option<StyleId>,
    ) -> Result<Placed> {
        let (row, column) = (cell.row, cell.column);
        let mut placed = Placed::default();
        let format = cell.data.format.as_deref().and_then(named);
        let known = format.filter(|code| NumberFormat::parse(code).is_ok());
        placed.unformatted = known.is_none() && format.is_some();
        let value = self.value(&text, cell.data.value, known);
        let shown = matches!(cell.data.value, Stated::Shown | Stated::Mark);
        placed.covered = shown && text.len() > 1 && text.bytes().all(|b| b == b'#');
        placed.rounded = cell.data.value == Stated::Shown
            && matches!(value, CellValue::Number(_))
            && (known.is_some() || text.contains(|c: char| !c.is_ascii_digit() && c != '-'));
        let lines = matches!(value, CellValue::Text(_)) && text.contains('\n');
        let mut look = look(&cell.layout, &value);
        // Quarter turns belong to the direction of the text.
        if matches!(cell.data.rotation, -89..=-1 | 1..=89) {
            look.alignment.rotation = cell.data.rotation;
        }
        let text = match &value {
            CellValue::Number(number) => number.to_string(),
            CellValue::Boolean(true) => "TRUE".into(),
            CellValue::Boolean(false) => "FALSE".into(),
            CellValue::Blank | CellValue::Formula(_) => String::new(),
            CellValue::Text(text) | CellValue::Error(text) => text.clone(),
        };
        let content = Cell {
            text,
            row_span: cell.rows,
            column_span: cell.columns,
            style,
        };
        if content != Cell::default() {
            table.set_typed(row, column, content, value)?;
        }
        if let Some(code) = known {
            table.set_number_format(row, column, Some(code.to_owned()))?;
        }
        if look != CellLook::default() {
            if *self.look != look {
                self.look = Arc::new(look);
            }
            let (rows, columns) = (row..row + cell.rows, column..column + cell.columns);
            table
                .grid_mut()
                .set_look(rows, columns, Some(Arc::clone(&self.look)))?;
        }
        if cell.data.wrap || lines {
            table
                .grid_mut()
                .set_wrap(row..row + 1, column..column + 1, true)?;
        }
        Ok(placed)
    }

    fn value(&self, text: &str, stated: Stated, format: Option<&str>) -> CellValue {
        let shown = text.trim_matches(|c: char| c.is_whitespace() || c == '\u{a0}');
        // A format with room beside the text shows spaces that are not a part of it.
        let padded = format.is_some_and(|code| code.contains(['_', '*']));
        let kept = || match if padded { shown } else { text } {
            "" => CellValue::Blank,
            text => CellValue::Text(text.to_owned()),
        };
        match stated {
            Stated::Number(number) => return CellValue::Number(number),
            Stated::Boolean(value) => return CellValue::Boolean(value),
            Stated::Text => return kept(),
            Stated::Mark | Stated::Shown => {}
        }
        if format == Some("@") {
            return kept();
        }
        match shown {
            "" => kept(),
            "TRUE" => CellValue::Boolean(true),
            "FALSE" => CellValue::Boolean(false),
            _ if ERRORS.contains(&shown) => CellValue::Error(shown.to_owned()),
            _ if stated == Stated::Mark => kept(),
            _ => self
                .number(shown, format)
                .map_or_else(kept, CellValue::Number),
        }
    }

    /// Without a format a cell shows only digits, so that dates, codes and amounts in it are text.
    fn number(&self, shown: &str, format: Option<&str>) -> Option<f64> {
        let locale = self.culture.locale;
        let (decimal, group) = self
            .separators
            .unwrap_or((locale.decimal(), locale.group()));
        if format.is_none() {
            let digits = shown.strip_prefix('-').unwrap_or(shown);
            let plain = digits
                .chars()
                .all(|c| c.is_ascii_digit() || c == decimal || matches!(c, 'E' | '+' | '-'));
            let padded =
                digits.len() > 1 && digits.starts_with('0') && !digits[1..].starts_with(decimal);
            let whole = digits.split(decimal).next().unwrap_or_default();
            if !plain || padded || whole.len() > 15 {
                return None;
            }
        }
        let translated: String = shown
            .chars()
            .filter(|c| !matches!(c, '$' | '¢' | '£' | '¤' | '¥' | '\u{20a0}'..='\u{20cf}'))
            .map(|c| match c {
                c if c == decimal => locale.decimal(),
                c if c == group => locale.group(),
                '\u{a0}' | '\u{202f}' if locale.group() != c => ' ',
                '\u{2212}' => '-',
                c => c,
            })
            .collect();
        let mut translated = translated.trim().to_owned();
        // Without its format a fraction alone would be a date.
        let fraction = format.is_some_and(|code| code.contains("?/") || code.contains("#/"));
        if fraction && translated.contains('/') && !translated.contains(' ') {
            let sign = usize::from(translated.starts_with('-'));
            translated.insert_str(sign, "0 ");
        }
        text_number(&translated, self.culture)
            .or_else(|| text_number(shown, self.culture))
            .filter(|number| number.is_finite())
    }
}

const ERRORS: [&str; 9] = [
    "#NULL!", "#DIV/0!", "#VALUE!", "#REF!", "#NAME?", "#NUM!", "#N/A", "#SPILL!", "#CALC!",
];

/// The code behind the names that Excel uses for some formats. `None` is the general format.
fn named(code: &str) -> Option<&str> {
    Some(match code {
        "" | "General" | "general" | "General Number" => return None,
        "Fixed" => "0.00",
        "Standard" => "#,##0.00",
        "Percent" => "0.00%",
        "Scientific" => "0.00E+00",
        "Currency" => "\"$\"#,##0.00_);[Red]\\(\"$\"#,##0.00\\)",
        "General Date" => "m/d/yyyy h:mm",
        "Short Date" => "m/d/yyyy",
        "Medium Date" => "d-mmm-yy",
        "Long Date" => "dddd, mmmm d, yyyy",
        "Short Time" => "h:mm",
        "Medium Time" => "h:mm AM/PM",
        "Long Time" => "h:mm:ss AM/PM",
        code => code,
    })
}

fn line(border: CellBorder) -> BorderLine {
    BorderLine {
        width_emu: u32::from(border.width_eighth_pt) * 12_700 / 8,
        style: match border.style {
            BorderStyle::Single => LineStyle::Solid,
            BorderStyle::Dotted => LineStyle::Dotted,
            BorderStyle::Dashed => LineStyle::Dashed,
            BorderStyle::Double => LineStyle::Double,
        },
        rgb: border.color,
    }
}

fn look(layout: &CellLayout, value: &CellValue) -> CellLook {
    let horizontal = match layout.horizontal {
        None => CellHorizontal::General,
        Some(Alignment::Start) => CellHorizontal::Left,
        Some(Alignment::Center) => CellHorizontal::Center,
        Some(Alignment::End) => CellHorizontal::Right,
        Some(Alignment::Justify) => CellHorizontal::Justify,
        Some(Alignment::Distribute) => CellHorizontal::Distributed,
    };
    // Spreadsheets also write the side that the value takes by itself.
    let natural = match value {
        CellValue::Number(_) => CellHorizontal::Right,
        CellValue::Boolean(_) | CellValue::Error(_) => CellHorizontal::Center,
        CellValue::Blank | CellValue::Text(_) | CellValue::Formula(_) => CellHorizontal::Left,
    };
    let [top, right, bottom, left] = layout.borders.map(|border| border.map(line));
    CellLook {
        fill: layout.fill.map(CellFill::Solid),
        borders: CellBorders {
            left,
            top,
            right,
            bottom,
            ..CellBorders::default()
        },
        alignment: CellAlignment {
            horizontal: if horizontal == natural {
                CellHorizontal::General
            } else {
                horizontal
            },
            vertical: match layout.vertical {
                VerticalAlign::Top => CellVertical::Top,
                VerticalAlign::Center => CellVertical::Center,
                VerticalAlign::Bottom => CellVertical::Bottom,
            },
            ..CellAlignment::default()
        },
        ..CellLook::default()
    }
}

/// Cells that one clip may write, as for a paste.
const MAX_CELLS: u64 = 1_048_576;

/// The copied cells without the empty rows and columns behind the last one that holds something.
pub(super) fn used(table: &Table, range: CellRange) -> Result<CellRange> {
    let rows = range.first_row..range.first_row + range.row_count;
    let columns = range.first_column..range.first_column + range.column_count;
    let (mut row_count, mut column_count) = (1, 1);
    for ((row, column), cell) in table.cells_in(rows, columns) {
        row_count = row_count.max(row + cell.row_span - range.first_row);
        column_count = column_count.max(column + cell.column_span - range.first_column);
    }
    let range = CellRange {
        row_count: row_count.min(range.row_count),
        column_count: column_count.min(range.column_count),
        ..range
    };
    if u64::from(range.row_count) * u64::from(range.column_count) > MAX_CELLS {
        return Err(Error::Limit);
    }
    Ok(range)
}

/// Areas whose look a table of a text cannot show as it is.
pub(super) fn lost_looks(table: &Table, range: CellRange) -> Vec<ConversionDifference> {
    let Some(grid) = table.grid() else {
        return Vec::new();
    };
    let rows = range.first_row..range.first_row + range.row_count;
    let columns = range.first_column..range.first_column + range.column_count;
    let lost = |look: &CellLook| {
        let alignment = look.alignment;
        !matches!(look.fill, None | Some(CellFill::Solid(_)))
            || look.borders.down.is_some()
            || look.borders.up.is_some()
            || alignment.stacked
            || alignment.shrink
            || alignment.indent_emu != 0
            || matches!(
                alignment.horizontal,
                CellHorizontal::Fill | CellHorizontal::CenterAcross
            )
    };
    let parts = grid.looks_in(rows, columns).into_iter();
    parts
        .filter(|(_, _, look)| look.is_some_and(lost))
        .map(|(rows, columns, _)| ConversionDifference {
            subject: ConversionSubject::CellLook(CellRange {
                table: range.table,
                first_row: rows.start,
                first_column: columns.start,
                row_count: rows.end - rows.start,
                column_count: columns.end - columns.start,
            }),
            effect: ConversionEffect::Rewrite,
        })
        .collect()
}

fn border(line: BorderLine) -> CellBorder {
    CellBorder {
        width_eighth_pt: (line.width_emu.min(1_000_000) * 8)
            .div_ceil(12_700)
            .clamp(2, 48) as u16,
        style: match line.style {
            LineStyle::Dotted | LineStyle::Hair => BorderStyle::Dotted,
            LineStyle::Dashed
            | LineStyle::DashDot
            | LineStyle::DashDotDot
            | LineStyle::SlantDashDot => BorderStyle::Dashed,
            LineStyle::Double => BorderStyle::Double,
            LineStyle::Solid
            | LineStyle::Inset
            | LineStyle::Outset
            | LineStyle::Groove
            | LineStyle::Ridge => BorderStyle::Single,
        },
        color: line.rgb,
    }
}

/// The look of a worksheet cell as a table of a text has it.
pub(super) fn cell_layout(
    model: &Model,
    id: ObjectId,
    table: &Table,
    (row, column): (u32, u32),
) -> Result<CellLayout> {
    let none = CellLook::default();
    let grid = table.grid();
    let look = grid
        .and_then(|grid| grid.look(row, column))
        .unwrap_or(&none);
    let borders = look.borders;
    Ok(CellLayout {
        format: cell_format(model, Some(id), table, (row, column))?,
        fill: match &look.fill {
            None => None,
            Some(CellFill::Solid(rgb)) => Some(*rgb),
            Some(CellFill::Pattern { paper, .. }) => Some(*paper),
            Some(CellFill::Linear { stops, .. } | CellFill::Path { stops, .. }) => {
                stops.first().map(|stop| stop.rgb)
            }
        },
        borders: [borders.top, borders.right, borders.bottom, borders.left]
            .map(|line| line.map(border)),
        horizontal: match look.alignment.horizontal {
            CellHorizontal::General | CellHorizontal::Fill => None,
            CellHorizontal::Left => Some(Alignment::Start),
            CellHorizontal::Center | CellHorizontal::CenterAcross => Some(Alignment::Center),
            CellHorizontal::Right => Some(Alignment::End),
            CellHorizontal::Justify | CellHorizontal::Distributed => Some(Alignment::Justify),
        },
        vertical: match look.alignment.vertical {
            CellVertical::Top => VerticalAlign::Top,
            CellVertical::Center | CellVertical::Justify | CellVertical::Distributed => {
                VerticalAlign::Center
            }
            CellVertical::Bottom => VerticalAlign::Bottom,
        },
        ..CellLayout::default()
    })
}

/// The side that a value takes by itself.
fn natural(source: &Snapshot, table: &Table, at: CellAddress) -> Option<Alignment> {
    use CalculatedValue::{Boolean, Error, Number};
    match table.value(at.row, at.column) {
        CellValue::Number(_) => Some(Alignment::End),
        CellValue::Boolean(_) | CellValue::Error(_) => Some(Alignment::Center),
        CellValue::Formula(_) => match source
            .result(at)
            .or_else(|| source.model().formula_cache(at))
        {
            Some(Number(_)) => Some(Alignment::End),
            Some(Boolean(_) | Error(_)) => Some(Alignment::Center),
            _ => None,
        },
        CellValue::Blank | CellValue::Text(_) => None,
    }
}

/// The cells as a table of a text, which shows their values and has no formulas.
pub(super) fn as_table(
    source: &Snapshot,
    range: CellRange,
) -> Result<(Clip, Vec<ConversionDifference>)> {
    let model = source.model();
    let Object::Table(table) = model.object(range.table)? else {
        return Err(Error::Unrepresentable);
    };
    let range = used(table, range)?;
    let sheet = model.sheet(range.table).is_some();
    let mut out = Table::new(range.row_count, range.column_count)?;
    let mut layout = TableLayout::default();
    let mut losses = Vec::new();
    let mut formulas = false;
    for row in 0..range.row_count {
        for column in 0..range.column_count {
            let at = CellAddress {
                table: range.table,
                row: range.first_row + row,
                column: range.first_column + column,
            };
            if !table.is_anchor(at.row, at.column) {
                continue;
            }
            let mut look = cell_layout(model, range.table, table, (at.row, at.column))?;
            if let Some(cell) = table.cell(at.row, at.column) {
                formulas |= table.formula(at.row, at.column).is_some();
                if sheet {
                    look.horizontal = look.horizontal.or(natural(source, table, at));
                }
                let text = if sheet {
                    shown_text(source, at)?
                } else {
                    cell.text.clone()
                };
                let cell = Cell {
                    text,
                    row_span: cell.row_span.min(range.row_count - row),
                    column_span: cell.column_span.min(range.column_count - column),
                    style: None,
                };
                out.set(row, column, cell)?;
            }
            if look != CellLayout::default() {
                layout.cells.insert((row, column), look);
            }
        }
    }
    if formulas {
        losses.push(ConversionDifference {
            subject: ConversionSubject::Diagnostic(Location::Cells(range)),
            effect: ConversionEffect::Flatten,
        });
    }
    losses.extend(lost_looks(table, range));
    out.set_document_layout(layout)?;
    let mut model = Model::default();
    let object = model.insert(Object::Table(out))?;
    let source = Document::new(model)?.snapshot()?;
    let parts = vec![ClipPart {
        object,
        bytes: None,
    }];
    Ok((Clip::new(source, ClipContent::Body(parts))?, losses))
}
