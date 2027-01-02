//! Workbooks with every feature that EOC writes, each with the facts that Excel must report about it.
//! bench/office/excel_files.py opens them in Excel when EOC_EXCEL_FILES names a directory.
use std::path::PathBuf;

use eoc::model::{
    CalculatedValue, CellAddress, CellRange, CellValue, Comment, CommentTarget, Condition,
    ConditionalRule, ConditionalStyle, DocumentId, FilterColumn, FilterCondition, FilterCriterion,
    FilterOperator, Format, ObjectId, Orientation, PivotAxis, PivotFunction, PivotGroup,
    PivotLayout, PivotMeasure, PivotPeriod, PrintArea, PrintOrder, PrintPaper, PrintScale,
    RuleOperator, RulePrompt, ScaleStop, ScaleValue, SheetColor, SheetPrintSettings, SheetRule,
    SheetVisibility, Snapshot, TableTotal, TotalFunction, Transaction, ValidationKind,
    ValidationRule, ValidationSeverity,
};
use eoc::table::calculation::{Calculator, Command, DataTable};
use eoc::table::edit::{set_array_formula, set_number_format, set_value};
use eoc::table::eval::Context;
use eoc::table::workbook::{
    add_sheet, define_name, protect_sheet, rename_sheet, set_visibility, table,
};
use eoc::table::{organize, pivot, print, rules, structured};
use eoc::{
    Conformance::{Strict, Transitional},
    FileFormat, SaveTarget, Session, SheetRangeOptions,
};

const EMU: u64 = 12_700;
const CONTEXT: Context = Context {
    now: 46_387.75,
    seed: 57,
    cell_limit: 65_536,
};

type Edit = Result<(), eoc::model::ModelError>;

fn at(table: ObjectId, reference: &str) -> CellAddress {
    let digits = reference.find(|c: char| c.is_ascii_digit()).unwrap();
    let column = reference[..digits]
        .bytes()
        .fold(0, |n, b| n * 26 + u32::from(b - b'A') + 1);
    CellAddress {
        table,
        row: reference[digits..].parse::<u32>().unwrap() - 1,
        column: column - 1,
    }
}

fn area(table: ObjectId, reference: &str) -> CellRange {
    let (first, last) = reference.split_once(':').unwrap_or((reference, reference));
    let (first, last) = (at(table, first), at(table, last));
    CellRange {
        table,
        first_row: first.row,
        first_column: first.column,
        row_count: last.row - first.row + 1,
        column_count: last.column - first.column + 1,
    }
}

/// A leading "=" is a formula, digits a number, TRUE and FALSE logical values.
fn cell(source: &str) -> CellValue {
    match source {
        "TRUE" | "FALSE" => CellValue::Boolean(source == "TRUE"),
        _ if source.starts_with('=') => CellValue::Formula(source.into()),
        _ if source.starts_with('#') => CellValue::Error(source.into()),
        _ => source
            .parse()
            .map_or_else(|_| CellValue::Text(source.into()), CellValue::Number),
    }
}

fn fill(tx: &mut Transaction<'_>, sheet: ObjectId, first: &str, rows: &[&[&str]]) -> Edit {
    let start = at(sheet, first);
    for (r, row) in rows.iter().enumerate() {
        for (c, source) in row.iter().enumerate().filter(|(_, s)| !s.is_empty()) {
            let address = CellAddress {
                table: sheet,
                row: start.row + r as u32,
                column: start.column + c as u32,
            };
            set_value(tx, address, cell(source))?;
        }
    }
    Ok(())
}

const SALES: &[&[&str]] = &[
    &["Region", "Product", "Date", "Amount", "Units"],
    &["North", "Pen", "44197", "120.5", "3"],
    &["South", "Ink", "44228", "80", "5"],
    &["North", "Ink", "44287", "15.25", "1"],
    &["East", "Pen", "44562", "240", "12"],
    &["South", "Pen", "44593", "9.75", "2"],
    &["East", "Ink", "44927", "310", "7"],
];

struct Case {
    name: &'static str,
    facts: &'static [&'static str],
    build: fn(&mut Session<'_>, DocumentId) -> Snapshot,
}

fn change(
    session: &Session<'_>,
    id: DocumentId,
    apply: impl FnOnce(&mut Transaction<'_>, ObjectId) -> Edit,
) -> Snapshot {
    let doc = session.document(id).unwrap();
    let start = doc.snapshot().unwrap();
    let sheet = start.model().order()[0];
    doc.edit(start.version(), |tx| apply(tx, sheet)).unwrap()
}

fn cells(session: &mut Session<'_>, id: DocumentId) -> Snapshot {
    change(session, id, |tx, sheet| {
        fill(
            tx,
            sheet,
            "A1",
            &[
                &[
                    "text",
                    "形式 <&> \"q\"",
                    "  spaces  ",
                    "line\nbreak",
                    "_x0041_",
                ],
                &["number", "0.1", "-1234.5678", "1E+300", "-1E-300"],
                &["logic", "TRUE", "FALSE", "#N/A", "#DIV/0!"],
                &["formula", "=B2*2", "=A1&\"!\"", "=1/0", "=SUM(B2:C2)"],
                &["", "44197.75", "0.256", "-3.5", "1234567.891"],
                &["merged", "", "", "wrapped text in a narrow column", "bold"],
            ],
        )?;
        for (reference, code) in [
            ("B5", "yyyy-mm-dd hh:mm"),
            ("C5", "0.0%"),
            ("D5", "0.00;[Red](0.00)"),
            ("E5", "#,##0.00"),
        ] {
            set_number_format(tx, at(sheet, reference), Some(code.into()))?;
        }
        let mut grid = table(tx.model(), sheet)?.clone();
        grid.merge(5, 0, 2, 3).unwrap();
        let layout = grid.grid_mut();
        layout.set_bold(5..6, 4..5, true).unwrap();
        layout.set_wrap(5..6, 3..4, true).unwrap();
        layout.freeze(1, 1).unwrap();
        layout.rows.set_hidden(8..10, true).unwrap();
        layout.rows.set_group(11..14, Some(false)).unwrap();
        layout.rows.set_size(2..3, Some(30 * EMU)).unwrap();
        layout.columns.set_group(6..8, Some(false)).unwrap();
        tx.replace(sheet, eoc::model::Object::Table(grid))
    })
}

fn tables(session: &mut Session<'_>, id: DocumentId) -> Snapshot {
    let snapshot = change(session, id, |tx, sheet| {
        fill(tx, sheet, "B2", SALES)?;
        fill(tx, sheet, "H2", SALES)?;
        fill(
            tx,
            sheet,
            "N1",
            &[&["=SUM(Sales[Amount])"], &["=ROWS(Sales[#Data])"]],
        )?;
        set_value(tx, at(sheet, "G2"), cell("Total"))?;
        let key = structured::create(tx, area(sheet, "B2:G8"), "Sales")?;
        structured::set_calculated(
            tx,
            sheet,
            key,
            6,
            Some("=Sales[[#This Row],[Amount]]*Sales[[#This Row],[Units]]".into()),
        )?;
        structured::set_total(tx, sheet, key, 1, TableTotal::Label("Total".into()))?;
        for (column, function) in [
            (3, TotalFunction::Max),
            (4, TotalFunction::Sum),
            (5, TotalFunction::Average),
            (6, TotalFunction::Count),
        ] {
            structured::set_total(tx, sheet, key, column, TableTotal::Function(function))?;
        }
        fill(tx, sheet, "K12", &[&["a b", "c[d]"], &["1", "2"]])?;
        structured::create(tx, area(sheet, "K12:L13"), "Tiny")?;
        Ok(())
    });
    let doc = session.document(id).unwrap();
    let sheet = snapshot.model().order()[0];
    organize::apply_filter(
        doc,
        &snapshot,
        area(sheet, "H2:L8"),
        vec![
            FilterColumn {
                column: 0,
                condition: FilterCondition::Values {
                    items: vec!["North".into(), "East".into()],
                    blank: false,
                },
            },
            FilterColumn {
                column: 3,
                condition: FilterCondition::Custom {
                    first: FilterCriterion {
                        operator: FilterOperator::Greater,
                        value: "20".into(),
                    },
                    second: Some(FilterCriterion {
                        operator: FilterOperator::LessOrEqual,
                        value: "300".into(),
                    }),
                    and: true,
                },
            },
        ],
    )
    .unwrap()
}

fn rule_cells(session: &mut Session<'_>, id: DocumentId) -> Snapshot {
    change(session, id, |tx, sheet| {
        for row in 1..=5 {
            for column in ["A", "B", "C", "D", "E", "F", "G", "H"] {
                set_value(
                    tx,
                    at(sheet, &format!("{column}{row}")),
                    CellValue::Number(f64::from(row)),
                )?;
            }
        }
        use RuleOperator::*;
        use ValidationKind::*;
        for (reference, kind, operator, formulas) in [
            ("A1:A5", Whole, Between, &["=1", "=10"][..]),
            ("B1:B5", Decimal, GreaterThan, &["=0.5"]),
            ("C1:C5", List, Between, &["=\"1,2,3,4,5\""]),
            ("D1:D5", List, Between, &["=$H$1:$H$5"]),
            ("E1:E5", Date, NotBetween, &["=DATE(2021,1,1)", "=44561"]),
            ("F1:F5", Time, LessThan, &["=0.5"]),
            ("G1:G5", TextLength, NotEqual, &["=3"]),
            ("H1:H5", Custom, Between, &["=ISNUMBER($H1)"]),
        ] {
            let rule = ValidationRule {
                kind,
                operator,
                severity: match reference {
                    "B1:B5" => ValidationSeverity::Warning,
                    "C1:C5" => ValidationSeverity::Information,
                    _ => ValidationSeverity::Stop,
                },
                show_dropdown: reference != "D1:D5",
                input: RulePrompt {
                    title: "形式".into(),
                    text: "Enter <1> & \"2\"".into(),
                },
                error: RulePrompt {
                    title: "Wrong".into(),
                    text: "Not allowed".into(),
                },
                ..ValidationRule::default()
            };
            let formulas = formulas.iter().map(|&f| f.into()).collect();
            rules::insert(
                tx,
                SheetRule::validation(area(sheet, reference), rule, formulas),
            )?;
        }
        let style = ConditionalStyle {
            fill: Some([255, 199, 206].into()),
            font: Format {
                bold: Some(true),
                color_rgb: Some([156, 0, 6]),
                ..Format::default()
            },
            ..ConditionalStyle::default()
        };
        for (index, (reference, condition, formulas)) in [
            ("A1:A5", Condition::Expression, &["=$A1>2"][..]),
            ("B1:B5", Condition::CellIs(GreaterThanOrEqual), &["=3"]),
            ("C1:C5", Condition::CellIs(Between), &["=2", "=4"]),
            ("D1:D5", Condition::CellIs(Equal), &["=$E$1"]),
        ]
        .into_iter()
        .enumerate()
        {
            let rule = ConditionalRule {
                priority: index as u32 + 1,
                stop_if_true: index == 0,
                condition,
                style: style.clone(),
            };
            let formulas = formulas.iter().map(|&f| f.into()).collect();
            rules::insert(
                tx,
                SheetRule::conditional(area(sheet, reference), rule, formulas),
            )?;
        }
        let stop = |value, rgb| ScaleStop {
            value,
            color: SheetColor::Rgb(rgb),
        };
        for (index, (reference, stops)) in [
            (
                "E1:E5",
                vec![
                    stop(ScaleValue::Minimum, [248, 105, 107]),
                    stop(ScaleValue::Percentile(50), [255, 235, 132]),
                    stop(ScaleValue::Maximum, [99, 190, 123]),
                ],
            ),
            (
                "F1:F5",
                vec![
                    stop(ScaleValue::Number("1.5".into()), [255, 255, 255]),
                    stop(ScaleValue::Percent(90), [0, 0, 255]),
                ],
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let rule = ConditionalRule {
                priority: index as u32 + 5,
                stop_if_true: false,
                condition: Condition::ColorScale(stops),
                style: ConditionalStyle::default(),
            };
            rules::insert(
                tx,
                SheetRule::conditional(area(sheet, reference), rule, Vec::new()),
            )?;
        }
        Ok(())
    })
}

fn notes(session: &mut Session<'_>, id: DocumentId) -> Snapshot {
    change(session, id, |tx, sheet| {
        fill(
            tx,
            sheet,
            "A1",
            &[&["1", "3", "2", "5"], &["4", "-1", "0", "2"]],
        )?;
        for (reference, text, visible) in [
            ("A1", "First <note> & \"more\"", false),
            ("C2", "Second line\n形式", true),
        ] {
            let note = tx.insert_comment(Comment {
                target: CommentTarget::Cell(at(sheet, reference)),
                author: "Reviewer".into(),
                text: text.into(),
                created_unix_ms: 1_714_000_000_000,
            })?;
            tx.set_note_visible(note, visible)?;
        }
        Ok(())
    })
}

fn pivots(session: &mut Session<'_>, id: DocumentId) -> Snapshot {
    let mut out = None;
    let snapshot = change(session, id, |tx, sheet| {
        rename_sheet(tx, sheet, "Data")?;
        fill(tx, sheet, "A1", SALES)?;
        out = Some(add_sheet(tx, "Out")?);
        Ok(())
    });
    let doc = session.document(id).unwrap();
    let source = area(snapshot.model().order()[0], "A1:E7");
    let out = out.unwrap();
    let measure = |field, function, caption: &str| PivotMeasure::new(field, function, caption);
    let mut first = PivotLayout::new("ByRegion", source, at(out, "A4"));
    first.place(0, PivotAxis::Rows, 0).unwrap();
    first.place(1, PivotAxis::Columns, 0).unwrap();
    first.values = vec![measure(3, PivotFunction::Sum, "Sum of Amount")];
    let mut second = PivotLayout::new("ByYear", source, at(out, "H4"));
    second.place(2, PivotAxis::Rows, 0).unwrap();
    second.rows[0].group = Some(PivotGroup::Date {
        period: PivotPeriod::Year,
        excel1904: false,
    });
    second.place(0, PivotAxis::Pages, 0).unwrap();
    second.values = vec![
        measure(3, PivotFunction::Average, "Average Amount"),
        measure(4, PivotFunction::Max, "Most Units"),
    ];
    let mut third = PivotLayout::new("Nested", source, at(out, "A14"));
    third.place(0, PivotAxis::Rows, 0).unwrap();
    third.place(1, PivotAxis::Rows, 1).unwrap();
    third.rows[0].subtotal = true;
    third.column_grand_totals = false;
    third.values = vec![measure(4, PivotFunction::Count, "Orders")];
    [first, second, third]
        .into_iter()
        .fold(snapshot, |base, layout| {
            pivot::create(doc, &base, layout).unwrap()
        })
}

fn formulas(session: &mut Session<'_>, id: DocumentId) -> Snapshot {
    change(session, id, |tx, sheet| {
        rename_sheet(tx, sheet, "My Sheet")?;
        let other = add_sheet(tx, "Other")?;
        fill(tx, sheet, "A1", &[&["1", "2"], &["3", "4"], &["5", "6"]])?;
        define_name(tx, None, "Rate", "=0.25")?;
        define_name(tx, None, "Grid", "='My Sheet'!$A$1:$B$3")?;
        define_name(tx, Some(other), "Local", "='My Sheet'!$B$2")?;
        fill(
            tx,
            sheet,
            "D1",
            &[
                &["=SUM(Grid)*Rate"],
                &["=SEQUENCE(2,3)"],
                &[],
                &["=LET(x,A1,x+1)"],
                &["=XLOOKUP(3,A1:A3,B1:B3,\"none\")"],
                &["=SUM(FILTER(A1:B3,A1:A3>1))"],
                &["=IFS(A1>1,\"a\",TRUE,\"b\")"],
                &["=SUM(D2#)"],
            ],
        )?;
        set_array_formula(tx, area(sheet, "H1:I2"), "{=TRANSPOSE(A1:B2)}")?;
        set_array_formula(tx, area(sheet, "H4"), "{=SUM(A1:A3*B1:B3)}")?;
        fill(
            tx,
            other,
            "A1",
            &[
                &["=Local*2"],
                &["='My Sheet'!A3"],
                &["=SUM(Other:Other!A1)"],
            ],
        )?;
        fill(
            tx,
            other,
            "C1",
            &[&["2"], &["10"], &["", "=C1*C2", "3", "4"]],
        )?;
        fill(tx, other, "D4", &[&["20"], &["30"]])?;
        DataTable {
            results: area(other, "E4:F5"),
            row_input: Some(at(other, "C1")),
            column_input: Some(at(other, "C2")),
        }
        .insert(tx)
    })
}

fn pages(session: &mut Session<'_>, id: DocumentId) -> Snapshot {
    change(session, id, |tx, sheet| {
        for row in 0..60 {
            for column in 0..12 {
                let value = CellValue::Number(f64::from(row * 100 + column));
                set_value(
                    tx,
                    CellAddress {
                        table: sheet,
                        row,
                        column,
                    },
                    value,
                )?;
            }
        }
        let settings = SheetPrintSettings {
            areas: vec![
                PrintArea {
                    rows: 0..40,
                    columns: 0..8,
                },
                PrintArea {
                    rows: 45..60,
                    columns: 2..12,
                },
            ],
            repeat_rows: Some(0..2),
            repeat_columns: Some(0..1),
            row_breaks: vec![10, 25],
            column_breaks: vec![4],
            scale: PrintScale::Percent(85),
            orientation: Orientation::Landscape,
            paper: PrintPaper::A4,
            margins: [36 * EMU, 72 * EMU, 54 * EMU, 18 * EMU],
            order: PrintOrder::OverThenDown,
            ..SheetPrintSettings::default()
        };
        print::set_settings(tx, sheet, settings)?;
        let fitted = add_sheet(tx, "Fitted")?;
        set_value(tx, at(fitted, "A1"), cell("locked"))?;
        set_value(tx, at(fitted, "B2"), cell("open"))?;
        let settings = SheetPrintSettings {
            scale: PrintScale::Fit {
                width: 1,
                height: 0,
            },
            paper: PrintPaper::LETTER,
            ..SheetPrintSettings::default()
        };
        print::set_settings(tx, fitted, settings)?;
        let mut grid = table(tx.model(), fitted)?.clone();
        grid.grid_mut().set_locked(1..2, 1..2, false).unwrap();
        tx.replace(fitted, eoc::model::Object::Table(grid))?;
        protect_sheet(tx, fitted, true)?;
        let hidden = add_sheet(tx, "Hidden")?;
        set_value(tx, at(hidden, "A1"), cell("1"))?;
        set_visibility(tx, hidden, SheetVisibility::Hidden)?;
        let deep = add_sheet(tx, "Deep")?;
        set_value(tx, at(deep, "A1"), cell("2"))?;
        set_visibility(tx, deep, SheetVisibility::VeryHidden)
    })
}

fn links(session: &mut Session<'_>, id: DocumentId) -> Snapshot {
    change(session, id, |tx, sheet| {
        tx.set_workbook_link("1", "linked.xlsx")?;
        define_name(tx, None, "Far", "='[1]Sheet1'!$A$1")?;
        set_value(tx, at(sheet, "A1"), cell("5"))
    })
}

const CASES: &[Case] = &[
    Case {
        name: "cells",
        facts: &[
            "sheet\tSheet1\tvisible=-1\tlocked=False",
            "format\tSheet1\tB5\tyyyy-mm-dd hh:mm\t2021-01-01 18:00",
            "format\tSheet1\tC5\t0.0%\t25.6%",
            "format\tSheet1\tD5\t0.00;[Red](0.00)\t(3.50)",
            "format\tSheet1\tE5\t#,##0.00\t1,234,567.89",
            "merge\tSheet1\tA6:C7",
            "bold\tSheet1\tE6",
            "wrap\tSheet1\tD6",
            "freeze\tSheet1\t1\t1",
            "hidden\tSheet1\t9:10",
            "outline\tSheet1\t12:14",
            "height\tSheet1\t3\t30",
        ],
        build: cells,
    },
    Case {
        name: "tables",
        facts: &[
            "sheet\tSheet1\tvisible=-1\tlocked=False",
            "table\tSheet1\tSales\tB2:G9\ttotals=True\tfilter=True\tRegion|Product|Date|Amount|Units|Total",
            "total\tSales\tRegion\t0\tTotal",
            "total\tSales\tDate\t6\t44562",
            "total\tSales\tAmount\t1\t360.5",
            "total\tSales\tUnits\t2\t7.5",
            "total\tSales\tTotal\t3\t2",
            "table\tSheet1\tTiny\tK12:L13\ttotals=False\tfilter=True\ta b|c[d]",
            "filter\tSheet1\tH2:L8\t1\t2\t=North\t=East",
            "filter\tSheet1\tH2:L8\t4\t1\t>20\t<=300",
            "hidden\tSheet1\t4:5",
            "hidden\tSheet1\t7:8",
        ],
        build: tables,
    },
    Case {
        name: "rules",
        facts: &[
            "sheet\tSheet1\tvisible=-1\tlocked=False",
            "validation\tSheet1\tA1:A5\ttype=1\toperator=1\talert=1\tblank=True\tlist=True\t1\t10\t形式\tEnter <1> & \"2\"\tWrong\tNot allowed",
            "validation\tSheet1\tB1:B5\ttype=2\toperator=5\talert=2\tblank=True\tlist=True\t0.5\t\t形式\tEnter <1> & \"2\"\tWrong\tNot allowed",
            "validation\tSheet1\tC1:C5\ttype=3\toperator=1\talert=3\tblank=True\tlist=True\t1,2,3,4,5\t\t形式\tEnter <1> & \"2\"\tWrong\tNot allowed",
            "validation\tSheet1\tD1:D5\ttype=3\toperator=1\talert=1\tblank=True\tlist=False\t=$H$1:$H$5\t\t形式\tEnter <1> & \"2\"\tWrong\tNot allowed",
            "validation\tSheet1\tE1:E5\ttype=4\toperator=2\talert=1\tblank=True\tlist=True\t=DATE(2021,1,1)\t12/31/2021\t形式\tEnter <1> & \"2\"\tWrong\tNot allowed",
            "validation\tSheet1\tF1:F5\ttype=5\toperator=6\talert=1\tblank=True\tlist=True\t12:00:00 PM\t\t形式\tEnter <1> & \"2\"\tWrong\tNot allowed",
            "validation\tSheet1\tG1:G5\ttype=6\toperator=4\talert=1\tblank=True\tlist=True\t3\t\t形式\tEnter <1> & \"2\"\tWrong\tNot allowed",
            "validation\tSheet1\tH1:H5\ttype=7\toperator=1\talert=1\tblank=True\tlist=True\t=ISNUMBER($H1)\t\t形式\tEnter <1> & \"2\"\tWrong\tNot allowed",
            "condition\tSheet1\tA1:A5\tpriority=1\ttype=2\toperator=\tstop=True\t=$A1>2\t\tfill=FFC7CE\tfont=9C0006\tbold=True",
            "condition\tSheet1\tB1:B5\tpriority=2\ttype=1\toperator=7\tstop=False\t=3\t\tfill=FFC7CE\tfont=9C0006\tbold=True",
            "condition\tSheet1\tC1:C5\tpriority=3\ttype=1\toperator=1\tstop=False\t=2\t=4\tfill=FFC7CE\tfont=9C0006\tbold=True",
            "condition\tSheet1\tD1:D5\tpriority=4\ttype=1\toperator=3\tstop=False\t=$E$1\t\tfill=FFC7CE\tfont=9C0006\tbold=True",
            "scale\tSheet1\tE1:E5\tpriority=5\t1:F8696B|5:50:FFEB84|2:63BE7B",
            "scale\tSheet1\tF1:F5\tpriority=6\t0:1.5:FFFFFF|3:90:0000FF",
        ],
        build: rule_cells,
    },
    Case {
        name: "notes",
        facts: &[
            "sheet\tSheet1\tvisible=-1\tlocked=False",
            "note\tSheet1\tA1\tReviewer\tvisible=False\tFirst <note> & \"more\"",
            "note\tSheet1\tC2\tReviewer\tvisible=True\tSecond line\\n形式",
        ],
        build: notes,
    },
    Case {
        name: "pivots",
        facts: &[
            "sheet\tData\tvisible=-1\tlocked=False",
            "sheet\tOut\tvisible=-1\tlocked=False",
            "pivot\tOut\tByRegion\tA4\tData!A1:E7\trows=Region\tcolumns=Product\tpages=\tvalues=Sum of Amount:-4157\tgrand=True,True",
            "pivot\tOut\tByYear\tH5\tData!A1:E7\trows=Date\tcolumns=Average Amount\tpages=Region\tvalues=Average Amount:-4106|Most Units:-4136\tgrand=True,True",
            "pivot\tOut\tNested\tA14\tData!A1:E7\trows=Region|Product\tcolumns=\tpages=\tvalues=Orders:-4112\tgrand=True,False",
        ],
        build: pivots,
    },
    Case {
        name: "formulas",
        facts: &[
            "sheet\tMy Sheet\tvisible=-1\tlocked=False",
            "sheet\tOther\tvisible=-1\tlocked=False",
            "name\tRate\t=0.25\tvisible=True",
            "name\tGrid\t='My Sheet'!$A$1:$B$3\tvisible=True",
            "name\tOther!Local\t='My Sheet'!$B$2\tvisible=True",
            "spill\tMy Sheet\tD2\tD2:F3",
            "array\tMy Sheet\tH1:I2\t=TRANSPOSE(A1:B2)",
            "array\tMy Sheet\tH4\t=SUM(A1:A3*B1:B3)",
            "array\tOther\tD3:F5\t=TABLE(C1,C2)",
        ],
        build: formulas,
    },
    Case {
        name: "pages",
        facts: &[
            "sheet\tSheet1\tvisible=-1\tlocked=False",
            "sheet\tFitted\tvisible=-1\tlocked=True",
            "sheet\tHidden\tvisible=0\tlocked=False",
            "sheet\tDeep\tvisible=2\tlocked=False",
            "print\tSheet1\t$A$1:$H$40,$C$46:$L$60\t$1:$2\t$A:$A\tzoom=85\tfit=\torientation=2\tpaper=9\torder=2\t36,72,54,18\trows=11,26\tcolumns=5",
            "print\tFitted\t\t\t\tzoom=False\tfit=1,False\torientation=1\tpaper=1\torder=1\t54,50.4,54,50.4\trows=\tcolumns=",
            "editable\tFitted\tB2",
        ],
        build: pages,
    },
    Case {
        name: "links",
        facts: &[
            "sheet\tSheet1\tvisible=-1\tlocked=False",
            "link\tlinked.xlsx",
        ],
        build: links,
    },
];

fn show(value: &CalculatedValue) -> String {
    match value {
        CalculatedValue::Number(n) => format!("n:{n:?}"),
        CalculatedValue::Boolean(b) => format!("b:{}", if *b { "TRUE" } else { "FALSE" }),
        CalculatedValue::Error(e) => format!("e:{e}"),
        CalculatedValue::Text(t) => format!(
            "t:{}",
            t.replace('\\', "\\\\")
                .replace('\t', "\\t")
                .replace('\n', "\\n")
        ),
        CalculatedValue::Blank => "-".into(),
    }
}

/// One line for each cell, as excel_read.ps1 writes them.
fn values(snapshot: &Snapshot) -> String {
    let model = snapshot.model();
    let mut lines = String::new();
    for &id in model.order() {
        let Some(sheet) = model.sheet(id) else {
            continue;
        };
        let grid = table(model, id).unwrap();
        let (rows, columns) = (60, 16);
        for row in 0..rows {
            for column in 0..columns {
                let address = CellAddress {
                    table: id,
                    row,
                    column,
                };
                let value = snapshot.confirmed_result(address).cloned().or_else(|| {
                    Some(match grid.value(row, column) {
                        CellValue::Number(n) => CalculatedValue::Number(n),
                        CellValue::Boolean(b) => CalculatedValue::Boolean(b),
                        CellValue::Text(t) => CalculatedValue::Text(t),
                        CellValue::Error(e) => CalculatedValue::Error(e),
                        CellValue::Blank | CellValue::Formula(_) => return None,
                    })
                });
                if let Some(value) = value.filter(|v| *v != CalculatedValue::Blank) {
                    lines.push_str(&format!(
                        "{}\t{}\t{}\t{}\n",
                        sheet.name,
                        row + 1,
                        column + 1,
                        show(&value)
                    ));
                }
            }
        }
    }
    lines
}

#[test]
fn workbooks_with_every_feature_reopen_with_the_same_values() {
    let output = std::env::var_os("EOC_EXCEL_FILES").map(PathBuf::from);
    for case in CASES {
        for (class, suffix) in [(Transitional, ""), (Strict, "-strict")] {
            let mut session = Session::default();
            let id = session.create(FileFormat::Xlsx(class)).unwrap();
            let built = (case.build)(&mut session, id);
            let report = Calculator::default()
                .calculate(
                    session.document(id).unwrap(),
                    built.version(),
                    Command::Rebuild,
                    CONTEXT,
                )
                .unwrap();
            assert!(
                report.failures.is_empty(),
                "{} {:?}",
                case.name,
                report.failures
            );
            let cells = values(&report.snapshot);
            let mut files = vec![(
                format!("{}{suffix}", case.name),
                session
                    .encode(&report.snapshot, SaveTarget::NewFile)
                    .unwrap(),
                cells,
                case.facts.join("\n"),
            )];
            if case.name == "tables" {
                let sheet = report.snapshot.model().order()[0];
                let plan = session
                    .plan_sheet_range(
                        &report.snapshot,
                        &[area(sheet, "B2:F6")],
                        FileFormat::Xlsx(class),
                        SheetRangeOptions {
                            hidden: true,
                            ..SheetRangeOptions::default()
                        },
                    )
                    .unwrap();
                // Half a table cannot stay a table, so its displayed results are written.
                let bytes = plan.encode_flattened().unwrap();
                let mut copy = Session::default();
                let id = copy.open_bytes(&bytes).unwrap();
                let cells = values(&copy.document(id).unwrap().snapshot().unwrap());
                let selected: String = files[0]
                    .2
                    .lines()
                    .filter(|line| {
                        let mut place = line
                            .split('\t')
                            .skip(1)
                            .take(2)
                            .map(|n| n.parse::<u32>().unwrap());
                        (2..=6).contains(&place.next().unwrap())
                            && (2..=6).contains(&place.next().unwrap())
                    })
                    .map(|line| format!("{line}\n"))
                    .collect();
                assert_eq!(cells, selected);
                files.push((format!("range{suffix}"), bytes, cells, String::new()));
            }
            for (name, bytes, cells, facts) in files {
                let mut again = Session::default();
                let id = again.open_bytes(&bytes).unwrap();
                let document = again.document(id).unwrap();
                let version = document.snapshot().unwrap().version();
                let report = Calculator::default()
                    .calculate(document, version, Command::Rebuild, CONTEXT)
                    .unwrap();
                assert_eq!(values(&report.snapshot), cells, "{name}");
                if let Some(directory) = &output {
                    std::fs::write(directory.join(format!("{name}.xlsx")), bytes).unwrap();
                    std::fs::write(directory.join(format!("{name}.facts")), facts).unwrap();
                    std::fs::write(directory.join(format!("{name}.values")), cells).unwrap();
                }
            }
        }
    }
}
