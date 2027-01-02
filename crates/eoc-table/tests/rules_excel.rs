//! Where conditional formats and validations go with their cells, answered by Excel.
use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    AnnotationOrigin, BarAxis, CellAddress, CellRange, CellValue, Condition, ConditionKind,
    ConditionalRule, ConditionalStyle, DataBar, DefinedName, Document, DrawnRule, IconRule,
    IconSet, ModelError, ObjectId, RuleDrawing, RuleKind, RuleOperator, RuleSettings, ScaleStop,
    ScaleValue, SheetAnnotations, SheetRule, Snapshot, TextTest, Transaction, ValidationKind,
    ValidationRule,
};
use eoc_table::edit::{Axis, Resize, fill, resize, set_annotations, set_value};
use eoc_table::formula::shift;
use eoc_table::organize::{
    Arriving, CopiedCells, Paste, PasteLimits, PasteOptions, paste_cells, paste_special,
};
use eoc_table::remap::{copy_range, insert_cut, move_range};
use eoc_table::rules;
use eoc_table::workbook::{add_sheet, new_workbook, rename_sheet, table};

const ANSWERS: &str = include_str!("excel/rules.tsv");
const FILLS: &str = include_str!("excel/fills.tsv");
const LINES: &str = include_str!("excel/lines.tsv");
const SPLITS: &str = include_str!("excel/splits.tsv");

fn place(name: &str) -> (u32, u32) {
    let digits = name.find(|c: char| c.is_ascii_digit()).unwrap();
    let column = name[..digits]
        .bytes()
        .fold(0, |n, b| n * 26 + u32::from(b - b'A') + 1);
    (name[digits..].parse::<u32>().unwrap() - 1, column - 1)
}

fn area(table: ObjectId, name: &str) -> CellRange {
    let (first, last) = name.split_once(':').unwrap_or((name, name));
    let (first, last) = (place(first), place(last));
    CellRange {
        table,
        first_row: first.0,
        first_column: first.1,
        row_count: last.0 - first.0 + 1,
        column_count: last.1 - first.1 + 1,
    }
}

fn cells(area: CellRange) -> impl Iterator<Item = (u32, u32)> {
    let columns = area.first_column..area.first_column + area.column_count;
    (area.first_row..area.first_row + area.row_count)
        .flat_map(move |row| columns.clone().map(move |column| (row, column)))
}

fn condition(range: CellRange, priority: u32, condition: Condition, formula: &str) -> SheetRule {
    let rule = ConditionalRule {
        priority,
        stop_if_true: false,
        condition,
        style: ConditionalStyle {
            fill: Some([255, 0, 0].into()),
            ..ConditionalStyle::default()
        },
    };
    SheetRule::conditional(range, rule, vec![formula.into()])
}

fn limit(range: CellRange, low: &str, high: &str) -> SheetRule {
    let rule = ValidationRule {
        kind: ValidationKind::Whole,
        ..ValidationRule::default()
    };
    SheetRule::validation(range, rule, vec![low.into(), high.into()])
}

fn prepared(
    tx: &mut Transaction<'_>,
    [s, o]: [ObjectId; 2],
    sheet: &str,
) -> Result<(), ModelError> {
    for column in [1, 5, 7, 8, 9] {
        for row in 1..20 {
            let at = CellAddress {
                table: s,
                row,
                column,
            };
            set_value(tx, at, CellValue::Number(f64::from(row)))?;
        }
    }
    let less = || Condition::CellIs(RuleOperator::GreaterThan);
    rules::insert(tx, condition(area(o, "D10:D12"), 1, less(), "=7"))?;
    rules::insert(tx, condition(area(s, "F2:F13"), 1, less(), "=20"))?;
    let own = Condition::Expression;
    rules::insert(tx, condition(area(s, "B2:B6"), 2, own, "=B2>$B$1"))?;
    rules::insert(tx, limit(area(s, "C2:C6"), "=1", "=9"))?;
    if sheet == "W" {
        rules::insert(tx, condition(area(s, "K2:L6"), 3, less(), "=9"))?;
        rules::insert(tx, limit(area(s, "E2:E6"), "=11", "=19"))?;
    }
    let others: &[(u32, &str, u32)] = match sheet {
        "P" => &[(3, "H2:H6", 5), (4, "I2:I6", 4), (5, "J2:J6", 6)],
        "K" => &[
            (3, "M2:M6", 3),
            (4, "N2:N6", 8),
            (5, "O2:O6", 12),
            (6, "P2:P6", 9),
            (7, "Q2:Q6", 10),
            (8, "H2:H6", 5),
            (9, "I2:I6", 4),
            (10, "J2:J6", 6),
        ],
        _ => &[],
    };
    for &(place, name, number) in others {
        let (formula, known) = kind(number);
        let range = area(s, name);
        let formulas: Vec<_> = (!formula.is_empty())
            .then(|| formula.replace("H2", name.split(':').next().unwrap()))
            .into_iter()
            .collect();
        let condition = match known {
            Kind::Asks(condition) => condition,
            Kind::Draws(drawing) => {
                let mut notes: SheetAnnotations = table(tx.model(), s)?.annotations().clone();
                notes.rules.push(SheetRule {
                    origin: Some(AnnotationOrigin {
                        sheet: s,
                        index: place,
                    }),
                    kind: RuleKind::ConditionalFormat,
                    range,
                    formulas,
                    settings: RuleSettings::Drawn(DrawnRule {
                        priority: place,
                        stop_if_true: false,
                        drawing,
                    }),
                });
                set_annotations(tx, s, notes)?;
                continue;
            }
        };
        let scale = matches!(condition, Condition::ColorScale(_));
        let fill = (!scale).then(|| [255, 0, 0].into());
        let rule = ConditionalRule {
            priority: place,
            stop_if_true: false,
            condition,
            style: ConditionalStyle {
                fill,
                ..ConditionalStyle::default()
            },
        };
        rules::insert(tx, SheetRule::conditional(range, rule, formulas))?;
    }
    if sheet == "K" {
        rules::insert(tx, condition(area(s, "K2:L6"), 11, less(), "=9"))?;
    }
    Ok(())
}

enum Kind {
    Asks(Condition),
    Draws(RuleDrawing),
}

/// The formula for H2 and the rule behind each number of Excel for a kind of conditional format.
fn kind(number: u32) -> (&'static str, Kind) {
    let stop = |value, shade| ScaleStop {
        value,
        color: [shade; 3].into(),
    };
    let limit = |percent| (ScaleValue::Percent(percent), true);
    match number {
        3 => {
            let stops = vec![stop(ScaleValue::Minimum, 0), stop(ScaleValue::Maximum, 255)];
            ("", Kind::Asks(Condition::ColorScale(stops)))
        }
        4 => {
            let bar = DataBar {
                low: ScaleValue::Minimum,
                high: ScaleValue::Maximum,
                color: [0, 0, 255].into(),
                shows_value: true,
                lengths: [10, 90],
                gradient: true,
                border: None,
                negative: None,
                negative_border: None,
                axis: BarAxis::None,
                axis_color: [0; 3].into(),
                right_to_left: None,
            };
            ("", Kind::Draws(RuleDrawing::Bar(bar)))
        }
        5 => {
            let top = Condition::Top {
                rank: 2,
                percent: false,
                bottom: false,
            };
            ("", Kind::Asks(top))
        }
        6 => {
            let icons = IconRule {
                icons: (0..3).map(|i| Some((IconSet::Lights3, i))).collect(),
                limits: vec![limit(0), limit(33), limit(67)],
                shows_value: true,
            };
            ("", Kind::Draws(RuleDrawing::Icons(icons)))
        }
        8 => ("", Kind::Asks(Condition::Duplicates { unique: false })),
        9 => {
            let text = Condition::Text(TextTest::Contains, "a".into());
            ("=NOT(ISERROR(SEARCH(\"a\",H2)))", Kind::Asks(text))
        }
        10 => ("=LEN(TRIM(H2))=0", Kind::Asks(Condition::Blanks(true))),
        12 => {
            let average = Condition::Average {
                above: true,
                equal: false,
                deviations: 0,
            };
            ("", Kind::Asks(average))
        }
        _ => panic!("{number}"),
    }
}

/// The numbers of Excel's kinds of conditional formats.
const KINDS: [(u32, ConditionKind); 8] = [
    (3, ConditionKind::ColorScale),
    (4, ConditionKind::DataBar),
    (5, ConditionKind::TopBottom),
    (6, ConditionKind::IconSet),
    (8, ConditionKind::Duplicates),
    (9, ConditionKind::Text),
    (10, ConditionKind::Blanks),
    (12, ConditionKind::Average),
];

/// One call of `paste_special` pastes once.
const SEVERAL_CALLS: [&str; 2] = ["formats F2 M2:N5", "transposed F2:F3 M2:N3"];

/// Each conditional format in its order: what it asks and where.
type Formats = Vec<(String, BTreeSet<(u32, u32)>)>;
type Limits = BTreeMap<(u32, u32), String>;

fn found(state: &Snapshot, sheet: ObjectId) -> (Formats, Limits) {
    let mut formats: BTreeMap<u32, (String, BTreeSet<_>)> = BTreeMap::new();
    let mut limits = Limits::new();
    for rule in &table(state.model(), sheet).unwrap().annotations().rules {
        let first = rule.formulas.first().map_or("", String::as_str);
        if rule.kind == RuleKind::Validation {
            for at in cells(rule.range) {
                assert_eq!(limits.insert(at, first.replace('=', "")), None, "{at:?}");
            }
            continue;
        }
        let known = KINDS
            .iter()
            .find(|(_, kind)| *kind == rule.condition_kind());
        let what = match known {
            Some((number, _)) => format!("type{number}"),
            _ if first.ends_with("$B$1") => {
                let letter = char::from(b'A' + rule.range.first_column as u8);
                let own = format!("={letter}{}>$B$1", rule.range.first_row + 1);
                assert_eq!(first, own);
                "own".into()
            }
            _ => first.to_owned(),
        };
        let (known, places) = formats
            .entry(rule.settings.priority().unwrap())
            .or_insert_with(|| (what.clone(), BTreeSet::new()));
        assert_eq!(*known, what);
        for at in cells(rule.range) {
            assert!(places.insert(at), "{at:?}");
        }
    }
    (formats.into_values().collect(), limits)
}

fn expected(formats: &str, limits: &str, sheet: ObjectId) -> (Formats, Limits) {
    let places = |names: &str| -> BTreeSet<_> {
        names
            .split(',')
            .flat_map(|name| cells(area(sheet, name)))
            .collect()
    };
    let mut out = (Formats::new(), Limits::new());
    for entry in formats.split("; ").filter(|entry| !entry.is_empty()) {
        let [_, names, what] = entry.split(' ').collect::<Vec<_>>().try_into().unwrap();
        let what = if what.ends_with(">$B$1") { "own" } else { what };
        out.0.push((what.into(), places(names)));
    }
    for entry in limits.split("; ").filter(|entry| *entry != "-") {
        let (names, low) = entry.split_once(' ').unwrap();
        out.1
            .extend(places(names).into_iter().map(|at| (at, low.to_owned())));
    }
    out
}

fn step(doc: &Document, [s, o]: [ObjectId; 2], text: &str, copy: bool) -> Snapshot {
    let [how, from, to] = text.split(' ').collect::<Vec<_>>().try_into().unwrap();
    let on = |name: &str| match name.strip_prefix("O!") {
        Some(name) => area(o, name),
        None => area(s, name),
    };
    let (from, to) = (on(from), on(to));
    let first = CellAddress {
        table: to.table,
        row: to.first_row,
        column: to.first_column,
    };
    let base = doc.snapshot().unwrap();
    let special = |paste, transpose, skip_blanks| {
        let options = PasteOptions {
            paste,
            transpose,
            skip_blanks,
        };
        if transpose {
            return paste_special(doc, &base, from, first, options, 1000).unwrap();
        }
        // One call pastes once, so a larger target takes several.
        let rows = (0..to.row_count).step_by(from.row_count as usize);
        let mut state = base.clone();
        for row in rows {
            for column in (0..to.column_count).step_by(from.column_count as usize) {
                let at = CellAddress {
                    row: first.row + row,
                    column: first.column + column,
                    ..first
                };
                state = paste_special(doc, &state, from, at, options, 1000).unwrap();
            }
        }
        state
    };
    match how {
        "fill" => doc.edit(base.version(), |tx| fill(tx, from, to, 1000)),
        "move" => doc.edit(base.version(), |tx| move_range(tx, from, first)),
        "all" if copy => doc.edit(base.version(), |tx| copy_range(tx, from, first)),
        "all" => {
            let copied = CopiedCells {
                source: &base,
                range: from,
                address: None,
                above: Arriving::default(),
            };
            let limits = PasteLimits {
                cells: 1000,
                excel: false,
            };
            let pasted = paste_cells(doc, base.version(), copied, to, limits);
            let pasted = pasted.ok().unwrap();
            assert_eq!(pasted.left_out, 0);
            return pasted.snapshot;
        }
        "values" => return special(Paste::Values, false, false),
        "formulas" => return special(Paste::Formulas, false, false),
        "number" => return special(Paste::FormulasAndNumberFormats, false, false),
        "formats" => return special(Paste::Formats, false, false),
        "skipping" => return special(Paste::Formats, false, true),
        "transposed" => return special(Paste::Formats, true, false),
        _ => panic!("{how}"),
    }
    .unwrap()
}

#[test]
fn rules_follow_their_cells_as_in_excel() {
    let (mut count, mut wrong) = (0, Vec::new());
    for line in ANSWERS.lines().filter(|line| !line.starts_with('#')) {
        let [sheet, steps, formats, limits, other, others] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        if SEVERAL_CALLS.contains(&steps) {
            continue;
        }
        let single = steps.starts_with("all") && !steps.contains('+');
        let single = single && !steps.rsplit(' ').next().unwrap().contains(':');
        for copy in [false, true].into_iter().take(if single { 2 } else { 1 }) {
            let doc = new_workbook().unwrap();
            let start = doc.snapshot().unwrap();
            let mut ids = [start.model().order()[0]; 2];
            doc.edit(start.version(), |tx| {
                ids[1] = add_sheet(tx, "O")?;
                prepared(tx, ids, sheet)
            })
            .unwrap();
            if steps != "start" {
                for text in steps.split(" + ") {
                    step(&doc, ids, text, copy);
                }
            }
            let state = doc.snapshot().unwrap();
            let mut answers = [
                expected(formats, limits, ids[0]),
                expected(other, others, ids[1]),
            ];
            let mut results = ids.map(|id| found(&state, id));
            // Only the formats turn here.
            if steps.starts_with("transposed") {
                results[0].1.clear();
                answers[0].1.clear();
            }
            count += 1;
            if results != answers {
                wrong.push(format!(
                    "{sheet} {steps} {copy}\n  {results:?}\n  {answers:?}"
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {count}\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    assert!(count > 200, "{count}");
}

/// Formats in their order and the formula for each of their cells, and what each validated cell
/// reads.
type Read = (Vec<BTreeMap<(u32, u32), String>>, Limits);

fn moved(formula: &str, from: (u32, u32), to: (u32, u32)) -> String {
    let by = |from: u32, to: u32| i64::from(to) - i64::from(from);
    shift(formula, by(from.0, to.0), by(from.1, to.1)).unwrap()
}

fn read(state: &Snapshot, sheet: ObjectId) -> Read {
    let mut formats: BTreeMap<u32, BTreeMap<_, _>> = BTreeMap::new();
    let mut limits = Limits::new();
    for rule in &table(state.model(), sheet).unwrap().annotations().rules {
        let first = (rule.range.first_row, rule.range.first_column);
        for at in cells(rule.range) {
            // Quotes around a sheet name mean nothing, and Excel leaves them out.
            let text = moved(&rule.formulas[0], first, at).replace('\'', "");
            let known = match rule.settings.priority() {
                Some(place) => formats.entry(place).or_default().insert(at, text),
                None => limits.insert(at, text),
            };
            assert_eq!(known, None, "{at:?}");
        }
    }
    (formats.into_values().collect(), limits)
}

fn answered(formats: &str, limits: &str, sheet: ObjectId) -> Read {
    let mut out = Read::default();
    for entry in formats.split("; ").filter(|entry| !entry.is_empty()) {
        let (_, entry) = entry.split_once(' ').unwrap();
        let (names, formula) = entry.split_once(' ').unwrap();
        // Excel states the formula for the first row and column that any of the areas has.
        let corners = || names.split(',').map(|name| area(sheet, name));
        let from = (
            corners().map(|area| area.first_row).min().unwrap(),
            corners().map(|area| area.first_column).min().unwrap(),
        );
        let places = names.split(',').flat_map(|name| cells(area(sheet, name)));
        out.0
            .push(places.map(|at| (at, moved(formula, from, at))).collect());
    }
    for entry in limits.split("; ").filter(|entry| !entry.is_empty()) {
        let (name, formula) = entry.split_once(' ').unwrap();
        out.1.insert(place(name), formula.to_owned());
    }
    out
}

#[test]
fn rules_that_read_other_cells_split_as_in_excel() {
    let (mut count, mut wrong) = (0, Vec::new());
    for line in SPLITS.lines().filter(|line| !line.starts_with('#')) {
        let [formula, how, from, to, formats, limits, other, others] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        // Excel drops the name of the own sheet when a rule is entered.
        let formula = &formula.replace("S!", "");
        let doc = new_workbook().unwrap();
        let start = doc.snapshot().unwrap();
        let first = start.model().order()[0];
        let mut ids = [first; 2];
        let ready = doc.edit(start.version(), |tx| {
            rename_sheet(tx, first, "S")?;
            ids[1] = add_sheet(tx, "O")?;
            tx.set_defined_name(DefinedName {
                sheet: None,
                name: "Nm".into(),
                formula: "=S!$A$1".into(),
            })?;
            let cell = || Condition::CellIs(RuleOperator::GreaterThan);
            for (place, name, condition_of, formula) in [
                (1, "E2:E6", cell(), "=1"),
                (2, "B2:B6", Condition::Expression, formula),
                (3, "F2:F6", cell(), "=3"),
                (4, "G2:G6", Condition::Expression, "=$A$4>7"),
                (5, "G2:G6", cell(), "=4"),
            ] {
                rules::insert(
                    tx,
                    condition(area(first, name), place, condition_of, formula),
                )?;
            }
            let rule = ValidationRule {
                kind: ValidationKind::Custom,
                ..ValidationRule::default()
            };
            let range = area(first, "B2:B6");
            rules::insert(
                tx,
                SheetRule::validation(range, rule, vec![formula.clone()]),
            )
            .map(drop)
        });
        let ready = ready.ok().unwrap();
        let sheet = table(ready.model(), first).unwrap();
        let (height, width) = (sheet.rows(), sheet.columns());
        let lines = |name: &str| -> (Axis, CellRange) {
            let (a, b) = name.split_once(':').unwrap();
            match (a.parse::<u32>(), b.parse::<u32>()) {
                (Ok(a), Ok(b)) => {
                    let range = CellRange {
                        table: first,
                        first_row: a - 1,
                        first_column: 0,
                        row_count: b - a + 1,
                        column_count: width,
                    };
                    (Axis::Rows, range)
                }
                _ if a.ends_with(|c: char| c.is_ascii_digit()) => (Axis::Rows, area(first, name)),
                _ => {
                    let (a, b) = (place(&format!("{a}1")).1, place(&format!("{b}1")).1);
                    let range = CellRange {
                        table: first,
                        first_row: 0,
                        first_column: a,
                        row_count: height,
                        column_count: b - a + 1,
                    };
                    (Axis::Columns, range)
                }
            }
        };
        let (target, name) = match to.strip_prefix("O!") {
            Some(name) => (ids[1], name),
            None => (first, to),
        };
        let at = |name: &str| {
            let (row, column) = place(name);
            CellAddress {
                table: target,
                row,
                column,
            }
        };
        let next = doc.edit(ready.version(), |tx| match how {
            "move" => move_range(tx, area(first, from), at(name)),
            "copy" => copy_range(tx, area(first, from), at(name)),
            "insert" | "delete" => {
                let (axis, range) = lines(from);
                let (at, count) = match axis {
                    Axis::Rows => (range.first_row, range.row_count),
                    Axis::Columns => (range.first_column, range.column_count),
                };
                let change = if how == "insert" {
                    Resize::Insert
                } else {
                    Resize::Delete
                };
                resize(tx, first, axis, at, count, change)
            }
            _ => {
                let (axis, range) = lines(from);
                let before = match name.split_once(':') {
                    Some((row, _)) => CellAddress {
                        table: first,
                        row: row.parse::<u32>().unwrap() - 1,
                        column: 0,
                    },
                    None => at(name),
                };
                insert_cut(tx, range, before, axis)
            }
        });
        let next = next.ok().unwrap();
        let results = ids.map(|id| read(&next, id));
        let answers = [
            answered(formats, limits, ids[0]),
            answered(other, others, ids[1]),
        ];
        count += 1;
        if results != answers {
            wrong.push(format!(
                "X {formula} {how} {from} {to}\n  {results:?}\n  {answers:?}"
            ));
        }
        let undone = doc.undo(next.version()).unwrap();
        assert_eq!(undone.content_id(), ready.content_id());
    }
    assert!(
        wrong.is_empty(),
        "{} of {count}\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    assert_eq!(count, 135);
}

#[test]
fn rules_of_a_fill_repeat_from_where_it_begins_as_in_excel() {
    let mut count = 0;
    for line in FILLS.lines().filter(|line| !line.starts_with('#')) {
        let [from, to, shown, formats] = line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let doc = new_workbook().unwrap();
        let start = doc.snapshot().unwrap();
        let sheet = start.model().order()[0];
        let next = doc.edit(start.version(), |tx| {
            for (number, (row, column)) in (1..).zip(cells(area(sheet, from))) {
                let at = CellAddress {
                    table: sheet,
                    row,
                    column,
                };
                set_value(tx, at, CellValue::Text(format!("x{number}")))?;
                let own = CellRange {
                    table: sheet,
                    first_row: row,
                    first_column: column,
                    row_count: 1,
                    column_count: 1,
                };
                let more = Condition::CellIs(RuleOperator::GreaterThan);
                let text = format!("={number}");
                rules::insert(tx, condition(own, number, more, &text))?;
                rules::insert(tx, limit(own, &text, "=9"))?;
            }
            fill(tx, area(sheet, from), area(sheet, to), 1000)
        });
        let next = next.ok().unwrap();
        let (found, limits) = read(&next, sheet);
        let data = table(next.model(), sheet).unwrap();
        let line = cells(area(sheet, to)).map(|at| {
            let CellValue::Text(text) = data.value(at.0, at.1) else {
                panic!("{at:?}");
            };
            format!("{text} {}", limits[&at].replace('=', ""))
        });
        assert_eq!(line.collect::<Vec<_>>().join("; "), shown, "{from} {to}");
        assert_eq!(found, answered(formats, "", sheet).0, "{from} {to}");
        count += 1;
    }
    assert_eq!(count, 16);
}

#[test]
fn inserted_and_deleted_rows_divide_rules_as_in_excel() {
    let (mut count, mut wrong) = (0, Vec::new());
    for line in LINES.lines().filter(|line| !line.starts_with('#')) {
        let [formula, how, rows, formats, limits] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let doc = new_workbook().unwrap();
        let start = doc.snapshot().unwrap();
        let sheet = start.model().order()[0];
        let next = doc.edit(start.version(), |tx| {
            let more = Condition::CellIs(RuleOperator::GreaterThan);
            rules::insert(tx, condition(area(sheet, "E4:E12"), 1, more, "=1"))?;
            let range = area(sheet, "B4:B12");
            rules::insert(tx, condition(range, 2, Condition::Expression, formula))?;
            let rule = ValidationRule {
                kind: ValidationKind::Custom,
                ..ValidationRule::default()
            };
            rules::insert(tx, SheetRule::validation(range, rule, vec![formula.into()]))?;
            let (first, last) = rows.split_once(':').unwrap();
            let (first, last): (u32, u32) = (first.parse().unwrap(), last.parse().unwrap());
            let change = match how {
                "insert" => Resize::Insert,
                _ => Resize::Delete,
            };
            resize(tx, sheet, Axis::Rows, first - 1, last - first + 1, change)
        });
        let results = read(&next.ok().unwrap(), sheet);
        let answers = answered(formats, limits, sheet);
        count += 1;
        if results != answers {
            wrong.push(format!(
                "X {formula} {how} {rows}\n  {results:?}\n  {answers:?}"
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {count}\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    assert_eq!(count, 153);
}

#[test]
fn a_new_rule_holds_only_the_formulas_that_excel_takes() {
    let (mut count, mut wrong) = (0, Vec::new());
    let lines = include_str!("excel/allowed.tsv").lines();
    for line in lines.filter(|line| !line.starts_with('#')) {
        let fields: Vec<_> = line.split('\t').collect();
        let [kind, formula, answer] = fields.try_into().unwrap();
        let doc = new_workbook().unwrap();
        let start = doc.snapshot().unwrap();
        let s = start.model().order()[0];
        let ready = doc.edit(start.version(), |tx| {
            add_sheet(tx, "Sheet2")?;
            for (name, title) in [("A1", "Qty"), ("B1", "Amount")] {
                let at = area(s, name);
                let at = CellAddress {
                    table: s,
                    row: at.first_row,
                    column: at.first_column,
                };
                set_value(tx, at, CellValue::Text(title.into()))?;
            }
            eoc_table::structured::create(tx, area(s, "A1:B6"), "Sales")?;
            tx.set_defined_name(DefinedName {
                sheet: None,
                name: "Werte".into(),
                formula: "=Sheet1!$B$2:$B$6".into(),
            })
        });
        let range = area(s, "D2:D6");
        let formulas = vec![formula.to_owned()];
        let conditional = |condition| {
            let rule = ConditionalRule {
                priority: 1,
                stop_if_true: false,
                condition,
                style: ConditionalStyle::default(),
            };
            SheetRule::conditional(range, rule, formulas.clone())
        };
        let validation = |kind| {
            let rule = ValidationRule {
                kind,
                ..ValidationRule::default()
            };
            SheetRule::validation(range, rule, formulas.clone())
        };
        let rule = match kind {
            "rule" => conditional(Condition::Expression),
            "cell" => conditional(Condition::CellIs(RuleOperator::GreaterThan)),
            "custom" => validation(ValidationKind::Custom),
            "list" => validation(ValidationKind::List),
            "bar" => {
                let (_, Kind::Draws(RuleDrawing::Bar(mut bar))) = self::kind(4) else {
                    panic!();
                };
                bar.high = ScaleValue::Formula;
                SheetRule {
                    origin: None,
                    kind: RuleKind::ConditionalFormat,
                    range,
                    formulas,
                    settings: RuleSettings::Drawn(DrawnRule {
                        priority: 1,
                        stop_if_true: false,
                        drawing: RuleDrawing::Bar(bar),
                    }),
                }
            }
            "scale" => {
                let stop = |value| ScaleStop {
                    value,
                    color: [0; 3].into(),
                };
                let stops = vec![stop(ScaleValue::Minimum), stop(ScaleValue::Formula)];
                conditional(Condition::ColorScale(stops))
            }
            _ => panic!("{kind}"),
        };
        let found = doc.edit(ready.unwrap().version(), |tx| {
            rules::insert(tx, rule).map(drop)
        });
        count += 1;
        if found.is_ok() != (answer == "yes") {
            wrong.push(format!(
                "{kind} {formula}: Excel {answer}, here {:?}",
                found.err()
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(count > 50, "{count}");
}
