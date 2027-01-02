//! Clicks on form controls.
use eoc_model::{
    BarKind, CalculatedValue, CellAddress, CellRange, CellValue, CheckState, Control, ControlKind,
    DrawingAnchor, Model, ModelError, Object, ObjectId, SheetGraphic, Snapshot, Table, Transaction,
};

use crate::edit;
use crate::workbook::table;

/// What the user does with a control.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Press {
    /// A check box, an option button or a button.
    Click,
    /// An entry of a list, counted from one. A list with several choices turns the entry over.
    Entry(u32),
    /// Arrows of a bar. Negative goes up or left.
    Steps(i32),
    /// The track of a scroll bar.
    Pages(i32),
    /// The thumb of a scroll bar.
    Value(i32),
}

pub(super) fn control(table: &Table, index: usize) -> Result<&Control, ModelError> {
    match table.drawings().get(index).map(|drawing| &drawing.graphic) {
        Some(SheetGraphic::Control(control)) => Ok(control),
        _ => Err(ModelError::InvalidLocation),
    }
}

/// Looks up the result of a formula.
type Results<'a> = &'a dyn Fn(CellAddress) -> Option<CalculatedValue>;

/// The value that a linked cell shows.
fn linked(
    model: &Model,
    cell: CellAddress,
    results: Results<'_>,
) -> Result<CalculatedValue, ModelError> {
    Ok(
        match table(model, cell.table)?.value(cell.row, cell.column) {
            CellValue::Boolean(value) => CalculatedValue::Boolean(value),
            CellValue::Number(value) => CalculatedValue::Number(value),
            CellValue::Text(value) => CalculatedValue::Text(value),
            CellValue::Error(value) => CalculatedValue::Error(value),
            CellValue::Formula(_) | CellValue::Blank => {
                results(cell).unwrap_or(CalculatedValue::Blank)
            }
        },
    )
}

/// The option buttons that answer one question, in their order on the worksheet.
///
/// Buttons inside the same group box belong together, and so do all buttons outside of any box.
pub(super) fn group(table: &Table, index: usize) -> Vec<usize> {
    let corner = |at: usize| match table.drawings()[at].anchor {
        DrawingAnchor::Cells([from, _]) | DrawingAnchor::Cell { from, .. } => {
            Some([(from.row, from.offset[1]), (from.column, from.offset[0])])
        }
        DrawingAnchor::Sheet { .. } => None,
    };
    let boxes: Vec<_> = table
        .drawings()
        .iter()
        .filter(|drawing| {
            matches!(&drawing.graphic, SheetGraphic::Control(c) if c.kind == ControlKind::GroupBox)
        })
        .filter_map(|drawing| match drawing.anchor {
            DrawingAnchor::Cells(points) => Some(points.map(|at| {
                [(at.row, at.offset[1]), (at.column, at.offset[0])]
            })),
            _ => None,
        })
        .collect();
    let holder = |at: usize| {
        let corner = corner(at)?;
        boxes.iter().position(|[from, to]| {
            (0..2).all(|axis| from[axis] <= corner[axis] && corner[axis] <= to[axis])
        })
    };
    let own = holder(index);
    (0..table.drawings().len())
        .filter(|&at| {
            matches!(control(table, at), Ok(c) if matches!(c.kind, ControlKind::OptionButton { .. }))
                && holder(at) == own
        })
        .collect()
}

/// The linked cell of an option button, which the first button of its group holds.
fn group_link(table: &Table, members: &[usize]) -> Option<CellAddress> {
    members
        .iter()
        .find_map(|&at| control(table, at).ok().and_then(|control| control.link))
}

fn entries(items: Option<CellRange>) -> u32 {
    items.map_or(0, |range| range.row_count)
}

/// The control with the state it shows now. A linked cell decides, as in Excel 16.0.20625.
pub fn shown(
    snapshot: &Snapshot,
    sheet: ObjectId,
    index: usize,
) -> Result<ControlKind, ModelError> {
    let model = snapshot.model();
    state(model, sheet, index, &|cell| {
        let result = snapshot.result(cell);
        result.or_else(|| model.formula_cache(cell)).cloned()
    })
}

fn state(
    model: &Model,
    sheet: ObjectId,
    index: usize,
    results: Results<'_>,
) -> Result<ControlKind, ModelError> {
    let table = table(model, sheet)?;
    let control = control(table, index)?;
    let mut kind = control.kind.clone();
    let value =
        |link: Option<CellAddress>| link.map(|cell| linked(model, cell, results)).transpose();
    match &mut kind {
        ControlKind::CheckBox(state) => {
            if let Some(value) = value(control.link)? {
                *state = match value {
                    CalculatedValue::Boolean(true) => CheckState::On,
                    CalculatedValue::Number(n) if n != 0. => CheckState::On,
                    CalculatedValue::Error(code) if code == "#N/A" => CheckState::Mixed,
                    _ => CheckState::Off,
                };
            }
        }
        ControlKind::OptionButton { on, .. } => {
            let members = group(table, index);
            let place = members.iter().position(|&at| at == index);
            match value(group_link(table, &members))? {
                Some(CalculatedValue::Number(n)) => {
                    *on = place.is_some_and(|place| n == (place + 1) as f64);
                }
                Some(CalculatedValue::Boolean(chosen)) => *on = chosen && place == Some(0),
                Some(CalculatedValue::Blank) => *on = false,
                // Text leaves the last choice in place.
                _ => {}
            }
        }
        ControlKind::List {
            items,
            chosen,
            multiple: false,
            ..
        } => {
            if let Some(CalculatedValue::Number(n)) = value(control.link)? {
                let entry = n.trunc().clamp(0., entries(*items).into()) as u32;
                *chosen = (entry > 0).then_some(entry).into_iter().collect();
            }
        }
        ControlKind::Bar {
            value: position,
            min,
            max,
            ..
        } => {
            if let Some(CalculatedValue::Number(n)) = value(control.link)? {
                *position = n.trunc().clamp((*min).into(), (*max).into()) as i32;
            }
        }
        _ => {}
    }
    Ok(kind)
}

/// Does what a click does in Excel: the control and its linked cell change in one step.
/// On a protected worksheet only the lock of the linked cell counts, not that of the control.
///
/// Returns the macro that the control names. EOC never runs it.
pub fn press(
    tx: &mut Transaction<'_>,
    sheet: ObjectId,
    index: usize,
    press: Press,
) -> Result<Option<String>, ModelError> {
    let source = table(tx.model(), sheet)?;
    let current = control(source, index)?.clone();
    let results = |cell| tx.model().formula_cache(cell).cloned();
    let mut kind = state(tx.model(), sheet, index, &results)?;
    let refused = ModelError::InvalidLocation;
    let mut link = current.link;
    let mut group_members = Vec::new();
    let result = match (&mut kind, press) {
        (ControlKind::Button, Press::Click) => return Ok(current.macro_name),
        (ControlKind::CheckBox(state), Press::Click) => {
            *state = match state {
                CheckState::On => CheckState::Off,
                CheckState::Off | CheckState::Mixed => CheckState::On,
            };
            CellValue::Boolean(*state == CheckState::On)
        }
        (ControlKind::OptionButton { on, .. }, Press::Click) => {
            *on = true;
            group_members = group(source, index);
            link = group_link(source, &group_members);
            let place = group_members.iter().position(|&at| at == index);
            CellValue::Number((place.ok_or(refused)? + 1) as f64)
        }
        (
            ControlKind::List {
                items,
                chosen,
                multiple,
                ..
            },
            Press::Entry(entry),
        ) => {
            if entry == 0 || entry > entries(*items) {
                return Err(refused);
            }
            if *multiple {
                match chosen.binary_search(&entry) {
                    Ok(at) => drop(chosen.remove(at)),
                    Err(at) => chosen.insert(at, entry),
                }
                // Excel leaves the linked cell of such a list alone.
                link = None;
            } else {
                *chosen = vec![entry];
            }
            CellValue::Number(entry.into())
        }
        (
            ControlKind::Bar {
                kind: bar,
                value,
                min,
                max,
                step,
                page,
            },
            press,
        ) => {
            let next = match press {
                Press::Steps(count) => {
                    // The upper arrow of a spinner counts up, that of a scroll bar counts down.
                    let count = if *bar == BarKind::Spinner {
                        -count
                    } else {
                        count
                    };
                    i64::from(*value) + i64::from(count) * i64::from(*step)
                }
                Press::Pages(count) if *bar != BarKind::Spinner => {
                    i64::from(*value) + i64::from(count) * i64::from(*page)
                }
                Press::Value(next) if *bar != BarKind::Spinner => next.into(),
                _ => return Err(refused),
            };
            *value = next.clamp((*min).into(), (*max).into()) as i32;
            CellValue::Number((*value).into())
        }
        _ => return Err(refused),
    };
    let mut drawings = source.drawings().to_vec();
    for at in group_members {
        if let SheetGraphic::Control(member) = &mut drawings[at].graphic
            && let ControlKind::OptionButton { on, .. } = &mut member.kind
        {
            *on = at == index;
        }
    }
    if let SheetGraphic::Control(control) = &mut drawings[index].graphic {
        control.kind = kind;
    }
    let mut next = source.clone();
    next.set_drawings(drawings).map_err(edit::error)?;
    tx.replace(sheet, Object::Table(next))?;
    if let Some(cell) = link {
        edit::set_value(tx, cell, result)?;
    }
    Ok(current.macro_name)
}
