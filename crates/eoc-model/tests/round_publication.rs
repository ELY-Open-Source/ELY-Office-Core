use std::iter::{from_fn, once_with};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::thread;
use std::time::Duration;

use eoc_model::{
    CalculatedValue::{self, Number},
    Calculation, CellAddress, CellRange, CellValue, ChangeKind, Document, ExternalKey, Model,
    ModelError, Object, Snapshot, Table,
};

const WAIT: Duration = Duration::from_secs(10);

struct Sheet {
    doc: Document,
    spill: CellRange,
    external: ExternalKey,
}

impl Sheet {
    fn new() -> Result<Self, ModelError> {
        let mut model = Model::default();
        let mut data = Table::new(1, 4).unwrap();
        data.set_value(0, 0, CellValue::Number(2.0)).unwrap();
        data.set_value(0, 1, CellValue::Formula("=SEQUENCE(1,2,A1+TODAY())".into()))
            .unwrap();
        data.set_value(0, 3, CellValue::Formula("=SUM(B1:C1)".into()))
            .unwrap();
        let table = model.insert(Object::Table(data))?;
        let external = model.record_external(Some([1].into()))?;
        let spill = CellRange {
            table,
            first_row: 0,
            first_column: 1,
            row_count: 1,
            column_count: 2,
        };
        let sheet = Self {
            doc: Document::new(model)?,
            spill,
            external,
        };
        let first = sheet.ticket()?;
        let initial = sheet.doc.publish_calculation(first, sheet.values(2.0))?;
        sheet.doc.mark_saved(&initial)?;
        Ok(sheet)
    }

    fn ticket(&self) -> Result<Calculation, ModelError> {
        let mut ticket = self.doc.begin_calculation(self.doc.snapshot()?.version())?;
        ticket.set_spill(self.spill)?;
        Ok(ticket)
    }

    fn at(&self, column: u32) -> CellAddress {
        CellAddress {
            table: self.spill.table,
            row: 0,
            column,
        }
    }

    fn values(&self, start: f64) -> [(CellAddress, CalculatedValue); 3] {
        [
            (self.at(1), Number(start)),
            (self.at(2), Number(start + 1.0)),
            (self.at(3), Number(start * 2.0 + 1.0)),
        ]
    }

    fn confirmed(&self, snapshot: &Snapshot, start: f64) {
        assert_eq!(snapshot.spill(self.at(1)), Some(self.spill));
        assert_eq!(snapshot.pending_formulas().count(), 0);
        for (at, value) in self.values(start) {
            assert_eq!(snapshot.confirmed_result(at), Some(&value));
        }
    }

    fn pending(&self, snapshot: &Snapshot, retained: bool) {
        assert_eq!(
            snapshot.pending_formulas().collect::<Vec<_>>(),
            [self.at(1), self.at(3)]
        );
        assert_eq!(snapshot.spill(self.at(1)), retained.then_some(self.spill));
        for (at, value) in self.values(2.0) {
            assert_eq!(snapshot.confirmed_result(at), None);
            assert_eq!(snapshot.result(at), retained.then_some(&value));
        }
    }

    // Pause after the whole spill has been staged but before its dependent arrives.
    fn race(
        &self,
        ticket: Calculation,
        cancel: &AtomicBool,
        during: impl FnOnce() -> Result<(), ModelError>,
    ) -> Result<Snapshot, ModelError> {
        thread::scope(|scope| {
            let (ready, paused) = channel();
            let (release, resume) = channel();
            let writer = scope.spawn(move || {
                let [a, b, total] = self.values(20.0);
                let updates = [a, b].into_iter().chain(once_with(move || {
                    ready.send(()).unwrap();
                    resume.recv_timeout(WAIT).unwrap();
                    total
                }));
                self.doc.publish_calculation_until(ticket, updates, cancel)
            });
            paused.recv_timeout(WAIT).unwrap();
            let action = during();
            release.send(()).unwrap();
            let result = writer.join().unwrap();
            action?;
            result
        })
    }
}

#[test]
fn pre_cancelled_round_never_reads_updates_or_revives_an_older_ticket() -> Result<(), ModelError> {
    let sheet = Sheet::new()?;
    let doc = &sheet.doc;
    let saved = doc.snapshot()?;
    let prior = sheet.ticket()?;
    let mut latest = sheet.ticket()?;
    let expected = prior.round();
    let actual = latest.round();
    latest.set_recalculate_on_load(true);
    let updates = sheet.values(10.0).into_iter().inspect(|_| unreachable!());
    assert_eq!(
        doc.publish_calculation_until(latest, updates, &AtomicBool::new(true))
            .err(),
        Some(ModelError::Cancelled)
    );
    assert_eq!(
        doc.publish_calculation(prior, sheet.values(8.0)).err(),
        Some(ModelError::StaleCalculation { expected, actual })
    );
    let current = doc.snapshot()?;
    sheet.confirmed(&current, 2.0);
    assert_eq!(current.version(), saved.version());
    assert_eq!(current.changes(), saved.changes());
    assert_eq!(current.recalculate_on_load(), None);
    assert!(!doc.needs_write(&current)?);
    assert!(!doc.can_undo(current.version())?);
    Ok(())
}

#[test]
fn cancellation_at_a_block_or_iterator_end_discards_every_staged_cell() -> Result<(), ModelError> {
    const ROWS: u32 = 4096;
    let mut model = Model::default();
    let mut data = Table::new(ROWS, 1).unwrap();
    data.set_value(0, 0, CellValue::Formula("=SEQUENCE(4096)".into()))
        .unwrap();
    let table = model.insert(Object::Table(data))?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let at = |row| CellAddress {
        table,
        row,
        column: 0,
    };
    let region = CellRange {
        table,
        first_row: 0,
        first_column: 0,
        row_count: ROWS,
        column_count: 1,
    };
    let cancel = AtomicBool::new(false);
    let mut interrupted = doc.begin_calculation(base.version())?;
    interrupted.set_spill(region)?;
    let block = (0..ROWS).map(|row| {
        assert!(row <= 512);
        if row == 512 {
            cancel.store(true, Ordering::Release);
        }
        (at(row), Number(f64::from(row + 1)))
    });
    assert_eq!(
        doc.publish_calculation_until(interrupted, block, &cancel)
            .err(),
        Some(ModelError::Cancelled)
    );
    let unchanged = doc.snapshot()?;
    assert_eq!(unchanged.version(), base.version());
    assert_eq!(unchanged.calculated_cells().count(), 0);
    assert_eq!(unchanged.spills().count(), 0);
    assert!(!doc.needs_write(&unchanged)?);

    cancel.store(false, Ordering::Release);
    let mut retry = doc.begin_calculation(base.version())?;
    retry.set_spill(region)?;
    let values = (0..ROWS).map(|row| (at(row), Number(f64::from(row + 1))));
    let ready = doc.publish_calculation_until(retry, values, &cancel)?;
    doc.mark_saved(&ready)?;
    let mut shrink = doc.begin_calculation(ready.version())?;
    shrink.set_recalculate_on_load(true);
    let replacement = [(at(0), Number(0.0))].into_iter().chain(from_fn(|| {
        cancel.store(true, Ordering::Release);
        None
    }));
    assert_eq!(
        doc.publish_calculation_until(shrink, replacement, &cancel)
            .err(),
        Some(ModelError::Cancelled)
    );
    let current = doc.snapshot()?;
    assert_eq!(current.version(), ready.version());
    assert_eq!(current.recalculate_on_load(), None);
    assert_eq!(current.spill(at(0)), Some(region));
    assert_eq!(
        current.results_in(table, 0..ROWS, 0..1).count(),
        ROWS as usize
    );
    for row in [0, 512, ROWS - 1] {
        assert_eq!(
            current.confirmed_result(at(row)),
            Some(&Number(f64::from(row + 1)))
        );
    }
    assert!(!doc.needs_write(&current)?);
    Ok(())
}

#[test]
fn an_input_committed_during_publication_survives_the_race_and_a_cancelled_retry()
-> Result<(), ModelError> {
    let sheet = Sheet::new()?;
    let doc = &sheet.doc;
    let saved = doc.snapshot()?;
    let cancel = AtomicBool::new(false);
    let lost = sheet.race(sheet.ticket()?, &cancel, || {
        let current = doc.snapshot()?;
        assert_eq!(current.version(), saved.version());
        sheet.confirmed(&current, 2.0);
        let id = sheet.spill.table;
        doc.edit(saved.version(), |tx| {
            let Object::Table(data) = tx.model().object(id)? else {
                unreachable!()
            };
            let mut edited = data.clone();
            edited.set_value(0, 0, CellValue::Number(7.0)).unwrap();
            tx.replace(id, Object::Table(edited))
        })?;
        Ok(())
    });
    assert_eq!(
        lost.err(),
        Some(ModelError::StaleRevision {
            expected: 0,
            actual: 1
        })
    );
    let changed = doc.snapshot()?;
    assert_eq!(changed.kind(), ChangeKind::Edit);
    assert_eq!(changed.previous_version(), saved.version());
    sheet.pending(&changed, true);
    let mut retry = sheet.ticket()?;
    retry.set_recalculate_on_load(true);
    let cancelled = sheet.race(retry, &cancel, || {
        let current = doc.snapshot()?;
        assert_eq!(current.version(), changed.version());
        sheet.pending(&current, true);
        cancel.store(true, Ordering::Release);
        Ok(())
    });
    assert_eq!(cancelled.err(), Some(ModelError::Cancelled));
    let retained = doc.snapshot()?;
    assert_eq!(retained.version(), changed.version());
    assert_eq!(retained.content_id(), changed.content_id());
    assert_eq!(retained.recalculate_on_load(), None);
    let Object::Table(data) = retained.model().object(sheet.spill.table)? else {
        unreachable!()
    };
    assert_eq!(data.value(0, 0), CellValue::Number(7.0));
    sheet.pending(&retained, true);
    sheet.confirmed(&saved, 2.0);
    assert!(doc.is_modified()?);
    assert!(doc.needs_write(&retained)?);
    assert!(doc.can_undo(retained.version())?);
    assert!(!doc.can_redo(retained.version())?);
    cancel.store(false, Ordering::Release);
    let finished = doc.publish_calculation_until(sheet.ticket()?, sheet.values(7.0), &cancel)?;
    sheet.confirmed(&finished, 7.0);
    assert_eq!(finished.previous_version(), changed.version());
    assert_eq!(finished.content_id(), changed.content_id());
    assert_eq!(doc.saved_revision()?, saved.version().revision);
    let undone = doc.undo(finished.version())?;
    assert_eq!(undone.content_id(), saved.content_id());
    assert!(!doc.can_undo(undone.version())?);
    let redone = doc.redo(undone.version())?;
    assert_eq!(redone.content_id(), changed.content_id());
    Ok(())
}

#[test]
fn external_invalidation_and_external_input_both_discard_the_staged_spill() -> Result<(), ModelError>
{
    for replace in [false, true] {
        let sheet = Sheet::new()?;
        let doc = &sheet.doc;
        let saved = doc.snapshot()?;
        let old = sheet.race(sheet.ticket()?, &AtomicBool::new(false), || {
            let next = if replace {
                doc.update_external(saved.version(), &sheet.external, [2].into())?
            } else {
                doc.invalidate_external(saved.version())?
            };
            sheet.pending(&next, false);
            Ok(())
        });
        let error = if replace {
            ModelError::StaleRevision {
                expected: 0,
                actual: 1,
            }
        } else {
            ModelError::StaleExternal {
                expected: 0,
                actual: 1,
            }
        };
        assert_eq!(old.err(), Some(error));
        let current = doc.snapshot()?;
        assert_eq!(current.version().external, 1);
        assert_eq!(current.version().revision, u64::from(replace));
        assert_eq!(current.version().calculation, saved.version().calculation);
        assert_eq!(
            current.model().external(sheet.external.id())?.unwrap(),
            if replace { [2] } else { [1] }
        );
        assert_eq!(saved.model().external(sheet.external.id())?.unwrap(), [1]);
        sheet.confirmed(&saved, 2.0);
        sheet.pending(&current, false);
        assert_eq!(doc.can_undo(current.version())?, replace);
        let fresh = doc.publish_calculation_until(
            sheet.ticket()?,
            sheet.values(4.0),
            &AtomicBool::new(false),
        )?;
        sheet.confirmed(&fresh, 4.0);
        assert_eq!(fresh.version().external, 1);
        assert_eq!(fresh.previous_version(), current.version());
    }
    Ok(())
}

#[test]
fn a_newer_round_wins_before_or_after_it_reaches_the_reader() -> Result<(), ModelError> {
    for publish in [false, true] {
        let sheet = Sheet::new()?;
        let doc = &sheet.doc;
        let initial = doc.snapshot()?;
        let mut next = None;
        let earlier = sheet.ticket()?;
        let earlier_round = earlier.round();
        let old = sheet.race(earlier, &AtomicBool::new(false), || {
            sheet.confirmed(&doc.snapshot()?, 2.0);
            let newer = sheet.ticket()?;
            assert_eq!(newer.round(), earlier_round + 1);
            if publish {
                let snapshot = doc.publish_calculation(newer, sheet.values(8.0))?;
                sheet.confirmed(&snapshot, 8.0);
            } else {
                next = Some(newer);
            }
            Ok(())
        });
        let expected = if publish {
            initial.version().calculation
        } else {
            earlier_round
        };
        assert_eq!(
            old.err(),
            Some(ModelError::StaleCalculation {
                expected,
                actual: earlier_round + 1
            })
        );
        if let Some(newer) = next {
            let still = doc.snapshot()?;
            sheet.confirmed(&still, 2.0);
            assert_eq!(still.version(), initial.version());
            doc.publish_calculation(newer, sheet.values(8.0))?;
        }
        let final_state = doc.snapshot()?;
        assert_eq!(final_state.previous_version(), initial.version());
        assert_eq!(final_state.version().calculation, earlier_round + 1);
        assert_eq!(final_state.kind(), ChangeKind::Calculation);
        sheet.confirmed(&final_state, 8.0);
        sheet.confirmed(&initial, 2.0);
        assert!(!doc.is_modified()?);
        assert!(doc.needs_write(&final_state)?);
    }
    Ok(())
}

#[test]
fn a_reader_sees_only_whole_rounds_and_validation_errors_remain_typed() -> Result<(), ModelError> {
    let sheet = Sheet::new()?;
    let doc = &sheet.doc;
    let old = doc.snapshot()?;
    let cancel = AtomicBool::new(false);
    let mut read = None;
    let published = sheet.race(sheet.ticket()?, &cancel, || {
        read = Some(doc.snapshot()?);
        Ok(())
    })?;
    let read = read.unwrap();
    assert_eq!(read.version(), old.version());
    sheet.confirmed(&read, 2.0);
    sheet.confirmed(&published, 20.0);
    assert_eq!(published.previous_version(), read.version());
    let [a, b, _] = sheet.values(8.0);
    let duplicate = doc.publish_calculation_until(sheet.ticket()?, [a.clone(), b, a], &cancel);
    assert_eq!(
        duplicate.err(),
        Some(ModelError::DuplicateCell(sheet.at(1)))
    );
    let missing =
        doc.publish_calculation_until(sheet.ticket()?, [(sheet.at(1), Number(1.0))], &cancel);
    assert_eq!(missing.err(), Some(ModelError::InvalidCell(sheet.at(2))));
    let current = doc.snapshot()?;
    assert_eq!(current.version(), published.version());
    sheet.confirmed(&current, 20.0);
    Ok(())
}
