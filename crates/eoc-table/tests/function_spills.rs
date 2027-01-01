use eoc_model::{
    CalculatedValue::{self, Error, Number},
    CellAddress, CellRange, CellValue, Document, ObjectId, Snapshot,
};
use eoc_table::{
    calculation::{Calculator, Command},
    edit::{merge, set_value, split},
    eval::Context,
    workbook::{new_workbook, table},
};

struct Book {
    doc: Document,
    sheet: ObjectId,
    engine: Calculator,
}

impl Book {
    fn new() -> Self {
        let doc = new_workbook().unwrap();
        let sheet = doc.snapshot().unwrap().model().order()[0];
        Self {
            doc,
            sheet,
            engine: Calculator::default(),
        }
    }

    fn at(&self, row: u32, column: u32) -> CellAddress {
        CellAddress {
            table: self.sheet,
            row,
            column,
        }
    }

    fn area(&self, row: u32, column: u32, rows: u32, columns: u32) -> CellRange {
        CellRange {
            table: self.sheet,
            first_row: row,
            first_column: column,
            row_count: rows,
            column_count: columns,
        }
    }

    fn put(&self, cells: impl IntoIterator<Item = (u32, u32, CellValue)>) {
        self.doc
            .edit(self.doc.snapshot().unwrap().version(), |tx| {
                for (row, column, value) in cells {
                    set_value(tx, self.at(row, column), value)?;
                }
                Ok(())
            })
            .unwrap();
    }

    fn run(&mut self) -> Snapshot {
        let context = Context {
            now: 45_123.75,
            seed: 57,
            cell_limit: 128,
        };
        let base = self.doc.snapshot().unwrap();
        let report = self
            .engine
            .calculate(&self.doc, base.version(), Command::Edit, context)
            .unwrap();
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        assert!(report.cycles.is_empty());
        assert!(self.engine.pending().is_empty());
        report.snapshot
    }

    fn check(&self, snapshot: &Snapshot, row: u32, column: u32, value: CalculatedValue) {
        let at = self.at(row, column);
        assert_eq!(snapshot.confirmed_result(at), Some(&value), "{at:?}");
    }
}

fn formula(source: &str) -> CellValue {
    CellValue::Formula(source.into())
}

#[test]
fn one_cell_array_calls_and_spill_references_keep_their_addresses_with_storage_prefixes() {
    let mut book = Book::new();
    let inputs = [
        ("=_xlfn._xlws.FILTER({2;3},{0;1})", 3.0),
        ("=COM.MICROSOFT.UNIQUE({7;7})", 7.0),
        ("=_xlfn.TAKE({4;5},-1)", 5.0),
        ("=((_xlfn._xlws.SORT({8})))", 8.0),
        ("=com.microsoft.sortby({7},{1})", 7.0),
        ("=TRANSPOSE({3})", 3.0),
        ("=MINVERSE({4})", 0.25),
        ("=MMULT({2,3},{4;5})", 23.0),
        ("=_xlfn.MUNIT(1)", 1.0),
        ("=COM.MICROSOFT.SEQUENCE(1,1,6)", 6.0),
        ("={4}", 4.0),
    ];
    book.put(inputs.iter().enumerate().flat_map(|(i, (source, _))| {
        let r = i as u32;
        let n = r + 1;
        [
            (r, 0, formula(source)),
            (r, 1, formula(&format!("=A{n}#"))),
            (r, 2, formula(&format!("=SUM(B{n}#)"))),
        ]
    }));
    let snapshot = book.run();
    assert_eq!(snapshot.spills().count(), inputs.len() * 2);
    for (i, (source, expected)) in inputs.into_iter().enumerate() {
        let r = i as u32;
        for c in 0..3 {
            let spill = (c != 2).then_some(book.area(r, c, 1, 1));
            assert_eq!(snapshot.spill(book.at(r, c)), spill, "{source}");
            book.check(&snapshot, r, c, Number(expected));
        }
    }
}

#[test]
fn filters_shrink_to_one_release_old_members_fail_empty_and_expand_again() {
    let mut book = Book::new();
    book.put([
        (0, 0, formula("=D3+1")),
        (0, 1, CellValue::Number(1.0)),
        (1, 1, CellValue::Number(2.0)),
        (2, 1, CellValue::Number(3.0)),
        (0, 2, CellValue::Number(0.0)),
        (0, 3, formula("=FILTER(B1:B3,B1:B3>C1)")),
        (0, 4, formula("=SUM(D1#)")),
        (0, 5, formula("=ROWS(D1#)")),
        (0, 6, formula("=D1#")),
        (0, 7, formula("=SUM(G1#)")),
    ]);
    let first = book.run();
    book.check(&first, 0, 0, Number(4.0));
    book.check(&first, 0, 7, Number(6.0));
    let threshold = |book: &mut Book, n| {
        book.put([(0, 2, CellValue::Number(n))]);
        book.run()
    };
    for n in [2, 1, 3, 2, 0] {
        let current = threshold(&mut book, f64::from(n));
        let count = 3 - n;
        for column in [3, 6] {
            let anchor = book.at(0, column);
            let expected = (count != 0).then(|| book.area(0, column, count, 1));
            assert_eq!(current.spill(anchor), expected);
            if count == 0 {
                book.check(&current, 0, column, Error("#CALC!".into()));
            } else {
                for r in 0..count {
                    book.check(&current, r, column, Number(f64::from(n + 1 + r)));
                }
            }
            for r in count.max(1)..3 {
                assert_eq!(current.result(book.at(r, column)), None);
            }
        }
        book.check(&current, 0, 0, Number(if n == 0 { 4.0 } else { 1.0 }));
        for column in [4, 5, 7] {
            let value = if column == 5 {
                Number(f64::from(count.max(1)))
            } else if count == 0 {
                Error("#CALC!".into())
            } else {
                Number(f64::from((n + 1..=3).sum::<u32>()))
            };
            book.check(&current, 0, column, value);
        }
    }
    assert_eq!(first.spill(book.at(0, 3)), Some(book.area(0, 3, 3, 1)));
    book.check(&first, 2, 3, Number(3.0));
}

// The values of `X#` were measured in Excel 16.0.20625.
#[test]
fn scalar_wrappers_implicit_intersection_and_single_errors_never_create_spills() {
    let mut book = Book::new();
    let inputs = [
        ("=SUM(SEQUENCE(1))", Number(1.0)),
        ("=ROWS(UNIQUE({1;1}))", Number(1.0)),
        ("=MDETERM({5})", Number(5.0)),
        ("=@SORT({4})", Number(4.0)),
        ("=1", Number(1.0)),
        ("=SEQUENCE(0)", Error("#CALC!".into())),
        ("=TAKE({1},0)", Error("#CALC!".into())),
        ("=FILTER({1;2},{0;0})", Error("#CALC!".into())),
        ("=SORT({1},2)", Error("#VALUE!".into())),
        ("=MINVERSE({0})", Error("#NUM!".into())),
        ("=TRANSPOSE({#N/A})", Error("#N/A".into())),
        ("=MUNIT(0)", Error("#VALUE!".into())),
        ("=C1#", Error("#REF!".into())),
    ];
    book.put(inputs.iter().enumerate().flat_map(|(i, (source, _))| {
        let r = i as u32;
        [
            (r, 0, formula(source)),
            (r, 1, formula(&format!("=A{}#", r + 1))),
        ]
    }));
    let out = book.run();
    for (i, (_, expected)) in inputs.into_iter().enumerate() {
        let row = i as u32;
        assert_eq!(out.spill(book.at(row, 0)), None);
        book.check(&out, row, 0, expected.clone());
        book.check(&out, row, 1, expected);
    }
}

#[test]
fn equal_number_switches_between_array_and_scalar_recalculate_reference_users() {
    let mut book = Book::new();
    book.put([(0, 1, formula("=A1#")), (0, 2, formula("=SUM(B1#)"))]);
    for (source, dynamic) in [
        ("=SEQUENCE(1)", true),
        ("=SUM(SEQUENCE(1))", false),
        ("=(_xlfn.MUNIT(1))", true),
        ("=@SEQUENCE(1)", false),
    ] {
        book.put([(0, 0, formula(source))]);
        let current = book.run();
        book.check(&current, 0, 0, Number(1.0));
        let expected = dynamic.then_some(book.area(0, 0, 1, 1));
        assert_eq!(current.spill(book.at(0, 0)), expected, "{source}");
        assert_eq!(current.spill(book.at(0, 1)), Some(book.area(0, 1, 1, 1)));
        for c in [1, 2] {
            book.check(&current, 0, c, Number(1.0));
        }
        assert_eq!(current.spill(book.at(0, 2)), None);
    }
}

#[test]
fn invalid_growth_releases_the_anchor_without_overwriting_the_blocker() {
    let mut book = Book::new();
    book.put([
        (0, 0, formula("=MUNIT(C1)")),
        (0, 1, CellValue::Number(7.0)),
        (0, 2, CellValue::Number(1.0)),
        (0, 3, formula("=SUM(A1#)")),
    ]);
    let one = book.run();
    assert_eq!(one.spill(book.at(0, 0)), Some(book.area(0, 0, 1, 1)));
    book.check(&one, 0, 3, Number(1.0));
    book.put([(0, 2, CellValue::Number(2.0))]);
    let blocked = book.run();
    assert!(blocked.spills().next().is_none());
    book.check(&blocked, 0, 0, Error("#SPILL!".into()));
    book.check(&blocked, 0, 3, Error("#SPILL!".into()));
    assert_eq!(
        table(blocked.model(), book.sheet).unwrap().value(0, 1),
        CellValue::Number(7.0)
    );
    book.put([(0, 1, CellValue::Blank)]);
    let freed = book.run();
    assert_eq!(freed.spill(book.at(0, 0)), Some(book.area(0, 0, 2, 2)));
    book.check(&freed, 0, 3, Number(2.0));
    book.check(&freed, 1, 1, Number(1.0));
    book.put([(0, 2, CellValue::Number(1.0))]);
    let again = book.run();
    assert_eq!(again.spill(book.at(0, 0)), Some(book.area(0, 0, 1, 1)));
    assert_eq!(again.result(book.at(1, 1)), None);
    book.check(&again, 0, 3, Number(1.0));
}

#[test]
fn merged_cell_cannot_own_a_spill_and_split_allows_the_next_recalculation() {
    let mut book = Book::new();
    book.put([
        (0, 0, formula("=UNIQUE({3;3})")),
        (0, 2, formula("=SUM(A1#)")),
    ]);
    let version = book.doc.snapshot().unwrap().version();
    book.doc
        .edit(version, |tx| merge(tx, book.area(0, 0, 1, 2)))
        .unwrap();
    let blocked = book.run();
    assert_eq!(blocked.spill(book.at(0, 0)), None);
    book.check(&blocked, 0, 2, Number(3.0));
    book.doc
        .edit(blocked.version(), |tx| split(tx, book.at(0, 0)))
        .unwrap();
    let restored = book.run();
    assert_eq!(restored.spill(book.at(0, 0)), Some(book.area(0, 0, 1, 1)));
    book.check(&restored, 0, 2, Number(3.0));
}

#[test]
fn a_spill_reference_to_a_constant_or_an_empty_cell_stays_invalid() {
    let mut book = Book::new();
    book.put([
        (0, 0, CellValue::Number(4.0)),
        (0, 1, formula("=SUM(A1#)")),
        (0, 2, formula("=SUM(D1#)")),
    ]);
    let out = book.run();
    book.check(&out, 0, 1, Error("#REF!".into()));
    book.check(&out, 0, 2, Error("#REF!".into()));
    book.put([(0, 0, formula("=2+2"))]);
    let out = book.run();
    book.check(&out, 0, 1, Number(4.0));
}
