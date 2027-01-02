use super::*;
use eoc::model::{CellAddress, CellValue, WORKSHEET_COLUMNS, WORKSHEET_ROWS};
use eoc::table::{edit, workbook};

const NS: &str = "urn:oasis:names:tc:opendocument:xmlns:datastyle:1.0";
const STYLE: &str = "urn:oasis:names:tc:opendocument:xmlns:style:1.0";
const FILE: &str = "content.xml";
const ORDINARY: [&str; 12] = [
    "#,##0.00",
    "$#,##0.00",
    "0.0%",
    "0.00E+00",
    "# ?/8",
    "yyyy-mm-dd",
    "hh:mm:ss",
    "[h]:mm:ss",
    "m/d/yyyy h:mm AM/PM",
    "@",
    r#"[Red]0.00" & kg""#,
    "#,##0.00",
];

fn versions() -> impl Iterator<Item = FileFormat> {
    formats().filter(|f| matches!(f, Ods(_)))
}

fn address(table: ObjectId, column: u32) -> CellAddress {
    CellAddress {
        table,
        row: 0,
        column,
    }
}

fn formatted(format: FileFormat, codes: &[&str]) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(format)?;
    let doc = session.document(id)?;
    let initial = doc.snapshot()?;
    let sheet = initial.model().order()[0];
    let edited = doc.edit(initial.version(), |tx| {
        for (i, &code) in codes.iter().enumerate() {
            let at = address(sheet, i as u32);
            edit::set_value(tx, at, CellValue::Number(45_900.25))?;
            edit::set_number_format(tx, at, Some(code.into()))?;
        }
        Ok(())
    })?;
    session.encode(&edited, SaveTarget::NewFile)
}

fn verify_codes(data: &[u8], codes: &[&str]) -> Result<()> {
    let (_, doc) = Package::open(data)?;
    let snapshot = doc.snapshot()?;
    let table = workbook::table(snapshot.model(), snapshot.model().order()[0])?;
    assert_eq!(table.number_formats().count(), codes.len());
    for (i, &code) in codes.iter().enumerate() {
        assert_eq!(table.number_format(0, i as u32), Some(code));
        assert_eq!(table.value(0, i as u32), CellValue::Number(45_900.25));
    }
    Ok(())
}

#[test]
fn ods_styles_use_real_number_elements_and_format_the_last_cell_without_dense_expansion()
-> Result<()> {
    for format in versions() {
        let data = formatted(format, &ORDINARY)?;
        verify_codes(&data, &ORDINARY)?;
        let xml = part(&data, FILE)?;
        let tree = roxmltree::Document::parse(&xml).map_err(|_| Error::InvalidXml)?;
        let count = |tag: &str| {
            tree.descendants()
                .filter(|n| n.has_tag_name((NS, tag)))
                .count()
        };
        for tag in [
            "currency-style",
            "currency-symbol",
            "percentage-style",
            "scientific-number",
            "fraction",
            "text-content",
            "am-pm",
        ] {
            assert_eq!(count(tag), 1, "{tag}");
        }
        assert_eq!(count("number-style"), 4);
        assert_eq!(count("date-style"), 2);
        assert_eq!(count("time-style"), 2);
        assert!(xml.contains(r#"number:truncate-on-overflow="false""#));
        assert!(xml.contains(r#"number:denominator-value="8""#));
        let mut session = Session::default();
        let id = session.open_bytes(&data)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let sheet = before.model().order()[0];
        let far = CellAddress {
            table: sheet,
            row: WORKSHEET_ROWS - 1,
            column: WORKSHEET_COLUMNS - 1,
        };
        let after = doc.edit(before.version(), |tx| {
            edit::set_number_format(tx, address(sheet, 0), None)?;
            edit::set_number_format(tx, address(sheet, 1), Some("0.0000".into()))?;
            edit::set_number_format(tx, far, Some("0.0000".into()))?;
            edit::configure(tx, sheet, |grid| grid.set_wrap(0..1, 1..2, true))
        })?;
        let saved = session.encode(&after, SaveTarget::NewFile)?;
        let xml = part(&saved, FILE)?;
        assert_eq!(xml.matches(r#"number:decimal-places="4""#).count(), 1);
        assert!(xml.matches("<table:table-row").count() <= 4);
        assert!(xml.matches("<table:table-cell").count() <= ORDINARY.len() + 4);
        let (_, reopened) = Package::open(&saved)?;
        let state = reopened.snapshot()?;
        let table = workbook::table(state.model(), state.model().order()[0])?;
        assert_eq!(table.number_format(0, 0), None);
        assert_eq!(table.number_format(0, 1), Some("0.0000"));
        assert_eq!(table.number_format(0, 11), Some("#,##0.00"));
        assert_eq!(table.number_format(far.row, far.column), Some("0.0000"));
        assert_eq!(table.value(far.row, far.column), CellValue::Blank);
        assert_eq!(table.allocated_blocks(), 2);
        assert!(table.grid().is_some_and(|g| g.is_wrapped(0, 1)));
        let undo = doc.undo(after.version())?;
        assert_eq!(session.encode(&undo, SaveTarget::NewFile)?, data);
    }
    Ok(())
}

#[test]
fn optional_decimals_engineering_and_bounded_fractions_require_odf_13() -> Result<()> {
    let codes = [
        "#,##0.0##",
        "##0.00E-00",
        "# ??/??",
        "# ?/?",
        "hh:mm:ss.000",
    ];
    for format in versions() {
        if format == Ods(OdfVersion::V1_2) {
            for code in &codes[..4] {
                assert_eq!(
                    formatted(format, &[*code]),
                    Err(Error::Model(eoc::model::FormatLoss::NumberFormat.into())),
                    "{code}"
                );
            }
            continue;
        }
        let bytes = formatted(format, &codes)?;
        let xml = part(&bytes, FILE)?;
        for attribute in [
            r#"number:min-decimal-places="1""#,
            r#"number:exponent-interval="3""#,
            r#"number:forced-exponent-sign="false""#,
            r#"number:max-denominator-value="99""#,
        ] {
            assert!(xml.contains(attribute));
        }
        verify_codes(&bytes, &codes)?;
    }
    Ok(())
}

fn sample(format: FileFormat, styles: &str, rows: &str, epoch: &str) -> Result<Vec<u8>> {
    let data = formatted(format, &[])?;
    let xml = part(&data, FILE)?
        .replace("<office:body>", &format!(
            r#"<office:automatic-styles xmlns:n="{NS}" xmlns:s="{STYLE}" xmlns:k="urn:test">{styles}</office:automatic-styles><office:body>"#
        ))
        .replace("<office:spreadsheet>", &format!("<office:spreadsheet>{epoch}"))
        .replace(r#"<table:table-column table:number-columns-repeated="16384"/><table:table-row><table:table-cell/></table:table-row>"#, rows);
    with_parts(&data, &[(FILE, xml.as_bytes())])
}

#[test]
fn source_style_priority_clones_only_the_edited_reference_in_a_repeated_row() -> Result<()> {
    let styles = r#"<n:number-style s:name="N1"><n:number n:decimal-places="2" n:min-integer-digits="1"/></n:number-style>
        <n:percentage-style s:name="N2"><n:number n:decimal-places="0"/><n:text>%</n:text></n:percentage-style>
        <n:currency-style s:name="N3"><n:currency-symbol>$</n:currency-symbol><n:number n:decimal-places="1"/></n:currency-style>
        <s:style s:name="C1" s:family="table-cell" s:data-style-name="N1"/>
        <s:style s:name="C2" s:family="table-cell" s:data-style-name="N2"/>
        <s:style s:name="C3" s:family="table-cell" s:data-style-name="N3" k:key="7"><s:table-cell-properties k:other="8"/></s:style>"#;
    let rows = r#"<table:table-column table:number-columns-repeated="16384" table:default-cell-style-name="C1"/>
        <table:table-row table:number-rows-repeated="2" table:default-cell-style-name="C2">
            <table:table-cell office:value-type="percentage" office:value="0.25"/>
            <table:table-cell table:number-columns-repeated="2" table:style-name="C3" office:value-type="currency" office:currency="USD" office:value="11"/>
        </table:table-row>
        <table:table-row><table:table-cell office:value-type="float" office:value="3.5"/></table:table-row>
        <table:table-row table:number-rows-repeated="1048573"><table:table-cell table:number-columns-repeated="16384"/></table:table-row>"#;
    for format in versions() {
        let data = sample(format, styles, rows, "")?;
        let mut session = Session::default();
        let id = session.open_bytes(&data)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let sheet = before.model().order()[0];
        let table = workbook::table(before.model(), sheet)?;
        assert_eq!(table.number_formats().count(), 7);
        assert_eq!(table.number_format(1, 0), Some("0%"));
        assert_eq!(table.number_format(1, 1), Some("$0.0"));
        assert_eq!(table.number_format(2, 0), Some("0.00"));
        let after = doc.edit(before.version(), |tx| {
            edit::set_number_format(tx, address(sheet, 1), Some("0.000".into()))?;
            edit::set_value(tx, address(sheet, 2), CellValue::Number(12.0))?;
            edit::set_number_format(tx, address(sheet, 0), None)
        })?;
        let saved = session.encode(&after, SaveTarget::NewFile)?;
        let xml = part(&saved, FILE)?;
        assert!(xml.contains(styles));
        for attr in [r#"k:key="7""#, r#"k:other="8""#] {
            assert_eq!(xml.matches(attr).count(), 2);
        }
        assert_eq!(xml.matches(r#"office:currency="USD""#).count(), 3);
        let (_, reopened) = Package::open(&saved)?;
        let snapshot = reopened.snapshot()?;
        let table = workbook::table(snapshot.model(), snapshot.model().order()[0])?;
        assert_eq!(table.number_format(0, 0), None);
        assert_eq!(table.number_format(0, 1), Some("0.000"));
        assert_eq!(table.number_format(0, 2), Some("$0.0"));
        assert_eq!(table.number_format(1, 0), Some("0%"));
        assert_eq!(table.number_format(1, 1), Some("$0.0"));
        assert_eq!(table.value(0, 2), CellValue::Number(12.0));
        assert_eq!(table.value(1, 2), CellValue::Number(11.0));
    }
    Ok(())
}

#[test]
fn native_date_values_use_the_source_epoch_and_keep_iso_literals_on_format_edits() -> Result<()> {
    let styles = r#"<n:date-style s:name="D"><n:year n:style="long"/><n:text>-</n:text><n:month n:style="long"/><n:text>-</n:text><n:day n:style="long"/></n:date-style>
        <n:time-style s:name="T" n:truncate-on-overflow="false"><n:hours/><n:text>:</n:text><n:minutes n:style="long"/><n:text>:</n:text><n:seconds n:style="long"/></n:time-style>
        <s:style s:name="CD" s:family="table-cell" s:data-style-name="D"/>
        <s:style s:name="CT" s:family="table-cell" s:data-style-name="T"/>"#;
    let rows = r#"<table:table-column table:number-columns-repeated="3"/><table:table-row>
        <table:table-cell table:style-name="CD" office:value-type="date" office:date-value="1904-02-29T06:00:00"/>
        <table:table-cell table:style-name="CT" office:value-type="time" office:time-value="P1DT12H"/>
        <table:table-cell table:style-name="CT" office:value-type="time" office:time-value="-PT06H00M00S"/>
        </table:table-row>"#;
    let epoch = r#"<table:calculation-settings><table:null-date table:date-value="1904-01-01"/></table:calculation-settings>"#;
    for format in versions() {
        for (settings, expected) in [(epoch, 59.25), ("", 1521.25)] {
            let bytes = sample(format, styles, rows, settings)?;
            let mut session = Session::default();
            let id = session.open_bytes(&bytes)?;
            let doc = session.document(id)?;
            let before = doc.snapshot()?;
            let sheet = before.model().order()[0];
            let table = workbook::table(before.model(), sheet)?;
            assert_eq!(table.number_format(0, 0), Some("yyyy-mm-dd"));
            assert_eq!(table.number_format(0, 1), Some("[h]:mm:ss"));
            assert_eq!(table.value(0, 0), CellValue::Number(expected));
            assert_eq!(table.value(0, 1), CellValue::Number(1.5));
            assert_eq!(table.value(0, 2), CellValue::Number(-0.25));
            let after = doc.edit(before.version(), |tx| {
                edit::set_number_format(tx, address(sheet, 0), Some("dd/mm/yyyy hh:mm".into()))
            })?;
            let saved = session.encode(&after, SaveTarget::NewFile)?;
            let content = part(&saved, FILE)?;
            assert!(content.contains(settings));
            assert!(content.contains(r#"office:date-value="1904-02-29T06:00:00""#));
            let (_, reopened) = Package::open(&saved)?;
            let state = reopened.snapshot()?;
            let table = workbook::table(state.model(), state.model().order()[0])?;
            assert_eq!(table.value(0, 0), CellValue::Number(expected));
            assert_eq!(table.number_format(0, 0), Some("dd/mm/yyyy hh:mm"));
            let edited = doc.edit(after.version(), |tx| {
                edit::set_value(tx, address(sheet, 0), CellValue::Number(expected + 1.25))?;
                edit::set_value(tx, address(sheet, 1), CellValue::Number(-1.75))
            })?;
            let bytes = session.encode(&edited, SaveTarget::NewFile)?;
            let content = part(&bytes, FILE)?;
            assert!(content.contains(r#"office:date-value="1904-03-01T12:00:00""#));
            assert!(content.contains(r#"office:time-value="-P1DT18H0M0S""#));
            let (_, again) = Package::open(&bytes)?;
            let snapshot = again.snapshot()?;
            let table = workbook::table(snapshot.model(), snapshot.model().order()[0])?;
            assert_eq!(table.value(0, 0), CellValue::Number(expected + 1.25));
            assert_eq!(table.value(0, 1), CellValue::Number(-1.75));
        }
    }
    Ok(())
}

#[test]
fn xlsx_and_ods_exchange_numeric_codes_with_their_scalars() -> Result<()> {
    let codes = ["0.00", "0%", "m/d/yyyy", "$#,##0.00", "# ?/8", "0.00E+00"];
    for class in [Strict, Transitional] {
        let bytes = formatted(Xlsx(class), &codes)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let original = session.document(id)?.snapshot()?;
        for format in versions() {
            let ods = session
                .plan_conversion(&original, format)?
                .encode_confirmed()?;
            verify_codes(&ods, &codes)?;
            let mut other = Session::default();
            let id = other.open_bytes(&ods)?;
            let state = other.document(id)?.snapshot()?;
            let xlsx = other
                .plan_conversion(&state, Xlsx(class))?
                .encode_confirmed()?;
            verify_codes(&xlsx, &codes)?;
        }
    }
    Ok(())
}

#[test]
fn opaque_number_styles_never_override_their_xml_or_trust_a_misleading_title() -> Result<()> {
    let styles = r#"<n:number-style s:name="N1" n:title="0.000"><n:number n:decimal-places="2"/></n:number-style>
        <n:number-style s:name="N2" n:title="0.00"><n:number n:decimal-places="0"><n:embedded-text n:position="2">-</n:embedded-text></n:number></n:number-style>
        <s:style s:name="C1" s:family="table-cell" s:data-style-name="N1"/>
        <s:style s:name="C2" s:family="table-cell" s:data-style-name="N2"/>"#;
    let rows = r#"<table:table-column table:number-columns-repeated="2"/><table:table-row>
        <table:table-cell table:style-name="C1" office:value-type="float" office:value="1"/>
        <table:table-cell table:style-name="C2" office:value-type="float" office:value="2"/>
        </table:table-row>"#;
    let bytes = sample(Ods(OdfVersion::V1_4), styles, rows, "")?;
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    let doc = session.document(id)?;
    let before = doc.snapshot()?;
    let sheet = before.model().order()[0];
    let table = workbook::table(before.model(), sheet)?;
    assert_eq!(table.number_format(0, 0), Some("0.00"));
    assert_eq!(table.number_format(0, 1), None);
    let changed = doc.edit(before.version(), |tx| {
        edit::set_number_format(tx, address(sheet, 0), Some("0.0".into()))
    })?;
    let out = session.encode(&changed, SaveTarget::NewFile)?;
    assert!(part(&out, FILE)?.contains(styles));
    let ambiguous = doc.edit(changed.version(), |tx| {
        edit::set_number_format(tx, address(sheet, 1), Some("0.0".into()))
    })?;
    assert_eq!(
        session.encode(&ambiguous, SaveTarget::NewFile),
        Err(Error::Unrepresentable)
    );
    let undo = doc.undo(ambiguous.version())?;
    assert_eq!(session.encode(&undo, SaveTarget::NewFile)?, out);
    Ok(())
}

#[test]
fn fixed_regions_round_trip_in_number_attributes_without_using_the_system_locale() -> Result<()> {
    use eoc::model::CalculatedValue;
    use eoc::table::format::{DateSystem, Locale, display};
    let codes = ["[$-407]#,##0.00", "[$-en-GH]0.0%", "[$€-de-DE]#,##0.00"];
    for format in versions() {
        let data = formatted(format, &codes)?;
        let xml = part(&data, FILE)?;
        assert_eq!(xml.matches(r#"number:country="DE""#).count(), 2);
        assert!(xml.contains(r#"number:language="en" number:country="GH""#));
        assert!(xml.contains("<number:currency-symbol>€</number:currency-symbol>"));
        verify_codes(&data, &codes)?;
        let styles = r#"<n:currency-style s:name="N" n:language="de" n:country="DE">
            <n:currency-symbol/><n:number n:decimal-places="2" n:grouping="true"/></n:currency-style>
            <s:style s:name="C" s:family="table-cell" s:data-style-name="N"/>"#;
        let rows = r#"<table:table-column/><table:table-row><table:table-cell table:style-name="C"
            office:value-type="currency" office:currency="EUR" office:value="1234.5"/></table:table-row>"#;
        let (_, doc) = Package::open(&sample(format, styles, rows, "")?)?;
        let snapshot = doc.snapshot()?;
        let table = workbook::table(snapshot.model(), snapshot.model().order()[0])?;
        let code = table.number_format(0, 0).ok_or(Error::InvalidXml)?;
        let result = display(
            &CalculatedValue::Number(1234.5),
            code,
            Locale::EnUs,
            DateSystem::ODF,
        );
        assert_eq!(result.as_deref(), Ok("€1.234,50"));
    }
    Ok(())
}
