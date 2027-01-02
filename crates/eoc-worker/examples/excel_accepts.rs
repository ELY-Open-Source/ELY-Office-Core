//! One small file for each thing that only Excel checks: the kinds of values in a pivot table, groups,
//! filters and tables. EOC reads its own files without noticing, so a file that Excel refuses is found
//! only by opening it. `excel_accepts <folder>` writes them, bench/office/excel_accepts.ps1 opens them.
use eoc::model::*;
use eoc::table::workbook::{add_sheet, rename_sheet, table};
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

fn save(session: &Session<'_>, state: &Snapshot, out: &str, name: &str) {
    match session.encode(state, SaveTarget::NewFile) {
        Ok(bytes) => std::fs::write(format!("{out}/{name}.xlsx"), bytes).unwrap(),
        Err(error) => println!("{name}: not saved {error:?}"),
    }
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
        for place in [
            "row",
            "plain",
            "page",
            "pick",
            "pick_plain",
            "most",
            "most_plain",
            "column",
            "value",
            "hidden",
            "table",
        ] {
            let (picked, most) = (place.starts_with("pick"), place.starts_with("most"));
            if most && values.len() < 3 {
                continue;
            }
            // Several values without a column field, with and without a row that says so.
            let several = matches!(place, "value" | "hidden");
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
                _ if picked || most || place == "page" => (PivotAxis::Pages, PivotAxis::Rows),
                "column" => (PivotAxis::Columns, PivotAxis::Rows),
                _ => (PivotAxis::Rows, PivotAxis::Columns),
            };
            if !several {
                layout.place(0, flag, 0).unwrap();
            }
            let other = if several { PivotAxis::Rows } else { other };
            layout.place(2, other, 0).unwrap();
            if picked || most {
                let item = |value: &CellValue| {
                    let value = match value {
                        CellValue::Number(n) => CalculatedValue::Number(*n),
                        CellValue::Text(s) => CalculatedValue::Text(s.clone()),
                        CellValue::Boolean(b) => CalculatedValue::Boolean(*b),
                        CellValue::Error(e) => CalculatedValue::Error(e.clone()),
                        _ => CalculatedValue::Blank,
                    };
                    PivotItem::try_from(value).unwrap()
                };
                let count = if most { values.len() - 1 } else { 1 };
                layout.pages[0].include = Some(values[..count].iter().map(item).collect());
            }
            layout.values = vec![PivotMeasure::new(1, PivotFunction::Sum, "Sum")];
            if several {
                layout
                    .values
                    .push(PivotMeasure::new(0, PivotFunction::Count, "Number"));
            }
            if !place.ends_with("plain") {
                layout.report = Some(PivotReport {
                    values_row: place == "value",
                    ..PivotReport::default()
                });
            }
            match pivot::create(doc, &state, layout) {
                Ok(mut next) => {
                    if several {
                        // Excel moves a report down over this cell when it finds another shape.
                        let report = table(next.model(), sheet).unwrap().pivots()[0].output;
                        let below = at(sheet, report.first_row + report.row_count, 0);
                        let edit = |tx: &mut Transaction<'_>| set_value(tx, below, text("stay"));
                        next = doc.edit(next.version(), edit).unwrap();
                    }
                    save(&session, &next, out, &format!("pivot_{name}_{place}"));
                }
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
    // Excel dissolves a group with one member only.
    let pen = CalculatedValue::Text("Pen".into());
    let cap = CalculatedValue::Text("Cap".into());
    let named = |name: &str| PivotTexts {
        name: Some(name.into()),
        ..PivotTexts::default()
    };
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
        ("items", &names, items(&[pen.clone(), cap.clone()]), None),
        (
            "items_named",
            &names,
            items(&[pen.clone(), cap]),
            Some(named("Goods")),
        ),
        (
            "items_mixed",
            &mixed,
            items(&[pen, CalculatedValue::Boolean(true)]),
            Some(named("Goods")),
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
                Ok(next) => save(&session, &next, out, &name),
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
                Ok(next) => save(&session, &next, out, &name),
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
            Ok(next) => save(&session, &next, out, &format!("table_{name}")),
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

/// Plain reports with filled cells all around them, which Excel must not touch.
/// The name holds the numbers of row fields, column fields, values and filters, and the first row.
fn shapes(out: &str) {
    let names = ["R1", "R2", "C1", "C2", "P1", "P2", "P3", "Units", "Price"];
    let columns: Vec<_> = (0..names.len())
        .map(|field| {
            let value = |n: usize| match field {
                7 | 8 => number((n * (field - 6) + 1) as f64),
                _ => text(["Pen", "Ink", "Cap"][(n * (field + 1) + n / 3) % 3]),
            };
            (names[field], (0..18).map(value).collect::<Vec<_>>())
        })
        .collect();
    for (rows, across, values, filters, start) in (0..3_u32)
        .flat_map(|rows| (0..3_u32).map(move |across| (rows, across)))
        .flat_map(|(rows, across)| (0..3_usize).map(move |values| (rows, across, values)))
        .flat_map(|(rows, across, values)| (0..4_u32).map(move |f| (rows, across, values, f)))
        .flat_map(|(r, c, v, f)| [1_u32, 4].map(|start| (r, c, v, f, start)))
        .filter(|&(rows, across, values, ..)| rows + across > 0 || values > 0)
    {
        let mut session = Session::default();
        let (id, data, sheet, state) = book(&mut session, &columns, false);
        let doc = session.document(id).unwrap();
        let anchor = at(sheet, start - 1, 1);
        let mut layout = PivotLayout::new("One", area(data, 19, 9), anchor);
        for (count, first, axis) in [
            (rows, 0, PivotAxis::Rows),
            (across, 2, PivotAxis::Columns),
            (filters, 4, PivotAxis::Pages),
        ] {
            for place in 0..count {
                layout.place(first + place, axis, place as usize).unwrap();
            }
        }
        // The first filter shows everything, the second one item, the third one two.
        for (page, chosen) in layout.pages.iter_mut().zip([0, 1, 2]) {
            let items = ["Ink", "Pen"].into_iter().take(chosen);
            let items = items.map(|own| PivotItem::try_from(CalculatedValue::Text(own.into())));
            page.include = (chosen > 0).then(|| items.map(Result::unwrap).collect());
        }
        let sums = [(7, "Sum"), (8, "Cost")].into_iter().take(values);
        layout.values = sums
            .map(|(field, name)| PivotMeasure::new(field, PivotFunction::Sum, name))
            .collect();
        let name = format!("shape_{rows}{across}{values}{filters}_{start}");
        let made = pivot::create(doc, &state, layout).and_then(|made| {
            let own = table(made.model(), sheet)?.pivots()[0].output;
            let (bottom, right) = (
                own.first_row + own.row_count,
                own.first_column + own.column_count,
            );
            let ring = (own.first_row.saturating_sub(1)..=bottom)
                .flat_map(|row| (0..=right).map(move |column| (row, column)))
                .filter(|&(row, column)| {
                    !(own.first_row..bottom).contains(&row) || column == 0 || column == right
                });
            Ok(doc.edit(made.version(), |tx| {
                ring.clone().try_for_each(|(row, column)| {
                    set_value(tx, at(sheet, row, column), text("stay"))
                })
            })?)
        });
        match made {
            Ok(next) => save(&session, &next, out, &name),
            Err(error) => println!("{name}: {error:?}"),
        }
    }
}

fn main() {
    let out = std::env::args().nth(1).unwrap();
    pivots(&out);
    groups(&out);
    shapes(&out);
    filters(&out);
    tables(&out);
}
