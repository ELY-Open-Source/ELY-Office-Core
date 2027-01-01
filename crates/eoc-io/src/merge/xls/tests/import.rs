use super::*;
use eoc_model::{CellDirection, CellValue, EMU_PER_TWIP, GridPanes, SheetVisibility::*};

fn load(rows: &[u8]) -> Result<Table> {
    let file = source(&[("Data", 0, plain(rows))], &[])?;
    Ok(workbook(&file)?.sheets.remove(0).2)
}

#[test]
fn bound_sheet_order_visibility_and_empty_tabs_are_independent_of_storage_order() -> Result<()> {
    let mut first = Vec::new();
    let mut second = Vec::new();
    cell(&mut first, 0x0203, 0, 0, &1f64.to_le_bytes());
    cell(&mut second, 0x0203, 0, 0, &2f64.to_le_bytes());
    let mut stream = book(
        &[
            ("形式", 2, plain(&second)),
            ("Data", 0, plain(&first)),
            ("B", 1, worksheet(&dimensions((0, 0), (0, 0)), &[])),
        ],
        &[],
    );
    let offsets: Vec<_> = stream
        .windows(2)
        .enumerate()
        .filter_map(|(i, code)| (code == [0x85, 0]).then_some(i + 4))
        .collect();
    assert_eq!(offsets.len(), 3);
    let a = dword(&stream, offsets[0])?;
    let b = dword(&stream, offsets[1])?;
    stream[offsets[0]..offsets[0] + 4].copy_from_slice(&b.to_le_bytes());
    stream[offsets[1]..offsets[1] + 4].copy_from_slice(&a.to_le_bytes());
    let file = ole("Workbook", &stream)?;
    let book = workbook(&file)?;
    let tabs: Vec<_> = book
        .sheets
        .iter()
        .map(|(name, state, _)| (name.as_str(), *state))
        .collect();
    assert_eq!(
        tabs,
        [("形式", VeryHidden), ("Data", Visible), ("B", Hidden)]
    );
    assert_eq!(book.sheets[0].2.value(0, 0), CellValue::Number(1.0));
    assert_eq!(book.sheets[1].2.value(0, 0), CellValue::Number(2.0));
    assert_eq!(book.sheets[2].2.allocated_blocks(), 0);
    for (_, _, sheet) in &book.sheets {
        assert_eq!((sheet.rows(), sheet.columns()), (1_048_576, 16_384));
    }
    assert_eq!(read(&file, "形式"), Err(Error::InvalidRange));
    assert_eq!(read(&file, "B"), Err(Error::InvalidRange));
    let data = read(&file, "Data")?;
    assert_eq!((data.rows(), data.columns()), (5, 8));
    assert_eq!(text(&data, 0, 0), "2");
    let invisible = source(&[("A", 1, plain(&[])), ("B", 2, plain(&[]))], &[])?;
    assert_eq!(workbook(&invisible).unwrap_err(), Error::InvalidPackage);
    Ok(())
}

#[test]
fn full_import_preserves_typed_literals_and_sparse_extremes() -> Result<()> {
    let mut rows = Vec::new();
    cell(&mut rows, 0x0204, 0, 0, &[2, 0, 0, b'=', b'1']);
    cell(&mut rows, 0x0204, 0, 1, &[0, 0, 0]);
    cell(&mut rows, 0x0201, 0, 2, &[]);
    cell(&mut rows, 0x0205, 0, 3, &[0, 0]);
    cell(&mut rows, 0x0205, 0, 4, &[1, 0]);
    cell(
        &mut rows,
        0x027e,
        0,
        5,
        &((-1234i32 << 2) | 3).to_le_bytes(),
    );
    cell(&mut rows, 0x00fd, 0, 6, &0u32.to_le_bytes());
    let errors = [
        (0, "#NULL!"),
        (7, "#DIV/0!"),
        (15, "#VALUE!"),
        (23, "#REF!"),
        (29, "#NAME?"),
        (36, "#NUM!"),
        (42, "#N/A"),
    ];
    for (index, &(code, _)) in errors.iter().enumerate() {
        cell(&mut rows, 0x0205, 1, index as u16, &[code, 1]);
    }
    cell(&mut rows, 0x0203, u16::MAX, 255, &12000f64.to_le_bytes());
    let mut globals = Vec::new();
    record(&mut globals, SST, &[1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, b'A']);
    let input = worksheet(&dimensions((0, 0), (65536, 256)), &rows);
    let file = source(&[("Data", 0, input)], &globals)?;
    let result = workbook(&file)?;
    let t = &result.sheets[0].2;
    assert_eq!(t.value(0, 0), CellValue::Text("=1".into()));
    assert_eq!(t.value(0, 1), CellValue::Text(String::new()));
    assert_eq!(t.value(0, 2), CellValue::Blank);
    assert_eq!(t.value(0, 3), CellValue::Boolean(false));
    assert_eq!(t.value(0, 4), CellValue::Boolean(true));
    assert_eq!(t.value(0, 5), CellValue::Number(-12.34));
    assert_eq!(t.value(0, 6), CellValue::Text("A".into()));
    for (index, &(_, name)) in errors.iter().enumerate() {
        assert_eq!(t.value(1, index as u32), CellValue::Error(name.into()));
    }
    assert_eq!(t.value(65535, 255), CellValue::Number(12000.0));
    assert_eq!(t.allocated_blocks(), 2);
    assert_eq!(read(&file, "Data"), Err(Error::Unrepresentable));
    Ok(())
}

#[test]
fn typed_merge_anchors_keep_numbers_and_expressions_without_flattening_covered_values() -> Result<()>
{
    let mut rows = Vec::new();
    cell(&mut rows, 0x0203, 0, 0, &12f64.to_le_bytes());
    cell(&mut rows, 0x0201, 0, 1, &[]);
    formula(&mut rows, 2, 9f64.to_le_bytes(), &[0x1e, 2, 0]);
    let file = |rows: &[u8]| {
        source(
            &[(
                "Data",
                0,
                worksheet_with_merges(
                    &dimensions((0, 0), (4, 4)),
                    rows,
                    &[&ranges(&[[0, 0, 0, 1], [1, 2, 2, 3], [3, 3, 0, 255]])],
                ),
            )],
            &[],
        )
    };
    let original = file(&rows)?;
    let result = workbook(&original)?;
    let table = &result.sheets[0].2;
    assert_eq!(table.value(0, 0), CellValue::Number(12.0));
    assert_eq!(table.value(1, 2), CellValue::Formula("=2".into()));
    assert_eq!(table.value(3, 0), CellValue::Blank);
    assert_eq!(table.cell(3, 0).unwrap().column_span, 256);
    assert_eq!(table.cell(1, 2).unwrap().row_span, 2);
    assert!(!table.is_anchor(2, 3));
    assert_eq!(read(&original, "Data"), Err(Error::Unrepresentable));
    cell(&mut rows, 0x0205, 2, 3, &[1, 0]);
    assert_eq!(workbook(&file(&rows)?).unwrap_err(), Error::Unrepresentable);
    Ok(())
}

#[test]
fn stored_formulas_survive_stale_caches_precedence_errors_and_escaped_strings() -> Result<()> {
    let mut rows = Vec::new();
    record(&mut rows, 0x005e, &[0, 0]);
    formula(
        &mut rows,
        0,
        12000f64.to_le_bytes(),
        &[0x44, 0, 0, 0, 0xc0, 0x1e, 2, 0, 3, 0x1e, 3, 0, 5],
    );
    formula(&mut rows, 1, special(2, 7), &[0x1e, 1, 0, 0x1e, 0, 0, 6]);
    formula(&mut rows, 2, special(0, 0), &[0x17, 3, 0, b'A', b'"', b'B']);
    record(&mut rows, 0x0207, &[1, 0, 0, b'1']);
    formula(&mut rows, 3, special(1, 1), &[0x1d, 1]);
    formula(
        &mut rows,
        4,
        1f64.to_le_bytes(),
        &[0x25, 0, 0, 3, 0, 0, 0, 1, 0xc0, 0x19, 0x10, 0, 0],
    );
    formula(
        &mut rows,
        5,
        3f64.to_le_bytes(),
        &[0x44, 0, 0, 0, 0x40, 0x44, 1, 0, 1, 0x80, 0x42, 2, 4, 0],
    );
    formula(
        &mut rows,
        6,
        0f64.to_le_bytes(),
        &[0x1e, 2, 0, 0x13, 0x41, 24, 0],
    );
    formula(
        &mut rows,
        7,
        1f64.to_le_bytes(),
        &[
            0x1d, 1, 0x19, 2, 7, 0, 0x1e, 1, 0, 0x19, 8, 10, 0, 0x1e, 2, 0, 0x19, 8, 3, 0, 0x42, 3,
            1, 0,
        ],
    );
    let table = load(&rows)?;
    let expected = [
        "=(A1+2)*3",
        "=1/0",
        "=\"A\"\"B\"",
        "=TRUE",
        "=SUM($A$1:B4)",
        "=SUM(A$1,$B2)",
        "=ABS(-2)",
        "=IF(TRUE,1,2)",
    ];
    for (col, source) in expected.into_iter().enumerate() {
        assert_eq!(table.formula(1, col as u32), Some(source));
    }
    assert_eq!(one(&rows, &[]), Err(Error::Unrepresentable));
    Ok(())
}

fn shared(rows: &mut Vec<u8>, row: u16, anchor: u16) {
    let mut input = 9f64.to_le_bytes().to_vec();
    input.extend([8, 0, 0, 0, 0, 0, 5, 0, 1]);
    input.extend(anchor.to_le_bytes());
    input.extend([1, 0]);
    cell(rows, 0x0006, row, 1, &input);
}

#[test]
fn shared_formulas_expand_relative_parts_from_each_owning_cell() -> Result<()> {
    let mut rows = Vec::new();
    shared(&mut rows, 1, 1);
    let mut definition = vec![1, 0, 2, 0, 1, 1, 0, 2, 11, 0];
    definition.extend([0x4c, 0xff, 0xff, 0xff, 0xff, 0x4c, 0, 0, 0, 0x80, 3]);
    record(&mut rows, 0x04bc, &definition);
    assert_eq!(load(&rows).unwrap_err(), Error::InvalidPackage);
    let mut bad = rows.clone();
    shared(&mut bad, 3, 1);
    assert_eq!(load(&bad).unwrap_err(), Error::InvalidPackage);
    shared(&mut rows, 2, 1);
    let table = load(&rows)?;
    assert_eq!(table.formula(1, 1), Some("=A1+$A2"));
    assert_eq!(table.formula(2, 1), Some("=A2+$A3"));
    assert_eq!(text(&one(&rows, &[])?, 1, 1), "9");
    Ok(())
}

fn define(data: &mut Vec<u8>, scope: u16, name: &[u8], builtin: bool, tokens: &[u8]) {
    let mut record_data = vec![if builtin { 32 } else { 0 }, 0, 0, name.len() as u8];
    record_data.extend((tokens.len() as u16).to_le_bytes());
    record_data.extend([0, 0]);
    record_data.extend(scope.to_le_bytes());
    record_data.extend([0, 0, 0, 0, 0]);
    record_data.extend(name);
    record_data.extend(tokens);
    record(data, 0x0018, &record_data);
}

#[test]
fn local_and_global_names_resolve_sheet_indices_with_quotes() -> Result<()> {
    let mut links = Vec::new();
    record(&mut links, 0x01ae, &[2, 0, 1, 4]);
    record(&mut links, 0x0017, &[1, 0, 0, 0, 1, 0, 1, 0]);
    define(&mut links, 0, b"ABC", false, &[0x3a, 0, 0, 0, 0, 1, 0]);
    define(&mut links, 2, b"_A", false, &[0x1e, 3, 0]);
    define(
        &mut links,
        2,
        &[6],
        true,
        &[0x3b, 0, 0, 0, 0, 1, 0, 0, 0, 2, 0],
    );
    let mut rows = Vec::new();
    formula(
        &mut rows,
        0,
        1f64.to_le_bytes(),
        &[0x5a, 0, 0, 2, 0, 0, 0x80],
    );
    formula(
        &mut rows,
        1,
        1f64.to_le_bytes(),
        &[0x43, 1, 0, 0, 0, 0x43, 2, 0, 0, 0, 3],
    );
    let sheets = [("Data", 0, plain(&rows)), ("A'B", 1, plain(&[]))];
    let book = workbook(&source(&sheets, &links)?)?;
    assert_eq!(book.sheets[0].2.formula(1, 0), Some("='A''B'!$A3"));
    assert_eq!(book.sheets[0].2.formula(1, 1), Some("=ABC+'A''B'!_A"));
    assert_eq!(
        book.names,
        [
            (None, "ABC".into(), "='A''B'!$B$1".into()),
            (Some(1), "_A".into(), "=3".into()),
            (
                Some(1),
                "_xlnm.Print_Area".into(),
                "='A''B'!$A$1:$C$2".into()
            ),
        ]
    );
    define(&mut links, 2, b"_a", false, &[0x1e, 1, 0]);
    assert_eq!(
        workbook(&source(&sheets, &links)?).unwrap_err(),
        Error::InvalidPackage
    );
    Ok(())
}

#[test]
fn row_column_flags_and_window_panes_use_typed_units() -> Result<()> {
    let mut globals = Vec::new();
    for _ in 1..15 {
        record(&mut globals, 0x00e0, &[0; 20]);
    }
    let mut xf = [0; 20];
    xf[4] = 2;
    xf[6] = 8;
    xf[8] = 0x80;
    record(&mut globals, 0x00e0, &xf);
    for frozen in [false, true] {
        let mut tab = bof(WORKSHEET);
        record(&mut tab, WS_BOOL, &[0xc1, 4]);
        record(&mut tab, 0x0225, &[0, 0, 0x2c, 1]);
        record(&mut tab, 0x0055, &[8, 0]);
        record(&mut tab, 0x007d, &[1, 0, 2, 0, 0, 10, 0, 0, 1, 1, 0, 0]);
        record(&mut tab, 0x0200, &dimensions((0, 0), (3, 3)));
        record(
            &mut tab,
            0x0208,
            &[0, 0, 0, 0, 1, 0, 0x90, 1, 0, 0, 0, 0, 0x21, 1, 0, 0],
        );
        record(
            &mut tab,
            0x0208,
            &[1, 0, 0, 0, 0, 0, 0x2c, 1, 0, 0, 0, 0, 0x10, 1, 0, 0],
        );
        let mut number = vec![0, 0, 0, 0, 15, 0];
        number.extend(4f64.to_le_bytes());
        record(&mut tab, 0x0203, &number);
        let mut window = [0; 18];
        window[0] = 0x40 | if frozen { 8 } else { 0 };
        record(&mut tab, 0x023e, &window);
        record(&mut tab, 0x0041, &[2, 0, 1, 0, 1, 0, 2, 0, 0, 0]);
        record(&mut tab, EOF, &[]);
        let book = workbook(&source(&[("Data", 0, tab)], &globals)?)?;
        let grid = book.sheets[0].2.grid().unwrap();
        let unit = EMU_PER_TWIP as u64;
        let panes = if frozen {
            GridPanes::Frozen {
                rows: 1,
                columns: 2,
            }
        } else {
            GridPanes::Split {
                x_emu: 2 * unit,
                y_emu: unit,
            }
        };
        assert_eq!(grid.panes(), panes);
        assert!(grid.rtl);
        assert!(grid.rows.is_hidden(0));
        assert_eq!(grid.rows.size(0), Some(400 * unit));
        assert_eq!(grid.rows.size(2), Some(300 * unit));
        assert_eq!(grid.rows.groups().collect::<Vec<_>>(), [(0..1, true)]);
        assert_eq!(grid.columns.size(2), Some(crate::sheet::column_emu(10.0)?));
        assert!(grid.columns.is_hidden(2));
        assert_eq!(grid.columns.groups().collect::<Vec<_>>(), [(1..3, false)]);
        assert!(!grid.is_locked(0, 0) && grid.is_concealed(0, 0));
        assert!(grid.is_wrapped(0, 0));
        assert_eq!(grid.direction(0, 0), CellDirection::RightToLeft);
    }
    Ok(())
}

#[test]
fn unsupported_expressions_external_sources_and_protection_never_fall_back_to_cache() -> Result<()>
{
    for (tokens, expected) in [
        (&[0x1e, 0][..], Error::InvalidPackage),
        (&[0x1e, 0, 0, 0x03], Error::InvalidPackage),
        (&[0x44, 0, 0, 0, 1], Error::InvalidPackage),
        (&[0x1c, 0xff], Error::InvalidPackage),
        (&[0x5a, 0, 0, 0, 0, 0, 0], Error::InvalidPackage),
        (&[0x01, 0, 0, 0, 0], Error::Unsupported),
        (&[0x42, 1, 0xff, 0], Error::Unsupported),
    ] {
        let mut rows = Vec::new();
        formula(&mut rows, 0, 9f64.to_le_bytes(), tokens);
        assert_eq!(load(&rows).unwrap_err(), expected);
        assert_eq!(text(&one(&rows, &[])?, 1, 0), "9");
    }
    let mut external = Vec::new();
    record(&mut external, 0x01ae, &[1, 0, 2, 0, 0, b'A', b'B']);
    let info = source(&[("Data", 0, plain(&[]))], &external)?;
    assert_eq!(workbook(&info).unwrap_err(), Error::Unsupported);
    for level in [true, false] {
        let mut protection = Vec::new();
        record(&mut protection, 0x0012, &[1, 0]);
        let data = if level {
            source(&[("Data", 0, plain(&[]))], &protection)?
        } else {
            source(&[("Data", 0, plain(&protection))], &[])?
        };
        assert_eq!(workbook(&data).unwrap_err(), Error::ProtectionRequired);
    }
    let mut chart = bof(CHART);
    record(&mut chart, EOF, &[]);
    let data = source(&[("Data", 0, plain(&[])), ("A", 0x200, chart)], &[])?;
    assert_eq!(workbook(&data).unwrap_err(), Error::Unsupported);
    assert!(read(&data, "Data").is_ok());
    Ok(())
}

#[test]
fn imported_workbook_converts_with_types_names_and_merge_anchors() -> Result<()> {
    use crate::{
        Conformance, ConversionEffect, ConversionSubject, FileFormat, ImportFormat, Input, Package,
    };
    let mut globals = Vec::new();
    define(&mut globals, 1, b"ABC", false, &[0x1e, 3, 0]);
    let mut rows = Vec::new();
    cell(&mut rows, 0x0203, 0, 0, &1f64.to_le_bytes());
    cell(&mut rows, 0x0205, 0, 1, &[0, 0]);
    cell(&mut rows, 0x0205, 0, 2, &[0x07, 1]);
    cell(&mut rows, 0x0204, 0, 3, &[2, 0, 0, b'=', b'1']);
    formula(
        &mut rows,
        0,
        2f64.to_le_bytes(),
        &[0x1e, 1, 0, 0x1e, 1, 0, 3],
    );
    let bounds = dimensions((0, 0), (5, 8));
    let tab = worksheet_with_merges(&bounds, &rows, &[&[1, 0, 0, 0, 1, 0, 3, 0, 4, 0]]);
    let file = source(&[("Data", 0, tab), ("B", 2, plain(&[]))], &globals)?;
    let (package, document) = Package::open(&file)?;
    assert_eq!(package.input(), Input::Import(ImportFormat::Xls));
    let original = document.snapshot()?;
    for class in [Conformance::Strict, Conformance::Transitional] {
        let target = FileFormat::Xlsx(class);
        let plan = package.plan_conversion(&original, target)?;
        assert!(
            plan.differences()
                .iter()
                .any(|d| d.subject == ConversionSubject::Part("Workbook".into())
                    && d.effect == ConversionEffect::LoseEditability)
        );
        assert_eq!(plan.encode(), Err(Error::ConfirmationRequired));
        let (out, book) = Package::open(&plan.encode_confirmed()?)?;
        assert_eq!(out.input(), Input::Document(target));
        let saved = book.snapshot()?;
        let model = saved.model();
        let ids = model.order();
        assert_eq!(ids.len(), 2);
        assert_eq!(model.sheet(ids[0]).unwrap().name, "Data");
        assert_eq!(model.sheet(ids[1]).unwrap().visibility, VeryHidden);
        assert_eq!(
            model.defined_name(Some(ids[0]), "ABC").unwrap().formula,
            "=3"
        );
        let sheet = eoc_table::workbook::table(model, ids[0])?;
        assert_eq!(sheet.value(0, 0), CellValue::Number(1.0));
        assert_eq!(sheet.value(0, 1), CellValue::Boolean(false));
        assert_eq!(sheet.value(0, 2), CellValue::Error("#DIV/0!".into()));
        assert_eq!(sheet.value(0, 3), CellValue::Text("=1".into()));
        assert_eq!(sheet.formula(1, 0), Some("=1+1"));
        let anchor = sheet.cell(0, 3).unwrap();
        assert_eq!((anchor.row_span, anchor.column_span), (2, 2));
    }
    Ok(())
}
