use super::*;
use crate::Package;
use eoc_model::{CellValue, Object, Snapshot};

const EPOCH: &str = r#"<table:calculation-settings><table:null-date table:date-value="1904-01-01"/></table:calculation-settings>"#;

fn with_cells(version: OdfVersion, cells: &str) -> Result<Parts> {
    let mut parts = source(version, EPOCH)?;
    let xml = parts.text(CONTENT)?.replace("<table:table-cell/>", cells);
    parts.set(CONTENT, xml)?;
    Ok(parts)
}

fn serials(snapshot: &Snapshot) -> Result<Vec<u64>> {
    let model = snapshot.model();
    let Object::Table(table) = model.object(model.order()[0])? else {
        return Err(Error::InvalidPackage);
    };
    (0..5)
        .map(|column| {
            let CellValue::Number(value) = table.value(0, column) else {
                return Err(Error::InvalidPackage);
            };
            Ok(value.to_bits())
        })
        .collect()
}

#[test]
fn changing_null_date_preserves_numeric_serials_annotations_and_fractional_seconds_after_reopen()
-> Result<()> {
    const NOTE: &str = r#"<office:annotation xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:creator>EOC</dc:creator><dc:date>2024-02-29T00:00:00</dc:date><text:p>1904-02-29</text:p></office:annotation>"#;
    let cells = format!(
        r#"<table:table-cell office:value-type="date" office:date-value="1904-02-29T06:00:00.123400">{NOTE}<text:p><text:span text:style-name="EOC">1904-02-29</text:span></text:p></table:table-cell>
        <table:table-cell office:value-type="date" office:date-value="1904-03-01T00:00:00"><text:p>60.0</text:p></table:table-cell>
        <table:table-cell office:value-type="date" office:date-value="1903-12-31T18:00:00"><text:p>1903-12-31T18:00:00</text:p></table:table-cell>
        <table:table-cell office:value-type="date" office:date-value="1904-03-01T24:00:00"/>
        <table:table-cell office:value-type="time" office:time-value="-PT06H00M00S"/>"#
    );
    for version in VERSIONS {
        let parts = with_cells(version, &cells)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let before = doc.snapshot()?;
        let previous = before.model().calculation_settings();
        assert_eq!(previous.date_system, changed().date_system);
        let values = serials(&before)?;
        assert_eq!(values[1..], [60_f64, -0.25, 61., -0.25].map(f64::to_bits));
        let after = doc.edit(before.version(), |tx| {
            tx.set_calculation_settings(defaults())
        })?;
        assert_eq!(serials(&after)?, values);
        let (saved, reopened) = Package::open(&package.encode(&after)?)?;
        let xml = saved.parts.text(CONTENT)?;
        assert!(xml.contains(NOTE));
        assert!(xml.contains(r#"office:date-value="1900-02-27T06:00:00.123400""#));
        assert!(xml.contains(r#"<text:span text:style-name="EOC">1900-02-27</text:span>"#));
        assert!(xml.contains(r#"office:date-value="1900-02-28T00:00:00"><text:p>60.0</text:p>"#));
        assert!(xml.contains(
            r#"office:date-value="1899-12-29T18:00:00"><text:p>1899-12-29T18:00:00</text:p>"#
        ));
        assert!(xml.contains(r#"office:date-value="1900-02-28T24:00:00""#));
        assert!(xml.contains(r#"office:time-value="-PT06H00M00S""#));
        let loaded = reopened.snapshot()?;
        assert_eq!(loaded.model().calculation_settings(), defaults());
        assert_eq!(serials(&loaded)?, values);
        let restored =
            reopened.edit(loaded.version(), |tx| tx.set_calculation_settings(previous))?;
        let restored = Parts::read(&saved.encode(&restored)?)?;
        assert!(restored.text(CONTENT)?.contains(&cells));
    }
    Ok(())
}

#[test]
fn changing_null_date_patches_repeated_rows_once_and_leaves_non_cells_alone() -> Result<()> {
    let mut parts = source(OdfVersion::V1_4Extended, EPOCH)?;
    let repeated = r#"<table:table-row-group><table:table-row table:number-rows-repeated="1048576"><table:table-cell xmlns:x="urn:test" x:key="7" table:number-columns-repeated="16384" office:value-type="date" office:date-value="1904-03-01"><x:v office:date-value="1904-03-01"/></table:table-cell></table:table-row></table:table-row-group>"#;
    let old = parts.text(CONTENT)?.replace(
        "<table:table-row><table:table-cell/></table:table-row>",
        repeated,
    );
    parts.set(CONTENT, old.clone())?;
    write(&mut parts, defaults())?;
    let expected = old
        .replace("1904-01-01", "1899-12-30")
        .replacen("1904-03-01", "1900-02-28", 1);
    assert_eq!(parts.text(CONTENT)?, expected);
    Ok(())
}

#[test]
fn out_of_range_timezone_protected_or_ambiguous_dates_never_partially_rebase() -> Result<()> {
    for bad in [
        r#"<table:table-cell office:value-type="date" office:date-value="0001-01-01"/>"#,
        r#"<table:table-cell office:value-type="date" office:date-value="1904-03-01T00:00:00Z"/>"#,
        r#"<table:table-cell table:protected="true" office:value-type="date" office:date-value="1904-03-01"/>"#,
        r#"<table:table-cell xmlns:q="urn:oasis:names:tc:opendocument:xmlns:of:1.2" table:formula="q:=60" table:protected="true" office:value-type="date" office:date-value="1904-03-01"/>"#,
        r#"<table:table-cell office:value-type="date" office:date-value="1904-03-01" office:value="60"/>"#,
        r#"<table:table-cell office:value-type="date" office:date-value="1904-03-01"><text:p>01.03.1904</text:p></table:table-cell>"#,
        r#"<table:table-cell office:value-type="date" office:date-value="1904-03-01"><text:p><text:span>1904</text:span><text:span>-03-01</text:span></text:p></table:table-cell>"#,
    ] {
        let cells = format!(
            r#"<table:table-cell office:value-type="date" office:date-value="1904-01-02"/>{bad}"#
        );
        let mut parts = with_cells(OdfVersion::V1_4, &cells)?;
        let before = parts.clone();
        assert_eq!(
            write(&mut parts, defaults()),
            Err(Error::Unrepresentable),
            "{bad}"
        );
        assert!(before.names().all(|name| before.unchanged(&parts, name)));
    }
    Ok(())
}
