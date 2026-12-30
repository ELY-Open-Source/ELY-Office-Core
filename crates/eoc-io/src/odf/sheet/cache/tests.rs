use eoc_model::CalculatedValue::{Blank, Boolean, Number, Text};
use eoc_model::{Cell, CellAddress, Document, Object};

use super::*;
use crate::{OdfVersion, Package};

const OLD: &str = "初版往返校验文本";
const NEW: &str = "修订后往返校验文本";
const OF: &str = "urn:oasis:names:tc:opendocument:xmlns:of:1.2";

fn tab(name: &str, rows: &str) -> String {
    format!(
        r#"<t:table xmlns:t="{TABLE}" xmlns:o="{OFFICE}" xmlns:p="{TEXT}" xmlns:q="{OF}"
        xmlns:u="urn:test" t:name="{name}"><t:table-column t:number-columns-repeated="16384"/>
        {rows}</t:table>"#
    )
}

fn book(version: OdfVersion, tables: &str) -> Result<Parts> {
    let mut parts = odf::blank(DocumentApp::Table, version)?;
    let content = parts.text(CONTENT)?.replace(odf::sheet::blank(), tables);
    parts.set(CONTENT, content)?;
    Ok(parts)
}

fn one_row(values: &str) -> Result<Parts> {
    let rows = format!("<t:table-row>{values}</t:table-row>");
    book(OdfVersion::V1_3, &tab("Sheet1", &rows))
}

fn publish(
    doc: &Document,
    updates: impl IntoIterator<Item = (usize, u32, u32, CalculatedValue)>,
) -> Result<Snapshot> {
    let before = doc.snapshot()?;
    let ticket = doc.begin_calculation(before.version())?;
    let values = updates.into_iter().map(|(index, row, column, value)| {
        let table = before.model().order()[index];
        (CellAddress { table, row, column }, value)
    });
    Ok(doc.publish_calculation(ticket, values)?)
}

#[test]
fn typed_results_patch_only_formula_caches_and_repeat_without_changes() -> Result<()> {
    let rows = format!(
        r#"<t:table-row>
        <t:table-cell u:key='1' t:formula='q:=1+2' o:value-type='string' o:string-value='{OLD}'>
        <p:p p:style-name='p1'>{OLD}</p:p></t:table-cell>
        <t:table-cell t:formula="q:=2+2" o:value-type="float" o:value="1"><p:p>1</p:p></t:table-cell>
        <t:table-cell t:formula="q:=1"/>
        <t:table-cell t:formula='q:=1+2' o:value-type='float' o:value='3.0E0'><p:p>3.0</p:p></t:table-cell>
        <t:table-cell t:formula='q:=0' o:value-type='boolean' o:boolean-value='0'/>
        <t:table-cell t:formula='q:=2' o:value-type='string'><p:p>{OLD}</p:p></t:table-cell>
        <t:table-cell u:key='2'><p:p>{OLD}</p:p></t:table-cell>
        </t:table-row>"#
    );
    let string = format!("  {NEW}\t<&>\"'\n  ");
    let updates = [
        (0, 0, 0, Number(3.0)),
        (0, 0, 1, Text(string.clone())),
        (0, 0, 2, Boolean(true)),
        (0, 0, 3, Number(3.0)),
        (0, 0, 4, Boolean(false)),
        (0, 0, 5, Text(String::new())),
    ];
    for version in [
        OdfVersion::V1_2,
        OdfVersion::V1_3,
        OdfVersion::V1_4,
        OdfVersion::V1_4Extended,
    ] {
        let parts = book(version, &tab("Sheet1", &rows))?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let changed = publish(&doc, updates.clone())?;
        assert_eq!(changed.calculated_cells().count(), 4);
        let (saved, reopened) = Package::open(&package.encode(&changed)?)?;
        for name in parts.names() {
            assert_eq!(parts.bytes(name)?, package.parts.bytes(name)?);
            if name != CONTENT {
                assert_eq!(parts.bytes(name)?, saved.parts.bytes(name)?);
            }
        }
        let output = saved.parts.text(CONTENT)?;
        assert!(output.contains("u:key='1' t:formula='q:=1+2' o:value-type='float' o:value='3'"));
        assert!(output.contains("<p:p p:style-name='p1'>3</p:p>"));
        assert!(output.contains("o:value='3.0E0'><p:p>3.0</p:p>"));
        assert!(output.contains("o:boolean-value='0'/>"));
        assert!(output.contains(&format!("u:key='2'><p:p>{OLD}</p:p>")));
        let parsed = xml::parse(output)?;
        let formulas: Vec<_> = parsed
            .descendants()
            .filter(|n| n.has_attribute((TABLE, "formula")))
            .collect();
        assert_eq!(formulas.len(), updates.len());
        for (node, (_, _, _, value)) in formulas.iter().zip(&updates) {
            assert_eq!(cached(*node)?.as_ref(), Some(value));
        }
        assert_eq!(
            text::read(formulas[1].first_element_child().unwrap(), 256)?,
            string
        );
        assert_eq!(formulas[1].attribute((OFFICE, "value")), None);
        assert_eq!(
            formulas[2].first_element_child().unwrap().text(),
            Some("TRUE")
        );
        let same = publish(&reopened, updates.clone())?;
        assert_eq!(same.calculated_cells().count(), 0);
        let unchanged = Parts::read(&saved.encode(&same)?)?;
        for name in saved.parts.names() {
            assert_eq!(saved.parts.bytes(name)?, unchanged.bytes(name)?);
        }
    }
    Ok(())
}

#[test]
fn native_formula_dates_use_the_current_epoch_and_drop_stale_results() -> Result<()> {
    let rows = r#"<t:table-row>
        <t:table-cell o:value-type="date" o:date-value="1904-02-28T06:00:00"/>
        <t:table-cell t:formula="q:=[.A1]+1" u:key="7" o:value-type="date" o:date-value="1904-02-29T06:00:00"><p:p p:style-name="EOC">1904-02-29T06:00:00</p:p></t:table-cell>
        </t:table-row>"#;
    let epoch = r#"<table:calculation-settings><table:null-date table:date-value="1904-01-01"/></table:calculation-settings>"#;
    for version in [
        OdfVersion::V1_2,
        OdfVersion::V1_3,
        OdfVersion::V1_4,
        OdfVersion::V1_4Extended,
    ] {
        let parts = book(version, &format!("{epoch}{}", tab("Sheet1", rows)))?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let before = doc.snapshot()?;
        let at = CellAddress {
            table: before.model().order()[0],
            row: 0,
            column: 1,
        };
        assert_eq!(before.model().formula_cache(at), Some(&Number(59.25)));
        assert_eq!(before.confirmed_result(at), None);
        let edited = doc.edit(before.version(), |tx| {
            eoc_table::edit::set_value(
                tx,
                CellAddress { column: 0, ..at },
                eoc_model::CellValue::Number(59.25),
            )?;
            tx.set_calculation_settings(eoc_model::CalculationSettings {
                date_system: DateSystem::ODF,
                ..before.model().calculation_settings()
            })
        })?;
        let dirty = Parts::read(&package.encode(&edited)?)?;
        let source = xml::parse(dirty.text(CONTENT)?)?;
        let formula = source
            .descendants()
            .find(|n| n.has_attribute((TABLE, "formula")))
            .unwrap();
        assert_eq!(formula.attribute((TABLE, "formula")), Some("q:=[.A1]+1"));
        assert!(!formula.has_attribute((OFFICE, "date-value")));
        assert!(!formula.has_attribute((OFFICE, "value-type")));
        assert_eq!(formula.first_element_child().unwrap().text(), None);

        let calculated = publish(&doc, [(0, 0, 1, Number(60.25))])?;
        let (saved, reopened) = Package::open(&package.encode(&calculated)?)?;
        let output = saved.parts.text(CONTENT)?;
        assert!(output.contains(r#"o:date-value="1900-02-27T06:00:00""#));
        assert!(output.contains(r#"t:formula="q:=[.A1]+1" u:key="7" o:value-type="date" o:date-value="1900-02-28T06:00:00""#));
        assert!(output.contains(r#"<p:p p:style-name="EOC">1900-02-28T06:00:00</p:p>"#));
        let state = reopened.snapshot()?;
        let at = CellAddress {
            table: state.model().order()[0],
            ..at
        };
        assert_eq!(state.model().formula_cache(at), Some(&Number(60.25)));
        assert_eq!(state.confirmed_result(at), None);
        let same = publish(&reopened, [(0, 0, 1, Number(60.25))])?;
        assert_eq!(Parts::read(&saved.encode(&same)?)?.text(CONTENT)?, output);
    }
    Ok(())
}

#[test]
fn ordinary_values_and_unrepresentable_results_never_replace_any_part() -> Result<()> {
    let first = r#"<t:table-cell t:formula="q:=1"/>"#;
    let second = r#"<t:table-cell t:formula="q:=2"/>"#;
    let parts = one_row(&format!("{first}{second}"))?;
    let (_, doc) = Package::open(&parts.encode()?)?;
    let changed = publish(&doc, [(0, 0, 0, Number(1.0)), (0, 0, 1, Number(2.0))])?;
    for bad in [
        "",
        "<t:table-cell/>",
        r#"<t:table-cell t:formula="u:=2"/>"#,
        r#"<t:table-cell t:formula="q:="/>"#,
        r#"<t:covered-table-cell t:formula="q:=2"/>"#,
        r#"<t:table-cell t:formula="q:=2" t:protected="1"/>"#,
        r#"<t:table-cell t:formula="q:=2" t:number-columns-repeated="2"/>"#,
        r#"<t:table-cell t:formula="q:=2" t:number-columns-spanned="2"/>"#,
        r#"<t:table-cell t:formula="q:=2" t:number-matrix-rows-spanned="2"/>"#,
        r#"<t:table-cell t:formula="q:=2" o:value-type="float" o:value="1" o:string-value="2"/>"#,
        r#"<t:table-cell t:formula="q:=2" o:value-type="percentage" o:value="0.1"/>"#,
        r#"<t:table-cell t:formula="q:=2" u:value-type="float"/>"#,
        r#"<t:table-cell t:formula="q:=2"><p:p><p:span>2</p:span></p:p></t:table-cell>"#,
        r#"<t:table-cell t:formula="q:=2"><p:p/><p:p/></t:table-cell>"#,
        r#"<t:table-cell t:formula="q:=2"><o:annotation/></t:table-cell>"#,
    ] {
        let mut out = one_row(&format!("{first}{bad}"))?;
        let original = out.clone();
        assert_eq!(
            write(&mut out, changed.model(), &changed),
            Err(Error::Unrepresentable)
        );
        assert!(original.names().all(|name| original.unchanged(&out, name)));
    }
    for value in [Blank, Text("\0".into()), Text("\r".into())] {
        let mut out = parts.clone();
        let result = publish(&doc, [(0, 0, 1, value)])?;
        assert_eq!(
            write(&mut out, result.model(), &result),
            Err(Error::Unrepresentable)
        );
        assert!(parts.names().all(|name| parts.unchanged(&out, name)));
    }
    Ok(())
}

#[test]
fn string_caches_remain_text_until_calculation_produces_a_typed_error() -> Result<()> {
    let rows = r##"<t:table-row>
        <t:table-cell t:formula="q:=1"/>
        <t:table-cell t:formula="q:=1/0" o:value-type="string" o:string-value="#DIV/0!"/>
        </t:table-row>"##;
    for version in [
        OdfVersion::V1_2,
        OdfVersion::V1_3,
        OdfVersion::V1_4,
        OdfVersion::V1_4Extended,
    ] {
        let parts = book(version, &tab("Sheet1", rows))?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let before = doc.snapshot()?;
        let cell = CellAddress {
            table: before.model().order()[0],
            row: 0,
            column: 1,
        };
        let text = Text("#DIV/0!".into());
        assert_eq!(before.model().formula_cache(cell), Some(&text));
        let error = CalculatedValue::Error("#DIV/0!".into());
        let changed = publish(&doc, [(0, 0, 0, Number(1.0)), (0, 0, 1, error.clone())])?;
        assert_eq!(changed.result(cell), Some(&error));
        assert_eq!(changed.calculated_cells().count(), 2);
        if matches!(version, OdfVersion::V1_4 | OdfVersion::V1_4Extended) {
            let (encoded, check) = Package::open(&package.encode(&changed)?)?;
            let output = encoded.parts.text(CONTENT)?;
            assert!(output.contains(r##"o:error="#DIV/0!""##));
            assert!(!output.contains(r##"o:string-value="#DIV/0!""##));
            let reopened = check.snapshot()?;
            let address = CellAddress {
                table: reopened.model().order()[0],
                ..cell
            };
            assert_eq!(reopened.model().formula_cache(address), Some(&error));
            let updated = publish(&check, [(0, 0, 1, text.clone())])?;
            let (restored, _) = Package::open(&encoded.encode(&updated)?)?;
            assert!(
                restored
                    .parts
                    .text(CONTENT)?
                    .contains(r##"o:string-value="#DIV/0!""##)
            );
        } else {
            assert_eq!(package.encode(&changed), Err(Error::Unrepresentable));
            let mut out = parts.clone();
            assert_eq!(
                write(&mut out, changed.model(), &changed),
                Err(Error::Unrepresentable)
            );
            assert!(parts.names().all(|name| parts.unchanged(&out, name)));
        }
        let corrected = publish(&doc, [(0, 0, 1, text)])?;
        assert_eq!(corrected.calculated_cells().count(), 1);
        let (saved, _) = Package::open(&package.encode(&corrected)?)?;
        let output = saved.parts.text(CONTENT)?;
        assert!(output.contains(r##"o:string-value="#DIV/0!""##));
    }
    Ok(())
}

#[test]
fn cached_numbers_booleans_and_paragraphs_are_typed() -> Result<()> {
    let sample = |suffix: &str| -> Result<Option<CalculatedValue>> {
        let source = format!(
            r#"<t:table-cell xmlns:t="{TABLE}" xmlns:o="{OFFICE}" xmlns:q="{OF}" xmlns:p="{TEXT}" t:formula="q:=1" {suffix}"#
        );
        cached(xml::parse(&source)?.root_element())
    };
    assert_eq!(sample("/>")?, None);
    assert_eq!(sample("o:value-type='error' o:error='#DIV/0!'/>")?, None);
    assert_eq!(
        sample("o:value-type='string'><p:p>#N/A</p:p></t:table-cell>")?,
        Some(Text("#N/A".into()))
    );
    assert_eq!(
        sample("o:value-type='float' o:value='-2.5E-1'/>")?,
        Some(Number(-0.25))
    );
    assert_eq!(
        sample("o:value-type='boolean' o:boolean-value='1'/>")?,
        Some(Boolean(true))
    );
    assert_eq!(
        sample("o:value-type='string'/>")?,
        Some(Text(String::new()))
    );
    assert_eq!(
        sample("o:value-type='string'><p:p><p:s/>1<p:tab/><p:line-break/></p:p></t:table-cell>")?,
        Some(Text(" 1\t\n".into()))
    );
    for invalid in [
        "o:value-type='float'/>",
        "o:value-type='float' o:value='NaN'/>",
        "o:value-type='float' o:value='1E309'/>",
        "o:value-type='boolean' o:boolean-value='2'/>",
    ] {
        assert_eq!(sample(invalid), Err(Error::InvalidXml));
    }
    Ok(())
}

#[test]
fn sparse_grouped_rows_are_located_after_a_native_edit_on_multiple_sheets() -> Result<()> {
    let rows = r#"<t:table-row-group>
        <t:table-row t:number-rows-repeated="1048575"><t:table-cell/></t:table-row>
        <t:table-row><t:table-cell t:number-columns-repeated="16383"/>
        <t:table-cell t:formula="q:=1+2"/></t:table-row></t:table-row-group>"#;
    let second = r#"<t:table-row><t:table-cell t:formula="q:=0"/></t:table-row>"#;
    let parts = book(OdfVersion::V1_4, &(tab("Sheet1", rows) + &tab(NEW, second)))?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let snapshot = doc.snapshot()?;
    let first = snapshot.model().order()[0];
    let Object::Table(table) = snapshot.model().object(first)? else {
        return Err(Error::InvalidPackage);
    };
    let mut edited = table.clone();
    edited.set(
        0,
        0,
        Cell {
            text: OLD.into(),
            ..Cell::default()
        },
    )?;
    doc.edit(snapshot.version(), |tx| {
        tx.replace(first, Object::Table(edited))
    })?;
    let changes = [
        (1, 0, 0, Boolean(false)),
        (0, ROWS - 1, COLUMNS - 1, Number(3.0)),
    ];
    let result = publish(&doc, changes.clone())?;
    let (saved, reopened) = Package::open(&package.encode(&result)?)?;
    assert!(saved.parts.text(CONTENT)?.len() < 4096);
    let after = reopened.snapshot()?;
    let Object::Table(table) = after.model().object(after.model().order()[0])? else {
        return Err(Error::InvalidPackage);
    };
    assert_eq!(table.cell(0, 0).unwrap().text, OLD);
    assert_eq!(table.cell(ROWS - 1, COLUMNS - 1).unwrap().text, "3");
    assert_eq!(publish(&reopened, changes)?.calculated_cells().count(), 0);
    Ok(())
}

#[test]
fn an_earlier_span_or_repeated_row_cannot_share_a_cache_target() -> Result<()> {
    let gap = "<t:table-row t:number-rows-repeated='2'><t:table-cell/></t:table-row>";
    let row = "<t:table-row><t:table-cell/><t:table-cell t:formula='q:=1'/></t:table-row>";
    let source = tab("Sheet1", &format!("{gap}{row}"));
    let original = book(OdfVersion::V1_3, &source)?;
    let (_, doc) = Package::open(&original.encode()?)?;
    let changed = publish(&doc, [(0, 2, 1, Number(1.0))])?;
    for tables in [
        source.replace(gap, "<t:table-row><t:table-cell t:number-rows-spanned='3' t:number-columns-spanned='2'/></t:table-row><t:table-row/>"),
        source.replace(gap, "<t:table-row><t:table-cell t:number-matrix-rows-spanned='3' t:number-matrix-columns-spanned='2'/></t:table-row><t:table-row/>"),
        source.replace("<t:table-row>", "<t:table-row t:number-rows-repeated='2'>"),
        source.replace(gap, "").replace("<t:table-row>", "<t:table-row t:number-rows-repeated='3'>"),
        source.replace("<t:table ", "<t:table t:protected='true' "),
        source.clone() + &tab(NEW, row),
    ] {
        let mut out = book(OdfVersion::V1_3, &tables)?;
        let before = out.clone();
        assert_eq!(write(&mut out,changed.model(),&changed), Err(Error::Unrepresentable));
        assert!(before.unchanged(&out, CONTENT));
    }
    Ok(())
}

#[test]
fn inserted_attributes_and_display_do_not_shadow_local_prefixes() -> Result<()> {
    let parts = one_row(
        r#"<t:table-cell xmlns:office="urn:x" xmlns:o="urn:y" xmlns:text="urn:z"
        office:key="1" o:key="2" text:key="3" t:formula="q:=1&#x2B;2"><p:p/></t:table-cell>"#,
    )?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let value = format!("  {NEW}\n\t");
    let changed = publish(&doc, [(0, 0, 0, Text(value.clone()))])?;
    let (saved, _) = Package::open(&package.encode(&changed)?)?;
    let output = saved.parts.text(CONTENT)?;
    assert!(output.contains(r#"t:formula="q:=1&#x2B;2""#));
    let doc = xml::parse(output)?;
    let cell = doc
        .descendants()
        .find(|n| n.has_attribute((TABLE, "formula")))
        .ok_or(Error::InvalidXml)?;
    for (ns, key) in [("urn:x", "1"), ("urn:y", "2"), ("urn:z", "3")] {
        assert_eq!(cell.attribute((ns, "key")), Some(key));
    }
    assert_eq!(
        cell.attribute((OFFICE, "string-value")),
        Some(value.as_str())
    );
    assert_eq!(text::read(cell.first_element_child().unwrap(), 128)?, value);
    Ok(())
}
