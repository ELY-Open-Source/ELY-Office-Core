use eoc_model::{
    CalculatedValue::Number, CalculationState, CellAddress, CellRange, CellValue, Chart, ChartKind,
    Document, ExternalKey, FilterColumn, FilterCondition, FormulaKind, FormulaRegion, Model,
    ModelError, Object, ObjectId, PivotField, PivotFunction, PivotLayout, PivotMeasure, Series,
    Snapshot, Table, WORKSHEET_COLUMNS, WORKSHEET_ROWS, Worksheet,
};
use eoc_table::{
    calculation::{Calculator, Command, Report},
    edit::set_value,
    eval::Context,
    organize::{apply_filter, reapply_filters},
    pivot::{self, Status},
    remap::{SortKey, sort_confirmed, sort_rows},
    workbook::table,
};

const BRANCH: &str = "=IF($D$1,$D$3,$D$2)";
const KEY: [SortKey; 1] = [SortKey {
    column: 1,
    descending: true,
}];

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn area(cell: CellAddress, rows: u32, columns: u32) -> CellRange {
    CellRange {
        table: cell.table,
        first_row: cell.row,
        first_column: cell.column,
        row_count: rows,
        column_count: columns,
    }
}

fn insert(model: &mut Model, data: Table, name: &str) -> ObjectId {
    let id = model.insert(Object::Table(data)).unwrap();
    model
        .set_sheet(
            id,
            Worksheet {
                name: name.into(),
                visibility: Default::default(),
                protection: Default::default(),
            },
        )
        .unwrap();
    id
}

fn values(column: u32, items: &[&str]) -> Vec<FilterColumn> {
    vec![FilterColumn {
        column,
        condition: FilterCondition::Values {
            items: items.iter().map(|s| (*s).into()).collect(),
            blank: false,
        },
    }]
}

fn run(doc: &Document, engine: &mut Calculator) -> Report {
    let context = Context {
        now: 45_000.25,
        seed: 17,
        cell_limit: 4096,
    };
    engine
        .calculate(
            doc,
            doc.snapshot().unwrap().version(),
            Command::Recalculate,
            context,
        )
        .unwrap()
}

struct Book {
    doc: Document,
    id: ObjectId,
    chart: ObjectId,
    layout: PivotLayout,
    link: Option<ExternalKey>,
}

impl Book {
    fn new(linked: bool) -> Self {
        let mut model = Model::default();
        let mut data = Table::new(8, 6).unwrap();
        let (link, formula) = if linked {
            model.set_workbook_link("1", "Book.xlsx").unwrap();
            (
                Some(model.record_external(None).unwrap()),
                "='[1]Sheet1'!A1",
            )
        } else {
            (None, "=X_UNKNOWN(1)")
        };
        for (row, column, value) in [
            (0, 0, CellValue::Text("K".into())),
            (0, 1, CellValue::Text("N".into())),
            (1, 0, CellValue::Text("A".into())),
            (2, 0, CellValue::Text("B".into())),
            (1, 1, CellValue::Formula(BRANCH.into())),
            (2, 1, CellValue::Number(4.0)),
            (0, 3, CellValue::Boolean(true)),
            (1, 3, CellValue::Number(9.0)),
            (2, 3, CellValue::Formula(formula.into())),
        ] {
            data.set_value(row, column, value).unwrap();
        }
        let id = insert(&mut model, data, "Sheet1");
        for cell in [at(id, 1, 1), at(id, 2, 3)] {
            model
                .record_formula_cache(area(cell, 1, 1), Some(Number(99.0)))
                .unwrap();
        }
        let target = insert(&mut model, Table::new(8, 6).unwrap(), "Pivot");
        let mut layout = PivotLayout::new("Pivot", area(at(id, 0, 0), 3, 2), at(target, 0, 0));
        layout.rows.push(PivotField::new(0));
        layout.values.push(PivotMeasure {
            field: 1,
            function: PivotFunction::Sum,
            caption: "N".into(),
        });
        let mut series = Series::new("N".into(), ChartKind::Column, area(at(id, 1, 1), 2, 1));
        series.categories = Some(area(at(id, 1, 0), 2, 1));
        let chart = model
            .insert(Object::Chart(Chart::new(String::new(), vec![series])))
            .unwrap();
        Self {
            doc: Document::new(model).unwrap(),
            id,
            chart,
            layout,
            link,
        }
    }

    fn rows(&self) -> CellRange {
        area(at(self.id, 1, 0), 2, 2)
    }

    fn gate(&self, enabled: bool) {
        let version = self.doc.snapshot().unwrap().version();
        self.doc
            .edit(version, |tx| {
                set_value(tx, at(self.id, 0, 3), CellValue::Boolean(enabled))
            })
            .unwrap();
    }

    fn repair(&self) {
        let version = self.doc.snapshot().unwrap().version();
        if let Some(link) = &self.link {
            let mut data = Table::new(WORKSHEET_ROWS, WORKSHEET_COLUMNS).unwrap();
            data.set_value(0, 0, CellValue::Number(2.0)).unwrap();
            self.doc
                .update_workbook(
                    version,
                    link,
                    [1].into(),
                    "1",
                    vec![("Sheet1".into(), Some(data))],
                )
                .unwrap();
        } else {
            self.doc
                .edit(version, |tx| {
                    set_value(tx, at(self.id, 2, 3), CellValue::Formula("=1+1".into()))
                })
                .unwrap();
        }
    }

    fn rejected(&self, snapshot: &Snapshot, state: CalculationState, established: bool) {
        let doc = &self.doc;
        let target = at(self.id, 1, 1);
        let version = snapshot.version();
        let history = (
            doc.can_undo(version).unwrap(),
            doc.can_redo(version).unwrap(),
        );
        let dirty = (
            doc.is_modified().unwrap(),
            doc.needs_write(snapshot).unwrap(),
        );
        assert_eq!(snapshot.calculation_state(target), state);
        assert_eq!(snapshot.model().formula_cache(target), Some(&Number(99.0)));
        assert_eq!(snapshot.confirmed_result(target), None);
        let reason = ModelError::UnconfirmedCell(target);
        assert_eq!(snapshot.chart_data(self.chart), Err(reason));
        assert_eq!(
            sort_confirmed(doc, snapshot, self.rows(), &KEY).err(),
            Some(reason)
        );
        assert_eq!(
            doc.edit(version, |tx| sort_rows(tx, self.rows(), &KEY))
                .err(),
            Some(reason)
        );
        let filtered = apply_filter(doc, snapshot, self.layout.source, values(1, &["99"]));
        assert_eq!(filtered.err(), Some(reason));
        let anchor = self.layout.anchor;
        let pivot = if established {
            assert_eq!(reapply_filters(doc, snapshot, self.id).err(), Some(reason));
            assert_eq!(
                pivot::status(snapshot, anchor),
                Ok(Status::Unconfirmed(target))
            );
            pivot::refresh(doc, snapshot, anchor)
        } else {
            pivot::create(doc, snapshot, self.layout.clone())
        };
        assert_eq!(pivot.err(), Some(pivot::Error::Model(reason)));
        let current = doc.snapshot().unwrap();
        assert_eq!(current.version(), version);
        assert_eq!(current.content_id(), snapshot.content_id());
        assert_eq!(
            (
                doc.can_undo(version).unwrap(),
                doc.can_redo(version).unwrap()
            ),
            history
        );
        assert_eq!(
            (
                doc.is_modified().unwrap(),
                doc.needs_write(&current).unwrap()
            ),
            dirty
        );
        assert_eq!(current.calculation_state(target), state);
        let source = table(current.model(), self.id).unwrap();
        assert_eq!(source.formula(1, 1), Some(BRANCH));
        if established {
            let filters = source.filters();
            assert_eq!(filters.len(), 1);
            assert_eq!(filters[0].criteria, values(1, &["4", "9"]));
            assert!(filters[0].excluded.is_empty());
            self.cached(&current, 9.0);
        } else {
            assert!(source.filters().is_empty());
            assert_eq!(
                pivot::get(&current, anchor).err(),
                Some(pivot::Error::Missing(anchor))
            );
        }
    }

    fn cached(&self, snapshot: &Snapshot, first: f64) {
        let anchor = self.layout.anchor;
        let pivot = pivot::get(snapshot, anchor).unwrap();
        assert_eq!(pivot.cache.value(0, 1), Some(Number(first)));
        assert_eq!(pivot.cache.value(1, 1), Some(Number(4.0)));
        assert_eq!(
            table(snapshot.model(), anchor.table).unwrap().value(3, 1),
            CellValue::Number(first + 4.0)
        );
    }
}

#[test]
fn consumers_reject_cached_failures_and_follow_only_the_selected_branch_after_refresh() {
    for (linked, state) in [
        (false, CalculationState::Uncomputed),
        (true, CalculationState::Failed),
    ] {
        let book = Book::new(linked);
        let doc = &book.doc;
        let mut engine = Calculator::default();
        let key = at(book.id, 1, 1);
        let unavailable = at(book.id, 2, 3);
        let file = doc.snapshot().unwrap();
        book.rejected(&file, CalculationState::FileCache, false);
        let failed = run(doc, &mut engine);
        assert_eq!(failed.snapshot.calculation_state(unavailable), state);
        book.rejected(&failed.snapshot, state, false);

        book.gate(false);
        let skipped = run(doc, &mut engine);
        assert!(skipped.failures.keys().copied().eq([unavailable]));
        assert_eq!(skipped.snapshot.confirmed_result(key), Some(&Number(9.0)));
        let chart = skipped.snapshot.chart_data(book.chart).unwrap();
        assert_eq!(chart.series[0].values, [Some(9.0), Some(4.0)]);
        let created = pivot::create(doc, &skipped.snapshot, book.layout.clone()).unwrap();
        book.cached(&created, 9.0);
        let ready = run(doc, &mut engine).snapshot;
        let filtered =
            apply_filter(doc, &ready, book.layout.source, values(1, &["4", "9"])).unwrap();
        assert!(
            table(filtered.model(), book.id).unwrap().filters()[0]
                .excluded
                .is_empty()
        );
        book.gate(true);
        let again = run(doc, &mut engine);
        book.rejected(&again.snapshot, state, true);

        book.repair();
        let updated = run(doc, &mut engine);
        assert!(updated.failures.is_empty());
        assert_eq!(
            updated.snapshot.calculation_state(key),
            CalculationState::Calculated
        );
        assert_eq!(updated.snapshot.confirmed_result(key), Some(&Number(2.0)));
        let anchor = book.layout.anchor;
        assert_eq!(
            pivot::status(&updated.snapshot, anchor),
            Ok(Status::SourceChanged(key))
        );
        let refreshed = pivot::refresh(doc, &updated.snapshot, anchor).unwrap();
        book.cached(&refreshed, 2.0);
        let ready = run(doc, &mut engine).snapshot;
        let reapplied = reapply_filters(doc, &ready, book.id).unwrap();
        let data = table(reapplied.model(), book.id).unwrap();
        assert!(data.is_filtered_out(1));
        assert!(!data.is_filtered_out(2));
        let ready = run(doc, &mut engine).snapshot;
        let sorted = sort_confirmed(doc, &ready, book.rows(), &KEY).unwrap();
        let data = table(sorted.model(), book.id).unwrap();
        assert_eq!(data.value(1, 0), CellValue::Text("B".into()));
        assert_eq!(data.formula(2, 1), Some(BRANCH));
        assert!(!data.is_filtered_out(1));
        assert!(data.is_filtered_out(2));
        let current = run(doc, &mut engine).snapshot;
        let actual = current.chart_data(book.chart).unwrap();
        assert_eq!(
            actual.series[0].categories,
            Some(vec![Some("B".into()), Some("A".into())])
        );
        assert_eq!(actual.series[0].values, [Some(4.0), Some(2.0)]);
        assert_eq!(skipped.snapshot.chart_data(book.chart).unwrap(), chart);
        assert_eq!(failed.snapshot.calculation_state(key), state);
        assert_eq!(file.calculation_state(key), CalculationState::FileCache);
    }
}

fn array_source(cached: bool, other: CellValue) -> (Model, CellAddress) {
    let mut model = Model::default();
    let mut data = Table::new(4, 4).unwrap();
    data.set_value(0, 2, CellValue::Text("N".into())).unwrap();
    data.set_value(1, 1, CellValue::Formula("=SEQUENCE(1,2,8)".into()))
        .unwrap();
    data.set_value(2, 2, other).unwrap();
    data.set_formula_regions(vec![FormulaRegion {
        rows: 1..2,
        columns: 1..3,
        kind: FormulaKind::Array,
    }])
    .unwrap();
    let id = insert(&mut model, data, "Sheet1");
    let member = at(id, 1, 2);
    model
        .record_formula_cache(area(at(id, 1, 1), 1, 1), Some(Number(8.0)))
        .unwrap();
    if cached {
        model
            .record_formula_cache(area(member, 1, 1), Some(Number(99.0)))
            .unwrap();
    }
    (model, member)
}

fn array(cached: bool, other: CellValue) -> (Document, CellAddress) {
    let (model, member) = array_source(cached, other);
    (Document::new(model).unwrap(), member)
}

#[test]
fn a_filter_on_a_sparse_array_member_requires_its_own_confirmed_value() {
    for cached in [true, false] {
        let (doc, member) = array(cached, CellValue::Number(4.0));
        let id = member.table;
        let file = doc.snapshot().unwrap();
        let range = area(at(id, 0, 2), 3, 1);
        assert!(table(file.model(), id).unwrap().cell(1, 2).is_none());
        let result = apply_filter(&doc, &file, range, values(0, &["9"]));
        assert_eq!(result.err(), Some(ModelError::UnconfirmedCell(member)));
        assert_eq!(doc.snapshot().unwrap().version(), file.version());
        assert!(!doc.can_undo(file.version()).unwrap());

        let mut engine = Calculator::default();
        let ready = run(&doc, &mut engine).snapshot;
        assert_eq!(ready.confirmed_result(member), Some(&Number(9.0)));
        let filtered = apply_filter(&doc, &ready, range, values(0, &["9"])).unwrap();
        let data = table(filtered.model(), id).unwrap();
        assert!(!data.is_filtered_out(1));
        assert!(data.is_filtered_out(2));
        assert!(data.cell(1, 2).is_none());
        assert_eq!(
            reapply_filters(&doc, &filtered, id).err(),
            Some(ModelError::UnconfirmedCell(member))
        );
        assert_eq!(doc.snapshot().unwrap().version(), filtered.version());
        let ready = run(&doc, &mut engine).snapshot;
        let reapplied = reapply_filters(&doc, &ready, id).unwrap();
        assert_eq!(
            table(reapplied.model(), id).unwrap().filters(),
            data.filters()
        );
    }
}

#[test]
fn sorting_cannot_treat_an_unconfirmed_array_key_as_an_empty_run_or_split_its_owner() {
    let keys = [SortKey {
        column: 2,
        descending: false,
    }];
    for other in [CellValue::Blank, CellValue::Number(4.0)] {
        let (doc, member) = array(true, other);
        let range = area(member, 2, 1);
        let file = doc.snapshot().unwrap();
        let expected = ModelError::UnconfirmedCell(member);
        assert_eq!(
            sort_confirmed(&doc, &file, range, &keys).err(),
            Some(expected)
        );
        assert_eq!(
            doc.edit(file.version(), |tx| sort_rows(tx, range, &keys))
                .err(),
            Some(expected)
        );
        assert_eq!(doc.snapshot().unwrap().version(), file.version());
        assert!(!doc.is_modified().unwrap());
    }

    let (doc, member) = array(true, CellValue::Number(4.0));
    let range = area(member, 2, 1);
    let owner = at(member.table, 1, 1);
    let group = area(owner, 1, 2);
    let ready = run(&doc, &mut Calculator::default()).snapshot;
    assert_eq!(ready.confirmed_result(member), Some(&Number(9.0)));
    assert!(matches!(
        sort_confirmed(&doc, &ready, range, &keys),
        Err(ModelError::InvalidRange(area)) if area == range || area == group
    ));
    let unchanged = doc.snapshot().unwrap();
    assert_eq!(unchanged.version(), ready.version());
    assert_eq!(unchanged.confirmed_result(member), Some(&Number(9.0)));
    assert_eq!(unchanged.spill(owner), Some(group));
    assert!(!doc.can_undo(ready.version()).unwrap());
}

#[test]
fn a_single_array_member_drives_a_chart_and_a_pivot_without_exposing_the_anchor() {
    for cached in [true, false] {
        let (mut model, member) = array_source(cached, CellValue::Blank);
        let target = insert(&mut model, Table::new(4, 4).unwrap(), "Pivot");
        let source = area(at(member.table, 0, 2), 2, 1);
        let anchor = at(target, 0, 0);
        let mut layout = PivotLayout::new("Pivot", source, anchor);
        layout.values.push(PivotMeasure {
            field: 0,
            function: PivotFunction::Sum,
            caption: "N".into(),
        });
        let series = Series::new("N".into(), ChartKind::Column, area(member, 1, 1));
        let chart = model
            .insert(Object::Chart(Chart::new(String::new(), vec![series])))
            .unwrap();
        let doc = Document::new(model).unwrap();
        let file = doc.snapshot().unwrap();
        let error = ModelError::UnconfirmedCell(member);
        assert_eq!(file.chart_data(chart), Err(error));
        assert_eq!(
            pivot::create(&doc, &file, layout.clone()).err(),
            Some(pivot::Error::Model(error))
        );
        assert_eq!(doc.snapshot().unwrap().version(), file.version());

        let mut engine = Calculator::default();
        let ready = run(&doc, &mut engine).snapshot;
        assert_eq!(
            ready.chart_data(chart).unwrap().series[0].values,
            [Some(9.0)]
        );
        let published = pivot::create(&doc, &ready, layout).unwrap();
        let saved = pivot::get(&published, anchor).unwrap();
        assert_eq!(saved.cache.value(0, 0), Some(Number(9.0)));
        let summary = pivot::summarize(&saved.layout, &saved.cache).unwrap();
        assert_eq!(summary.value(0, 0, 0), Some(&Number(9.0)));

        let confirmed = run(&doc, &mut engine).snapshot;
        let mut ticket = doc.begin_calculation(confirmed.version()).unwrap();
        ticket.mark_pending([at(member.table, 1, 1)]).unwrap();
        let deferred = doc.publish_calculation(ticket, []).unwrap();
        assert_eq!(deferred.chart_data(chart), Err(error));
        assert_eq!(
            pivot::status(&deferred, anchor),
            Ok(Status::Unconfirmed(member))
        );
        assert_eq!(
            pivot::refresh(&doc, &deferred, anchor).err(),
            Some(pivot::Error::Model(error))
        );
        let current = doc.snapshot().unwrap();
        assert_eq!(current.version(), deferred.version());
        assert_eq!(pivot::get(&current, anchor).unwrap(), saved);
        assert_eq!(file.chart_data(chart), Err(error));
    }
}
