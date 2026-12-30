use super::*;
use eoc::model::{CellAddress, CellValue, WORKSHEET_COLUMNS as COLS, WORKSHEET_ROWS as ROWS};
use eoc::table::{edit, workbook::table};
use eoc::{StreamPhase, StreamProgress};
use std::cell::Cell;
use std::rc::Rc;

const SHEET: &str = "xl/worksheets/sheet1.xml";

fn cell(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn initial(class: Conformance) -> Result<Vec<u8>> {
    let mut s = Session::default();
    let id = s.create(Xlsx(class))?;
    let doc = s.document(id)?;
    let base = doc.snapshot()?;
    let sheet = base.model().order()[0];
    let state = doc.edit(base.version(), |tx| {
        edit::set_number_format(tx, cell(sheet, 0, 0), Some("0.00".into()))
    })?;
    s.encode(&state, SaveTarget::NewFile)
}

fn sample(class: Conformance, content: &str) -> Result<Vec<u8>> {
    let source = initial(class)?;
    let sheet = part(&source, SHEET)?;
    let tree = roxmltree::Document::parse(&sheet).map_err(|_| Error::InvalidXml)?;
    let ns = tree.root_element().tag_name().namespace().unwrap();
    let xml =
        format!(r#"<worksheet xmlns="{ns}"><dimension ref="A1:XFD1048576"/>{content}</worksheet>"#);
    let styles = super::grid_bold::style_path(&source)?;
    let style = format!(
        r#"<styleSheet xmlns="{ns}">
        <numFmts count="2"><numFmt numFmtId="164" formatCode="0.000"/><numFmt numFmtId="165" formatCode="_xD800_"/></numFmts>
        <fonts count="2"><font/><font><b val="invalid"/></font></fonts>
        <cellXfs count="5"><xf/><xf numFmtId="2"/><xf numFmtId="164"/><xf numFmtId="165"/><xf fontId="1"/></cellXfs>
        </styleSheet>"#
    );
    with_parts(
        &source,
        &[(SHEET, xml.as_bytes()), (&styles, style.as_bytes())],
    )
}

#[test]
fn sparse_column_defaults_respect_row_and_explicit_general_without_expanding_used_range()
-> Result<()> {
    let raw = r#"<cols><col min="2" max="16384" style="1"/></cols><sheetData>
        <row r="1"><c r="D1"/><c r="E1" s="0"/><c r="F1" s="2"/></row>
        <row r="3" s="2" customFormat="true"><c r="C3" s="1"/></row>
        <row r="1048576"><c r="XFD1048576" s="1"/></row></sheetData>"#;
    for class in [Strict, Transitional] {
        let bytes = sample(class, raw)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let tid = start.model().order()[0];
        let data = table(start.model(), tid)?;
        assert!(data.allocated_blocks() <= 2);
        assert_eq!(data.number_format(0, 1), Some("0.00"));
        assert_eq!(data.number_format(0, 3), None);
        assert_eq!(data.number_format(0, 4), None);
        assert_eq!(data.number_format(0, 5), Some("0.000"));
        assert_eq!(data.number_format(2, 0), Some("0.000"));
        assert_eq!(data.number_format(2, 2), Some("0.00"));
        assert_eq!(data.number_format(ROWS - 1, COLS - 1), Some("0.00"));
        let changed = doc.edit(start.version(), |tx| {
            edit::set_value(tx, cell(tid, ROWS - 2, COLS - 1), CellValue::Number(88.5))?;
            edit::set_value(tx, cell(tid, 2, 9), CellValue::Number(2.5))?;
            edit::set_number_format(tx, cell(tid, 100_000, 100), None)?;
            edit::set_number_format(tx, cell(tid, 0, 5), Some("0%".into()))
        })?;
        let saved = session.encode(&changed, SaveTarget::NewFile)?;
        let content = part(&saved, SHEET)?;
        assert!(content.len() < 4096, "{content}");
        let (_, again) = Package::open(&saved)?;
        let next = again.snapshot()?;
        let data = table(next.model(), next.model().order()[0])?;
        assert!(data.same_number_formats(table(changed.model(), tid)?, 16_384)?);
        assert_eq!(data.number_format(ROWS - 2, COLS - 1), Some("0.00"));
        assert_eq!(data.number_format(2, 9), Some("0.000"));
        assert_eq!(data.number_format(100_000, 100), None);
        assert_eq!(data.number_format(100_001, 100), Some("0.00"));
        assert_eq!(data.number_format(0, 5), Some("0%"));
        let style = part(&saved, &super::grid_bold::style_path(&saved)?)?;
        assert!(style.contains(r#"formatCode="_xD800_""#));
        assert!(style.contains(r#"<b val="invalid"/>"#));
    }
    Ok(())
}

#[test]
fn bad_unused_formats_are_preserved_and_fail_when_referenced() -> Result<()> {
    for class in [Strict, Transitional] {
        for index in [3, 4] {
            let bytes = sample(
                class,
                &format!(r#"<sheetData><row r="1"><c r="A1" s="{index}"/></row></sheetData>"#),
            )?;
            assert!(matches!(Package::open(&bytes), Err(Error::InvalidXml)));
        }
    }
    Ok(())
}

#[test]
fn entire_styled_columns_survive_sparse_overrides_column_splits_and_history() -> Result<()> {
    for class in [Strict, Transitional] {
        let mut s = Session::default();
        let id = s.create(Xlsx(class))?;
        let doc = s.document(id)?;
        let start = doc.snapshot()?;
        let sheet = start.model().order()[0];
        let next = doc.edit(start.version(), |tx| {
            edit::configure(tx, sheet, |grid| {
                grid.set_number_format(0..ROWS, 1..COLS, Some("0.00"))?;
                grid.set_wrap(0..ROWS, 1..5, true)?;
                grid.set_bold(0..ROWS, 1..5, true)
            })?;
            edit::set_number_format(tx, cell(sheet, 506, 3), None)?;
            edit::set_value(tx, cell(sheet, ROWS - 1, 2), CellValue::Number(52.5))
        })?;
        let saved = s.encode(&next, SaveTarget::NewFile)?;
        let raw = part(&saved, SHEET)?;
        assert!(raw.len() < 4096, "{raw}");
        assert!(raw.matches("<col ").count() <= 3, "{raw}");
        let second = s.open_bytes(&saved)?;
        let doc = s.document(second)?;
        let first = doc.snapshot()?;
        let tid = first.model().order()[0];
        let check = table(first.model(), tid)?;
        assert!(check.same_number_formats(table(next.model(), sheet)?, 16_384)?);
        assert!(check.grid().unwrap().is_bold(506, 3));
        assert!(check.grid().unwrap().is_wrapped(ROWS - 1, 2));
        assert_eq!(check.number_format(506, 3), None);
        assert_eq!(check.number_format(ROWS - 1, COLS - 1), Some("0.00"));
        let split = doc.edit(first.version(), |tx| {
            edit::configure(tx, tid, |grid| {
                grid.set_number_format(0..ROWS, 2..4, Some("0%"))?;
                grid.set_bold(0..ROWS, 3..4, false)
            })
        })?;
        let bytes = s.encode(&split, SaveTarget::NewFile)?;
        let raw = part(&bytes, SHEET)?;
        assert!(raw.len() < 8192, "{raw}");
        let (_, reopened) = Package::open(&bytes)?;
        let state = reopened.snapshot()?;
        let output = table(state.model(), state.model().order()[0])?;
        assert!(output.same_number_formats(table(split.model(), tid)?, 16_384)?);
        assert_eq!(output.number_format(500, 2), Some("0%"));
        assert_eq!(output.number_format(506, 3), Some("0%"));
        assert_eq!(output.number_format(506, 4), Some("0.00"));
        assert!(!output.grid().unwrap().is_bold(506, 3));
        let undone = doc.undo(split.version())?;
        assert!(table(undone.model(), tid)?.same_number_formats(check, 16_384)?);
        assert_eq!(s.encode(&undone, SaveTarget::NewFile)?, saved);
    }
    Ok(())
}

#[test]
fn workbook_session_checks_cancel_at_physical_row_boundaries_and_retries_with_the_same_file()
-> Result<()> {
    let mut rows = String::from("<sheetData>");
    for n in 1..=2048 {
        rows.push_str(&format!(r#"<row r="{n}"><c r="A{n}"><v>{n}</v></c></row>"#));
    }
    rows.push_str("</sheetData>");
    let bytes = sample(Strict, &rows)?;
    with_file(&bytes, |file| {
        let mut session = Session::default();
        let mut blocks = 0;
        assert_eq!(
            session.open_workbook(
                Source {
                    file,
                    credential: None
                },
                None,
                move |p| {
                    if p.phase == StreamPhase::Model {
                        blocks += 1
                    }
                    blocks == 3
                }
            ),
            Err(Error::Cancelled)
        );
        let progress = Rc::new(Cell::new(StreamProgress::default()));
        let event = progress.clone();
        let id = session.open_workbook(
            Source {
                file,
                credential: None,
            },
            Some(1),
            move |p| {
                event.set(p);
                false
            },
        )?;
        let p = progress.get();
        assert!(p.peaks.index_bytes > 0 && p.peaks.decoded_bytes > 0 && p.peaks.model_bytes > 0);
        assert_eq!(p.peaks.temporary_bytes, 0);
        assert!(session.prepare_workbook_load(id, 1, |_| false)?.is_none());
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let tid = before.model().order()[0];
        let after = doc.edit(before.version(), |tx| {
            edit::set_value(tx, cell(tid, 1500, 0), CellValue::Number(0.5))
        })?;
        assert_eq!(
            session.encode_workbook(&after, SaveTarget::Original, |p| p.phase
                == StreamPhase::Encode),
            Err(Error::Cancelled)
        );
        assert_eq!(doc.snapshot()?.version(), after.version());
        let saved = session.encode_workbook(&after, SaveTarget::Original, |_| false)?;
        let reopened = session.open_workbook_bytes(&saved, None, |_| false)?;
        let state = session.document(reopened)?.snapshot()?;
        assert_eq!(
            table(state.model(), state.model().order()[0])?
                .cell(1500, 0)
                .unwrap()
                .text,
            "0.5"
        );
        Ok(())
    })
}

#[test]
fn sparse_column_formats_do_not_expand_when_converting_between_xlsx_and_ods() -> Result<()> {
    for class in [Strict, Transitional] {
        let mut s = Session::default();
        let id = s.create(Xlsx(class))?;
        let doc = s.document(id)?;
        let start = doc.snapshot()?;
        let sheet = start.model().order()[0];
        let next = doc.edit(start.version(), |tx| {
            edit::configure(tx, sheet, |grid| {
                grid.set_number_format(0..ROWS, 1..8, Some("0.00"))
            })?;
            edit::set_value(tx, cell(sheet, ROWS - 1, 1), CellValue::Number(7.5))?;
            edit::set_number_format(tx, cell(sheet, ROWS / 2, 5), None)?;
            edit::set_number_format(tx, cell(sheet, ROWS - 3, 3), Some("0%".into()))
        })?;
        let original = table(next.model(), sheet)?;
        let bytes = s.encode(&next, SaveTarget::NewFile)?;
        let (xlsx, doc) = Package::open(&bytes)?;
        for v in [
            OdfVersion::V1_2,
            OdfVersion::V1_3,
            OdfVersion::V1_4,
            OdfVersion::V1_4Extended,
        ] {
            let ods_bytes = xlsx
                .plan_conversion(&doc.snapshot()?, Ods(v))?
                .encode_confirmed()?;
            let content = part(&ods_bytes, "content.xml")?;
            assert!(content.len() < 32_768, "{v:?} {}", content.len());
            let (ods, reopened) = Package::open(&ods_bytes)?;
            let state = reopened.snapshot()?;
            let data = table(state.model(), state.model().order()[0])?;
            assert!(data.same_number_formats(original, 65_536)?);
            assert_eq!(data.value(ROWS - 1, 1), CellValue::Number(7.5));
            let output = ods
                .plan_conversion(&state, Xlsx(class))?
                .encode_confirmed()?;
            assert!(part(&output, SHEET)?.len() < 8192);
            let (_, result) = Package::open(&output)?;
            let snapshot = result.snapshot()?;
            let data = table(snapshot.model(), snapshot.model().order()[0])?;
            assert!(data.same_number_formats(original, 65_536)?);
            assert!(data.allocated_blocks() <= 3);
        }
    }
    Ok(())
}
