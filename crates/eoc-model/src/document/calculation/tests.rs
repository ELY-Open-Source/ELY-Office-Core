use super::*;
use crate::{CellValue, Table};

const ROWS: u32 = 300;

type Edit = dyn Fn(&mut Table) -> Result<(), crate::TableError>;

fn at(table: crate::ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn book() -> Result<(Document, crate::ObjectId), ModelError> {
    let mut sheet = Table::new(ROWS, 8).unwrap();
    for row in 0..ROWS {
        sheet
            .set_value(row, 0, CellValue::Number(f64::from(row)))
            .unwrap();
        sheet
            .set_value(row, 1, CellValue::Formula(format!("=A{}", row + 1)))
            .unwrap();
    }
    sheet
        .set_value(0, 3, CellValue::Formula("=A1:A3".into()))
        .unwrap();
    let mut model = Model::default();
    let id = model.insert(Object::Table(sheet))?;
    Ok((Document::new(model)?, id))
}

// Confirms the formulas selected by keep. The rest stay pending, one of them failed.
fn calculate(
    doc: &Document,
    id: crate::ObjectId,
    keep: impl Fn(u32) -> bool,
) -> Result<Snapshot, ModelError> {
    let base = doc.snapshot()?;
    let mut round = doc.begin_calculation(base.version())?;
    let Object::Table(sheet) = base.model().object(id)? else {
        return Err(ModelError::InvalidLocation);
    };
    let mut updates = Vec::new();
    let mut waiting = Vec::new();
    for row in 0..ROWS {
        if sheet.formula(row, 1).is_none() {
            continue;
        }
        if keep(row) {
            updates.push((at(id, row, 1), CalculatedValue::Number(f64::from(row))));
        } else {
            waiting.push(at(id, row, 1));
        }
    }
    if sheet.cell_kind(2, 3) == CellKind::Blank {
        let area = CellRange {
            table: id,
            first_row: 0,
            first_column: 3,
            row_count: 3,
            column_count: 1,
        };
        round.set_spill(area)?;
        updates.extend(members(area).map(|cell| (cell, CalculatedValue::Number(1.))));
    } else {
        waiting.push(at(id, 0, 3));
    }
    round.mark_pending(waiting.iter().copied())?;
    if let Some(&first) = waiting.first() {
        round.mark_failed(first)?;
    }
    doc.publish_calculation(round, updates)
}

#[test]
fn expiring_changed_cells_matches_a_scan_of_every_formula() -> Result<(), ModelError> {
    let (doc, id) = book()?;
    let edits: [&Edit; 6] = [
        &|t| t.set_value(7, 0, CellValue::Number(-1.)),
        &|t| t.set_value(8, 1, CellValue::Formula("=A9*2".into())),
        &|t| t.set_value(9, 1, CellValue::Number(4.)),
        &|t| t.set_value(2, 3, CellValue::Text("blocked".into())),
        &|t| {
            t.remove(290, 1)
                .map(|_| ())
                .ok_or(crate::TableError::InvalidLayout)
        },
        &|t| t.set_value(5, 5, CellValue::Formula("=B1".into())),
    ];
    for (step, edit) in edits.iter().enumerate() {
        for confirm in [true, false] {
            if confirm {
                calculate(&doc, id, |row| step % 2 == 0 || row % 5 != 0)?;
            }
            let base = doc.snapshot()?;
            let next = doc.edit(base.version(), |tx| {
                let Object::Table(mut sheet) = tx.model().object(id)?.clone() else {
                    return Err(ModelError::InvalidLocation);
                };
                if confirm {
                    edit(&mut sheet).unwrap();
                } else {
                    sheet
                        .set_value(20, 0, CellValue::Number(step as f64 + 0.5))
                        .unwrap();
                }
                tx.replace(id, Object::Table(sheet))
            })?;
            let mut changes = ChangeSet::between(base.model(), next.model());
            let mut results = base.retained_results(next.model(), &changes);
            base.retain_spills(next.model(), &mut results, &mut changes);
            assert!(base.keeps_tables(next.model(), &changes));
            let local = base.expire(next.model(), &results, Some(&changes));
            let full = base.expire(next.model(), &results, None);
            assert_eq!(local, full, "{step} {confirm}");
            assert_eq!((&next.pending, &next.outcomes), (&full.0, &full.1));
        }
    }
    Ok(())
}

#[test]
fn one_edit_reuses_the_confirmed_index_and_the_result_blocks() -> Result<(), ModelError> {
    let (doc, id) = book()?;
    let first = calculate(&doc, id, |_| true)?;
    let edited = doc.edit(first.version(), |tx| {
        let Object::Table(mut sheet) = tx.model().object(id)?.clone() else {
            return Err(ModelError::InvalidLocation);
        };
        sheet.set_value(7, 0, CellValue::Number(-1.)).unwrap();
        tx.replace(id, Object::Table(sheet))
    })?;
    assert!(edited.confirmed.is_empty());
    let next = calculate(&doc, id, |_| true)?;
    assert!(next.results.ptr_eq(&first.results));
    assert_eq!(next.confirmed, first.confirmed);
    assert!(next.pending.is_empty() && next.outcomes.is_empty());
    let partial = calculate(&doc, id, |row| row != 40)?;
    assert_eq!(partial.pending.iter().collect::<Vec<_>>(), [at(id, 40, 1)]);
    assert_eq!(
        partial.calculation_state(at(id, 40, 1)),
        CalculationState::Failed
    );
    Ok(())
}
