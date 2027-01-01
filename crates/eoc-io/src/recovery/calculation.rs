use std::collections::BTreeSet;

use eoc_model::{
    CalculationMode, CalculationSettings, CalculationState, CellAddress, CellKind, CellRange,
    CellValue, DateSystem, Document, FormulaKind, FormulaRegion, Model, Object, ObjectId, Snapshot,
    Table,
};

use super::wire::{Reader, Writer};
use crate::{Error, Result};

const AS_WRITTEN: u8 = 0;
const ALL_STALE: u8 = 1;
const LISTED: u8 = 2;

pub(super) fn sheets(model: &Model) -> Vec<ObjectId> {
    model
        .order()
        .iter()
        .copied()
        .filter(|&id| model.sheet(id).is_some())
        .collect()
}

fn position(sheets: &[ObjectId], id: ObjectId) -> Result<usize> {
    sheets
        .iter()
        .position(|&sheet| sheet == id)
        .ok_or(Error::Unrepresentable)
}

fn read_sheet(read: &mut Reader<'_>, sheets: &[ObjectId]) -> Result<ObjectId> {
    let index = read.u32()? as usize;
    sheets.get(index).copied().ok_or(Error::Integrity)
}

fn read_cell(read: &mut Reader<'_>, sheets: &[ObjectId]) -> Result<CellAddress> {
    Ok(CellAddress {
        table: read_sheet(read, sheets)?,
        row: read.u32()?,
        column: read.u32()?,
    })
}

fn grid(model: &Model, id: ObjectId) -> Result<&Table> {
    match model.object(id)? {
        Object::Table(table) => Ok(table),
        _ => Err(Error::Integrity),
    }
}

fn holds_result(model: &Model, at: CellAddress) -> Result<bool> {
    let table = grid(model, at.table)?;
    Ok(table.formula(at.row, at.column).is_some()
        || table.formula_region(at.row, at.column).is_some())
}

fn write_settings(out: &mut Writer, value: CalculationSettings) {
    let (kind, year, month, day) = match value.date_system {
        DateSystem::Excel1900 => (0, 0, 0, 0),
        DateSystem::Excel1904 => (1, 0, 0, 0),
        DateSystem::Odf { year, month, day } => (2, year, month, day),
    };
    out.byte(kind);
    out.0.extend_from_slice(&year.to_le_bytes());
    out.0.extend([month, day]);
    out.byte(match value.mode {
        CalculationMode::Automatic => 0,
        CalculationMode::AutomaticExceptTables => 1,
        CalculationMode::Manual => 2,
    });
    for flag in [
        value.calc_on_save,
        value.full_calc_on_load,
        value.force_full_calc,
        value.iterate,
        value.full_precision,
        value.whole_characters,
        value.calc_id.is_some(),
    ] {
        out.byte(u8::from(flag));
    }
    out.u32(value.calc_id.unwrap_or_default());
    out.u32(value.iterate_count);
    out.number(value.iterate_delta);
}

fn read_settings(read: &mut Reader<'_>) -> Result<CalculationSettings> {
    let kind = read.byte()?;
    let year = i32::from_le_bytes(read.array()?);
    let [month, day] = read.array()?;
    let date_system = match kind {
        0 => DateSystem::Excel1900,
        1 => DateSystem::Excel1904,
        2 => DateSystem::Odf { year, month, day },
        _ => return Err(Error::Integrity),
    };
    let mode = match read.byte()? {
        0 => CalculationMode::Automatic,
        1 => CalculationMode::AutomaticExceptTables,
        2 => CalculationMode::Manual,
        _ => return Err(Error::Integrity),
    };
    let calc_on_save = read.flag()?;
    let full_calc_on_load = read.flag()?;
    let force_full_calc = read.flag()?;
    let iterate = read.flag()?;
    let full_precision = read.flag()?;
    let whole_characters = read.flag()?;
    let has_id = read.flag()?;
    let calc_id = read.u32()?;
    let settings = CalculationSettings {
        date_system,
        mode,
        calc_on_save,
        full_calc_on_load,
        force_full_calc,
        calc_id: has_id.then_some(calc_id),
        iterate,
        iterate_count: read.u32()?,
        iterate_delta: read.number()?,
        full_precision,
        whole_characters,
    };
    settings.validate()?;
    Ok(settings)
}

pub(super) fn write_cells(
    snapshot: &Snapshot,
    cells: &[(CellAddress, CellValue)],
) -> Result<Vec<u8>> {
    let sheets = sheets(snapshot.model());
    let mut out = Writer::default();
    out.count(cells.len())?;
    for (at, value) in cells {
        out.count(position(&sheets, at.table)?)?;
        out.u32(at.row);
        out.u32(at.column);
        out.input(value)?;
    }
    Ok(out.0)
}

pub(super) fn read_cells(model: &Model, data: &[u8]) -> Result<Vec<(CellAddress, CellValue)>> {
    let sheets = sheets(model);
    let mut read = Reader(data);
    let mut cells = Vec::new();
    for _ in 0..read.u32()? {
        cells.push((read_cell(&mut read, &sheets)?, read.input()?));
    }
    read.finish()?;
    Ok(cells)
}

/// Whether results that cannot be rebuilt still match what the anchor package and the list can hold.
pub(super) fn fits(anchor: &Snapshot, snapshot: &Snapshot) -> Result<bool> {
    if snapshot.model().calculation_settings().mode == CalculationMode::Automatic {
        return Ok(true);
    }
    if !snapshot.spills().eq(anchor.spills()) {
        return Ok(false);
    }
    for (at, value) in snapshot.calculated_cells() {
        if snapshot.confirmed_result(at).is_some() && anchor.confirmed_result(at) != Some(value)
            || !holds_result(anchor.model(), at)? && anchor.result(at).is_none()
        {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) struct Calculation {
    pub settings: Vec<u8>,
    pub caches: Vec<u8>,
    pub states: Vec<u8>,
}

impl Calculation {
    pub fn capture(anchor: &Snapshot, snapshot: &Snapshot) -> Result<Self> {
        let model = snapshot.model();
        let settings = model.calculation_settings();
        let manual = settings.mode != CalculationMode::Automatic;
        let pending = anchor.version() != snapshot.version()
            || snapshot.pending_formulas().next().is_some()
            || snapshot
                .calculated_cells()
                .any(|(at, _)| snapshot.confirmed_result(at).is_none());
        let mut head = Writer::default();
        head.byte(match (manual, pending) {
            (true, _) => LISTED,
            (false, true) => ALL_STALE,
            (false, false) => AS_WRITTEN,
        });
        head.byte(
            snapshot
                .recalculate_on_load()
                .map_or(0, |on| 1 + u8::from(on)),
        );
        write_settings(&mut head, settings);
        let mut out = Self {
            settings: head.0,
            caches: Vec::new(),
            states: Vec::new(),
        };
        if manual {
            out.list(snapshot)?;
        }
        Ok(out)
    }

    fn list(&mut self, snapshot: &Snapshot) -> Result<()> {
        let model = snapshot.model();
        let sheets = sheets(model);
        let mut cells = BTreeSet::new();
        for &table in &sheets {
            cells.extend(
                grid(model, table)?
                    .indexed_cells(CellKind::Formula)
                    .map(|(row, column)| CellAddress { table, row, column }),
            );
        }
        cells.extend(model.cached_formula_cells());
        for (anchor, range) in snapshot.spills() {
            cells.extend(
                snapshot
                    .results_in(
                        anchor.table,
                        range.first_row..range.first_row + range.row_count,
                        range.first_column..range.first_column + range.column_count,
                    )
                    .map(|(at, _)| at),
            );
        }
        let mut caches = Writer::default();
        let spills: Vec<_> = snapshot.spills().collect();
        caches.count(spills.len())?;
        for (at, range) in spills {
            caches.count(position(&sheets, at.table)?)?;
            for value in [at.row, at.column, range.row_count, range.column_count] {
                caches.u32(value);
            }
        }
        caches.count(cells.len())?;
        let mut states = Writer::default();
        let mut run: Option<(u8, u32)> = None;
        for at in cells {
            let Ok(sheet) = position(&sheets, at.table) else {
                return Err(Error::Unrepresentable);
            };
            caches.count(sheet)?;
            caches.u32(at.row);
            caches.u32(at.column);
            caches.result(snapshot.result(at).or_else(|| model.formula_cache(at)))?;
            let state = u8::from(snapshot.calculation_state(at) == CalculationState::Stale);
            match &mut run {
                Some((kind, count)) if *kind == state => *count += 1,
                _ => {
                    if let Some((kind, count)) = run.replace((state, 1)) {
                        states.byte(kind);
                        states.u32(count);
                    }
                }
            }
        }
        if let Some((kind, count)) = run {
            states.byte(kind);
            states.u32(count);
        }
        self.caches = caches.0;
        self.states = states.0;
        Ok(())
    }
}

/// Put the listed results back before the document is published. Returns how many had no place.
pub(super) fn prepare(
    model: &mut Model,
    head: &[u8],
    caches: &[u8],
    states: &[u8],
) -> Result<usize> {
    let sheets = sheets(model);
    match head.first() {
        Some(&AS_WRITTEN) => Ok(0),
        Some(&ALL_STALE) => {
            let mut cells = Vec::new();
            for &table in &sheets {
                cells.extend(
                    grid(model, table)?
                        .indexed_cells(CellKind::Formula)
                        .map(|(row, column)| CellAddress { table, row, column }),
                );
            }
            for at in cells {
                model.record_stale_formula_cache(at)?;
            }
            Ok(0)
        }
        Some(&LISTED) => list_back(model, &sheets, caches, states),
        _ => Err(Error::Integrity),
    }
}

fn restore_spill(model: &mut Model, at: CellAddress, rows: u32, columns: u32) -> Result<()> {
    let table = grid(model, at.table)?;
    let (Some(bottom), Some(right)) = (at.row.checked_add(rows), at.column.checked_add(columns))
    else {
        return Err(Error::Integrity);
    };
    let region = FormulaRegion {
        rows: at.row..bottom,
        columns: at.column..right,
        kind: FormulaKind::Dynamic,
    };
    let old = table.formula_region(at.row, at.column);
    if old == Some(&region)
        || old.is_some_and(|r| r.kind != FormulaKind::Dynamic)
        || table.formula(at.row, at.column).is_none()
    {
        return Ok(());
    }
    let mut regions = table.formula_regions().to_vec();
    regions.retain(|r| r.kind != FormulaKind::Dynamic || r.anchor() != (at.row, at.column));
    regions.push(region);
    let mut table = table.clone();
    table.set_formula_regions(regions)?;
    model.replace(at.table, Object::Table(table))?;
    Ok(())
}

fn list_back(
    model: &mut Model,
    sheets: &[ObjectId],
    caches: &[u8],
    states: &[u8],
) -> Result<usize> {
    let mut read = Reader(caches);
    for _ in 0..read.u32()? {
        let at = read_cell(&mut read, sheets)?;
        let (rows, columns) = (read.u32()?, read.u32()?);
        restore_spill(model, at, rows, columns)?;
    }
    let mut states = Reader(states);
    let mut run = (0, 0);
    let mut skipped = 0;
    for _ in 0..read.u32()? {
        let at = read_cell(&mut read, sheets)?;
        let value = read.result()?;
        while run.1 == 0 {
            run = (states.byte()?, states.u32()?);
        }
        run.1 -= 1;
        if !holds_result(model, at)? {
            skipped += usize::from(value.is_some());
            continue;
        }
        let cell = CellRange {
            table: at.table,
            first_row: at.row,
            first_column: at.column,
            row_count: 1,
            column_count: 1,
        };
        model.record_formula_cache(cell, value)?;
        if run.0 == 1 {
            model.record_stale_formula_cache(at)?;
        }
    }
    read.finish()?;
    states.finish()?;
    if run.1 != 0 {
        return Err(Error::Integrity);
    }
    Ok(skipped)
}

/// Apply settings that the file format cannot hold as an edit, so a later save still checks them.
pub(super) fn finish(document: &Document, head: &[u8]) -> Result<()> {
    let mut read = Reader(head);
    read.byte()?;
    let intent = match read.byte()? {
        0 => None,
        1 => Some(false),
        2 => Some(true),
        _ => return Err(Error::Integrity),
    };
    let settings = read_settings(&mut read)?;
    read.finish()?;
    let mut current = document.snapshot()?;
    if current.model().calculation_settings() != settings {
        current = document.edit(current.version(), |tx| {
            tx.set_calculation_settings(settings)
        })?;
    }
    if let Some(enabled) = intent
        && enabled != settings.full_calc_on_load
    {
        let mut round = document.begin_calculation(current.version())?;
        round.set_recalculate_on_load(enabled);
        document.publish_calculation(round, [])?;
    }
    Ok(())
}
