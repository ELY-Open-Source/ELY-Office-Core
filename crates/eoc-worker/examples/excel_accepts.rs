//! One small file for each thing that only Excel checks. A file that it refuses names its cause.
use eoc::model::*;
use eoc::table::workbook::{add_sheet, rename_sheet};
use eoc::table::{edit::set_number_format, edit::set_value, organize, pivot, structured};
use eoc::{Conformance::Transitional, FileFormat, SaveTarget, Session};

fn text(s: &str) -> CellValue {
    CellValue::Text(s.into())
}

fn number(n: f64) -> CellValue {
    CellValue::Number(n)
}

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn area(table: ObjectId, rows: u32, columns: u32) -> CellRange {
    CellRange {
        table,
        first_row: 0,
        first_column: 0,
        row_count: rows,
        column_count: columns,
    }
}

/// A workbook with these columns on its first sheet, each with its header.
fn book(
    session: &mut Session<'_>,
    columns: &[(&str, Vec<CellValue>)],
    dated: bool,
) -> (DocumentId, ObjectId, ObjectId, Snapshot) {
    let id = session.create(FileFormat::Xlsx(Transitional)).unwrap();
    let doc = session.document(id).unwrap();
    let start = doc.snapshot().unwrap();
    let sheet = start.model().order()[0];
    let mut out = None;
    let state = doc
        .edit(start.version(), |tx| {
            rename_sheet(tx, sheet, "Data")?;
            for (c, (header, values)) in (0..).zip(columns) {
                set_value(tx, at(sheet, 0, c), text(header))?;
                for (r, value) in (1..).zip(values) {
                    if *value != CellValue::Blank {
                        set_value(tx, at(sheet, r, c), value.clone())?;
                    }
                }
            }
            if dated {
                for row in 1..=columns[0].1.len() as u32 {
                    set_number_format(tx, at(sheet, row, 0), Some("yyyy-mm-dd".into()))?;
                }
            }
            out = Some(add_sheet(tx, "Report")?);
            Ok(())
        })
        .unwrap();
    (id, sheet, out.unwrap(), state)
}

fn save(session: &mut Session<'_>, id: DocumentId, state: &Snapshot, out: &str, name: &str) {
    match session.encode(state, SaveTarget::NewFile) {
        Ok(bytes) => std::fs::write(format!("{out}/{name}.xlsx"), bytes).unwrap(),
        Err(error) => println!("{name}: not saved {error:?}"),
    }
    let _ = id;
}

fn pivots(out: &str) {
    let (yes, no, error, blank) = (
        CellValue::Boolean(true),
        CellValue::Boolean(false),
        CellValue::Error("#N/A".into()),
        CellValue::Blank,
    );
    let long = "x".repeat(300);
    let kinds: Vec<(&str, Vec<CellValue>)> = vec![
        ("text", vec![text("North"), text("South")]),
        ("text_true", vec![text("North"), yes.clone()]),
        ("text_error", vec![text("North"), error.clone()]),
        ("num_true", vec![number(5.), yes.clone()]),
        ("num_error", vec![number(5.), error.clone()]),
        ("num_text", vec![number(5.), text("North")]),
        ("num_as_text", vec![number(5.), text("5")]),
        ("true_as_text", vec![yes.clone(), text("TRUE")]),
        ("blank_true", vec![blank.clone(), yes.clone()]),
        ("blank_error", vec![blank.clone(), error.clone()]),
        ("blank_num", vec![blank.clone(), number(5.)]),
        ("blank_text", vec![blank.clone(), text("North")]),
        ("only_true", vec![yes.clone()]),
        ("only_error", vec![error.clone()]),
        ("true_error", vec![yes, no, error]),
        ("only_blank", vec![blank]),
        ("long", vec![text(&long), text("North")]),
        ("longer", vec![text(&"y".repeat(5_000)), number(1.)]),
        ("edge", vec![text(&"z".repeat(255)), text(&"z".repeat(256))]),
        ("big", vec![number(5e9), number(1e12)]),
        ("huge", vec![number(1e300), number(1e-300)]),
        (
            "whole_edge",
            vec![number(2_147_483_647.), number(2_147_483_648.)],
        ),
        ("negative", vec![number(-5.), number(-2.5)]),
        ("time", vec![number(0.25), number(0.75)]),
        ("empty_text", vec![text(""), text("North")]),
        ("spaces", vec![text(" North"), text("North ")]),
        ("lines", vec![text("a\nb"), text("a\tb")]),
        ("case", vec![text("North"), text("NORTH")]),
        ("signs", vec![text("<&>\"'"), text("_x000D_")]),
    ];
    for (name, values) in &kinds {
        let column: Vec<_> = values.iter().cycle().take(6).cloned().collect();
        let units: Vec<_> = (1..=6).map(|n| number(f64::from(n))).collect();
        let kind: Vec<_> = (1..=6).map(|n| text(["a", "b"][n % 2])).collect();
        for place in ["row", "plain", "page", "pick", "column", "value", "table"] {
            let mut session = Session::default();
            let columns = [
                ("Flag", column.clone()),
                ("Units", units.clone()),
                ("Kind", kind.clone()),
            ];
            let (id, data, sheet, mut state) = book(&mut session, &columns, false);
            let doc = session.document(id).unwrap();
            if place == "table" {
                let made = doc.edit(state.version(), |tx| {
                    structured::create(tx, area(data, 7, 3), "Lines").map(drop)
                });
                state = made.unwrap();
            }
            let mut layout = PivotLayout::new("One", area(data, 7, 3), at(sheet, 3, 0));
            let (flag, other) = match place {
                "page" | "pick" => (PivotAxis::Pages, PivotAxis::Rows),
                "column" => (PivotAxis::Columns, PivotAxis::Rows),
                _ => (PivotAxis::Rows, PivotAxis::Columns),
            };
            if place != "value" {
                layout.place(0, flag, 0).unwrap();
            }
            let other = if place == "value" {
                PivotAxis::Rows
            } else {
                other
            };
            layout.place(2, other, 0).unwrap();
            if place == "pick" {
                let value = match &values[0] {
                    CellValue::Number(n) => CalculatedValue::Number(*n),
                    CellValue::Text(s) => CalculatedValue::Text(s.clone()),
                    CellValue::Boolean(b) => CalculatedValue::Boolean(*b),
                    CellValue::Error(e) => CalculatedValue::Error(e.clone()),
                    _ => CalculatedValue::Blank,
                };
                layout.pages[0].include = Some(vec![PivotItem::try_from(value).unwrap()]);
            }
            layout.values = vec![PivotMeasure::new(1, PivotFunction::Sum, "Sum")];
            if place == "value" {
                layout
                    .values
                    .push(PivotMeasure::new(0, PivotFunction::Count, "Number"));
            }
            if place != "plain" {
                layout.report = Some(PivotReport::default());
            }
            match pivot::create(doc, &state, layout) {
                Ok(next) => save(
                    &mut session,
                    id,
                    &next,
                    out,
                    &format!("pivot_{name}_{place}"),
                ),
                Err(error) => println!("pivot_{name}_{place}: {error:?}"),
            }
        }
    }
}

fn groups(out: &str) {
    let numbers = |values: &[f64]| values.iter().map(|n| number(*n)).collect::<Vec<_>>();
    let days = numbers(&[45_000., 45_040., 45_400., 45_800.5, 46_000., 46_020.]);
    let plain = numbers(&[1., 4., 7.5, 12., 15., 19.]);
    let mut gaps = plain.clone();
    gaps[2] = CellValue::Blank;
    let names = ["Pen", "Ink", "Cap", "Pen", "Ink", "Cap"]
        .map(text)
        .to_vec();
    let mut mixed = names.clone();
    mixed[1] = CellValue::Boolean(true);
    let date = |period| PivotGroup::Date {
        period,
        excel1904: false,
    };
    let items = |all: &[CalculatedValue]| {
        let all = all
            .iter()
            .map(|v| PivotItem::try_from(v.clone()).unwrap())
            .collect();
        PivotGroup::Items(vec![("Tools".into(), all)])
    };
    let pen = CalculatedValue::Text("Pen".into());
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let words = |all: &[&str]| all.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
    let quarters = ["Qtr1", "Qtr2", "Qtr3", "Qtr4"];
    let texts = |name: Option<&str>, words: Vec<String>, pattern: &str| PivotTexts {
        name: name.map(str::to_owned),
        days: 1,
        words,
        pattern: pattern.into(),
        ..PivotTexts::default()
    };
    let step = PivotGroup::numbers(0., 20., 5.).unwrap();
    for (name, values, group, labels) in [
        ("numbers", &plain, step.clone(), None),
        ("numbers_gap", &gaps, step.clone(), None),
        (
            "numbers_own",
            &plain,
            step.clone(),
            Some(texts(None, vec![], "")),
        ),
        (
            "numbers_own_gap",
            &gaps,
            step,
            Some(texts(None, vec![], "")),
        ),
        (
            "numbers_part",
            &plain,
            PivotGroup::numbers(0.5, 19.5, 2.5).unwrap(),
            None,
        ),
        ("years", &days, date(PivotPeriod::Year), None),
        ("quarters", &days, date(PivotPeriod::Quarter), None),
        ("months", &days, date(PivotPeriod::Month), None),
        (
            "years_own",
            &days,
            date(PivotPeriod::Year),
            Some(texts(None, vec![], "m/d/yyyy")),
        ),
        (
            "years_named",
            &days,
            date(PivotPeriod::Year),
            Some(texts(Some("Years"), vec![], "m/d/yyyy")),
        ),
        (
            "quarters_own",
            &days,
            date(PivotPeriod::Quarter),
            Some(texts(None, words(&quarters), "m/d/yyyy")),
        ),
        (
            "months_own",
            &days,
            date(PivotPeriod::Month),
            Some(texts(None, words(&months), "m/d/yyyy")),
        ),
        ("items", &names, items(std::slice::from_ref(&pen)), None),
        (
            "items_named",
            &names,
            items(std::slice::from_ref(&pen)),
            Some(texts(Some("Goods"), vec![], "")),
        ),
        (
            "items_mixed",
            &mixed,
            items(&[pen, CalculatedValue::Boolean(true)]),
            Some(texts(Some("Goods"), vec![], "")),
        ),
    ] {
        for plain in [false, true] {
            let mut session = Session::default();
            let units = numbers(&[1., 2., 3., 4., 5., 6.]);
            let dated = matches!(group, PivotGroup::Date { .. });
            let columns = [("Flag", values.clone()), ("Units", units)];
            let (id, data, sheet, state) = book(&mut session, &columns, dated);
            let doc = session.document(id).unwrap();
            let mut layout = PivotLayout::new("One", area(data, 7, 2), at(sheet, 3, 0));
            layout.place(0, PivotAxis::Rows, 0).unwrap();
            layout.rows[0].group = Some(group.clone());
            layout.rows[0].texts = labels.clone();
            layout.values = vec![PivotMeasure::new(1, PivotFunction::Sum, "Sum")];
            if !plain {
                layout.report = Some(PivotReport::default());
            }
            let name = format!("group_{name}{}", if plain { "_plain" } else { "" });
            match pivot::create(doc, &state, layout) {
                Ok(next) => save(&mut session, id, &next, out, &name),
                Err(error) => println!("{name}: {error:?}"),
            }
        }
    }
}

fn filters(out: &str) {
    let values = |items: &[&str], blank| FilterCondition::Values {
        items: items.iter().map(|s| (*s).to_owned()).collect(),
        blank,
    };
    let term = |operator, value: &str| FilterCriterion {
        operator,
        value: value.into(),
    };
    let one = |operator, value: &str| FilterCondition::Custom {
        first: term(operator, value),
        second: None,
        and: false,
    };
    let span = |depth| DateSpan {
        fields: [2023, 3, 15, 6, 30, 15],
        depth,
    };
    let dates = |depth: u8, items: &[&str], blank| FilterCondition::Dates {
        spans: vec![span(depth)],
        items: items.iter().map(|s| (*s).to_owned()).collect(),
        blank,
    };
    use FilterOperator::*;
    let long = "x".repeat(300);
    for (name, condition) in [
        ("one", values(&["North"], false)),
        ("blanks", values(&[], true)),
        ("none", values(&[], false)),
        ("empty", values(&[""], false)),
        ("with_blank", values(&["North"], true)),
        ("number", values(&["5", "1,000.50"], false)),
        ("true", values(&["TRUE", "#N/A"], false)),
        ("long", values(&[&long], false)),
        ("twice", values(&["North", "north"], false)),
        ("lines", values(&["a\nb"], false)),
        ("equal", one(Equal, "North")),
        ("stars", one(Equal, "*o*")),
        ("not", one(NotEqual, "North")),
        ("equal_empty", one(Equal, "")),
        ("not_empty", one(NotEqual, "")),
        ("not_space", one(NotEqual, " ")),
        ("less", one(Less, "10")),
        ("less_text", one(Less, "North")),
        ("long_term", one(Equal, &long)),
        (
            "two",
            FilterCondition::Custom {
                first: term(Greater, "1"),
                second: Some(term(LessOrEqual, "6")),
                and: true,
            },
        ),
        (
            "two_or",
            FilterCondition::Custom {
                first: term(Equal, "North"),
                second: Some(term(Equal, "South")),
                and: false,
            },
        ),
        ("year", dates(1, &[], false)),
        ("month", dates(2, &["North"], false)),
        ("day", dates(3, &[], true)),
        ("hour", dates(4, &[], false)),
        ("minute", dates(5, &[], false)),
        ("second", dates(6, &["5"], true)),
    ] {
        for table in [false, true] {
            let mut session = Session::default();
            let column = vec![
                text("North"),
                text("South"),
                number(5.),
                CellValue::Blank,
                CellValue::Boolean(true),
                number(45_000.271),
                text("a\nb"),
            ];
            let other = (1..=7).map(|n| number(f64::from(n))).collect();
            let columns = [("Flag", column), ("Units", other)];
            let (id, data, _, mut state) = book(&mut session, &columns, false);
            let doc = session.document(id).unwrap();
            if table {
                let made = doc.edit(state.version(), |tx| {
                    structured::create(tx, area(data, 8, 2), "Lines").map(drop)
                });
                state = made.unwrap();
            }
            let criteria = vec![FilterColumn {
                column: 0,
                condition: condition.clone(),
            }];
            let name = format!("filter_{name}{}", if table { "_table" } else { "" });
            match organize::apply_filter(doc, &state, area(data, 8, 2), criteria) {
                Ok(next) => save(&mut session, id, &next, out, &name),
                Err(error) => println!("{name}: {error:?}"),
            }
        }
    }
}

fn tables(out: &str) {
    use TotalFunction::*;
    let long = "h".repeat(255);
    let totals = [
        ("none", None),
        ("label", Some(TableTotal::Label("Sum & <all>\n2".into()))),
        ("average", Some(TableTotal::Function(Average))),
        ("count", Some(TableTotal::Function(Count))),
        ("numbers", Some(TableTotal::Function(CountNums))),
        ("max", Some(TableTotal::Function(Max))),
        ("min", Some(TableTotal::Function(Min))),
        ("deviation", Some(TableTotal::Function(StdDev))),
        ("sum", Some(TableTotal::Function(Sum))),
        ("variance", Some(TableTotal::Function(Var))),
        (
            "formula",
            Some(TableTotal::Formula("=SUM(Lines[Units])+1".into())),
        ),
    ];
    let headers = [
        ("long", long.as_str()),
        ("lines", "a\nb"),
        ("tab", "a\tb"),
        ("spaces", "  a "),
        ("signs", "a'[#]@<&>\""),
        ("number", "2024"),
        ("formula", "=x"),
        ("code", "_x000D_"),
        ("true", "TRUE"),
    ];
    let build = |name: &str, header: &str, total: Option<TableTotal>, calculated: Option<&str>| {
        let mut session = Session::default();
        let numbers = || (1..=3).map(|n| number(f64::from(n))).collect::<Vec<_>>();
        let columns = [(header, numbers()), ("Units", numbers())];
        let (id, data, _, state) = book(&mut session, &columns, false);
        let doc = session.document(id).unwrap();
        let made = doc.edit(state.version(), |tx| {
            let key = structured::create(tx, area(data, 4, 2), "Lines")?;
            if let Some(formula) = calculated {
                structured::set_calculated(tx, data, key, 2, Some(formula.into()))?;
            }
            if let Some(total) = total {
                structured::set_total(tx, data, key, 2, total)?;
            }
            Ok(())
        });
        match made {
            Ok(next) => save(&mut session, id, &next, out, &format!("table_{name}")),
            Err(error) => println!("table_{name}: {error:?}"),
        }
    };
    for (name, total) in totals {
        build(&format!("total_{name}"), "Flag", total, None);
    }
    for (name, header) in headers {
        build(&format!("header_{name}"), header, None, None);
    }
    build("calculated", "Flag", None, Some("=[@Flag]*2"));
}

fn main() {
    let out = std::env::args().nth(1).unwrap();
    pivots(&out);
    groups(&out);
    filters(&out);
    tables(&out);
}
