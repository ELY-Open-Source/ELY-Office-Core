use super::{Document, ExternalKey, ModelError, Snapshot, Version};
use crate::memory::{Category, Charge, Cost};
use crate::{
    CellKind, NEXT_ID, ObjectId, Table, WORKSHEET_COLUMNS, WORKSHEET_ROWS, allocate,
    valid_sheet_name,
};
use std::collections::BTreeSet;
use std::sync::Arc;

pub(super) struct Book {
    pub index: String,
    sheets: Vec<LinkedSheet>,
    _charge: Charge,
}

pub struct LinkedSheet {
    pub name: String,
    pub id: ObjectId,
    pub values: Option<Table>,
}

impl Snapshot {
    pub fn linked_sheets(&self, index: &str) -> Option<&[LinkedSheet]> {
        self.linked
            .values()
            .find(|book| book.index.eq_ignore_ascii_case(index))
            .map(|book| book.sheets.as_slice())
    }
}

impl Document {
    pub fn update_workbook(
        &self,
        expected: Version,
        key: &ExternalKey,
        value: Arc<[u8]>,
        index: &str,
        sheets: Vec<(String, Option<Table>)>,
    ) -> Result<Snapshot, ModelError> {
        let mut names = BTreeSet::new();
        let mut inputs = Vec::new();
        inputs
            .try_reserve_exact(sheets.len())
            .map_err(|_| ModelError::ResourceLimit)?;
        for (name, values) in sheets {
            if !valid_sheet_name(&name)
                || !names.insert(name.to_uppercase())
                || values.as_ref().is_some_and(|table| {
                    table.rows() != WORKSHEET_ROWS
                        || table.columns() != WORKSHEET_COLUMNS
                        || table.indexed_cells(CellKind::Formula).next().is_some()
                })
            {
                return Err(ModelError::InvalidLocation);
            }
            inputs.push(LinkedSheet {
                name,
                id: ObjectId(allocate(&NEXT_ID)?),
                values,
            });
        }
        let mut cost = Cost::default();
        for sheet in &inputs {
            cost.add(size_of_val(sheet) + sheet.name.len());
            if let Some(values) = &sheet.values {
                values.cost(None, &mut cost);
            }
        }
        let current = self.checked_snapshot(expected)?;
        let charge = current.content.held.reserve(Category::Model, cost.bytes)?;
        self.update_input(
            expected,
            key,
            value,
            Some(Book {
                index: index.to_owned(),
                sheets: inputs,
                _charge: charge,
            }),
        )
    }
}
