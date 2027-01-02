use super::*;
use crate::{Conformance, DocumentApp, Package};
use eoc_model::{CellValue, ModelError, Object};
use eoc_table::workbook::{
    add_sheet, copy_sheet, define_name, move_sheet, rename_sheet, set_visibility, table,
};

const MAIN: &str = "xl/workbook.xml";
const FIRST: &str = "xl/worksheets/sheet1.xml";

#[test]
fn new_tab_owns_its_data_and_hidden_copies_keep_distinct_links() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let mut input = opc::blank(DocumentApp::Table, class)?;
        let blank = input.text(FIRST)?;
        let selected = blank.replace(
            r#"workbookViewId="0""#,
            r#"workbookViewId="0" tabSelected="1""#,
        );
        assert_ne!(selected, blank);
        let filled = "<sheetData><row><c><v>17</v></c></row></sheetData>";
        input.set(FIRST, selected.replace("<sheetData/>", filled))?;
        let (package, doc) = Package::open(&input.encode()?)?;
        let start = doc.snapshot()?;
        let first = start.model().order()[0];
        let changed = doc.edit(start.version(), |tx| {
            let added = add_sheet(tx, "A' B")?;
            let mut data = table(tx.model(), added)?.clone();
            data.set_value(9, 7, CellValue::Formula("=Sheet1!A1".into()))
                .map_err(|_| ModelError::InvalidLocation)?;
            tx.replace(added, Object::Table(data))?;
            let copy = copy_sheet(tx, first, "_x0041_")?;
            define_name(tx, Some(copy), "N", "=1")?;
            set_visibility(tx, copy, SheetVisibility::Hidden)?;
            set_visibility(tx, first, SheetVisibility::VeryHidden)?;
            move_sheet(tx, copy, 0)
        })?;
        let bytes = package.encode(&changed)?;
        let output = Parts::read(&bytes)?;
        let (xml, paths) = crate::sheet::worksheets(&Opc::open(&output)?)?;
        assert_eq!(
            paths,
            [
                "xl/worksheets/sheet2.xml",
                FIRST,
                "xl/worksheets/sheet3.xml"
            ]
        );
        for path in &paths[..2] {
            assert!(output.text(path)?.contains(r#"tabSelected="0""#));
        }
        let view = xml
            .descendants()
            .find(|n| n.has_tag_name("workbookView"))
            .unwrap();
        assert_eq!(view.attribute("activeTab"), Some("2"));
        assert_eq!(view.attribute("firstSheet"), Some("2"));
        assert!(xml.input_text().contains("_x005F_x0041_"));
        let (reopened, loaded) = Package::open(&bytes)?;
        let saved = loaded.snapshot()?;
        let model = saved.model();
        let ids = model.order();
        assert_eq!(ids.len(), 3);
        for (&a, &b) in ids.iter().zip(changed.model().order()) {
            assert_eq!(model.sheet(a), changed.model().sheet(b));
        }
        assert_eq!(table(model, ids[0])?.value(0, 0), CellValue::Number(17.));
        assert_eq!(table(model, ids[2])?.formula(9, 7), Some("=Sheet1!A1"));
        assert_eq!(model.defined_name(Some(ids[0]), "N").unwrap().formula, "=1");
        let deleted = loaded.edit(saved.version(), |tx| {
            set_visibility(tx, ids[0], SheetVisibility::Visible)?;
            tx.remove(ids[2])?;
            Ok(())
        })?;
        let smaller = Parts::read(&reopened.encode(&deleted)?)?;
        assert!(!smaller.contains(&paths[2]));
        let (main, remaining) = crate::sheet::worksheets(&Opc::open(&smaller)?)?;
        assert_eq!(remaining, paths[..2]);
        let view = main
            .descendants()
            .find(|n| n.has_tag_name("workbookView"))
            .unwrap();
        assert_eq!(view.attribute("activeTab"), Some("0"));
        assert_eq!(view.attribute("firstSheet"), Some("0"));
    }
    Ok(())
}

#[test]
fn stale_defined_names_cannot_be_captured_by_a_fresh_sheet() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let mut input = opc::blank(DocumentApp::Table, class)?;
        input.set(MAIN,input.text(MAIN)?.replace("</sheets>",
            r#"</sheets><definedNames><definedName name="N">Sheet1!$A$1</definedName></definedNames>"#))?;
        let (package, doc) = Package::open(&input.encode()?)?;
        let start = doc.snapshot()?;
        let first = start.model().order()[0];
        let stale = doc.edit(start.version(), |tx| {
            let mut old = tx.model().sheet(first).unwrap().clone();
            old.name = "A' B".into();
            tx.set_sheet(first, old)?;
            add_sheet(tx, "Sheet1")?;
            Ok(())
        })?;
        assert_eq!(package.encode(&stale), Err(Error::Unrepresentable));
        let restored = doc.undo(stale.version())?;
        let updated = doc.edit(restored.version(), |tx| {
            rename_sheet(tx, first, "A' B")?;
            add_sheet(tx, "Sheet1")?;
            Ok(())
        })?;
        let (_, loaded) = Package::open(&package.encode(&updated)?)?;
        assert_eq!(
            loaded
                .snapshot()?
                .model()
                .defined_name(None, "N")
                .unwrap()
                .formula,
            "='A'' B'!$A$1"
        );
    }
    Ok(())
}

#[test]
fn a_copied_sheet_keeps_extensions_and_links_and_a_protected_one_is_not_copied() -> Result<()> {
    for suffix in [
        r#"<sheetProtection sheet="1" password="FFFF"/>"#,
        r#"<extLst><ext uri="urn:test"/></extLst>"#,
        r#"<hyperlinks><hyperlink ref="A1" location="A!A1"/></hyperlinks>"#,
    ] {
        let mut input = opc::blank(DocumentApp::Table, Conformance::Strict)?;
        input.set(
            FIRST,
            input
                .text(FIRST)?
                .replace("</worksheet>", &format!("{suffix}</worksheet>")),
        )?;
        let (package, doc) = Package::open(&input.encode()?)?;
        let start = doc.snapshot()?;
        let first = start.model().order()[0];
        let copied = doc.edit(start.version(), |tx| {
            copy_sheet(tx, first, "Copy").map(drop)
        });
        if suffix.contains("Protection") {
            assert!(matches!(copied, Err(ModelError::Restricted { .. })));
            continue;
        }
        let output = Parts::read(&package.encode(&copied?)?)?;
        for path in [FIRST, "xl/worksheets/sheet2.xml"] {
            assert!(output.text(path)?.contains(suffix), "{path}");
        }
    }
    Ok(())
}
