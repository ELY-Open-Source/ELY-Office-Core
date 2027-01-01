use std::iter::once_with;
use std::sync::atomic::{AtomicBool, Ordering};

use eoc_model::{
    CalculatedValue::{Blank, Number},
    CellAddress, CellRange, CellValue, Chart, ChartKind, Document, ModelError, Object, ObjectId,
    PivotField, PivotFunction, PivotLayout, PivotMeasure, Series, Snapshot,
};
use eoc_table::{
    calculation::{Calculator, Command},
    edit::set_value,
    eval::Context,
    grid::{GridView, Selection},
    pivot::{self, Status},
    print::{self, PrintPlan},
    script,
    workbook::{add_sheet, new_workbook, table},
};

const DAY: f64 = 45_000.25;
const FIRST: &str = "=D1*10+TODAY()-45000";
const SECOND: &str = "=B2+1";
const SPILL: &str = "=SEQUENCE(D1,1,B2)";

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn range(first: CellAddress, row_count: u32, column_count: u32) -> CellRange {
    CellRange {
        table: first.table,
        first_row: first.row,
        first_column: first.column,
        row_count,
        column_count,
    }
}

fn calculate(doc: &Document, engine: &mut Calculator, command: Command, now: f64) -> Snapshot {
    let context = Context {
        now,
        seed: 23,
        cell_limit: 256,
    };
    let report = engine
        .calculate(doc, doc.snapshot().unwrap().version(), command, context)
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(report.cycles.is_empty());
    report.snapshot
}

struct Book {
    doc: Document,
    id: ObjectId,
    chart: ObjectId,
    pivot: CellAddress,
}

impl Book {
    fn new(engine: &mut Calculator) -> Self {
        let doc = new_workbook().unwrap();
        let base = doc.snapshot().unwrap();
        let id = base.model().order()[0];
        let mut pair = Series::new("N".into(), ChartKind::Column, range(at(id, 1, 1), 2, 1));
        pair.categories = Some(range(at(id, 1, 0), 2, 1));
        let tail = Series::new("S".into(), ChartKind::Column, range(at(id, 1, 4), 5, 1));
        let source = doc
            .edit(base.version(), |tx| {
                for (row, column, value) in [
                    (0, 0, CellValue::Text("K".into())),
                    (0, 1, CellValue::Text("N".into())),
                    (1, 0, CellValue::Text("A".into())),
                    (2, 0, CellValue::Text("B".into())),
                    (0, 3, CellValue::Number(4.0)),
                    (1, 1, CellValue::Formula(FIRST.into())),
                    (2, 1, CellValue::Formula(SECOND.into())),
                    (0, 4, CellValue::Formula(SPILL.into())),
                ] {
                    set_value(tx, at(id, row, column), value)?;
                }
                add_sheet(tx, "Pivot")?;
                tx.insert(Object::Chart(Chart::new(String::new(), vec![pair, tail])))?;
                Ok(())
            })
            .unwrap();
        let pivot = at(source.model().sheet_by_name("Pivot").unwrap(), 0, 0);
        let chart = *source.model().order().last().unwrap();
        let mut layout = PivotLayout::new("Pivot", range(at(id, 0, 0), 3, 2), pivot);
        layout.rows.push(PivotField::new(0));
        layout
            .values
            .push(PivotMeasure::new(1, PivotFunction::Sum, "N"));
        let ready = calculate(&doc, engine, Command::Full, DAY);
        pivot::create(&doc, &ready, layout).unwrap();
        let saved = calculate(&doc, engine, Command::Full, DAY);
        assert_eq!(pivot::status(&saved, pivot), Ok(Status::Current));
        doc.mark_saved(&saved).unwrap();
        Self {
            doc,
            id,
            chart,
            pivot,
        }
    }

    fn capture(
        &self,
        snapshot: &Snapshot,
        column: u32,
        end: u32,
    ) -> Result<script::Capture, script::Error> {
        let mut view = GridView::new(480, 180, 1., 1.).unwrap();
        let data = table(snapshot.model(), self.id).unwrap();
        view.selection = Some(Selection::new(data, (1, column), (end, column)).unwrap());
        script::capture(snapshot, self.id, &view)
    }

    fn cached(&self, snapshot: &Snapshot, first: f64) {
        let record = pivot::get(snapshot, self.pivot).unwrap();
        assert_eq!(record.cache.value(0, 1), Some(Number(first)));
        assert_eq!(record.cache.value(1, 1), Some(Number(first + 1.0)));
        let report = pivot::summarize(&record.layout, &record.cache).unwrap();
        let target = table(snapshot.model(), self.pivot.table).unwrap();
        for (row, value) in [first, first + 1.0, 2.0 * first + 1.0]
            .into_iter()
            .enumerate()
        {
            assert_eq!(report.value(row, 0, 0), Some(&Number(value)));
            assert_eq!(target.value(row as u32 + 1, 1), CellValue::Number(value));
        }
    }

    fn plan(&self, snapshot: &Snapshot, height: u32) -> PrintPlan {
        let plan = print::paginate(snapshot, self.id, 1).unwrap();
        assert_eq!(plan.version(), snapshot.version());
        assert_eq!(plan.pages().len(), 1);
        assert_eq!(plan.pages()[0].rows, 0..height);
        assert_eq!(plan.pages()[0].columns, 0..5);
        assert!(plan.rect(0, height - 1..height, 4..5).is_some());
        assert!(plan.rect(0, height..height + 1, 4..5).is_none());
        plan
    }

    fn confirmed(&self, snapshot: &Snapshot, first: f64, height: u32) {
        let chart = snapshot.chart_data(self.chart).unwrap();
        assert_eq!(chart.version, snapshot.version());
        assert_eq!(
            chart.series[0].categories,
            Some(vec![Some("A".into()), Some("B".into())])
        );
        assert_eq!(chart.series[0].values, [Some(first), Some(first + 1.0)]);
        let pair = self.capture(snapshot, 1, 2).unwrap();
        assert_eq!(pair.version(), snapshot.version());
        for (i, formula) in [FIRST, SECOND].into_iter().enumerate() {
            assert_eq!(pair.cells()[i].formula.as_deref(), Some(formula));
            assert_eq!(pair.cells()[i].value, Number(first + i as f64));
        }
        let tail = self.capture(snapshot, 4, 5).unwrap();
        assert_eq!(tail.version(), snapshot.version());
        assert_eq!(
            snapshot.spill(at(self.id, 0, 4)),
            Some(range(at(self.id, 0, 4), height, 1))
        );
        for row in 1..6 {
            let index = row as usize - 1;
            let value = (row < height).then_some(first + f64::from(row));
            assert_eq!(chart.series[1].values[index], value);
            assert_eq!(tail.cells()[index].value, value.map_or(Blank, Number));
            assert_eq!(tail.cells()[index].formula.as_deref(), value.map(|_| SPILL));
        }
        self.plan(snapshot, height);
    }

    fn unconfirmed(&self, snapshot: &Snapshot, first: CellAddress) {
        let error = ModelError::UnconfirmedCell(first);
        assert_eq!(snapshot.chart_data(self.chart), Err(error));
        assert_eq!(
            self.capture(snapshot, 1, 2).unwrap_err(),
            script::Error::Model(error)
        );
        assert_eq!(
            self.capture(snapshot, 4, 5).unwrap_err(),
            script::Error::Model(ModelError::UnconfirmedCell(at(self.id, 1, 4)))
        );
        assert_eq!(
            pivot::refresh(&self.doc, snapshot, self.pivot).err(),
            Some(pivot::Error::Model(error))
        );
        self.cached(snapshot, 40.0);
        // A page shows the last values, also those of the spilled cells.
        self.plan(snapshot, 4);
        assert_eq!(self.doc.snapshot().unwrap().version(), snapshot.version());
    }
}

#[test]
fn partial_recalculation_and_cancelled_publication_cannot_mix_two_source_rows() {
    let mut engine = Calculator::default();
    let book = Book::new(&mut engine);
    let doc = &book.doc;
    let old = doc.snapshot().unwrap();
    book.confirmed(&old, 40.0, 4);
    let old_plan = book.plan(&old, 4);
    let old_capture = book.capture(&old, 1, 2).unwrap();
    let old_chart = old.chart_data(book.chart).unwrap();

    let first = at(book.id, 1, 1);
    let second = at(book.id, 2, 1);
    let owner = at(book.id, 0, 4);
    let edited = doc
        .edit(old.version(), |tx| {
            set_value(tx, at(book.id, 0, 3), CellValue::Number(6.0))
        })
        .unwrap();
    assert_eq!(
        pivot::status(&edited, book.pivot),
        Ok(Status::Unconfirmed(first))
    );
    book.unconfirmed(&edited, first);

    let partial = calculate(doc, &mut engine, Command::Range(range(first, 1, 1)), DAY);
    assert_eq!(partial.confirmed_result(first), Some(&Number(60.0)));
    assert_eq!(partial.result(second), Some(&Number(41.0)));
    assert_eq!(partial.confirmed_result(second), None);
    assert_eq!(partial.result(at(book.id, 3, 4)), Some(&Number(43.0)));
    assert_eq!(partial.confirmed_result(at(book.id, 3, 4)), None);
    assert!(partial.pending_formulas().eq([owner, second]));
    book.unconfirmed(&partial, second);
    let cancel = AtomicBool::new(false);
    let ticket = doc.begin_calculation(partial.version()).unwrap();
    let updates = [(second, Number(61.0))].into_iter().chain(once_with(|| {
        book.unconfirmed(&doc.snapshot().unwrap(), second);
        cancel.store(true, Ordering::Release);
        (owner, Number(60.0))
    }));
    assert_eq!(
        doc.publish_calculation_until(ticket, updates, &cancel)
            .err(),
        Some(ModelError::Cancelled)
    );
    let kept = doc.snapshot().unwrap();
    assert_eq!(kept.version(), partial.version());
    book.unconfirmed(&kept, second);

    let current = calculate(doc, &mut engine, Command::Full, DAY);
    book.confirmed(&current, 60.0, 6);
    assert_eq!(
        pivot::status(&current, book.pivot),
        Ok(Status::SourceChanged(first))
    );
    book.cached(&current, 40.0);
    let refreshed = pivot::refresh(doc, &current, book.pivot).unwrap();
    book.cached(&refreshed, 60.0);
    let ready = calculate(doc, &mut engine, Command::Full, DAY);
    assert_eq!(pivot::status(&ready, book.pivot), Ok(Status::Current));
    book.confirmed(&ready, 60.0, 6);

    assert_eq!(old_plan.version(), old.version());
    assert_eq!(old_plan.pages()[0].rows, 0..4);
    assert_eq!(old_capture.cells()[1].value, Number(41.0));
    assert_eq!(old.chart_data(book.chart).unwrap(), old_chart);
    book.confirmed(&old, 40.0, 4);
    book.cached(&old, 40.0);
    assert_eq!(
        partial.chart_data(book.chart),
        Err(ModelError::UnconfirmedCell(second))
    );
}

#[test]
fn a_new_clock_round_wins_while_the_earlier_results_are_still_being_submitted() {
    let mut engine = Calculator::default();
    let book = Book::new(&mut engine);
    let doc = &book.doc;
    let old = doc.snapshot().unwrap();
    let ticket = doc.begin_calculation(old.version()).unwrap();
    let mut published = None;
    let updates = [(at(book.id, 1, 1), Number(41.0))]
        .into_iter()
        .chain(once_with(|| {
            book.confirmed(&doc.snapshot().unwrap(), 40.0, 4);
            let next = calculate(doc, &mut engine, Command::Full, DAY + 3.0);
            book.confirmed(&next, 43.0, 4);
            published = Some(next);
            (at(book.id, 2, 1), Number(42.0))
        }));
    let result = doc.publish_calculation_until(ticket, updates, &AtomicBool::new(false));
    let newer = published.unwrap();
    let stale = ModelError::StaleCalculation {
        expected: old.version().calculation,
        actual: newer.version().calculation,
    };
    assert_eq!(result.err(), Some(stale));
    assert_eq!(newer.previous_version(), old.version());
    assert_eq!(newer.version().revision, old.version().revision);
    assert_eq!(newer.content_id(), old.content_id());
    assert_eq!(
        pivot::refresh(doc, &old, book.pivot).err(),
        Some(pivot::Error::Model(stale))
    );
    let latest = doc.snapshot().unwrap();
    assert_eq!(latest.version(), newer.version());
    book.confirmed(&latest, 43.0, 4);
    book.cached(&latest, 40.0);
    assert_eq!(
        pivot::status(&latest, book.pivot),
        Ok(Status::SourceChanged(at(book.id, 1, 1)))
    );
    let refreshed = pivot::refresh(doc, &latest, book.pivot).unwrap();
    book.cached(&refreshed, 43.0);
    book.confirmed(&old, 40.0, 4);
    assert_eq!(pivot::status(&old, book.pivot), Ok(Status::Current));
}
