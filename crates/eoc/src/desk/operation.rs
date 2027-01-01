use std::ops::Range;

use super::Site;
use crate::EditTarget;
use crate::model::{
    CellAddress, CellRange, CellValue, Format, ModelError, Object, ObjectId, SlideId, Transaction,
};
use crate::table::{edit, workbook};

/// One change inside a transaction. The names are those of the command line's edit manifest.
#[derive(Clone, Debug, PartialEq)]
pub enum Operation {
    ReplaceText {
        target: EditTarget,
        bytes: Range<usize>,
        text: String,
    },
    FormatText {
        object: ObjectId,
        bytes: Range<usize>,
        format: Format,
    },
    /// Without `before` the paragraph goes to the end of the document.
    InsertParagraph {
        before: Option<ObjectId>,
        text: String,
    },
    RemoveObject(ObjectId),
    SetCell {
        cell: CellAddress,
        value: CellValue,
    },
    /// `values` holds the range row by row.
    SetRange {
        range: CellRange,
        values: Vec<CellValue>,
    },
    SetNumberFormat {
        range: CellRange,
        code: Option<String>,
    },
    AddSheet {
        name: String,
    },
    RenameSheet {
        sheet: ObjectId,
        name: String,
    },
    MoveSheet {
        sheet: ObjectId,
        to: usize,
    },
    SetNotes {
        slide: SlideId,
        text: String,
    },
    HideSlide {
        slide: SlideId,
        hidden: bool,
    },
    MoveSlide {
        slide: SlideId,
        to: usize,
    },
    RemoveSlide(SlideId),
}

fn each_cell(
    range: CellRange,
    cancelled: &dyn Fn() -> bool,
    mut change: impl FnMut(CellAddress) -> Result<(), ModelError>,
) -> Result<(), ModelError> {
    let end = |first: u32, count: u32| {
        first
            .checked_add(count)
            .filter(|_| count != 0)
            .ok_or(ModelError::InvalidRange(range))
    };
    let rows = range.first_row..end(range.first_row, range.row_count)?;
    let columns = range.first_column..end(range.first_column, range.column_count)?;
    for row in rows {
        if cancelled() {
            return Err(ModelError::Cancelled);
        }
        for column in columns.clone() {
            change(CellAddress {
                table: range.table,
                row,
                column,
            })?;
        }
    }
    Ok(())
}

impl Operation {
    pub(super) fn site(&self) -> Option<Site> {
        Some(match self {
            Self::ReplaceText { target, .. } => (*target).into(),
            Self::FormatText { object: id, .. }
            | Self::RemoveObject(id)
            | Self::RenameSheet { sheet: id, .. }
            | Self::MoveSheet { sheet: id, .. } => Site::Object(*id),
            Self::InsertParagraph { before, .. } => Site::Object((*before)?),
            Self::SetCell { cell, .. } => Site::Cell(*cell),
            Self::SetRange { range, .. } | Self::SetNumberFormat { range, .. } => {
                Site::Cell(CellAddress {
                    table: range.table,
                    row: range.first_row,
                    column: range.first_column,
                })
            }
            Self::AddSheet { .. } => return None,
            Self::SetNotes { slide, .. }
            | Self::HideSlide { slide, .. }
            | Self::MoveSlide { slide, .. }
            | Self::RemoveSlide(slide) => Site::Slide(*slide),
        })
    }

    pub(super) fn apply(
        &self,
        tx: &mut Transaction<'_>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), ModelError> {
        match self {
            Self::ReplaceText {
                target,
                bytes,
                text,
            } => tx.replace_utf8(*target, &[(bytes.clone(), text)]),
            Self::FormatText {
                object,
                bytes,
                format,
            } => tx.set_text_format(*object, bytes.clone(), format.clone()),
            Self::InsertParagraph { before, text } => {
                let at = before
                    .map(|next| {
                        let mut order = tx.model().order().iter();
                        order
                            .position(|&id| id == next)
                            .ok_or(ModelError::MissingObject(next))
                    })
                    .transpose()?;
                let id = tx.insert(Object::Paragraph(text.clone()))?;
                at.map_or(Ok(()), |at| tx.move_to(id, at))
            }
            Self::RemoveObject(id) => tx.remove(*id).map(drop),
            Self::SetCell { cell, value } => edit::set_value(tx, *cell, value.clone()),
            Self::SetRange { range, values } => {
                let cells = u64::from(range.row_count) * u64::from(range.column_count);
                if values.len() as u64 != cells {
                    return Err(ModelError::InvalidRange(*range));
                }
                let mut values = values.iter();
                each_cell(*range, cancelled, |at| {
                    let value = values.next().ok_or(ModelError::InvalidRange(*range))?;
                    edit::set_value(tx, at, value.clone())
                })
            }
            Self::SetNumberFormat { range, code } => each_cell(*range, cancelled, |at| {
                edit::set_number_format(tx, at, code.clone())
            }),
            Self::AddSheet { name } => workbook::add_sheet(tx, name).map(drop),
            Self::RenameSheet { sheet, name } => workbook::rename_sheet(tx, *sheet, name),
            Self::MoveSheet { sheet, to } => workbook::move_sheet(tx, *sheet, *to),
            Self::SetNotes { slide, text } => tx.set_slide_notes(*slide, text.clone()),
            Self::HideSlide { slide, hidden } => tx.set_slide_hidden(*slide, *hidden),
            Self::MoveSlide { slide, to } => tx.move_slide(*slide, *to),
            Self::RemoveSlide(slide) => tx.remove_slide(*slide),
        }
    }
}
