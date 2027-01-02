//! Filters on empty cells and long texts, set by Excel 16.0.20625. The rows it shows are the expected answers.
use std::path::Path;

use eoc::model::{AutoFilter, CellRange, FilterCondition, Snapshot};
use eoc::table::{organize, workbook};
use eoc::{SaveTarget, Session};

/// The rows that each filter shows, counted as in Excel.
const SHOWN: [(&str, &[u32]); 8] = [
    ("filter_empty", &[5]),
    ("filter_filled", &[2, 3, 4, 6, 7]),
    ("filter_long_and", &[2, 4]),
    ("filter_long_begins", &[2]),
    ("filter_long_not", &[3, 4, 5, 6, 7]),
    ("filter_long_one", &[2]),
    ("filter_long_or", &[2, 3]),
    ("filter_long_or_empty", &[2, 5]),
];

fn filter(state: &Snapshot) -> AutoFilter {
    let sheet = state.model().order()[0];
    let filters = workbook::table(state.model(), sheet).unwrap().filters();
    assert_eq!(filters.len(), 1);
    filters[0].clone()
}

fn shown(filter: &AutoFilter) -> Vec<u32> {
    let out = |row: &u32| !filter.excluded.iter().any(|rows| rows.contains(row));
    (1..7).filter(out).map(|row| row + 1).collect()
}

#[test]
fn filters_of_excel_show_the_same_rows_when_eoc_sets_and_saves_them() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/filters");
    for (name, rows) in SHOWN {
        let bytes = std::fs::read(folder.join(format!("{name}.xlsx"))).unwrap();
        let mut session = Session::default();
        let id = session.open_bytes(&bytes).unwrap();
        let doc = session.document(id).unwrap();
        let start = doc.snapshot().unwrap();
        let excel = filter(&start);
        assert_ne!(
            excel.criteria[0].condition,
            FilterCondition::Preserved,
            "{name}"
        );
        assert_eq!(shown(&excel), rows, "{name}");
        let sheet = start.model().order()[0];
        let none = organize::clear_filter(doc, &start, sheet, None).unwrap();
        let saved = session.encode(&none, SaveTarget::NewFile).unwrap();
        // Without the filter of Excel in the file, EOC writes its own.
        let mut session = Session::default();
        let id = session.open_bytes(&saved).unwrap();
        let doc = session.document(id).unwrap();
        let none = doc.snapshot().unwrap();
        let range = CellRange {
            table: none.model().order()[0],
            first_row: 0,
            first_column: 0,
            row_count: 7,
            column_count: 2,
        };
        let next = organize::apply_filter(doc, &none, range, excel.criteria.clone()).unwrap();
        assert_eq!(shown(&filter(&next)), rows, "{name}");
        let saved = session.encode(&next, SaveTarget::NewFile).unwrap();
        let mut session = Session::default();
        let id = session.open_bytes(&saved).unwrap();
        let again = filter(&session.document(id).unwrap().snapshot().unwrap());
        assert_eq!(again.criteria, excel.criteria, "{name}");
        assert_eq!(shown(&again), rows, "{name}");
    }
}
