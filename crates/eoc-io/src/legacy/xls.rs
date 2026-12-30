use crate::{
    ConversionDifference, ConversionEffect, ConversionSubject, Error, Result, merge::xls::workbook,
};
use eoc_model::{DefinedName, Model, Object, SheetProtection, SheetVisibility, Worksheet};
use std::ops::Range;

pub(super) fn read(
    bytes: &[u8],
    range: Range<usize>,
) -> Result<(Model, Vec<ConversionDifference>, usize)> {
    if range.start > range.end {
        return Err(Error::InvalidRange);
    }
    let book = workbook(bytes)?;
    let total = book.sheets.len();
    if !book
        .sheets
        .iter()
        .any(|(_, visibility, _)| *visibility == SheetVisibility::Visible)
    {
        return Err(Error::InvalidPackage);
    }
    let mut model = Model::default();
    for (name, visibility, table) in book.sheets.into_iter().take(range.end).skip(range.start) {
        let id = model.insert(Object::Table(table))?;
        model.set_sheet(
            id,
            Worksheet {
                name,
                visibility,
                protection: SheetProtection::None,
            },
        )?;
    }
    for (index, name, formula) in book.names {
        let sheet = match index {
            None if range.start == 0 => None,
            Some(i) if i >= total => return Err(Error::InvalidPackage),
            Some(i) if range.contains(&i) => Some(model.order()[i - range.start]),
            _ => continue,
        };
        if model.defined_name(sheet, &name).is_some() {
            return Err(Error::InvalidPackage);
        }
        model.set_defined_name(DefinedName {
            sheet,
            name,
            formula,
        })?;
    }
    let mut changes = Vec::new();
    if range.start == 0 {
        changes.push(ConversionDifference {
            subject: ConversionSubject::Part("Workbook".into()),
            effect: ConversionEffect::LoseEditability,
        });
    }
    Ok((model, changes, total))
}
