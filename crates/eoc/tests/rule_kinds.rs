//! Conditional formats that look at a whole range, at text, blanks, errors and dates, against the cells
//! that Microsoft Excel colors.
use std::io::{Cursor, Read};

use eoc::model::{
    CellAddress, Condition, ConditionKind, ObjectId, RuleSettings, Snapshot, Table, TextTest,
    TimePeriod,
};
use eoc::table::eval::Context;
use eoc::table::rules::{self, Evaluator};
use eoc::table::workbook;
use eoc::{SaveTarget, Session};
use eoc_io::{DocumentApp, OdfVersion, Result};
use zip::ZipArchive;

const BOOK: &[u8] = include_bytes!("../../../tests/excel/look/conditions.xlsx");
const ANSWERS: &str = include_str!("../../../tests/excel/look/conditions.tsv");
/// Values over eight color scales with two and three stops.
const SCALES: &[u8] = include_bytes!("../../../tests/excel/look/color_scales.xlsx");
const SHADES: &str = include_str!("../../../tests/excel/look/color_scales.tsv");
const GREEN: [u8; 3] = [0, 255, 0];

fn context() -> Context {
    let day = ANSWERS.lines().next().unwrap().rsplit(' ').next().unwrap();
    Context {
        now: day.parse::<f64>().unwrap() + 0.5,
        seed: 1,
        cell_limit: 4096,
    }
}

fn open(bytes: &[u8]) -> Result<Snapshot> {
    let mut session = Session::default();
    let file = session.open_bytes(bytes)?;
    Ok(session.document(file)?.snapshot()?)
}

fn sheets(state: &Snapshot) -> impl Iterator<Item = (ObjectId, &Table)> {
    let model = state.model();
    let ids = model.order().iter();
    ids.map(move |&id| (id, workbook::table(model, id).unwrap()))
}

fn colored(state: &Snapshot, table: ObjectId, rows: usize) -> String {
    let context = context();
    let mut evaluator = Evaluator::new(state, &context).with_last_values();
    let cells: String = (0..rows)
        .map(|row| {
            let at = CellAddress {
                table,
                row: row as u32,
                column: 0,
            };
            let style = evaluator.style(at).unwrap();
            if style.fill_rgb() == Some(GREEN) {
                '1'
            } else {
                '0'
            }
        })
        .collect();
    let skipped: Vec<_> = evaluator.skipped().collect();
    assert!(skipped.is_empty(), "{skipped:?}");
    cells
}

fn check(state: &Snapshot) {
    let mut compared = 0;
    for (answer, (id, _)) in ANSWERS.lines().skip(1).zip(sheets(state)) {
        let (name, expected) = answer.split_once('\t').unwrap();
        assert_eq!(state.model().sheet(id).unwrap().name, name);
        assert_eq!(colored(state, id, expected.len()), expected, "{name}");
        compared += 1;
    }
    assert_eq!(compared, 68);
}

#[test]
fn color_scales_give_every_value_the_color_of_excel() -> Result<()> {
    let state = open(SCALES)?;
    let (table, _) = sheets(&state).next().unwrap();
    let context = context();
    let mut evaluator = Evaluator::new(&state, &context);
    let mut rows = [0; 8];
    for answer in SHADES.lines().skip(1) {
        let fields: Vec<_> = answer.split('\t').collect();
        let column = fields[0].parse::<u32>().unwrap();
        let row = &mut rows[column as usize];
        let at = CellAddress {
            table,
            row: *row,
            column,
        };
        *row += 1;
        let [r, g, b] = evaluator.style(at).unwrap().fill_rgb().unwrap();
        assert_eq!(format!("{r:02X}{g:02X}{b:02X}"), fields[3], "{answer}");
    }
    assert_eq!(rows, [300; 8]);
    Ok(())
}

#[test]
fn every_rule_colors_the_cells_that_excel_colors() -> Result<()> {
    check(&open(BOOK)?);
    Ok(())
}

fn part(bytes: &[u8], path: &str) -> String {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    let mut file = archive.by_name(path).unwrap();
    file.read_to_string(&mut text).unwrap();
    text
}

#[test]
fn rules_are_edited_added_and_saved_with_the_words_of_excel() -> Result<()> {
    let mut session = Session::default();
    let file = session.open_bytes(BOOK)?;
    let doc = session.document(file)?;
    let first = doc.snapshot()?;
    // Every rule moves to a new one without a source, so all of it is written again.
    let state = doc.edit(first.version(), |tx| {
        for id in first.model().order().to_vec() {
            let table = workbook::table(tx.model(), id)?;
            let mut rule = table.annotations().rules[0].clone();
            assert!(matches!(rule.settings, RuleSettings::Conditional(_)));
            rule.origin = None;
            rules::remove(tx, id, 0)?;
            rules::insert(tx, rule)?;
        }
        Ok(())
    })?;
    let bytes = session.encode(&state, SaveTarget::NewFile)?;
    let saved = open(&bytes)?;
    check(&saved);
    for ((_, old), (_, new)) in sheets(&first).zip(sheets(&saved)) {
        let [old, new] = [old, new].map(|table| &table.annotations().rules[0]);
        assert_eq!(
            (&old.settings, &old.formulas),
            (&new.settings, &new.formulas)
        );
    }
    let sheet = part(&bytes, "xl/worksheets/sheet1.xml");
    assert!(sheet.contains(r#"type="aboveAverage""#), "{sheet}");

    let kinds: std::collections::BTreeSet<_> = sheets(&saved)
        .map(|(_, table)| table.annotations().rules[0].condition_kind())
        .collect();
    let all = [
        ConditionKind::TopBottom,
        ConditionKind::Average,
        ConditionKind::Duplicates,
        ConditionKind::Text,
        ConditionKind::Blanks,
        ConditionKind::Errors,
        ConditionKind::TimePeriod,
    ];
    assert_eq!(kinds, all.into_iter().collect());
    Ok(())
}

#[test]
fn rules_that_a_formula_decides_reach_the_open_format() -> Result<()> {
    let mut session = Session::default();
    let file = session.open_bytes(BOOK)?;
    let doc = session.document(file)?;
    let first = doc.snapshot()?;
    let kept = |condition: &Condition| {
        matches!(
            condition,
            Condition::Text(TextTest::Contains, _) | Condition::TimePeriod(TimePeriod::LastWeek)
        )
    };
    let state = doc.edit(first.version(), |tx| {
        for id in first.model().order().to_vec() {
            let table = workbook::table(tx.model(), id)?;
            let RuleSettings::Conditional(rule) = &table.annotations().rules[0].settings else {
                continue;
            };
            if !kept(&rule.condition) {
                rules::remove(tx, id, 0)?;
            }
        }
        Ok(())
    })?;
    let plan = session.plan_conversion(&state, DocumentApp::Table.odf(OdfVersion::V1_4))?;
    let output = open(&plan.encode_confirmed()?)?;
    let mut compared = 0;
    for (answer, (id, table)) in ANSWERS.lines().skip(1).zip(sheets(&output)) {
        if table.annotations().rules.is_empty() {
            continue;
        }
        let (name, expected) = answer.split_once('\t').unwrap();
        assert_eq!(colored(&output, id, expected.len()), expected, "{name}");
        compared += 1;
    }
    assert_eq!(compared, 3);
    Ok(())
}
