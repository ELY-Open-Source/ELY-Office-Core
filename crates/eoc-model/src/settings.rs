use crate::format::NumberFormat;
use crate::{
    CalculatedValue, CellAddress, CellKind, CellValue, DateSystem, Document, Model, ModelError,
    Object, Snapshot, Transaction, Version,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CalculationMode {
    #[default]
    Automatic,
    AutomaticExceptTables,
    Manual,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalculationSettings {
    pub date_system: DateSystem,
    pub mode: CalculationMode,
    pub calc_on_save: bool,
    pub full_calc_on_load: bool,
    pub force_full_calc: bool,
    pub calc_id: Option<u32>,
    pub iterate: bool,
    pub iterate_count: u32,
    pub iterate_delta: f64,
    pub full_precision: bool,
    /// LEN, MID, FIND, SEARCH and REPLACE count characters, not UTF-16 units: version 2 of Excel's compatibility.
    pub whole_characters: bool,
}

impl Default for CalculationSettings {
    fn default() -> Self {
        Self {
            date_system: DateSystem::Excel1900,
            mode: CalculationMode::Automatic,
            calc_on_save: true,
            full_calc_on_load: false,
            force_full_calc: false,
            calc_id: None,
            iterate: false,
            iterate_count: 100,
            iterate_delta: 0.001,
            full_precision: true,
            whole_characters: false,
        }
    }
}

impl CalculationSettings {
    pub fn validate(self) -> Result<(), ModelError> {
        if self.iterate_count == 0
            || self.iterate_delta < 0.0
            || !self.iterate_delta.is_finite()
            || self.date_system.date(0).is_err()
        {
            return Err(ModelError::InvalidCalculationSettings);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrecisionLoss {
    pub address: CellAddress,
    pub original: f64,
    pub stored: f64,
}

#[derive(Debug)]
pub struct DisplayPrecision {
    version: Version,
    losses: Vec<PrecisionLoss>,
    formulas: usize,
}

impl DisplayPrecision {
    pub fn losses(&self) -> &[PrecisionLoss] {
        &self.losses
    }

    pub fn formulas_to_recalculate(&self) -> usize {
        self.formulas
    }

    pub fn confirm(self, document: &Document) -> Result<Snapshot, ModelError> {
        document.edit(self.version, |tx| {
            tx.0.workbook.settings.full_precision = false;
            Ok(())
        })
    }
}

impl Snapshot {
    pub fn preview_display_precision(&self) -> Result<DisplayPrecision, ModelError> {
        let model = self.model();
        model.check_complete()?;
        if !model.calculation_settings().full_precision {
            return Err(ModelError::InvalidCalculationSettings);
        }
        let mut losses = Vec::new();
        let mut formulas = 0;
        let mut sheets = 0;
        for &table in model.order() {
            if model.sheet(table).is_none() {
                continue;
            }
            sheets += 1;
            let Object::Table(sheet) = model.object(table)? else {
                return Err(ModelError::InvalidLocation);
            };
            formulas += sheet.indexed_cells(CellKind::Formula).count();
            for (row, column) in sheet.indexed_cells(CellKind::Number) {
                let Some(code) = sheet.number_format(row, column) else {
                    continue;
                };
                if let CellValue::Number(original) = sheet.value(row, column) {
                    let address = CellAddress { table, row, column };
                    let stored = displayed(address, code, original)?;
                    if stored.to_bits() != original.to_bits() {
                        losses.push(PrecisionLoss {
                            address,
                            original,
                            stored,
                        });
                    }
                }
            }
        }
        if sheets == 0 {
            return Err(ModelError::InvalidLocation);
        }
        Ok(DisplayPrecision {
            version: self.version(),
            losses,
            formulas,
        })
    }
}

fn displayed(address: CellAddress, code: &str, value: f64) -> Result<f64, ModelError> {
    NumberFormat::parse(code)
        .and_then(|format| format.stored_value(value))
        .map_err(|_| ModelError::InvalidNumber(address))
}

impl Model {
    pub fn calculation_settings(&self) -> CalculationSettings {
        self.workbook.settings
    }

    pub fn set_calculation_settings(
        &mut self,
        settings: CalculationSettings,
    ) -> Result<(), ModelError> {
        settings.validate()?;
        self.workbook.settings = settings;
        Ok(())
    }

    pub fn apply_precision(
        &self,
        address: CellAddress,
        value: &mut CalculatedValue,
    ) -> Result<(), ModelError> {
        if !self.workbook.settings.full_precision
            && let CalculatedValue::Number(n) = value
            && self.sheet(address.table).is_some()
            && let Object::Table(sheet) = self.object(address.table)?
            && let Some(code) = sheet.number_format(address.row, address.column)
        {
            *n = displayed(address, code, *n)?;
        }
        Ok(())
    }

    pub(crate) fn store_precision(&mut self, before: &Model) -> Result<(), ModelError> {
        if self.workbook.settings.full_precision {
            return Ok(());
        }
        let mut replacements = Vec::new();
        for &id in self.order() {
            if self.sheet(id).is_none() {
                continue;
            }
            let Object::Table(sheet) = self.object(id)? else {
                return Err(ModelError::InvalidLocation);
            };
            let previous = if !before.workbook.settings.full_precision
                && before.sheet(id).is_some()
                && let Object::Table(old) = before.object(id)?
            {
                if std::ptr::eq(sheet, old) {
                    continue;
                }
                Some(old)
            } else {
                None
            };
            let mut result = None;
            for (row, column) in sheet.indexed_cells(CellKind::Number) {
                let Some(code) = sheet.number_format(row, column) else {
                    continue;
                };
                if previous.is_some_and(|old| {
                    old.same_value(sheet, row, column)
                        && old.number_format(row, column) == Some(code)
                }) {
                    continue;
                }
                if let CellValue::Number(original) = sheet.value(row, column) {
                    let address = CellAddress {
                        table: id,
                        row,
                        column,
                    };
                    let stored = displayed(address, code, original)?;
                    if stored.to_bits() != original.to_bits() {
                        result
                            .get_or_insert_with(|| sheet.clone())
                            .set_value(row, column, CellValue::Number(stored))
                            .map_err(|_| ModelError::InvalidCell(address))?;
                    }
                }
            }
            if let Some(result) = result {
                replacements.push((id, result));
            }
        }
        for (id, sheet) in replacements {
            self.replace(id, Object::Table(sheet))?;
        }
        Ok(())
    }
}

impl Transaction<'_> {
    pub fn set_calculation_settings(
        &mut self,
        settings: CalculationSettings,
    ) -> Result<(), ModelError> {
        self.0.check_complete()?;
        if self.0.workbook.settings.full_precision && !settings.full_precision {
            return Err(ModelError::PrecisionConfirmationRequired);
        }
        if !self.0.order().iter().any(|&id| self.0.sheet(id).is_some()) {
            return Err(ModelError::InvalidLocation);
        }
        self.0.set_calculation_settings(settings)
    }
}
