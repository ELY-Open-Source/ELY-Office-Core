use eoc::model::{
    CellAddress, CellRange, CellValue, Comment, CommentTarget, DefinedName, DocumentId, Object,
    ObjectId, SheetPrintSettings, SheetProtection, SheetVisibility, Snapshot, Table, Worksheet,
};
use eoc::{
    Conformance::{Strict, Transitional},
    FileError,
    FileFormat::{self, Ods, Xlsx},
    Input,
    OdfVersion::{V1_2, V1_3, V1_4, V1_4Extended},
    SaveTarget, Session, SheetDependency, SheetDependencyKind, SheetOmission, SheetRangeOptions,
};

use eoc::table::{
    calculation::{Calculator, Command},
    eval::Context,
};

const CONTEXT: Context = Context {
    now: 45_123.75,
    seed: 31,
    cell_limit: 64,
};

#[path = "sheet_range/links.rs"]
mod links;
#[path = "range_support/scan.rs"]
mod scan;

const FORMATS: [FileFormat; 6] = [
    Xlsx(Strict),
    Xlsx(Transitional),
    Ods(V1_2),
    Ods(V1_3),
    Ods(V1_4),
    Ods(V1_4Extended),
];
const KEPT: &str = "形式";
const OUTSIDE: &str = "746184001";
const HIDDEN: &str = "746184002";
const OTHER: &str = "746184003";
const NOTE: &str = "746184004";
const OUTSIDE_NOTE: &str = "746184005";
const NAME: &str = "SECRET746184006";
const OTHER_SHEET: &str = "S746184007";
const AUTHOR: &str = "746184008";
const PRIVATE: [&str; 6] = [OUTSIDE, HIDDEN, OTHER, OUTSIDE_NOTE, NAME, OTHER_SHEET];

fn range(table: ObjectId, r: std::ops::Range<u32>, c: std::ops::Range<u32>) -> CellRange {
    CellRange {
        table,
        first_row: r.start,
        first_column: c.start,
        row_count: r.end - r.start,
        column_count: c.end - c.start,
    }
}

fn sheet(snapshot: &Snapshot, id: ObjectId) -> &Table {
    let Object::Table(table) = snapshot.model().object(id).unwrap() else {
        panic!()
    };
    table
}

fn note(table: ObjectId, row: u32, column: u32, text: &str) -> Comment {
    Comment {
        target: CommentTarget::Cell(CellAddress { table, row, column }),
        author: AUTHOR.into(),
        text: text.into(),
        created_unix_ms: 1_714_000_000_000,
    }
}

fn source(session: &mut Session<'_>, format: FileFormat) -> DocumentId {
    let id = session.create(format).unwrap();
    let doc = session.document(id).unwrap();
    let start = doc.snapshot().unwrap();
    let first = start.model().order()[0];
    let mut table = sheet(&start, first).clone();
    let other = Table::new(table.rows(), table.columns()).unwrap();
    for (r, c, value) in [
        (0, 0, CellValue::Text(KEPT.into())),
        (1, 0, CellValue::Number(12.5)),
        (2, 0, CellValue::Text(HIDDEN.into())),
        (3, 0, CellValue::Boolean(true)),
        (0, 5, CellValue::Text(OUTSIDE.into())),
        (9, 0, CellValue::Number(746_184_001.)),
    ] {
        table.set_value(r, c, value).unwrap();
    }
    table.grid_mut().rows.set_hidden(2..3, true).unwrap();
    let edited = doc
        .edit(start.version(), |tx| {
            tx.replace(first, Object::Table(table))?;
            let mut second = other;
            second
                .set_value(0, 0, CellValue::Text(OTHER.into()))
                .unwrap();
            let second = tx.insert(Object::Table(second))?;
            tx.set_sheet(
                second,
                Worksheet {
                    name: OTHER_SHEET.into(),
                    visibility: SheetVisibility::Visible,
                    protection: SheetProtection::None,
                },
            )?;
            tx.set_defined_name(DefinedName {
                sheet: None,
                name: NAME.into(),
                formula: format!("={OTHER_SHEET}!$A$1"),
            })?;
            tx.insert_comment(note(first, 0, 0, NOTE))?;
            tx.insert_comment(note(first, 0, 5, OUTSIDE_NOTE))?;
            Ok(())
        })
        .unwrap();
    let bytes = session.encode(&edited, SaveTarget::NewFile).unwrap();
    for value in PRIVATE {
        assert!(scan::find(&bytes, value).is_some(), "{format:?} {value}");
    }
    session.close(id).unwrap();
    session.open_bytes(&bytes).unwrap()
}

fn reopen(bytes: &[u8], target: FileFormat) -> Snapshot {
    let mut session = Session::default();
    let id = session.open_bytes(bytes).unwrap();
    assert_eq!(session.input(id).unwrap(), Input::Document(target));
    session.document(id).unwrap().snapshot().unwrap()
}

#[test]
fn only_selected_cells_reach_the_bytes_in_every_format_pair() {
    for from in FORMATS {
        let mut session = Session::default();
        let id = source(&mut session, from);
        let doc = session.document(id).unwrap();
        let snap = doc.snapshot().unwrap();
        let first = snap.model().order()[0];
        let second = snap.model().order()[1];
        for target in [Xlsx(Transitional), Ods(V1_4Extended), from] {
            for comments in [false, true] {
                let options = SheetRangeOptions {
                    hidden: false,
                    comments,
                };
                let plan = session
                    .plan_sheet_range(&snap, &[range(first, 0..4, 0..2)], target, options)
                    .unwrap();
                assert_eq!(plan.dependencies(), [], "{from:?} {target:?}");
                assert!(plan.omitted().contains(&SheetOmission::Sheet(second)));
                assert!(plan.omitted().contains(&SheetOmission::HiddenRows {
                    sheet: first,
                    rows: 2..3
                }));
                let at = CellAddress {
                    table: first,
                    row: 0,
                    column: 0,
                };
                assert_eq!(
                    plan.omitted().contains(&SheetOmission::Comment(at)),
                    !comments
                );
                let bytes = plan.encode().unwrap();
                scan::absent(&bytes, &PRIVATE);
                assert_eq!(scan::find(&bytes, NOTE).is_some(), comments);
                assert_eq!(scan::find(&bytes, AUTHOR).is_some(), comments);
                assert!(scan::find(&bytes, KEPT).is_some());
                let copy = reopen(&bytes, target);
                assert_eq!(copy.model().order().len(), 1);
                let table = sheet(&copy, copy.model().order()[0]);
                assert_eq!(table.value(0, 0), CellValue::Text(KEPT.into()));
                assert_eq!(table.value(1, 0), CellValue::Number(12.5));
                assert_eq!(table.value(3, 0), CellValue::Boolean(true));
                assert_eq!(table.value(2, 0), CellValue::Blank);
                assert!(table.grid().unwrap().rows.is_hidden(2));
            }
        }
        let options = SheetRangeOptions {
            hidden: true,
            comments: false,
        };
        let bytes = session
            .plan_sheet_range(&snap, &[range(first, 0..4, 0..2)], from, options)
            .unwrap()
            .encode()
            .unwrap();
        assert!(scan::find(&bytes, HIDDEN).is_some());
        assert_eq!(doc.snapshot().unwrap().version(), snap.version());
        assert!(!doc.needs_write(&snap).unwrap());
    }
}

#[test]
fn formulas_need_their_inputs_and_offer_widening_or_displayed_results() {
    for format in [Xlsx(Transitional), Ods(V1_4)] {
        let mut session = Session::default();
        let id = session.create(format).unwrap();
        let doc = session.document(id).unwrap();
        let start = doc.snapshot().unwrap();
        let first = start.model().order()[0];
        let mut table = sheet(&start, first).clone();
        table
            .set_value(0, 0, CellValue::Formula("=F1*2+1".into()))
            .unwrap();
        table.set_value(0, 5, CellValue::Number(746_184.)).unwrap();
        let edited = doc
            .edit(start.version(), |tx| {
                tx.replace(first, Object::Table(table))
            })
            .unwrap();
        let area = range(first, 0..1, 0..1);
        let options = SheetRangeOptions::default();
        let unconfirmed = session
            .plan_sheet_range(&edited, &[area], format, options)
            .unwrap();
        let input = range(first, 0..1, 5..6);
        assert_eq!(
            unconfirmed.dependencies(),
            [SheetDependency {
                location: area,
                kind: SheetDependencyKind::Input(input)
            }]
        );
        assert_eq!(unconfirmed.encode(), Err(FileError::Unrepresentable));
        assert!(matches!(
            unconfirmed.encode_flattened(),
            Err(FileError::Model(eoc::model::ModelError::UnconfirmedCell(_)))
        ));
        let report = Calculator::default()
            .calculate(doc, edited.version(), Command::Save, CONTEXT)
            .unwrap();
        let plan = session
            .plan_sheet_range(&report.snapshot, &[area], format, options)
            .unwrap();
        let flat = plan.encode_flattened().unwrap();
        scan::absent(&flat, &["F1", "746184"]);
        let copy = reopen(&flat, format);
        let table = sheet(&copy, copy.model().order()[0]);
        assert_eq!(table.value(0, 0), CellValue::Number(1_492_369.));
        let wide = plan.widen().unwrap();
        assert_eq!(wide.dependencies(), []);
        assert!(wide.ranges().contains(&input));
        let live = wide.encode().unwrap();
        let copy = reopen(&live, format);
        let table = sheet(&copy, copy.model().order()[0]);
        assert_eq!(table.formula(0, 0), Some("=F1*2+1"));
        assert_eq!(table.value(0, 5), CellValue::Number(746_184.));
        assert_eq!(doc.snapshot().unwrap().version(), report.snapshot.version());
    }
}

#[test]
fn invalid_ranges_are_refused_and_print_titles_outside_the_range_are_reported() {
    let mut session = Session::default();
    let id = source(&mut session, Xlsx(Strict));
    let doc = session.document(id).unwrap();
    let snap = doc.snapshot().unwrap();
    let first = snap.model().order()[0];
    let plan = |ranges: &[CellRange], target| {
        session
            .plan_sheet_range(&snap, ranges, target, Default::default())
            .err()
    };
    assert_eq!(plan(&[], Xlsx(Strict)), Some(FileError::InvalidRange));
    assert_eq!(
        plan(&[range(first, 0..1_048_577, 0..1)], Xlsx(Strict)),
        Some(FileError::InvalidRange)
    );
    assert_eq!(
        plan(&[range(first, 0..1, 0..1)], FileFormat::Docx(Strict)),
        Some(FileError::Unsupported)
    );
    let mut table = sheet(&snap, first).clone();
    table
        .set_print_settings(SheetPrintSettings {
            repeat_rows: Some(0..1),
            ..Default::default()
        })
        .unwrap();
    let edited = doc
        .edit(snap.version(), |tx| tx.replace(first, Object::Table(table)))
        .unwrap();
    let plan = session
        .plan_sheet_range(
            &edited,
            &[range(first, 0..2, 0..1)],
            Xlsx(Strict),
            Default::default(),
        )
        .unwrap();
    assert!(plan.omitted().contains(&SheetOmission::PrintTitles(first)));
    let bytes = plan.encode().unwrap();
    scan::absent(&bytes, &PRIVATE);
    assert!(scan::find(&bytes, "Print_Titles").is_none());
}
