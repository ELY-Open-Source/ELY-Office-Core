use super::*;
use eoc::model::{CellAddress, CellValue, WORKSHEET_COLUMNS, WORKSHEET_ROWS};
use eoc::table::{edit, workbook};

fn style_path(bytes: &[u8]) -> Result<String> {
    let mut zip = ZipArchive::new(Cursor::new(bytes))?;
    for index in 0..zip.len() {
        let mut item = zip.by_index(index)?;
        if item.name()?.starts_with("xl/") && item.name()?.ends_with(".xml") {
            let mut xml = String::new();
            item.read_to_string(&mut xml)?;
            if xml.contains("<styleSheet ") {
                return Ok(item.name()?.into_owned());
            }
        }
    }
    panic!()
}

fn address(sheet: ObjectId, column: u32) -> CellAddress {
    CellAddress {
        table: sheet,
        row: 0,
        column,
    }
}

fn encoded(format: FileFormat, codes: &[&str]) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(format)?;
    let doc = session.document(id)?;
    let start = doc.snapshot()?;
    let sheet = start.model().order()[0];
    let next = doc.edit(start.version(), |tx| {
        for (i, &code) in codes.iter().enumerate() {
            let cell = address(sheet, i as u32);
            edit::set_value(tx, cell, CellValue::Number(45900.25))?;
            edit::set_number_format(tx, cell, Some(code.into()))?;
        }
        Ok(())
    })?;
    session.encode(&next, SaveTarget::NewFile)
}

#[test]
fn xlsx_numeric_formats_share_definitions_preserve_original_values_and_clear_after_reopen()
-> Result<()> {
    let custom = r##"[Red]0.000" & _x0031_";[Blue](0.00);0;@"##;
    let codes = [
        "0.00%", "m/d/yyyy", "h:mm", "##0.0E+0", "# ?/?", "@", custom, custom,
    ];
    for class in [Strict, Transitional] {
        let bytes = encoded(Xlsx(class), &codes)?;
        let path = style_path(&bytes)?;
        let xml = part(&bytes, &path)?;
        assert_eq!(xml.matches("<numFmt ").count(), 1);
        assert_eq!(xml.matches(r#"numFmtId="164""#).count(), 2);
        assert!(xml.contains(" &amp; _x005F_x0031_"));
        assert!(xml.contains(r#"numFmtId="14""#));
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let sheet = before.model().order()[0];
        let table = workbook::table(before.model(), sheet)?;
        for (i, &code) in codes.iter().enumerate() {
            assert_eq!(table.number_format(0, i as u32), Some(code));
            assert_eq!(table.value(0, i as u32), CellValue::Number(45900.25));
        }
        let far = CellAddress {
            table: sheet,
            row: WORKSHEET_ROWS - 1,
            column: WORKSHEET_COLUMNS - 1,
        };
        let changed = doc.edit(before.version(), |tx| {
            edit::set_number_format(tx, address(sheet, 0), None)?;
            edit::set_number_format(tx, address(sheet, 1), Some("0.0000".into()))?;
            edit::set_number_format(tx, far, Some("0.0000".into()))
        })?;
        let written = session.encode(&changed, SaveTarget::NewFile)?;
        let xml = part(&written, &path)?;
        assert_eq!(xml.matches("<numFmt ").count(), 2);
        assert!(xml.contains(r#"numFmtId="165""#));
        let mut reopened = Session::default();
        let id = reopened.open_bytes(&written)?;
        let snapshot = reopened.document(id)?.snapshot()?;
        let sheet = snapshot.model().order()[0];
        let table = workbook::table(snapshot.model(), sheet)?;
        assert_eq!(table.number_format(0, 0), None);
        assert_eq!(table.number_format(0, 1), Some("0.0000"));
        assert_eq!(table.number_format(0, 6), Some(custom));
        assert_eq!(table.number_format(far.row, far.column), Some("0.0000"));
        assert_eq!(table.value(far.row, far.column), CellValue::Blank);
        assert_eq!(table.allocated_blocks(), 2);
        let undo = doc.undo(changed.version())?;
        assert_eq!(session.encode(&undo, SaveTarget::NewFile)?, bytes);
    }
    Ok(())
}

#[test]
fn workbook_custom_code_uses_a_free_id_and_preserves_source_xf_properties() -> Result<()> {
    for class in [Strict, Transitional] {
        let bytes = encoded(Xlsx(class), &["0.0000"])?;
        let path = style_path(&bytes)?;
        let xml = part(&bytes, &path)?
            .replace("numFmtId=\"164\"", "numFmtId=\"169\"")
            .replace(
                "applyNumberFormat=\"1\"",
                "applyNumberFormat=\"1\" quotePrefix=\"1\"",
            );
        let input = with_parts(&bytes, &[(&path, xml.as_bytes())])?;
        let mut session = Session::default();
        let id = session.open_bytes(&input)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let sheet = before.model().order()[0];
        let next = doc.edit(before.version(), |tx| {
            edit::set_number_format(tx, address(sheet, 0), Some("0.00000".into()))
        })?;
        let out = session.encode(&next, SaveTarget::NewFile)?;
        let styles = part(&out, &path)?;
        for id in [164, 169] {
            assert_eq!(styles.matches(&format!("numFmtId=\"{id}\"")).count(), 2);
        }
        assert_eq!(styles.matches(r#"quotePrefix="1""#).count(), 2);
        let broken = styles.replace("numFmtId=\"169\"", "numFmtId=\"164\"");
        let duplicate = with_parts(&out, &[(&path, broken.as_bytes())])?;
        assert!(matches!(
            session.open_bytes(&duplicate),
            Err(Error::InvalidXml)
        ));
    }
    Ok(())
}

#[test]
fn xlsx_rejects_oversize_custom_format_without_truncating_it() -> Result<()> {
    for class in [Strict, Transitional] {
        let code = |n: usize| format!("0\"{}\"", "n".repeat(n - 3));
        let data = encoded(Xlsx(class), &[&code(254)])?;
        let mut session = Session::default();
        let id = session.open_bytes(&data)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let cell = address(before.model().order()[0], 0);
        let after = doc.edit(before.version(), |tx| {
            edit::set_number_format(tx, cell, Some(code(255)))
        });
        assert!(matches!(after, Err(ModelError::ResourceLimit)));
        assert_eq!(doc.snapshot()?.version(), before.version());
        assert_eq!(
            workbook::table(before.model(), cell.table)?.number_format(0, 0),
            Some(code(254).as_str())
        );
        assert_eq!(session.encode(&before, SaveTarget::NewFile)?, data);
    }
    Ok(())
}
