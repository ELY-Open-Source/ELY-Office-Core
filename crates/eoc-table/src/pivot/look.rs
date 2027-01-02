//! The style of a report stays when the report is written anew. Its shape follows the new rows and
//! columns, counted as Excel lists them in a file.
use eoc_model::{
    CellRange, PivotForm, PivotLabels, PivotLayout, PivotLine, PivotLineKind, PivotLook, Table,
};

use super::{AxisItem, Frame, ItemKind, Report, Result, repeated, unstacked};

/// One line for each item, or one for each of its values.
fn lines(items: &[AxisItem], measures: usize) -> Vec<PivotLine> {
    let several = measures > 1;
    let mut lines = Vec::with_capacity(items.len() * measures);
    let depth = items.iter().map(|item| item.path.len()).max().unwrap_or(0) as u32;
    for (index, item) in items.iter().enumerate() {
        let shared = repeated(items, index) as u32;
        let fields = item.path.len() as u32;
        let kind = match item.kind {
            ItemKind::Detail | ItemKind::Heading => PivotLineKind::Data,
            ItemKind::Subtotal | ItemKind::Across => PivotLineKind::Subtotal,
            ItemKind::GrandTotal => PivotLineKind::Grand,
        };
        for measure in 0..measures {
            lines.push(match kind {
                // The names of the values stand below the last column field.
                PivotLineKind::Data if measure > 0 => PivotLine {
                    kind,
                    level: fields,
                    fields: 1,
                },
                PivotLineKind::Data => PivotLine {
                    kind,
                    level: shared,
                    fields: fields - shared + u32::from(several),
                },
                // The file names every field for the first of these lines and only the last one then.
                _ if item.kind == ItemKind::Across => {
                    let before = index.checked_sub(1).map(|before| items[before].kind);
                    let first = before != Some(ItemKind::Across);
                    PivotLine {
                        kind,
                        level: if first { 0 } else { depth - 1 },
                        fields: if first { depth } else { 1 },
                    }
                }
                _ => PivotLine {
                    kind,
                    level: shared,
                    fields: 1,
                },
            });
        }
    }
    lines
}

fn shaped(old: &PivotLook, layout: &PivotLayout, report: &Report) -> Option<PivotLook> {
    let texts = layout.report.as_ref()?;
    let opened = unstacked(layout);
    let layout = opened.as_ref().unwrap_or(layout);
    let frame = Frame::new(layout, texts);
    let several = layout.values.len() > 1;
    let bare = layout.columns.is_empty() && several && !texts.values_row;
    let fields = layout.rows.iter().zip(&frame.label_columns);
    Some(PivotLook {
        first: (
            report.range.first_row + frame.top,
            report.range.first_column,
        ),
        page_rows: layout.page_size().0,
        page_columns: PivotLook::page_heights(
            layout.pages.len() as u32,
            layout.page_size(),
            layout.pages_across,
        ),
        heading_row: u32::from(!bare),
        header_rows: frame.header_rows,
        label_columns: frame.first_data_column(),
        rows: lines(&report.rows, 1),
        columns: lines(&report.columns, layout.values.len().max(1)),
        row_fields: fields
            .map(|(field, &column)| PivotLabels {
                column,
                tabular: field.form == PivotForm::Tabular,
            })
            .collect(),
        column_fields: layout.columns.len() as u32 + u32::from(several),
        ..old.clone()
    })
}

pub(super) fn covers(look: &PivotLook, area: CellRange) -> bool {
    let (rows, columns) = look.rows_and_columns();
    rows.start < area.first_row + area.row_count
        && area.first_row < rows.end
        && columns.start < area.first_column + area.column_count
        && area.first_column < columns.end
}

/// Each report comes with the output that it replaces.
pub(super) fn restyle<'a>(
    sheet: &mut Table,
    reports: impl Iterator<Item = (Option<CellRange>, &'a PivotLayout, &'a Report)> + Clone,
) -> Result<()> {
    let looks = sheet.pivot_looks();
    if looks.is_empty() {
        return Ok(());
    }
    let replaced = |look: &PivotLook| {
        let mut found = reports.clone();
        found.find(|(old, ..)| old.is_some_and(|old| covers(look, old)))
    };
    let next = looks.iter().filter_map(|look| match replaced(look) {
        Some((_, layout, report)) => shaped(look, layout, report),
        None => Some(look.clone()),
    });
    let next = next.collect();
    sheet.set_pivot_looks(next)?;
    Ok(())
}
