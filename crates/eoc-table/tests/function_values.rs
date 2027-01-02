//! Functions named as values, from entry to result.
use eoc_model::{CalculatedValue as Value, CellAddress, CellValue, ModelError};
use eoc_table::{
    edit::set_value,
    eval::{Context, evaluate, volatile},
    formula::{from_excel_formula, parse, to_excel_formula},
    workbook::{define_name, new_workbook, table},
};

#[test]
fn an_entered_function_name_is_marked_unless_it_is_defined() -> Result<(), ModelError> {
    let doc = new_workbook()?;
    let before = doc.snapshot()?;
    let id = before.model().order()[0];
    let at = |row| CellAddress {
        table: id,
        row,
        column: 0,
    };
    let cases = [
        ("=LET(f,SUM,f(1,2))", "=LET(f,_xleta.SUM,f(1,2))", 3.0),
        ("=LET(SUM,5,SUM+SUM(1,2))", "=LET(SUM,5,SUM+SUM(1,2))", 8.0),
        ("=TYPE(SUM)", "=TYPE(_xleta.SUM)", 128.0),
        ("=RATE*2", "=RATE*2", 14.0),
        ("=SUM(MAP({1,-2},ABS))", "=SUM(MAP({1,-2},ABS))", 3.0),
        ("=LET(f,IF,f(1,4,1/0))", "=LET(f,_xleta.IF,f(1,4,1/0))", 4.0),
    ];
    let after = doc.edit(before.version(), |tx| {
        define_name(tx, None, "Rate", "=7")?;
        for (row, (entered, ..)) in cases.iter().enumerate() {
            set_value(tx, at(row as u32), CellValue::Formula((*entered).into()))?;
        }
        Ok(())
    })?;
    let model = after.model();
    let context = Context {
        now: 45_123.75,
        seed: 57,
        cell_limit: 64,
    };
    for (row, (entered, kept, expected)) in cases.into_iter().enumerate() {
        let source = table(model, id)?.formula(row as u32, 0).unwrap();
        assert_eq!(source, kept);
        assert_eq!(from_excel_formula(source).unwrap(), entered);
        let formula = parse(source).unwrap();
        let output = evaluate(
            &formula,
            at(row as u32),
            model,
            &context,
            |_| panic!("{entered}"),
            |_| None,
            |_| panic!("{entered}"),
        )
        .unwrap();
        assert_eq!(output.values, [Value::Number(expected)], "{entered}");
    }
    assert_eq!(
        to_excel_formula("=LET(f,_xleta.SUM,f(1,2))").unwrap(),
        "=_xlfn.LET(_xlpm.f,_xleta.SUM,_xlpm.f(1,2))"
    );
    let named = parse("=LET(f,_xleta.RAND,f())").unwrap();
    assert!(volatile(&named, at(0), model));
    Ok(())
}
