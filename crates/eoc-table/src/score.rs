//! Reads the scoreboard table of one allowed sheet as displayed text.
use eoc_model::{
    CalculationState, CellAddress, DocumentId, GridTracks, ModelError, ObjectId, SheetVisibility,
    Snapshot, Version,
};
use eoc_render::RenderError;

use crate::format::Locale;
use crate::grid::shown_value;
use crate::workbook::table;

pub const MAX_ROWS: usize = 20;
pub const MAX_COLUMNS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Model(ModelError),
    /// The snapshot is from another workbook than the one allowed.
    WrongDocument,
    MissingSheet,
    HiddenSheet,
    TooLarge,
    Display(CellAddress, RenderError),
}

impl From<ModelError> for Error {
    fn from(value: ModelError) -> Self {
        Self::Model(value)
    }
}

type Result<T> = std::result::Result<T, Error>;

/// The host creates this after the user has allowed the sheet to be shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grant {
    document: DocumentId,
    sheet: ObjectId,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
    pub version: Version,
    pub rows: Vec<Vec<String>>,
    /// False while a displayed cell awaits calculation or could not be calculated.
    pub settled: bool,
}

/// Hidden, filtered and collapsed tracks are outside the display area.
fn visible(tracks: Option<&GridTracks>, length: u32) -> impl Iterator<Item = u32> + '_ {
    (0..length).filter(move |&i| tracks.is_none_or(|tracks| !tracks.is_hidden(i)))
}

impl Grant {
    pub fn new(snapshot: &Snapshot, sheet: &str) -> Result<Self> {
        let sheet = snapshot
            .model()
            .sheet_by_name(sheet)
            .ok_or(Error::MissingSheet)?;
        let grant = Self {
            document: snapshot.version().document,
            sheet,
        };
        grant.check(snapshot)?;
        Ok(grant)
    }

    pub fn sheet(&self) -> ObjectId {
        self.sheet
    }

    fn check(&self, snapshot: &Snapshot) -> Result<()> {
        if snapshot.version().document != self.document {
            return Err(Error::WrongDocument);
        }
        let sheet = snapshot
            .model()
            .sheet(self.sheet)
            .ok_or(Error::MissingSheet)?;
        if sheet.visibility != SheetVisibility::Visible {
            return Err(Error::HiddenSheet);
        }
        Ok(())
    }

    /// The first visible row sets the width. The first empty cell of each edge ends the table.
    pub fn read(&self, snapshot: &Snapshot, locale: Locale) -> Result<Reading> {
        self.check(snapshot)?;
        let model = snapshot.model();
        model.check_complete()?;
        let data = table(model, self.sheet)?;
        let dates = model.calculation_settings().date_system;
        let mut settled = true;
        let mut text = |row, column| {
            let at = CellAddress {
                table: self.sheet,
                row,
                column,
            };
            if data.formula(row, column).is_some()
                || data.formula_region(row, column).is_some()
                || snapshot.result(at).is_some()
            {
                settled &= matches!(
                    snapshot.calculation_state(at),
                    CalculationState::Calculated | CalculationState::FileCache
                );
            }
            shown_value(snapshot, data, at, locale, dates)
                .map(|value| value.text.trim().to_owned())
                .map_err(|error| Error::Display(at, error))
        };
        let grid = data.grid();
        let mut columns = Vec::new();
        let mut rows: Vec<Vec<String>> = Vec::new();
        for row in visible(grid.map(|g| &g.rows), data.rows()) {
            let mut cells = Vec::new();
            if rows.is_empty() {
                for column in visible(grid.map(|g| &g.columns), data.columns()) {
                    let cell = text(row, column)?;
                    if cell.is_empty() {
                        break;
                    }
                    if cells.len() == MAX_COLUMNS {
                        return Err(Error::TooLarge);
                    }
                    columns.push(column);
                    cells.push(cell);
                }
            } else {
                let name = text(row, columns[0])?;
                if !name.is_empty() {
                    if rows.len() == MAX_ROWS {
                        return Err(Error::TooLarge);
                    }
                    cells.push(name);
                    for &column in &columns[1..] {
                        cells.push(text(row, column)?);
                    }
                }
            }
            if cells.is_empty() {
                break;
            }
            rows.push(cells);
        }
        let version = snapshot.version();
        eprintln!(
            "stage=score_read version={version:?} rows={} columns={} settled={settled}",
            rows.len(),
            columns.len()
        );
        Ok(Reading {
            version,
            rows,
            settled,
        })
    }
}
