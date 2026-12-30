use super::*;
use crate::{Conformance, FileFormat, Package};
use eoc_model::{CalculatedValue, CellValue};
use eoc_table::format::{DateSystem, Locale, display};

fn code(records: &mut Vec<u8>, id: u16, mask: &str) {
    let mut bytes = id.to_le_bytes().to_vec();
    bytes.extend((mask.encode_utf16().count() as u16).to_le_bytes());
    bytes.push(u8::from(!mask.is_ascii()));
    if mask.is_ascii() {
        bytes.extend(mask.as_bytes());
    } else {
        bytes.extend(unicode(mask));
    }
    record(records, 0x041e, &bytes);
}

fn formats(codes: &[(u16, &str)], ids: &[u16]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for &(id, mask) in codes {
        code(&mut bytes, id, mask);
    }
    for _ in 1..15 {
        let mut style = [0; 20];
        style[4] = 0xf5;
        style[5] = 0xff;
        record(&mut bytes, 0x00e0, &style);
    }
    for &id in ids {
        let mut xf = [0; 20];
        xf[2..4].copy_from_slice(&id.to_le_bytes());
        xf[4] = 1;
        xf[9] = 4;
        record(&mut bytes, 0x00e0, &xf);
    }
    bytes
}

fn number(rows: &mut Vec<u8>, r: u16, c: u16, xf: u16, n: f64) {
    let offset = rows.len() + 8;
    cell(rows, 0x0203, r, c, &n.to_le_bytes());
    rows[offset..offset + 2].copy_from_slice(&xf.to_le_bytes());
}

#[test]
fn individual_then_row_then_column_then_default_xf_is_applied_only_to_present_cells() -> Result<()>
{
    let globals = formats(&[(164, "0.000")], &[2, 9, 14, 164, 0]);
    let mut tab = bof(WORKSHEET);
    record(&mut tab, WS_BOOL, &[0xc1, 4]);
    record(&mut tab, 0x007d, &[0, 0, 1, 0, 0, 8, 16, 0, 0, 0, 0, 0]);
    record(&mut tab, 0x0200, &dimensions((0, 0), (3, 4)));
    record(
        &mut tab,
        0x0208,
        &[0, 0, 0, 0, 4, 0, 0x2c, 1, 0, 0, 0, 0, 0x80, 1, 17, 0],
    );
    number(&mut tab, 0, 0, 0, 60.);
    number(&mut tab, 0, 1, 18, 0.125);
    number(&mut tab, 0, 2, 19, 0.);
    number(&mut tab, 1, 0, 0, 0.5);
    number(&mut tab, 1, 2, 0, 1.);
    record(&mut tab, EOF, &[]);
    let file = source(&[("Data", 0, tab)], &globals)?;
    let book = workbook(&file)?;
    let sheet = &book.sheets[0].2;
    assert_eq!(sheet.cells().count(), 5);
    assert_eq!(
        sheet.number_formats().collect::<Vec<_>>(),
        [
            ((0, 0), "m/d/yyyy"),
            ((0, 1), "0.000"),
            ((1, 0), "0%"),
            ((1, 2), "0.00"),
        ]
    );
    assert_eq!(sheet.value(0, 0), CellValue::Number(60.0));
    let shown = display(
        &CalculatedValue::Number(60.),
        sheet.number_format(0, 0).unwrap(),
        Locale::EnUs,
        DateSystem::Excel1900,
    )
    .unwrap();
    assert_eq!(shown, "2/29/1900");
    let raw = read(&file, "Data")?;
    assert_eq!(raw.number_formats().count(), 0);
    assert_eq!(text(&raw, 0, 0), "60");
    Ok(())
}

#[test]
fn unicode_currency_formula_and_typed_formats_survive_both_xlsx_profiles() -> Result<()> {
    let mask = r##""€"#,##0.00;[Red]("€"#,##0.00);"-";@"##;
    let globals = formats(&[(5, mask), (392, "0.000%")], &[0, 5, 392, 11]);
    let mut rows = Vec::new();
    number(&mut rows, 0, 0, 16, 1234.5);
    let offset = rows.len() + 8;
    formula(&mut rows, 0, 3f64.to_le_bytes(), &[0x1e, 3, 0]);
    rows[offset..offset + 2].copy_from_slice(&17_u16.to_le_bytes());
    record(
        &mut rows,
        0x00bd,
        &[2, 0, 0, 0, 18, 0, 6, 0, 0, 0, 17, 0, 10, 0, 0, 0, 1, 0],
    );
    let file = source(&[("Data", 0, plain(&rows))], &globals)?;
    let (source, doc) = Package::open(&file)?;
    let opened = doc.snapshot()?;
    let check = |table: &Table| {
        assert_eq!(
            table.number_formats().collect::<Vec<_>>(),
            [
                ((0, 0), mask),
                ((1, 0), "0.000%"),
                ((2, 0), "0.00E+00"),
                ((2, 1), "0.000%"),
            ]
        );
        assert_eq!(table.formula(1, 0), Some("=3"));
        assert_eq!(table.value(0, 0), CellValue::Number(1234.5));
        assert_eq!(table.value(2, 0), CellValue::Number(1.));
        assert_eq!(table.value(2, 1), CellValue::Number(2.));
    };
    check(eoc_table::workbook::table(
        opened.model(),
        opened.model().order()[0],
    )?);
    for class in [Conformance::Strict, Conformance::Transitional] {
        let plan = source.plan_conversion(&opened, FileFormat::Xlsx(class))?;
        assert_eq!(plan.encode(), Err(Error::ConfirmationRequired));
        let (_, saved) = Package::open(&plan.encode_confirmed()?)?;
        let saved = saved.snapshot()?;
        check(eoc_table::workbook::table(
            saved.model(),
            saved.model().order()[0],
        )?);
    }
    Ok(())
}

#[test]
fn blank_format_anchors_do_not_materialize_covered_coordinates() -> Result<()> {
    let globals = formats(&[(23, "0.000%")], &[0, 23, 2]);
    let mut rows = Vec::new();
    record(&mut rows, 0x00be, &[0, 0, 0, 0, 16, 0, 17, 0, 17, 0, 2, 0]);
    let sheet = worksheet_with_merges(
        &dimensions((0, 0), (1, 3)),
        &rows,
        &[&[1, 0, 0, 0, 0, 0, 0, 0, 1, 0]],
    );
    let data = workbook(&source(&[("Data", 0, sheet)], &globals)?)?;
    let sheet = &data.sheets[0].2;
    assert_eq!(
        sheet.number_formats().collect::<Vec<_>>(),
        [((0, 0), "0.000%"), ((0, 2), "0.00")]
    );
    assert_eq!(sheet.value(0, 0), CellValue::Blank);
    assert_eq!(sheet.cell(0, 0).unwrap().column_span, 2);
    assert_eq!(sheet.cell(0, 1), None);
    Ok(())
}

#[test]
fn missing_custom_formats_fail_but_unknown_regional_ids_are_not_guessed() -> Result<()> {
    let mut rows = Vec::new();
    number(&mut rows, 0, 0, 16, 1.);
    let open = |globals: &[u8]| workbook(&source(&[("Data", 0, plain(&rows))], globals)?);
    for invalid in [
        formats(&[], &[0, 164]),
        formats(&[], &[0, 393]),
        formats(&[(164, "0"), (164, "0")], &[0, 164]),
        formats(&[(164, "")], &[0, 164]),
        formats(&[(1, "0.0")], &[0, 1]),
        formats(&[(393, "0.0")], &[0, 393]),
        formats(&[(164, &"0".repeat(256))], &[0, 164]),
    ] {
        assert_eq!(open(&invalid).unwrap_err(), Error::InvalidPackage);
    }
    let mask = "0".repeat(255);
    assert_eq!(
        open(&formats(&[(164, &mask)], &[0, 164])).unwrap_err(),
        Error::Unrepresentable
    );
    let regional = open(&formats(&[], &[0, 27]))?;
    assert_eq!(regional.sheets[0].2.value(0, 0), CellValue::Number(1.));
    assert_eq!(regional.sheets[0].2.number_format(0, 0), None);
    Ok(())
}
