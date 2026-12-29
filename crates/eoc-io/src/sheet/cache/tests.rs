use eoc_model::CalculatedValue::{Blank, Boolean, Number, Text};
use eoc_model::{CellAddress, Document};

use super::*;
use crate::{Conformance, DocumentApp, Package, opc};

const ORIGINAL: &str = "初版往返校验文本";
const REVISED: &str = "修订后往返校验文本";
const MAIN: &str = "xl/workbook.xml";
const SHEET: &str = "xl/worksheets/sheet1.xml";
const CLASSES: [Conformance; 2] = [Conformance::Strict, Conformance::Transitional];

fn workbook(class: Conformance, cells: &str, suffix: &str) -> Result<Parts> {
    let mut parts = opc::blank(DocumentApp::Table, class)?;
    let ns = class.sheet();
    parts.set(
        SHEET,
        format!(r#"<worksheet xmlns="{ns}"><sheetData><row>{cells}</row></sheetData></worksheet>"#),
    )?;
    let main = parts
        .text(MAIN)?
        .replace("</workbook>", &format!("{suffix}</workbook>"));
    parts.set(MAIN, main)?;
    Ok(parts)
}

fn publish(
    doc: &Document,
    values: impl IntoIterator<Item = (u32, CalculatedValue)>,
    recalculate: Option<bool>,
) -> Result<Snapshot> {
    let snapshot = doc.snapshot()?;
    let table = snapshot.model().order()[0];
    let mut ticket = doc.begin_calculation(snapshot.version())?;
    if let Some(flag) = recalculate {
        ticket.set_recalculate_on_load(flag);
    }
    let updates = values.into_iter().map(|(column, value)| {
        (
            CellAddress {
                table,
                row: 0,
                column,
            },
            value,
        )
    });
    Ok(doc.publish_calculation(ticket, updates)?)
}

#[test]
fn typed_caches_keep_formulas_styles_extensions_and_equal_numeric_text() -> Result<()> {
    let text = format!(" {REVISED}<&>\r_x0041_\0 ");
    let encoded = strings::encode(&text)?;
    let cells = format!(
        r#"<c r='A1' s='0' t='str'><f t='normal' ca='1'>1+2</f><v>{ORIGINAL}</v></c>
        <c r='B1'><f>F1</f><v xml:space='default'>0</v></c>
        <c><f>G1</f><extLst/></c>
        <c><f>1+2</f><v>3.0E0</v></c>
        <c t='n'><f>H1</f><v/></c>
        <c t='str'><v xml:space='preserve'>{encoded}</v></c>
        <c t='b'><v>1</v></c><c t='str'><v/></c>"#
    );
    let updates = [
        (0, Number(3.0)),
        (1, Text(text)),
        (2, Boolean(true)),
        (3, Number(3.0)),
        (4, Text(String::new())),
    ];
    for class in CLASSES {
        let parts = workbook(
            class,
            &cells,
            r#"<calcPr calcMode="manual" fullCalcOnLoad="1"/>"#,
        )?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let result = publish(&doc, updates.clone(), None)?;
        assert_eq!(result.calculated_cells().count(), 4);
        let bytes = package.encode(&result)?;
        let out = Parts::read(&bytes)?;
        for path in parts.names().filter(|path| *path != SHEET) {
            assert_eq!(out.bytes(path)?, parts.bytes(path)?);
        }
        let expected = parts
            .text(SHEET)?
            .replace("s='0' t='str'", "s='0' t='n'")
            .replace(ORIGINAL, "3")
            .replace("<c r='B1'>", r#"<c t="str" r='B1'>"#)
            .replace(
                "xml:space='default'>0",
                &format!("xml:space='preserve'>{encoded}"),
            )
            .replace(
                "<c><f>G1</f>",
                &format!(r#"<c t="b"><f>G1</f><v xmlns="{}">1</v>"#, class.sheet()),
            )
            .replace("<c t='n'><f>H1</f><v/>", "<c t='str'><f>H1</f><v></v>");
        assert_eq!(out.text(SHEET)?, expected);
        let (saved, reopened) = Package::open(&bytes)?;
        let repeated = publish(&reopened, updates.clone(), Some(true))?;
        assert_eq!(repeated.calculated_cells().count(), 0);
        assert_eq!(repeated.recalculate_on_load(), None);
        let unchanged = Parts::read(&saved.encode(&repeated)?)?;
        for path in out.names() {
            assert_eq!(out.bytes(path)?, unchanged.bytes(path)?);
        }
    }
    Ok(())
}

#[test]
fn flag_only_edits_preserve_calculation_settings_and_workbook_order() -> Result<()> {
    for class in CLASSES {
        let inserted = format!(r#"<calcPr xmlns="{}" fullCalcOnLoad="1"/>"#, class.sheet());
        for (before, enabled, after) in [
            (
                "<definedNames/><extLst/>",
                true,
                format!("<definedNames/>{inserted}<extLst/>"),
            ),
            (
                "<calcPr calcId='17' calcMode='manual'/>",
                true,
                r#"<calcPr fullCalcOnLoad="1" calcId='17' calcMode='manual'/>"#.into(),
            ),
            (
                "<calcPr fullCalcOnLoad='true' iterate='1'/>",
                false,
                "<calcPr fullCalcOnLoad='0' iterate='1'/>".into(),
            ),
        ] {
            let mut parts = workbook(class, "", before)?;
            assert_eq!(recalculate_on_load(&parts)?, !enabled);
            let original = parts.clone();
            let (_, doc) = Package::open(&parts.encode()?)?;
            let changes = publish(&doc, [], Some(enabled))?;
            write(&mut parts, &changes)?;
            assert_eq!(
                parts.text(MAIN)?,
                original.text(MAIN)?.replace(before, &after)
            );
            assert_eq!(recalculate_on_load(&parts)?, enabled);
            for path in original.names().filter(|name| *name != MAIN) {
                assert!(original.unchanged(&parts, path));
            }
            let (_, reopened) = Package::open(&parts.encode()?)?;
            let same = publish(&reopened, [], Some(enabled))?;
            assert_eq!(same.recalculate_on_load(), None);
        }
    }
    Ok(())
}

#[test]
fn missing_unknown_empty_and_invalid_values_are_distinct() -> Result<()> {
    for (xml, expected) in [
        ("<c><v>1</v></c>", None),
        ("<c><f>1</f></c>", None),
        ("<c><f>1</f><v/></c>", None),
        ("<c t='e'><f>1/0</f><v>#DIV/0!</v></c>", None),
        ("<c t='str'><f>1</f><v/></c>", Some(Text(String::new()))),
        ("<c t='b'><f>1</f><v>0</v></c>", Some(Boolean(false))),
        ("<c><f>1</f><v>-2.5E-1</v></c>", Some(Number(-0.25))),
    ] {
        assert_eq!(cached(xml::parse(xml)?.root_element())?, expected);
    }
    for xml in [
        "<c><f>1</f><v>NaN</v></c>",
        "<c><f>1</f><v>1E309</v></c>",
        "<c t='b'><f>1</f><v>2</v></c>",
        "<c><f>1</f><v>1</v><v>2</v></c>",
        "<c><f>1</f><v><t/></v></c>",
        "<c t='str'><f>1</f><v>_xD800_</v></c>",
    ] {
        assert_eq!(
            cached(xml::parse(xml)?.root_element()),
            Err(Error::InvalidXml)
        );
    }
    for suffix in ["<calcPr/><calcPr/>", "<calcPr fullCalcOnLoad='2'/>"] {
        let parts = workbook(Conformance::Strict, "", suffix)?;
        assert_eq!(recalculate_on_load(&parts), Err(Error::InvalidXml));
    }
    Ok(())
}

#[test]
fn missing_or_ambiguous_targets_leave_every_part_unchanged() -> Result<()> {
    let first = "<c><f>1+2</f><v>1</v></c>";
    let second = "<c><f>2+2</f><v>1</v></c>";
    let class = Conformance::Strict;
    let source = workbook(class, &format!("{first}{second}"), "")?;
    let (_, doc) = Package::open(&source.encode()?)?;
    let changes = publish(&doc, [(0, Number(3.0)), (1, Number(4.0))], Some(true))?;
    for invalid in [
        "",
        "<c><v>1</v></c>",
        "<c><f t='shared' si='0'>2+2</f></c>",
        "<c><f t='array' ref='B1:C1'>2+2</f></c>",
        "<c><f t='dataTable' ref='B1:C1'/></c>",
        "<c><f si='1'>2+2</f></c>",
        "<c cm='1'><f>2+2</f></c>",
        "<c vm='1'><f>2+2</f></c>",
        "<c><f>2+2</f><v a='1'>1</v></c>",
        "<c><f>2+2</f></c><c><f t='array' ref='B1:C1'>2+2</f></c>",
    ] {
        let mut out = workbook(class, &format!("{first}{invalid}"), "")?;
        let original = out.clone();
        assert_eq!(write(&mut out, &changes), Err(Error::Unrepresentable));
        assert!(original.names().all(|name| original.unchanged(&out, name)));
    }
    for value in [Blank, Text("1".repeat(32_768))] {
        let changes = publish(&doc, [(1, value)], Some(true))?;
        let mut out = source.clone();
        assert_eq!(write(&mut out, &changes), Err(Error::Unrepresentable));
        assert!(source.names().all(|name| source.unchanged(&out, name)));
    }
    Ok(())
}

#[test]
fn workbook_relationship_order_and_sparse_coordinates_select_the_updated_sheets() -> Result<()> {
    for class in CLASSES {
        let ns = class.sheet();
        let main = "book/main.xml";
        let first = "book/z.xml";
        let last = "book/a.xml";
        let input = opc::build(DocumentApp::Table, class, |builder| {
            builder.main(main, format!(
                r#"<x:workbook xmlns:x="{ns}" xmlns:r="{}"><x:sheets><x:sheet name="Sheet1" sheetId="9" r:id="z"/><x:sheet name="{ORIGINAL}" sheetId="1" r:id="a"/></x:sheets></x:workbook>"#,
                class.rel(),
            ))?;
            for (id, path, expr) in [("z", first, "1+2"), ("a", last, "2+2")] {
                builder.part(path, crate::sheet::WORKSHEET, format!(
                    r#"<x:worksheet xmlns:x="{ns}"><x:sheetData><x:row><x:c r="XFD1048576"><x:f>{expr}</x:f></x:c></x:row></x:sheetData></x:worksheet>"#
                ))?;
                builder.rel(main, id, "worksheet", path)?;
            }
            Ok(())
        })?;
        let (package, doc) = Package::open(&input.encode()?)?;
        let snapshot = doc.snapshot()?;
        let address = |index: usize| CellAddress {
            table: snapshot.model().order()[index],
            row: crate::sheet::ROWS - 1,
            column: crate::sheet::COLUMNS - 1,
        };
        let mut ticket = doc.begin_calculation(snapshot.version())?;
        ticket.set_recalculate_on_load(true);
        let result = doc.publish_calculation(
            ticket,
            [(address(1), Number(4.0)), (address(0), Number(3.0))],
        )?;
        let bytes = package.encode(&result)?;
        let out = Parts::read(&bytes)?;
        assert!(recalculate_on_load(&out)?);
        for (path, expected) in [(first, 3), (last, 4)] {
            let value = format!(r#"<v xmlns="{ns}">{expected}</v></x:c>"#);
            assert_eq!(out.text(path)?, input.text(path)?.replace("</x:c>", &value));
        }
        let mut damaged = input.clone();
        damaged.set(last, input.text(last)?.replace("XFD1048576", "XFD1048575"))?;
        let before = damaged.clone();
        assert_eq!(write(&mut damaged, &result), Err(Error::Unrepresentable));
        assert!(before.names().all(|name| before.unchanged(&damaged, name)));
    }
    Ok(())
}

#[test]
fn equivalent_alternate_values_move_together_and_divergent_values_fail() -> Result<()> {
    let class = Conformance::Transitional;
    for old in [1, 2] {
        let cell = format!(
            r#"<c xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:x="{}"><f>1+2</f><mc:AlternateContent><mc:Choice Requires="x"><v>1</v></mc:Choice><mc:Fallback><v>{old}</v></mc:Fallback></mc:AlternateContent></c>"#,
            class.sheet()
        );
        let mut parts = workbook(class, &cell, "")?;
        let original = parts.clone();
        let (_, doc) = Package::open(&parts.encode()?)?;
        let changes = publish(&doc, [(0, Number(3.0))], None)?;
        if old == 1 {
            write(&mut parts, &changes)?;
            assert_eq!(parts.text(SHEET)?.matches("<v>3</v>").count(), 2);
        } else {
            assert_eq!(write(&mut parts, &changes), Err(Error::Unrepresentable));
            assert!(original.unchanged(&parts, SHEET));
        }
    }
    Ok(())
}
