#[path = "functions_perf/fixture.rs"]
mod fixture;

use std::collections::BTreeSet;

use eoc_model::{Document, Model, Object, SheetProtection, SheetVisibility, Worksheet};
use eoc_table::{
    calculation::{Calculator, Command},
    formula::{ExpressionKind, parse},
};

use fixture::{Book, SORT, UNIQUE, amount, formulas, sheets};

fn workbook(rows: u32, rounds: u32) -> Document {
    let (data, calc, amounts) = sheets(rows, rounds);
    let mut model = Model::default();
    for (name, table) in [("Data", data), ("Calc", calc)] {
        let id = model.insert(Object::Table(table)).unwrap();
        model
            .set_sheet(
                id,
                Worksheet {
                    name: name.into(),
                    visibility: SheetVisibility::Visible,
                    protection: SheetProtection::None,
                },
            )
            .unwrap();
    }
    model.set_defined_name(amounts).unwrap();
    Document::new(model).unwrap()
}

#[test]
fn perf10_small_recalculates_after_each_of_the_three_host_edits() {
    let document = workbook(500, 0);
    let book = Book::open(&document, 500);
    let mut calculator = Calculator::default();
    let mut snapshot = book.calculate(&mut calculator, Command::Full);
    book.check_values(&snapshot, 7);
    for round in 1..=3 {
        book.edit(&snapshot, round);
        snapshot = book.calculate(&mut calculator, Command::Edit);
        book.check_values(&snapshot, 1000 + round);
    }
}

#[test]
fn perf10_big_uses_the_full_data_ranges_and_twenty_thousand_linked_formulas() {
    let document = workbook(20_000, 3);
    let book = Book::open(&document, 20_000);
    let snapshot = book.calculate(&mut Calculator::default(), Command::Full);
    book.check_values(&snapshot, 1003);
}

#[test]
fn every_perf10_and_dependent_value_entry_occurs_in_the_exercised_formulas() {
    let mut calls = BTreeSet::new();
    let mut record = |scope: String, source: &str| {
        for node in parse(source).unwrap().nodes() {
            if let ExpressionKind::Call { name, .. } = &node.kind {
                let name = name.rsplit('.').next().unwrap();
                calls.insert((scope.clone(), name.to_owned()));
            }
        }
    };
    for (index, formula) in formulas(20_000).iter().enumerate() {
        record(format!("perf10_A{}", index + 1), formula);
    }
    record("perf10_D1".into(), SORT);
    record("perf10_E1".into(), UNIQUE);
    record("dependent_values".into(), &amount(1));
    let mut entries = 0;
    let mut names = BTreeSet::new();
    let mut scopes = BTreeSet::new();
    for line in include_str!("../../../tests/baseline/functions.csv")
        .lines()
        .skip(1)
    {
        let mut fields = line.splitn(4, ',');
        let name = fields.next().unwrap();
        let scope = fields.nth(1).unwrap();
        if scope.starts_with("perf10_") || scope == "dependent_values" {
            assert!(
                calls.contains(&(scope.to_owned(), name.to_owned())),
                "{line}"
            );
            entries += 1;
            names.insert(name);
            scopes.insert(scope);
        }
    }
    assert_eq!((entries, names.len(), scopes.len()), (47, 23, 18));
}
