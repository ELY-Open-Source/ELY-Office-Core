use eoc_model::{CellAddress, CellRange, CellValue, Model, Object, ObjectId, Table};
use eoc_table::edit::set_value;
use eoc_table::format::Locale;
use eoc_table::formula::{
    AddressMode, ErrorKind, FormulaBar, Notation, Parameter, Target, from_open_formula, parse,
};
use eoc_table::workbook::{new_workbook, table};

fn sheets() -> [(ObjectId, &'static str); 3] {
    let mut model = Model::default();
    ["S1", "初'版", "S3"].map(|name| {
        let id = model
            .insert(Object::Table(Table::new(1_048_576, 16_384).unwrap()))
            .unwrap();
        (id, name)
    })
}

#[test]
fn formula_draft_commits_once_and_keeps_failed_edits_out_of_history() {
    let book = new_workbook().unwrap();
    let blank = book.snapshot().unwrap();
    let id = blank.model().order()[0];
    let cell = CellAddress {
        table: id,
        row: 0,
        column: 1,
    };
    let before = book
        .edit(blank.version(), |tx| {
            set_value(tx, cell, CellValue::Formula("=A1*3".into()))
        })
        .unwrap();
    let previous = table(before.model(), id).unwrap().formula(0, 1).unwrap();
    let mut bar = FormulaBar::new(previous).unwrap();
    bar.replace(1..5, "SUM(").unwrap();
    assert_eq!(bar.commit().unwrap_err().kind, ErrorKind::UnclosedGroup);
    assert_eq!(before.version(), book.snapshot().unwrap().version());
    bar.cancel();
    assert_eq!(bar.source(), previous);
    bar.replace(4..5, "4").unwrap();
    let f = bar.commit().unwrap();
    let after = book
        .edit(before.version(), |tx| {
            set_value(tx, cell, CellValue::Formula(f.source().to_owned()))
        })
        .unwrap();
    assert_eq!(
        table(after.model(), id).unwrap().formula(0, 1),
        Some("=A1*4")
    );
    let undone = book.undo(after.version()).unwrap();
    assert_eq!(undone.content_id(), before.content_id());
    assert_eq!(
        book.redo(undone.version()).unwrap().content_id(),
        after.content_id()
    );
}

#[test]
fn offered_completions_and_parameters_follow_nested_drafts() {
    let mut bar = FormulaBar::new("=su").unwrap();
    let functions = ["SUM", "SUMIF", "COUNT"];
    assert_eq!(bar.suggestions(&functions), ["SUM", "SUMIF"]);
    let before = bar.clone();
    assert_eq!(
        bar.complete("COUNT", &functions).unwrap_err().kind,
        ErrorKind::InvalidCompletion
    );
    assert_eq!(bar, before);
    bar.complete("SUMIF", &functions).unwrap();
    assert_eq!(bar.source(), "=SUMIF()");
    assert_eq!(bar.selection(), 7..7);
    assert_eq!(
        bar.parameter_hint().unwrap().parameter,
        Some(Parameter::Range)
    );
    bar.insert("A1:A5,IF(TRUE,\"A,B\",").unwrap();
    let hint = bar.parameter_hint().unwrap();
    assert_eq!(hint.function, "IF");
    assert_eq!(hint.argument, 2);
    assert_eq!(hint.parameter, Some(Parameter::IfFalse));
    assert_eq!(hint.optional, Some(true));
    bar.insert("SUM({1,2;3,4},TabA[[#Data],[K]])),").unwrap();
    let hint = bar.parameter_hint().unwrap();
    assert_eq!(&bar.source()[hint.bytes], "SUMIF");
    assert_eq!(hint.parameter, Some(Parameter::SumRange));
    assert_eq!(hint.argument, 2);
    bar.insert("B1:B5").unwrap();
    bar.commit().unwrap();
    let text = FormulaBar::new("=SUM(\"SU").unwrap();
    assert!(text.suggestions(&functions).is_empty());
    assert_eq!(text.parameter_hint().unwrap().function, "SUM");
    let x = FormulaBar::new("=_xlfn.XLOOKUP(1,A1:A3,").unwrap();
    assert_eq!(
        x.parameter_hint().unwrap().parameter,
        Some(Parameter::ReturnRange)
    );
}

#[test]
fn dragging_uses_actual_sheet_ids_then_jumps_and_cycles_the_same_area() {
    let sheets = sheets();
    let current = sheets[0].0;
    let mut bar = FormulaBar::new("=SUM()").unwrap();
    bar.select(5..5).unwrap();
    let mut range = CellRange {
        table: sheets[1].0,
        first_row: 2,
        first_column: 25,
        row_count: 2,
        column_count: 2,
    };
    bar.pick(current, &sheets, range, AddressMode::Relative)
        .unwrap();
    assert_eq!(bar.source(), "=SUM('初''版'!Z3:AA4)");
    for expected in ["$Z$3:$AA$4", "Z$3:AA$4", "$Z3:$AA4", "Z3:AA4"] {
        bar.toggle_absolute().unwrap();
        assert_eq!(bar.source(), format!("=SUM('初''版'!{expected})"));
        assert_eq!(bar.jump(current, &sheets).unwrap(), [range]);
    }
    range.table = current;
    range.first_row = 0;
    range.row_count = 1_048_576;
    bar.pick(current, &sheets, range, AddressMode::AbsoluteColumn)
        .unwrap();
    assert_eq!(bar.source(), "=SUM($Z:$AA)");
    assert_eq!(bar.jump(current, &sheets).unwrap(), [range]);
    let before = bar.clone();
    range.row_count += 1;
    assert_eq!(
        bar.pick(current, &sheets, range, AddressMode::Relative)
            .unwrap_err()
            .kind,
        ErrorKind::InvalidReference
    );
    assert_eq!(bar, before);
    bar.select(7..7).unwrap();
    bar.toggle_absolute().unwrap();
    assert_eq!(bar.source(), "=SUM(Z:$AA)");
    bar.toggle_absolute().unwrap();
    assert_eq!(bar.source(), "=SUM($Z:$AA)");
}

#[test]
fn partial_highlights_share_colors_and_unsupported_jumps_keep_their_target() {
    let sheets = sheets();
    let bar = FormulaBar::new("=SUM(A1,$A$1,A2,S1:S3!B3:A1,[1]S1!A1,TabA[K],\"初").unwrap();
    let colors = bar.highlights();
    assert_eq!(
        colors.iter().map(|h| h.color).collect::<Vec<_>>(),
        [0, 0, 1, 2, 3, 4]
    );
    for hit in &colors {
        assert_eq!(
            bar.reference_at(hit.reference.bytes.start).unwrap(),
            hit.reference
        );
    }
    let areas = colors[3].reference.jump(sheets[0].0, &sheets).unwrap();
    assert_eq!(areas.len(), 3);
    for (area, &(table, _)) in areas.iter().zip(&sheets) {
        assert_eq!(
            *area,
            CellRange {
                table,
                first_row: 0,
                first_column: 0,
                row_count: 3,
                column_count: 2
            }
        );
    }
    assert_eq!(
        colors[4]
            .reference
            .jump(sheets[0].0, &sheets)
            .unwrap_err()
            .kind,
        ErrorKind::Unrepresentable
    );
    assert!(matches!(colors[5].reference.target, Target::Structured(_)));
    assert_eq!(bar.commit().unwrap_err().kind, ErrorKind::UnclosedString);
}

#[test]
fn invalid_utf8_positions_and_non_reference_pick_locations_are_atomic() {
    let mut bar = FormulaBar::new("=\"初\"").unwrap();
    let before = bar.clone();
    assert_eq!(
        bar.select(3..3).unwrap_err().kind,
        ErrorKind::InvalidPosition
    );
    assert_eq!(
        bar.replace(1..4, "1").unwrap_err().kind,
        ErrorKind::InvalidPosition
    );
    assert_eq!(
        bar.replace(1..usize::MAX, "2").unwrap_err().kind,
        ErrorKind::InvalidPosition
    );
    assert_eq!(
        bar.insert(&"1".repeat(8192)).unwrap_err().kind,
        ErrorKind::TooLong
    );
    assert_eq!(bar, before);
    let sheets = sheets();
    let table = sheets[0].0;
    let range = CellRange {
        table,
        first_row: 0,
        first_column: 0,
        row_count: 1,
        column_count: 1,
    };
    bar.select(2..5).unwrap();
    let before = bar.clone();
    assert!(
        bar.pick(table, &sheets, range, AddressMode::Relative)
            .is_err()
    );
    assert_eq!(bar, before);
    let mut bar = FormulaBar::default();
    bar.pick(table, &sheets, range, AddressMode::AbsoluteRow)
        .unwrap();
    assert_eq!(bar.source(), "=A$1");
}

fn draft_parameter(name: &str, index: usize) -> (Option<Parameter>, Option<bool>) {
    let input = format!("={name}({}", "1,".repeat(index));
    let bar = FormulaBar::new(&input).unwrap();
    let hint = bar.parameter_hint().unwrap();
    assert_eq!(hint.argument, index, "{input}");
    assert_eq!(hint.function, name);
    assert_eq!(&input[hint.bytes], name);
    (hint.parameter, hint.optional)
}

#[test]
fn catalog_parameters_are_identical_under_storage_prefixes() {
    let catalog = include_str!("../../../specs/functions.tsv");
    for row in catalog.lines().skip(1) {
        let fields: Vec<_> = row.split('\t').collect();
        let (name, arguments) = (fields[0], fields[4]);
        // A plain ODF name can belong to another function in a formula bar.
        let open = if fields[11].contains("MICROSOFT.") || [name, "-"].contains(&fields[11]) {
            fields[11].to_owned()
        } else {
            let read = from_open_formula(&format!("of:={}(1;2;3)", fields[11])).unwrap();
            read[1..read.find('(').unwrap()].to_owned()
        };
        for spelling in [name, fields[10], &open] {
            if spelling == "-" {
                continue;
            }
            if arguments == "-" {
                assert_eq!(draft_parameter(spelling, 0), (None, None), "{spelling}");
                continue;
            }
            if name == "LAMBDA" {
                assert_eq!(
                    draft_parameter(spelling, 0),
                    (Some(Parameter::NameOrCalculation), Some(false))
                );
                continue;
            }
            for (i, arg) in arguments.split(',').take_while(|s| *s != "...").enumerate() {
                let expected = draft_parameter(name, i);
                assert!(expected.0.is_some(), "{name} {arg}");
                assert_eq!(expected.1, Some(arg.starts_with('[')), "{name} {arg}");
                assert_eq!(draft_parameter(spelling, i), expected, "{spelling} {arg}");
            }
        }
    }
}

#[test]
fn parameter_roles_include_finance_database_engineering_and_legacy_spellings() {
    use Parameter::*;
    let signatures: &[(&str, &[Parameter], usize)] = &[
        (
            "PMT",
            &[Rate, Periods, PresentValue, FutureValue, PaymentType],
            3,
        ),
        ("IRR", &[CashFlows, Guess], 1),
        ("XIRR", &[CashFlows, Dates, Guess], 2),
        ("XNPV", &[Rate, CashFlows, Dates], 3),
        ("DATEDIF", &[Start, End, Unit], 3),
        ("DATE", &[Year, Month, Day], 3),
        ("EDATE", &[Start, Months], 2),
        ("DSUM", &[Table, Field, Criteria], 3),
        ("CONVERT", &[Number, FromUnit, ToUnit], 3),
        ("DEC2HEX", &[Number, Digits], 1),
        ("TEXT", &[Value, FormatCode], 2),
        ("INDIRECT", &[Reference, ReferenceStyle], 1),
        ("ROWS", &[Range], 1),
        ("ROW", &[Reference], 0),
        ("UNIQUE", &[Range, ByColumn, ExactlyOnce], 1),
        ("SORT", &[Range, Index, Order, ByColumn], 1),
        ("MUNIT", &[Size], 1),
        ("MMULT", &[Range, Range], 2),
        ("ROUNDUP", &[Number, Digits], 2),
        ("ROUNDDOWN", &[Number, Digits], 2),
        ("HLOOKUP", &[LookupValue, Table, Row, MatchType], 3),
        ("DDE", &[Server, Topic, Item, Mode], 3),
        (
            "_xlfn.TRANSLATE",
            &[Text, SourceLanguage, TargetLanguage],
            1,
        ),
    ];
    for &(name, roles, required) in signatures {
        for (i, &role) in roles.iter().enumerate() {
            assert_eq!(
                draft_parameter(name, i),
                (Some(role), Some(i >= required)),
                "{name} {i}"
            );
        }
        assert_eq!(draft_parameter(name, roles.len()), (None, None), "{name}");
    }
    for name in ["EOC", "COM.MICROSOFT.SUM", "_xlfn.EOC", "_xlfn._xlws.EOC"] {
        assert_eq!(draft_parameter(name, 1), (None, None));
    }
}

#[test]
fn optional_pairs_variadic_limits_and_aggregate_selector_keep_their_roles() {
    use Parameter::*;
    for (name, i, role, optional) in [
        ("SUM", 0, Number, false),
        ("SUM", 254, Number, true),
        ("NPV", 0, Rate, false),
        ("NPV", 1, Value, false),
        ("NPV", 2, Value, true),
        ("CUBEVALUE", 0, Connection, false),
        ("CUBEVALUE", 1, Member, true),
        ("SUMIFS", 0, SumRange, false),
        ("MAXIFS", 0, MaxRange, false),
        ("MINIFS", 0, MinRange, false),
        ("AVERAGEIFS", 0, AverageRange, false),
        ("AVERAGEIFS", 2, Criteria, false),
        ("SUMIFS", 3, Range, true),
        ("SUMIFS", 254, Criteria, true),
        ("COUNTIFS", 2, Range, true),
        ("COUNTIFS", 253, Criteria, true),
        ("IFS", 0, Test, false),
        ("IFS", 1, IfTrue, false),
        ("IFS", 2, Test, true),
        ("IFS", 253, IfTrue, true),
        ("SUBTOTAL", 0, FunctionNumber, false),
        ("SUBTOTAL", 1, Reference, false),
        ("SUBTOTAL", 2, Reference, true),
        ("SORTBY", 1, SortKey, false),
        ("SORTBY", 2, Order, true),
        ("SORTBY", 3, SortKey, true),
        ("AGGREGATE", 0, FunctionNumber, false),
        ("AGGREGATE", 1, Options, false),
        ("AGGREGATE", 2, Reference, false),
        ("AGGREGATE", 3, Reference, true),
        ("LET", 252, Calculation, false),
        ("LAMBDA", 253, Calculation, false),
        ("SWITCH", 253, DefaultValue, true),
    ] {
        assert_eq!(
            draft_parameter(name, i),
            (Some(role), Some(optional)),
            "{name} {i}"
        );
    }
    for (name, limit) in [
        ("SUM", 255),
        ("COUNTIFS", 254),
        ("CONCAT", 254),
        ("LET", 253),
        ("LAMBDA", 254),
        ("SWITCH", 254),
    ] {
        assert_eq!(draft_parameter(name, limit), (None, None), "{name}");
    }
    for (code, expected) in [
        ("14", Rank),
        ("15", Rank),
        ("16", Percentile),
        ("17", Quartile),
        ("18", Percentile),
        ("19", Quartile),
        ("1.4E1", Rank),
        ("19.0", Quartile),
    ] {
        let mut bar = FormulaBar::new(&format!("=AGGREGATE({code},6,")).unwrap();
        assert_eq!(bar.parameter_hint().unwrap().parameter, Some(Range));
        bar.insert("A1:A3,").unwrap();
        let hint = bar.parameter_hint().unwrap();
        assert_eq!(
            (hint.parameter, hint.optional),
            (Some(expected), Some(false))
        );
        bar.insert("1,").unwrap();
        assert_eq!(bar.parameter_hint().unwrap().parameter, None);
    }
}

#[test]
fn local_names_and_default_values_depend_on_the_enclosing_argument_count() {
    use Parameter::*;
    for (source, focus, name, argument, parameter, optional) in [
        ("=LET(x,1,y,SUM({1,2;3,4}),x+y)", "y,", "LET", 2, Name, true),
        (
            "=LET(x,1,y,SUM({1,2;3,4}),x+y)",
            "SUM(",
            "LET",
            3,
            Value,
            true,
        ),
        (
            "=LET(x,1,y,SUM({1,2;3,4}),x+y)",
            "x+y",
            "LET",
            4,
            Calculation,
            false,
        ),
        ("=LET(x,1,x+1)", "x+1", "LET", 2, Calculation, false),
        (
            "=LAMBDA(x,y,IF(x,y,{1,2}))(1,2)",
            "x,y",
            "LAMBDA",
            0,
            Name,
            true,
        ),
        (
            "=LAMBDA(x,y,IF(x,y,{1,2}))(1,2)",
            "y,IF",
            "LAMBDA",
            1,
            Name,
            true,
        ),
        (
            "=LAMBDA(x,y,IF(x,y,{1,2}))(1,2)",
            "IF(",
            "LAMBDA",
            2,
            Calculation,
            false,
        ),
        ("=LAMBDA(123)()", "123", "LAMBDA", 0, Calculation, false),
        ("=SWITCH(A1,1,2,3,4)", "3,4", "SWITCH", 3, CaseValue, true),
        ("=SWITCH(A1,1,2,3,4)", "4)", "SWITCH", 4, CaseResult, true),
        (
            r#"=SWITCH(A1,1,2,"形式,形势")"#,
            "形式",
            "SWITCH",
            3,
            DefaultValue,
            true,
        ),
        (
            r#"=IF(1,"形式",_xLfN._XlWs.SoRt(A1:B2,2,-1,0))"#,
            "-1",
            "_xLfN._XlWs.SoRt",
            2,
            Order,
            true,
        ),
        (
            r#"=IF(1,"形势",COM.MICROSOFT.LET(x,3,x+1))"#,
            "x+1",
            "COM.MICROSOFT.LET",
            2,
            Calculation,
            false,
        ),
    ] {
        let mut bar = FormulaBar::new(source).unwrap();
        let start = source.find(focus).unwrap();
        bar.select(start..start).unwrap();
        let hint = bar.parameter_hint().unwrap();
        assert_eq!(hint.function, name, "{source}");
        let offset = source.find(name).unwrap();
        assert_eq!(hint.bytes, offset..offset + name.len(), "{source}");
        assert_eq!(hint.argument, argument, "{source}");
        assert_eq!(
            (hint.parameter, hint.optional),
            (Some(parameter), Some(optional)),
            "{source}"
        );
        assert_eq!(bar.source(), source);
        assert_eq!(bar.selection(), start..start);
    }
    let mut bar = FormulaBar::new("=LET(x,1,").unwrap();
    let end = bar.selection().start;
    assert_eq!(
        bar.parameter_hint().unwrap().parameter,
        Some(NameOrCalculation)
    );
    bar.insert("x+1)").unwrap();
    bar.select(end..end).unwrap();
    assert_eq!(bar.parameter_hint().unwrap().parameter, Some(Calculation));
}

#[test]
fn formulas_follow_the_separators_of_a_region() {
    let german = Notation::of(Locale::DeDe);
    let spanish = Notation::of(Locale::EsEs);
    for (invariant, de, es) in [
        ("=ROUND(1.5,0)", "=ROUND(1,5;0)", "=ROUND(1,5;0)"),
        (
            "=SUM(.5,A1:B2,-2.5E3)",
            "=SUM(,5;A1:B2;-2,5E3)",
            "=SUM(,5;A1:B2;-2,5E3)",
        ),
        (
            r#"=MMULT({1.5,2;-3,4},{5;6})&"a,b;1.5""#,
            r#"=MMULT({1,5.2;-3.4};{5;6})&"a,b;1.5""#,
            r#"=MMULT({1,5\2;-3\4};{5;6})&"a,b;1.5""#,
        ),
        (
            "=AREAS((A1,$B$1:$C$3))",
            "=AREAS((A1;$B$1:$C$3))",
            "=AREAS((A1;$B$1:$C$3))",
        ),
        (
            "=STDEV.S('a,b;1.5'!A1,名.x)",
            "=STDEV.S('a,b;1.5'!A1;名.x)",
            "=STDEV.S('a,b;1.5'!A1;名.x)",
        ),
        (
            "=SUM(Sales[[#Headers],[#Data],[a,b]:['[x]],T[c,d])",
            "=SUM(Sales[[#Headers];[#Data];[a,b]:['[x]];T[c,d])",
            "=SUM(Sales[[#Headers];[#Data];[a,b]:['[x]];T[c,d])",
        ),
        (
            "={TRUE,#N/A,\"x\";1,2.5,#DIV/0!}",
            "={TRUE.#N/A.\"x\";1.2,5.#DIV/0!}",
            "={TRUE\\#N/A\\\"x\";1\\2,5\\#DIV/0!}",
        ),
        ("=MAX({.5,.25})", "=MAX({,5.,25})", "=MAX({,5\\,25})"),
        (
            "{=SUM(A1:A3*1.5,2)}",
            "{=SUM(A1:A3*1,5;2)}",
            "{=SUM(A1:A3*1,5;2)}",
        ),
    ] {
        assert!(parse(invariant).is_ok(), "{invariant}");
        for (notation, local) in [(german, de), (spanish, es)] {
            assert_eq!(notation.show(invariant).as_deref(), Ok(local));
            assert_eq!(notation.read(local).as_deref(), Ok(invariant));
        }
        for locale in [Locale::EnUs, Locale::ZhCn] {
            let notation = Notation::of(locale);
            assert_eq!(notation.show(invariant).as_deref(), Ok(invariant));
            assert_eq!(notation.read(invariant).as_deref(), Ok(invariant));
        }
    }
    for (local, at) in [
        ("=SUM(A1,B1)", 7),
        ("=SUM(A1,5)", 7),
        ("=SUM($A$1,5)", 9),
        ("=ROUND(1.5;0)", 8),
        ("=SUM(1,5,2)", 8),
        ("=SUM(Sales[[#Data],[a]])", 18),
    ] {
        assert_eq!(german.read(local).unwrap_err().bytes, at..at + 1, "{local}");
    }
    assert_eq!(Notation::new(',', ';', '.'), Some(german));
    assert_eq!(Notation::new(',', ',', '.'), None);
    assert_eq!(Notation::new('.', ';', '.'), None);
    assert_eq!(Notation::new('.', '(', ','), None);
}

#[test]
fn a_draft_with_a_decimal_comma_commits_the_invariant_formula() {
    let mut bar =
        FormulaBar::with_notation("=_xlfn.NORM.DIST(1.5,2,3,TRUE)", Notation::of(Locale::DeDe))
            .unwrap();
    assert_eq!(bar.source(), "=NORM.DIST(1,5;2;3;TRUE)");
    assert_eq!(bar.commit().unwrap().source(), "=NORM.DIST(1.5,2,3,TRUE)");
    bar.select(14..14).unwrap();
    assert_eq!(bar.parameter_hint().unwrap().argument, 0);
    bar.select(16..16).unwrap();
    assert_eq!(bar.parameter_hint().unwrap().argument, 1);
    bar.replace(11..14, "$A$1;2,5").unwrap();
    assert_eq!(bar.highlights().len(), 1);
    assert_eq!(
        bar.commit().unwrap().source(),
        "=NORM.DIST($A$1,2.5,2,3,TRUE)"
    );
    bar.replace(15..16, ",").unwrap();
    assert_eq!(bar.commit().unwrap_err().bytes, 15..16);
    bar.cancel();
    assert_eq!(bar.source(), "=NORM.DIST(1,5;2;3;TRUE)");
}
