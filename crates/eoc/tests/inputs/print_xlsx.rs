use super::*;
use eoc::model::{
    CellAddress, CellValue, DiagnosticKind, Orientation, PrintArea, PrintOrder, PrintPaper,
    PrintScale, SheetPrintSettings,
};
use eoc::table::{edit, print::set_settings, workbook};

const SHEET: &str = "xl/worksheets/sheet1.xml";
const BOOK: &str = "xl/workbook.xml";
const AREA: &str = "_xlnm.Print_Area";
const TITLES: &str = "_xlnm.Print_Titles";
const CLASSES: [Conformance; 2] = [Strict, Transitional];

fn example() -> SheetPrintSettings {
    SheetPrintSettings {
        areas: vec![
            PrintArea {
                rows: 1..28,
                columns: 2..10,
            },
            PrintArea {
                rows: 35..140,
                columns: 12..29,
            },
        ],
        repeat_rows: Some(0..2),
        repeat_columns: Some(1..3),
        row_breaks: vec![15, 60, 98],
        column_breaks: vec![6, 17],
        scale: PrintScale::Fit {
            width: 2,
            height: 0,
        },
        orientation: Orientation::Landscape,
        paper: PrintPaper::LEGAL,
        margins: [457_200, 228_600, 914_400, 685_800],
        order: PrintOrder::OverThenDown,
        ..Default::default()
    }
}

fn options(snapshot: &Snapshot, id: ObjectId) -> Result<&SheetPrintSettings> {
    Ok(workbook::table(snapshot.model(), id)?.print_settings())
}

fn input(class: Conformance, names: &str, data: &str) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let file = session.create(Xlsx(class))?;
    let state = session.document(file)?.snapshot()?;
    let bytes = session.encode(&state, SaveTarget::NewFile)?;
    let workbook = part(&bytes, BOOK)?.replace(
        "</sheets>",
        &format!("</sheets><definedNames>{names}</definedNames>"),
    );
    let sheet = part(&bytes, SHEET)?.replace("<sheetData/>", data);
    with_parts(
        &bytes,
        &[(SHEET, sheet.as_bytes()), (BOOK, workbook.as_bytes())],
    )
}

fn reopen(bytes: &[u8], class: Conformance) -> Result<Snapshot> {
    let (book, document) = Package::open(bytes)?;
    assert_eq!(book.input(), Input::Document(Xlsx(class)));
    Ok(document.snapshot()?)
}

fn verify_sheet(bytes: &[u8], class: Conformance) -> Result<()> {
    let ns = match class {
        Strict => "http://purl.oclc.org/ooxml/spreadsheetml/main",
        Transitional => "http://schemas.openxmlformats.org/spreadsheetml/2006/main",
    };
    let source = part(bytes, SHEET)?;
    let xml = roxmltree::Document::parse(&source).unwrap();
    assert!(
        xml.descendants()
            .filter(roxmltree::Node::is_element)
            .all(|n| n.tag_name().namespace() == Some(ns))
    );
    let order = xml
        .root_element()
        .children()
        .filter(roxmltree::Node::is_element)
        .map(|n| n.tag_name().name())
        .collect::<Vec<_>>();
    assert_eq!(
        order,
        [
            "sheetPr",
            "sheetViews",
            "sheetData",
            "pageMargins",
            "pageSetup",
            "rowBreaks",
            "colBreaks"
        ]
    );
    let node = |key| {
        xml.descendants()
            .find(|n| n.has_tag_name((ns, key)))
            .unwrap()
    };
    assert_eq!(node("pageSetUpPr").attribute("fitToPage"), Some("1"));
    let setup = node("pageSetup");
    for (key, value) in [
        ("pageOrder", "overThenDown"),
        ("orientation", "landscape"),
        ("paperSize", "5"),
        ("fitToWidth", "2"),
        ("fitToHeight", "0"),
    ] {
        assert_eq!(setup.attribute(key), Some(value));
    }
    for (key, value) in [
        ("top", "0.5"),
        ("right", "0.25"),
        ("bottom", "1"),
        ("left", "0.75"),
    ] {
        assert_eq!(node("pageMargins").attribute(key), Some(value));
    }
    for (group, breaks, last) in [
        ("rowBreaks", vec!["15", "60", "98"], "16383"),
        ("colBreaks", vec!["6", "17"], "1048575"),
    ] {
        let list = node(group);
        let count = breaks.len().to_string();
        assert_eq!(list.attribute("count"), Some(count.as_str()));
        assert_eq!(list.attribute("manualBreakCount"), Some(count.as_str()));
        let indices = list
            .children()
            .filter(|n| n.has_tag_name((ns, "brk")))
            .map(|item| {
                assert_eq!(item.attribute("max"), Some(last));
                assert_eq!(item.attribute("man"), Some("1"));
                item.attribute("id").unwrap()
            })
            .collect::<Vec<_>>();
        assert_eq!(indices, breaks);
    }
    let source = part(bytes, BOOK)?;
    let book = roxmltree::Document::parse(&source).unwrap();
    let expressions = book
        .descendants()
        .filter(|n| n.has_tag_name((ns, "definedName")))
        .map(|n| {
            (
                n.attribute("name").unwrap(),
                n.attribute("localSheetId"),
                n.text().unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(expressions.len(), 2);
    assert!(expressions.contains(&(AREA, Some("0"), "Sheet1!$C$2:$J$28,Sheet1!$M$36:$AC$140")));
    assert!(expressions.contains(&(TITLES, Some("0"), "Sheet1!$B:$C,Sheet1!$1:$2")));
    Ok(())
}

#[test]
fn empty_sheet_roundtrips_multiple_areas_fit_and_manual_breaks_then_changes_and_clears()
-> Result<()> {
    for class in CLASSES {
        let mut session = Session::default();
        let file = session.create(Xlsx(class))?;
        let doc = session.document(file)?;
        let blank = doc.snapshot()?;
        let id = blank.model().order()[0];
        assert_eq!(*options(&blank, id)?, SheetPrintSettings::default());
        let state = doc.edit(blank.version(), |tx| set_settings(tx, id, example()))?;
        let bytes = session.encode(&state, SaveTarget::NewFile)?;
        verify_sheet(&bytes, class)?;
        session.close(file)?;
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let state = doc.snapshot()?;
        let id = state.model().order()[0];
        assert_eq!(*options(&state, id)?, example());
        assert!(workbook::table(state.model(), id)?.cells().next().is_none());
        assert!(state.model().defined_names().next().is_none());
        let custom = SheetPrintSettings {
            scale: PrintScale::Percent(85),
            paper: PrintPaper {
                width: 7_100_003,
                height: 10_100_009,
            },
            areas: vec![
                PrintArea {
                    rows: 0..1_048_576,
                    columns: 0..1,
                },
                PrintArea {
                    rows: 1_048_575..1_048_576,
                    columns: 0..16_384,
                },
            ],
            repeat_columns: Some(26..29),
            row_breaks: vec![80],
            ..Default::default()
        };
        let changed = doc.edit(state.version(), |tx| set_settings(tx, id, custom.clone()))?;
        let saved = session.encode(&changed, SaveTarget::NewFile)?;
        let xml = part(&saved, SHEET)?;
        assert!(xml.contains(r#"scale="85""#) && xml.contains(r#"fitToPage="0""#));
        assert!(xml.contains("paperWidth=") && xml.contains("paperHeight="));
        assert!(
            !xml.contains("paperSize=")
                && !xml.contains("fitToWidth=")
                && !xml.contains("colBreaks")
        );
        let copy = reopen(&saved, class)?;
        assert_eq!(options(&copy, copy.model().order()[0])?, &custom);
        let removed = doc.edit(changed.version(), |tx| {
            set_settings(tx, id, SheetPrintSettings::default())
        })?;
        let saved = session.encode(&removed, SaveTarget::NewFile)?;
        let book = part(&saved, BOOK)?;
        assert!(!book.contains(AREA) && !book.contains(TITLES));
        let copy = reopen(&saved, class)?;
        assert_eq!(
            *options(&copy, copy.model().order()[0])?,
            SheetPrintSettings::default()
        );
        let undo = doc.undo(removed.version())?;
        assert_eq!(options(&undo, id)?, &custom);
        let redo = doc.redo(undo.version())?;
        assert_eq!(session.encode(&redo, SaveTarget::NewFile)?, saved);
    }
    Ok(())
}

#[test]
fn copied_and_renamed_sheets_keep_local_print_bindings_and_other_names_after_reordering()
-> Result<()> {
    let names = r#"<definedName name="_xlnm.Print_Area" localSheetId="0" hidden="1" comment="EOC">Sheet1!$B$2:$G$99</definedName>
        <definedName name="_xlnm.Print_Titles" localSheetId="0">Sheet1!$2:$3,Sheet1!$A:$B</definedName>
        <definedName name="Tax" localSheetId="0" hidden="1">17</definedName>
        <definedName name="Total">29</definedName>"#;
    let source = r#"<sheetData/><pageSetup paperSize="8" scale="90"/><rowBreaks count="1" manualBreakCount="1"><brk id="12" max="16383" man="1"/></rowBreaks>"#;
    for class in CLASSES {
        let bytes = input(class, names, source)?;
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let initial = doc.snapshot()?;
        let id = initial.model().order()[0];
        let expected = SheetPrintSettings {
            areas: vec![PrintArea {
                rows: 1..99,
                columns: 1..7,
            }],
            repeat_rows: Some(1..3),
            repeat_columns: Some(0..2),
            paper: PrintPaper::A3,
            scale: PrintScale::Percent(90),
            row_breaks: vec![12],
            ..Default::default()
        };
        assert_eq!(options(&initial, id)?, &expected);
        let edited = doc.edit(initial.version(), |tx| {
            let copied = workbook::copy_sheet(tx, id, "EOC '2")?;
            workbook::move_sheet(tx, copied, 0)?;
            workbook::rename_sheet(tx, id, "EOC")?;
            set_settings(tx, copied, example())
        })?;
        let encoded = session.encode(&edited, SaveTarget::NewFile)?;
        let book = part(&encoded, BOOK)?;
        let tree = roxmltree::Document::parse(&book).unwrap();
        let key = |scope, name| {
            tree.descendants()
                .find(|n| {
                    n.has_tag_name("definedName")
                        && n.attribute("localSheetId") == Some(scope)
                        && n.attribute("name") == Some(name)
                })
                .unwrap()
        };
        let first = key("1", AREA);
        assert_eq!(first.attribute("hidden"), Some("1"));
        assert_eq!(first.attribute("comment"), Some("EOC"));
        assert_eq!(first.text(), Some("EOC!$B$2:$G$99"));
        assert_eq!(
            key("0", TITLES).text(),
            Some("'EOC ''2'!$B:$C,'EOC ''2'!$1:$2")
        );
        let opened = reopen(&encoded, class)?;
        for snapshot in [&edited, &opened] {
            let model = snapshot.model();
            assert_eq!(model.order().len(), 2);
            let copy = model.order()[0];
            let original = model.order()[1];
            assert_eq!(model.sheet_by_name("EOC '2"), Some(copy));
            assert_eq!(model.sheet_by_name("EOC"), Some(original));
            assert_eq!(*options(snapshot, copy)?, example());
            assert_eq!(options(snapshot, original)?, &expected);
            assert_eq!(model.defined_name(None, "Total").unwrap().formula, "=29");
            for sheet in [copy, original] {
                assert!(model.defined_name(Some(sheet), AREA).is_none());
                assert!(model.defined_name(Some(sheet), TITLES).is_none());
                assert_eq!(
                    model.defined_name(Some(sheet), "Tax").unwrap().formula,
                    "=17"
                );
                assert!(model.defined_name_hidden(Some(sheet), "Tax"));
            }
        }
        let undone = doc.undo(edited.version())?;
        assert_eq!(session.encode(&undone, SaveTarget::NewFile)?, bytes);
    }
    Ok(())
}

#[test]
fn editing_known_attributes_preserves_headers_automatic_breaks_and_other_xml() -> Result<()> {
    let auto = r#"<brk id="6" max="16383" man="0" pt="1"/>"#;
    let manual = r#"<brk id="12" max="16383" man="1" xmlns:q="urn:eoc" q:v="17"/>"#;
    let footer = r#"<headerFooter><oddFooter>&amp;P</oddFooter></headerFooter>"#;
    let source = format!(
        r#"<sheetPr><outlinePr summaryBelow="0"/><pageSetUpPr fitToPage="true" autoPageBreaks="0"/></sheetPr>
        <sheetData/><printOptions horizontalCentered="1"/>
        <pageMargins left="0.70" right="0.70" top="0.75" bottom="0.75" header="0.27" footer="0.19"/>
        <pageSetup fitToWidth="2" fitToHeight="1" scale="77" paperWidth="21cm" paperHeight="297mm" paperSize="1" blackAndWhite="1" xmlns:q="urn:eoc" q:k="A"/>
        {footer}<rowBreaks count="2" manualBreakCount="1">{auto}{manual}</rowBreaks>"#
    );
    let names = r#"<definedName name="_xlnm.Print_Area" localSheetId="0" comment="EOC">Sheet1!$A$1:$C$50</definedName>"#;
    for class in CLASSES {
        let bytes = input(class, names, &source)?;
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let old = doc.snapshot()?;
        let id = old.model().order()[0];
        let mut target = options(&old, id)?.clone();
        assert_eq!(target.paper, PrintPaper::A4);
        assert_eq!(
            target.scale,
            PrintScale::Fit {
                width: 2,
                height: 1
            }
        );
        assert_eq!(target.row_breaks, [12]);
        target.scale = PrintScale::Percent(110);
        target.orientation = Orientation::Landscape;
        target.margins[0] = 914_400;
        target.row_breaks = vec![3, 12, 30];
        target.column_breaks = vec![5];
        let modified = doc.edit(old.version(), |tx| set_settings(tx, id, target.clone()))?;
        let result = session.encode(&modified, SaveTarget::NewFile)?;
        let xml = part(&result, SHEET)?;
        for fragment in [
            auto,
            manual,
            footer,
            r#"<printOptions horizontalCentered="1"/>"#,
            r#"left="0.70""#,
            r#"header="0.27""#,
            r#"footer="0.19""#,
            r#"blackAndWhite="1""#,
            r#"q:k="A""#,
            r#"autoPageBreaks="0""#,
            r#"paperWidth="21cm""#,
            r#"paperHeight="297mm""#,
        ] {
            assert!(xml.contains(fragment));
        }
        assert!(part(&result, BOOK)?.contains(names));
        let reopened = reopen(&result, class)?;
        assert_eq!(options(&reopened, reopened.model().order()[0])?, &target);
        target.row_breaks.clear();
        let blocked = doc.edit(modified.version(), |tx| {
            set_settings(tx, id, target.clone())
        })?;
        assert_eq!(
            session.encode(&blocked, SaveTarget::NewFile),
            Err(Error::Unrepresentable)
        );
        let undo = doc.undo(blocked.version())?;
        assert_eq!(session.encode(&undo, SaveTarget::NewFile)?, result);
    }
    Ok(())
}

#[test]
fn dynamic_relative_and_foreign_print_names_are_preserved_and_block_conflicting_edits() -> Result<()>
{
    for class in CLASSES {
        for raw in [
            "OFFSET(Sheet1!$A$1,0,0,4,4)",
            "Sheet1!A1:B2",
            "'Sheet2'!$A$1:$A$8",
        ] {
            let name = format!(
                r#"<definedName name="{AREA}" localSheetId="0" hidden="1" comment="EOC">{raw}</definedName>"#
            );
            let page = r#"<pageSetup paperSize="4096" copies="2" scale="0"/>"#;
            let bytes = input(class, &name, &format!("<sheetData/>{page}"))?;
            let mut session = Session::default();
            let file = session.open_bytes(&bytes)?;
            let doc = session.document(file)?;
            let initial = doc.snapshot()?;
            let id = initial.model().order()[0];
            assert!(options(&initial, id)?.areas.is_empty());
            assert!(
                initial
                    .model()
                    .diagnostics()
                    .any(|d| d.kind == DiagnosticKind::UnknownLayoutOption)
            );
            // The sheet still prints, without the settings that could not be read.
            assert!(eoc::table::print::paginate(&initial, id, 8).is_ok());
            assert_eq!(
                initial
                    .model()
                    .defined_name(Some(id), AREA)
                    .unwrap()
                    .formula,
                format!("={raw}")
            );
            assert!(initial.model().defined_name_hidden(Some(id), AREA));
            let edited = doc.edit(initial.version(), |tx| {
                edit::set_value(
                    tx,
                    CellAddress {
                        table: id,
                        row: 2,
                        column: 3,
                    },
                    CellValue::Number(17.),
                )?;
                set_settings(
                    tx,
                    id,
                    SheetPrintSettings {
                        repeat_rows: Some(0..2),
                        ..Default::default()
                    },
                )
            })?;
            let saved = session.encode(&edited, SaveTarget::NewFile)?;
            assert!(part(&saved, SHEET)?.contains(page));
            assert!(part(&saved, BOOK)?.contains(&name));
            let copy = reopen(&saved, class)?;
            let key = copy.model().order()[0];
            assert_eq!(options(&copy, key)?.repeat_rows, Some(0..2));
            assert_eq!(
                copy.model().defined_name(Some(key), AREA).unwrap().formula,
                format!("={raw}")
            );
            let mut conflict = options(&edited, id)?.clone();
            conflict.areas = example().areas;
            let bad = doc.edit(edited.version(), |tx| set_settings(tx, id, conflict))?;
            assert_eq!(
                session.encode(&bad, SaveTarget::NewFile),
                Err(Error::Unrepresentable)
            );
            assert_eq!(doc.snapshot()?.version(), bad.version());
            let undo = doc.undo(bad.version())?;
            assert_eq!(session.encode(&undo, SaveTarget::NewFile)?, saved);
        }
    }
    Ok(())
}

#[test]
fn damaged_print_records_and_duplicate_local_names_fail_on_input() -> Result<()> {
    let name =
        r#"<definedName name="_xlnm.Print_Area" localSheetId="0">Sheet1!$A$1:$C$50</definedName>"#;
    for class in CLASSES {
        let bytes = input(class, &name.repeat(2), "<sheetData/>")?;
        assert_eq!(Package::open(&bytes).err(), Some(Error::InvalidXml));
        for tail in [
            r#"<pageSetup scale="9"/>"#,
            r#"<pageSetup orientation="0"/>"#,
            r#"<pageSetup paperWidth="21cm"/>"#,
            r#"<pageSetup/><pageSetup/>"#,
            r#"<pageMargins top="NaN" left="0.7" right="0.7" bottom="1" header="0.3" footer="0.3"/>"#,
            r#"<rowBreaks count="2"><brk id="7" man="1"/></rowBreaks>"#,
            r#"<rowBreaks manualBreakCount="1"><brk id="7" man="0"/></rowBreaks>"#,
            r#"<rowBreaks><brk id="0" man="1"/></rowBreaks>"#,
            r#"<rowBreaks><brk id="1" min="5" max="4" man="1"/></rowBreaks>"#,
            r#"<colBreaks><brk id="16384" man="1"/></colBreaks>"#,
            r#"<colBreaks><brk id="7" man="1"/><brk id="7" man="1"/></colBreaks>"#,
        ] {
            let bytes = input(class, "", &format!("<sheetData/>{tail}"))?;
            assert_eq!(Package::open(&bytes).err(), Some(Error::InvalidXml));
        }
    }
    Ok(())
}

#[test]
fn printer_settings_stay_bound_to_their_sheet_and_a_copy_gets_its_own() -> Result<()> {
    const CONNECTION: &str = "xl/worksheets/_rels/sheet1.xml.rels";
    const DRIVER: &str = "xl/printerSettings/printerSettings1.bin";
    const TYPES_PART: &str = "[Content_Types].xml";
    for class in CLASSES {
        let rel = match class {
            Strict => "http://purl.oclc.org/ooxml/officeDocument/relationships",
            Transitional => "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
        };
        let xml = format!(r#"<sheetData/><pageSetup xmlns:r="{rel}" r:id="p1" paperSize="9"/>"#);
        let raw = input(class, "", &xml)?;
        assert_eq!(Package::open(&raw).err(), Some(Error::InvalidPackage));
        let types = part(&raw,TYPES_PART)?.replace("</Types>", &format!(
            r#"<Override PartName="/{DRIVER}" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.printerSettings"/></Types>"#
        ));
        let relation = links(
            rel,
            &[(
                "p1",
                "printerSettings",
                "../printerSettings/printerSettings1.bin",
            )],
        );
        let bytes = with_parts(
            &raw,
            &[
                (CONNECTION, relation.as_bytes()),
                (DRIVER, b"EOC"),
                (TYPES_PART, types.as_bytes()),
            ],
        )?;
        let external = relation.replace(
            r#"Target="../printerSettings/"#,
            r#"TargetMode="External" Target="https://example.invalid/"#,
        );
        let blocked = with_parts(&bytes, &[(CONNECTION, external.as_bytes())])?;
        assert_eq!(Package::open(&blocked).err(), Some(Error::InvalidPackage));

        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        let changed = doc.edit(start.version(), |tx| {
            let added = workbook::add_sheet(tx, "Sheet2")?;
            workbook::move_sheet(tx, added, 0)?;
            set_settings(tx, id, example())
        })?;
        let encoded = session.encode(&changed, SaveTarget::NewFile)?;
        assert!(part(&encoded, SHEET)?.contains(r#"r:id="p1""#));
        assert_eq!(part(&encoded, CONNECTION)?, relation);
        assert_eq!(part(&encoded, DRIVER)?, "EOC");
        let opened = reopen(&encoded, class)?;
        assert_eq!(*options(&opened, opened.model().order()[1])?, example());
        let duplicate = doc.edit(changed.version(), |tx| {
            workbook::copy_sheet(tx, id, "Sheet3").map(|_| ())
        })?;
        let copied = session.encode(&duplicate, SaveTarget::NewFile)?;
        for driver in [DRIVER, "xl/printerSettings/printerSettings2.bin"] {
            assert_eq!(part(&copied, driver)?, "EOC");
        }
        assert_eq!(part(&copied, CONNECTION)?, relation);
        let opened = reopen(&copied, class)?;
        for sheet in 1..3 {
            let id = opened.model().order()[sheet];
            assert_eq!(*options(&opened, id)?, example());
        }
        let undone = doc.undo(duplicate.version())?;
        assert_eq!(session.encode(&undone, SaveTarget::NewFile)?, encoded);
    }
    Ok(())
}

#[test]
fn invalid_settings_are_atomic_and_unrepresentable_page_targets_leave_history_intact() -> Result<()>
{
    for class in CLASSES {
        let mut session = Session::default();
        let file = session.create(Xlsx(class))?;
        let doc = session.document(file)?;
        let original = doc.snapshot()?;
        let id = original.model().order()[0];
        let invalid = SheetPrintSettings {
            row_breaks: vec![3, 3],
            ..Default::default()
        };
        let result = doc.edit(original.version(), |tx| {
            edit::set_value(
                tx,
                CellAddress {
                    table: id,
                    row: 2,
                    column: 3,
                },
                CellValue::Number(17.),
            )?;
            set_settings(tx, id, invalid)
        });
        assert_eq!(result.err(), Some(ModelError::InvalidLocation));
        assert_eq!(doc.snapshot()?.version(), original.version());
        assert!(!doc.can_undo(original.version())?);
        assert!(
            workbook::table(doc.snapshot()?.model(), id)?
                .cells()
                .next()
                .is_none()
        );
        let target = SheetPrintSettings {
            scale: PrintScale::Pages(1),
            ..example()
        };
        let mut stable = doc.edit(original.version(), |tx| {
            set_settings(tx, id, target.clone())
        })?;
        let bytes = session.encode(&stable, SaveTarget::NewFile)?;
        let copy = reopen(&bytes, class)?;
        let settings = options(&copy, copy.model().order()[0])?;
        assert_eq!(
            settings.scale,
            PrintScale::Fit {
                width: 1,
                height: 1
            }
        );
        assert!(settings.equivalent(&target));
        for unsupported in [
            SheetPrintSettings {
                print: false,
                ..example()
            },
            SheetPrintSettings {
                scale: PrintScale::Pages(2),
                ..example()
            },
            SheetPrintSettings {
                scale: PrintScale::Fit {
                    width: 32_768,
                    height: 0,
                },
                ..example()
            },
        ] {
            let changed = doc.edit(stable.version(), |tx| {
                set_settings(tx, id, unsupported.clone())
            })?;
            assert_eq!(
                session.encode(&changed, SaveTarget::NewFile),
                Err(Error::Unrepresentable)
            );
            assert_eq!(options(&doc.snapshot()?, id)?, &unsupported);
            assert!(doc.can_undo(changed.version())?);
            stable = doc.undo(changed.version())?;
            assert_eq!(options(&stable, id)?, &target);
            assert!(doc.can_redo(stable.version())?);
            assert_eq!(session.encode(&stable, SaveTarget::NewFile)?, bytes);
        }
    }
    Ok(())
}
