use super::*;
use crate::xml;
use crate::{Conformance, FileFormat, Package};
use eoc_model::{CellDirection, EMU_PER_LOGICAL_PX, EMU_PER_PT, EMU_PER_TWIP, GridPanes, Object};

const PIXEL: u64 = EMU_PER_LOGICAL_PX as u64;
const POINT: u64 = EMU_PER_PT as u64;
const NONE: SheetProtection = SheetProtection::None;
const LOCKED: SheetProtection = SheetProtection::Locked;
const SOURCE: SheetProtection = SheetProtection::Source;
const CLASSES: [Conformance; 2] = [Conformance::Strict, Conformance::Transitional];

fn load(source: &str, formats: &Formats<'_>) -> Result<Table> {
    let doc = xml::parse(source)?;
    let mut table = Table::new(ROWS, COLUMNS)?;
    let sheet = doc.root_element();
    let mut reader = Reader::new(sheet, formats)?;
    reader.rows(sheet, 0, &mut table, formats)?;
    reader.finish(sheet, &mut table, formats)?;
    Ok(table)
}

#[test]
fn blank_packages_keep_sheet_defaults_overrides_outlines_and_frozen_rtl_views() -> Result<()> {
    for class in CLASSES {
        let (package, doc) = Package::create(FileFormat::Xlsx(class))?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let Object::Table(original) = before.model().object(id)? else {
            return Err(Error::InvalidPackage);
        };
        let mut edited = original.clone();
        let grid = edited.grid_mut();
        grid.rows.set_default_size(Some(18 * POINT))?;
        grid.columns.set_default_size(Some(80 * PIXEL))?;
        grid.rows.set_size(2..5, Some(27 * POINT))?;
        grid.rows.set_size(ROWS - 1..ROWS, Some(21 * POINT))?;
        grid.columns.set_size(4..9, Some(120 * PIXEL))?;
        grid.rows.set_hidden(7..9, true)?;
        grid.rows.set_group(2..6, Some(true))?;
        grid.rows.set_group(3..5, Some(false))?;
        grid.columns.set_group(2..5, Some(true))?;
        grid.rtl = true;
        grid.freeze(2, 2)?;
        doc.edit(before.version(), |tx| {
            tx.replace(id, Object::Table(edited.clone()))
        })?;
        let bytes = package.encode(&doc.snapshot()?)?;
        let (reopened, book) = Package::open(&bytes)?;
        let snapshot = book.snapshot()?;
        let Object::Table(copy) = snapshot.model().object(snapshot.model().order()[0])? else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(copy.grid(), edited.grid());
        assert_eq!(copy.cells().count(), 0);
        let source = std::str::from_utf8(reopened.part("xl/worksheets/sheet1.xml")?)
            .map_err(|_| Error::InvalidXml)?;
        let data = xml::parse(source)?;
        let root = data.root_element();
        assert_eq!(
            children(child(root, "sheetData")?.ok_or(Error::InvalidXml)?, "row").count(),
            8
        );
        assert_eq!(
            child(root, "sheetFormatPr")?
                .unwrap()
                .attribute("outlineLevelRow"),
            Some("2")
        );
        assert!(source.contains(r#"topLeftCell="C3""#));
    }
    Ok(())
}

#[test]
fn allocated_cells_use_their_own_xf_and_unallocated_cells_inherit_row_then_column() -> Result<()> {
    for class in CLASSES {
        let ns = class.sheet();
        let styles = format!(
            r#"<styleSheet xmlns="{ns}"><cellXfs count="4">
            <xf/><xf applyProtection="1"><alignment wrapText="1" readingOrder="2"/><protection locked="0"/></xf>
            <xf><alignment textRotation="90"/></xf><xf><alignment textRotation="180"/></xf></cellXfs></styleSheet>"#
        );
        let doc = xml::parse(&styles)?;
        let mut formats = constraints::formats(Some(doc.root_element()))?;
        let text = format!(
            r#"<worksheet xmlns="{ns}"><cols><col min="2" max="5" style="1" width="12"/></cols>
            <sheetData><row r="1"><c r="C1"/><c r="D1" s="2"/></row>
            <row r="3" s="3" customFormat="true"><c r="C3" s="1"/><c r="D3" s="0"/></row>
            <row r="4" s="3" customFormat="0"/></sheetData></worksheet>"#
        );
        let doc = crate::xml::parse(&text)?;
        formats.load_columns(doc.root_element())?;
        formats.load_rows(doc.root_element(), 0)?;
        let table = load(&text, &formats)?;
        let grid = table.grid().unwrap();
        assert_eq!(grid.direction(0, 1), CellDirection::RightToLeft);
        assert!(!grid.is_locked(0, 1) && grid.is_wrapped(0, 1));
        assert!(grid.is_locked(0, 2) && !grid.is_wrapped(0, 2));
        assert_eq!(grid.direction(0, 3), CellDirection::BottomToTop);
        assert_eq!(grid.direction(2, 0), CellDirection::TopToBottom);
        assert!(grid.is_locked(2, 1) && !grid.is_wrapped(2, 1));
        assert!(!grid.is_locked(2, 2) && grid.is_wrapped(2, 2));
        assert_eq!(grid.direction(2, 3), CellDirection::LeftToRight);
        assert_eq!(grid.direction(3, 2), CellDirection::RightToLeft);
        assert!(grid.is_wrapped(ROWS - 1, 4));
        let doc = xml::parse(&text)?;
        let sheet = doc.root_element();
        let mut rows = children(child(sheet, "sheetData")?.unwrap(), "row");
        let first = rows.next().unwrap();
        assert_eq!(inherited_style(sheet, first, 0)?, None);
        assert_eq!(inherited_style(sheet, first, 1)?, Some(1));
        assert_eq!(inherited_style(sheet, rows.next().unwrap(), 1)?, Some(3));
        assert_eq!(inherited_style(sheet, rows.next().unwrap(), 1)?, Some(1));
    }
    Ok(())
}

#[test]
fn editing_one_column_keeps_the_other_widths_style_ids_and_foreign_nodes() -> Result<()> {
    for class in CLASSES {
        let ns = class.sheet();
        let data = r#"<x:c r="B2" s="4"><x:v>42</x:v></x:c>"#;
        let extra = r#"<x:extLst><x:ext uri="17"><a:b/></x:ext></x:extLst>"#;
        let source = format!(
            r#"<x:worksheet xmlns:x="{ns}" xmlns:a="urn:1">
            <x:sheetViews><x:sheetView workbookViewId="0" rightToLeft="true" zoomScale="145">
            <x:pane state="frozenSplit" xSplit="2" ySplit="1" topLeftCell="C2"/>
            <x:selection pane="bottomRight" activeCell="C3" sqref="C3"/></x:sheetView>
            <x:sheetView workbookViewId="1" zoomScale="75"/></x:sheetViews>
            <x:sheetFormatPr baseColWidth="8" defaultRowHeight="14.5"/>
            <x:cols><x:col min="1" max="10" style="7" width="10.25" customWidth="1" phonetic="1"/></x:cols>
            <x:sheetData><x:row r="2" s="2" a:t="1" ht="22.25">{data}</x:row></x:sheetData>{extra}</x:worksheet>"#
        );
        let formats = Formats::default();
        let old = load(&source, &formats)?;
        let before = old.grid().unwrap();
        assert_eq!(
            before.panes(),
            GridPanes::Frozen {
                rows: 1,
                columns: 2
            }
        );
        assert_eq!(before.columns.default_size(), Some(61 * PIXEL));
        assert_eq!(before.rows.size(1), Some(22 * POINT + POINT / 4));
        assert_eq!(write(&old, &old, NONE, NONE, ns, &source)?, source);
        let mut new = old.clone();
        let grid = new.grid_mut();
        grid.rtl = false;
        grid.split(821 * EMU_PER_TWIP as u64, 120 * EMU_PER_TWIP as u64)?;
        grid.columns.set_size(1..2, Some(48 * PIXEL))?;
        grid.rows.set_hidden(1..2, true)?;
        grid.rows.set_size(4..5, Some(28 * POINT))?;
        let output = write(&old, &new, NONE, NONE, ns, &source)?;
        assert_eq!(load(&output, &formats)?.grid(), new.grid());
        assert!(output.contains(extra) && output.contains(data));
        assert!(output.contains(r#"a:t="1""#));
        assert!(output.contains(r#"<x:sheetView workbookViewId="1" zoomScale="75"/>"#));
        assert_eq!(output.matches(r#"style="7""#).count(), 3);
        assert_eq!(output.matches(r#"width="10.25""#).count(), 2);
        assert_eq!(output.matches(r#"phonetic="1""#).count(), 3);
        let mut cleared = new.clone();
        cleared.grid_mut().freeze(0, 0)?;
        let output = write(&new, &cleared, NONE, NONE, ns, &output)?;
        assert!(!output.contains("<x:pane"));
        assert!(output.contains(r#"activeCell="C3" sqref="C3""#));
    }
    Ok(())
}

#[test]
fn public_range_edits_keep_existing_exceptions_and_never_turn_acl_entries_into_public_ranges()
-> Result<()> {
    for class in CLASSES {
        let ns = class.sheet();
        let acl = r#"<protectedRange name="2" sqref="D1" securityDescriptor="1"/>"#;
        let pwd = r#"<protectedRange name="3" sqref="E1" password="1234"/>"#;
        let source = format!(
            r#"<worksheet xmlns="{ns}"><sheetData><row><c s="2"/></row></sheetData>
            <protectedRanges><protectedRange name="_EOC_1" sqref="B1:C2"/>{acl}{pwd}</protectedRanges>
            <mergeCells count="1"><mergeCell ref="F1:G1"/></mergeCells></worksheet>"#
        );
        let mut formats = Formats::default();
        formats.unlocked.insert(2);
        let old = load(&source, &formats)?;
        let grid = old.grid().unwrap();
        assert!(!grid.is_locked(0, 0) && !grid.is_locked(1, 1));
        assert!(grid.is_locked(0, 3) && grid.is_locked(0, 4));
        let mut new = old.clone();
        new.grid_mut().set_locked(0..2, 2..3, true)?;
        new.grid_mut().set_locked(4..ROWS, 4..COLUMNS, false)?;
        let output = write(&old, &new, NONE, LOCKED, ns, &source)?;
        assert!(output.contains(acl) && output.contains(pwd));
        assert!(output.contains(r#"name="_EOC_1" sqref="B1:B2""#));
        assert!(output.contains(r#"name="_EOC_2" sqref="E5:XFD1048576""#));
        assert!(!output.contains(r#"sqref="A1"#));
        assert!(
            output.find("<sheetProtection").unwrap() < output.find("<protectedRanges").unwrap()
        );
        let doc = xml::parse(&output)?;
        assert_eq!(protection(doc.root_element())?, LOCKED);
        assert_eq!(load(&output, &formats)?.grid(), new.grid());
        let unlocked = write(&new, &new, LOCKED, NONE, ns, &output)?;
        assert_eq!(protection(xml::parse(&unlocked)?.root_element())?, NONE);
        assert!(unlocked.contains(acl) && unlocked.contains(pwd));
        for col in [3, 4] {
            let mut forbidden = old.clone();
            forbidden.grid_mut().set_locked(0..1, col..col + 1, false)?;
            assert_eq!(
                write(&old, &forbidden, NONE, LOCKED, ns, &source),
                Err(Error::Unrepresentable)
            );
        }
        for attr in [
            r#"hashValue="AA==""#,
            r#"password="3210x""#,
            r#"selectLockedCells="1""#,
        ] {
            let source = source.replace(
                "</sheetData>",
                &format!(r#"</sheetData><sheetProtection sheet="true" {attr}/>"#),
            );
            assert_eq!(protection(xml::parse(&source)?.root_element())?, SOURCE);
            assert_eq!(write(&old, &old, SOURCE, SOURCE, ns, &source)?, source);
            assert_eq!(
                write(&old, &old, SOURCE, NONE, ns, &source),
                Err(Error::Unrepresentable)
            );
            assert_eq!(
                write(&old, &new, SOURCE, SOURCE, ns, &source),
                Err(Error::Unrepresentable)
            );
        }
    }
    Ok(())
}

#[test]
fn outline_summaries_can_precede_details_and_expanding_keeps_unrelated_hidden_tracks() -> Result<()>
{
    for class in CLASSES {
        let ns = class.sheet();
        let source = format!(
            r#"<worksheet xmlns="{ns}">
            <sheetPr><outlinePr summaryBelow="false" summaryRight="false"/></sheetPr>
            <cols><col min="1" max="1" collapsed="1"/>
            <col min="2" max="5" outlineLevel="1" hidden="1"/><col min="9" max="10" width="0"/></cols>
            <sheetData><row r="1" collapsed="1"/><row r="2" outlineLevel="1" hidden="1"/>
            <row r="3" outlineLevel="1" hidden="1"/><row r="5" ht="0"/></sheetData></worksheet>"#
        );
        let formats = Formats::default();
        let old = load(&source, &formats)?;
        let grid = old.grid().unwrap();
        assert_eq!(grid.rows.groups().next(), Some((1..3, true)));
        assert_eq!(grid.columns.groups().next(), Some((1..5, true)));
        assert_eq!(grid.rows.hidden().next(), Some(4..5));
        assert_eq!(grid.columns.hidden().next(), Some(8..10));
        let mut new = old.clone();
        let grid = new.grid_mut();
        grid.columns.set_group(1..5, Some(false))?;
        grid.rows.set_group(1..3, Some(false))?;
        grid.columns.set_hidden(8..9, false)?;
        let expanded = write(&old, &new, NONE, NONE, ns, &source)?;
        let copy = load(&expanded, &formats)?;
        assert_eq!(copy.grid(), new.grid());
        let grid = copy.grid().unwrap();
        assert!(!grid.rows.is_hidden(1) && !grid.columns.is_hidden(4));
        assert!(grid.rows.is_hidden(4) && grid.columns.is_hidden(9));
        assert!(!grid.columns.is_hidden(8));
    }
    Ok(())
}

#[test]
fn zero_height_uses_sparse_exceptions_even_when_the_last_row_is_visible() -> Result<()> {
    let ns = CLASSES[0].sheet();
    let source = format!(r#"<worksheet xmlns="{ns}"><sheetData/></worksheet>"#);
    let old = Table::new(ROWS, COLUMNS)?;
    let mut new = old.clone();
    new.grid_mut().rows.set_hidden(0..ROWS - 1, true)?;
    let output = write(&old, &new, NONE, NONE, ns, &source)?;
    assert_eq!(output.matches("<row ").count(), 1);
    assert!(output.contains(r#"zeroHeight="1""#));
    assert!(output.contains(r#"r="1048576""#));
    assert_eq!(load(&output, &Formats::default())?.grid(), new.grid());
    let restored = write(&new, &old, NONE, NONE, ns, &output)?;
    assert!(load(&restored, &Formats::default())?.grid().is_none());
    Ok(())
}

#[test]
fn invalid_native_ranges_levels_and_coordinates_are_rejected_without_dropping_source_data()
-> Result<()> {
    let ns = CLASSES[1].sheet();
    let formats = Formats::default();
    for bad in [
        r#"<cols><col min="0" max="1"/></cols><sheetData/>"#,
        r#"<cols><col min="3" max="2"/></cols><sheetData/>"#,
        r#"<cols><col min="1" max="16385"/></cols><sheetData/>"#,
        r#"<cols><col min="1" max="1" width="NaN"/></cols><sheetData/>"#,
        r#"<sheetData><row r="1" ht="-1"/></sheetData>"#,
        r#"<sheetData><row r="1" outlineLevel="8"/></sheetData>"#,
        r#"<sheetViews><sheetView workbookViewId="0"><pane state="frozen" ySplit="1.5"/></sheetView></sheetViews><sheetData/>"#,
        r#"<sheetViews><sheetView workbookViewId="0"><pane xSplit="-1"/></sheetView></sheetViews><sheetData/>"#,
    ] {
        let source = format!(r#"<worksheet xmlns="{ns}">{bad}</worksheet>"#);
        assert_eq!(load(&source, &formats), Err(Error::InvalidXml));
    }
    let source = format!(
        r#"<worksheet xmlns="{ns}" xmlns:a="urn:1"><cols><col min="1" max="4" width="10" a:id="1"/></cols><sheetData/></worksheet>"#
    );
    let old = load(&source, &formats)?;
    let mut unsafe_split = old.clone();
    unsafe_split.grid_mut().columns.set_hidden(1..2, true)?;
    assert_eq!(
        write(&old, &unsafe_split, NONE, NONE, ns, &source),
        Err(Error::Unrepresentable)
    );
    let mut fractional = old.clone();
    fractional
        .grid_mut()
        .columns
        .set_size(0..4, Some(PIXEL + 1))?;
    assert_eq!(
        write(&old, &fractional, NONE, NONE, ns, &source),
        Err(Error::Unrepresentable)
    );
    let mut excessive = old.clone();
    for i in 0..8 {
        excessive
            .grid_mut()
            .rows
            .set_group(i..20 - i, Some(false))?;
    }
    assert_eq!(
        write(&old, &excessive, NONE, NONE, ns, &source),
        Err(Error::Unrepresentable)
    );
    assert_eq!(write(&old, &old, NONE, NONE, ns, &source)?, source);
    Ok(())
}
