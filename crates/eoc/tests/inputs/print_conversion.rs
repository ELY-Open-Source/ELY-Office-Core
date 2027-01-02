use super::*;
use eoc::model::{
    CellAddress, CellValue, Orientation, PrintArea, PrintOrder, PrintPaper, PrintScale,
    SheetPrintSettings, WORKSHEET_COLUMNS, WORKSHEET_ROWS,
};
use eoc::table::{edit, print::set_settings, workbook};

const ORIGINAL_TAB: &str = "EOC";
const COPY: &str = "EOC '2";
const RENAMED: &str = "EOC '3";

fn original() -> SheetPrintSettings {
    SheetPrintSettings {
        areas: vec![
            PrintArea {
                rows: 12..43,
                columns: 9..28,
            },
            PrintArea {
                rows: 1..9,
                columns: 1..5,
            },
        ],
        repeat_rows: Some(0..2),
        repeat_columns: Some(1..3),
        row_breaks: vec![7, 21, 32],
        column_breaks: vec![3, 21],
        scale: PrintScale::Percent(93),
        orientation: Orientation::Landscape,
        paper: PrintPaper {
            width: 7_001_003,
            height: 9_012_017,
        },
        margins: [345_001, 212_345, 423_457, 500_009],
        order: PrintOrder::OverThenDown,
        ..Default::default()
    }
}

fn projection(scale: PrintScale) -> SheetPrintSettings {
    SheetPrintSettings {
        areas: vec![PrintArea {
            rows: 3..88,
            columns: 2..13,
        }],
        repeat_rows: Some(1..4),
        row_breaks: vec![10, 40],
        column_breaks: vec![5],
        paper: PrintPaper::LETTER,
        scale,
        ..Default::default()
    }
}

fn sample(format: FileFormat, settings: &SheetPrintSettings) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let file = session.create(format)?;
    let doc = session.document(file)?;
    let initial = doc.snapshot()?;
    let id = initial.model().order()[0];
    let ready = doc.edit(initial.version(), |tx| {
        workbook::rename_sheet(tx, id, ORIGINAL_TAB)?;
        edit::set_value(
            tx,
            CellAddress {
                table: id,
                row: 4,
                column: 3,
            },
            CellValue::Number(17.0),
        )?;
        set_settings(tx, id, settings.clone())
    })?;
    session.encode(&ready, SaveTarget::NewFile)
}

fn verify(state: &Snapshot, expected: &[(&str, f64, &SheetPrintSettings)]) -> Result<()> {
    let model = state.model();
    assert_eq!(model.order().len(), expected.len());
    assert!(model.defined_names().next().is_none());
    for (&id, &(name, value, settings)) in model.order().iter().zip(expected) {
        assert_eq!(model.sheet_by_name(name), Some(id));
        let table = workbook::table(model, id)?;
        assert_eq!(table.value(4, 3), CellValue::Number(value));
        assert_eq!(table.print_settings(), settings);
    }
    Ok(())
}

#[test]
fn xlsx_ods_and_back_keep_print_geometry_with_the_renamed_and_moved_copy() -> Result<()> {
    let first = original();
    for xlsx in [Xlsx(Strict), Xlsx(Transitional)] {
        let bytes = sample(xlsx, &first)?;
        for ods in formats().filter(|f| matches!(f, Ods(_))) {
            let second = projection(if ods == Ods(OdfVersion::V1_2) {
                PrintScale::Fit {
                    width: 1,
                    height: 1,
                }
            } else {
                PrintScale::Fit {
                    width: 2,
                    height: 0,
                }
            });
            let mut source = Session::default();
            let file = source.open_bytes(&bytes)?;
            let doc = source.document(file)?;
            let start = doc.snapshot()?;
            let id = start.model().order()[0];
            let split = doc.edit(start.version(), |tx| {
                let copy = workbook::copy_sheet(tx, id, COPY)?;
                workbook::move_sheet(tx, copy, 0)?;
                edit::set_value(
                    tx,
                    CellAddress {
                        table: copy,
                        row: 4,
                        column: 3,
                    },
                    CellValue::Number(29.0),
                )?;
                set_settings(tx, copy, second.clone())
            })?;
            let converted = source.plan_conversion(&split, ods)?.encode_confirmed()?;
            source.close(file)?;

            let mut target = Session::default();
            let file = target.open_bytes(&converted)?;
            assert_eq!(target.input(file)?, Input::Document(ods));
            let doc = target.document(file)?;
            let state = doc.snapshot()?;
            verify(
                &state,
                &[(COPY, 29.0, &second), (ORIGINAL_TAB, 17.0, &first)],
            )?;
            let copy = state.model().order()[0];
            let changed = doc.edit(state.version(), |tx| {
                workbook::rename_sheet(tx, copy, RENAMED)?;
                workbook::move_sheet(tx, copy, 1)
            })?;
            let saved = target.plan_conversion(&changed, xlsx)?.encode_confirmed()?;
            target.close(file)?;
            let (book, reopened) = Package::open(&saved)?;
            assert_eq!(book.input(), Input::Document(xlsx));
            verify(
                &reopened.snapshot()?,
                &[(ORIGINAL_TAB, 17.0, &first), (RENAMED, 29.0, &second)],
            )?;
        }
    }
    Ok(())
}

#[test]
fn ods_entire_tracks_keep_the_last_breaks_and_the_axis_without_a_page_limit() -> Result<()> {
    for ods in formats().filter(|f| matches!(f, Ods(_))) {
        let mut expected = SheetPrintSettings {
            areas: vec![
                PrintArea {
                    rows: 0..WORKSHEET_ROWS,
                    columns: 2..4,
                },
                PrintArea {
                    rows: WORKSHEET_ROWS - 1..WORKSHEET_ROWS,
                    columns: 0..WORKSHEET_COLUMNS,
                },
            ],
            repeat_columns: Some(0..2),
            row_breaks: vec![WORKSHEET_ROWS - 1],
            column_breaks: vec![WORKSHEET_COLUMNS - 1],
            scale: if ods == Ods(OdfVersion::V1_2) {
                PrintScale::Pages(1)
            } else {
                PrintScale::Fit {
                    width: 0,
                    height: 3,
                }
            },
            ..Default::default()
        };
        let bytes = sample(ods, &expected)?;
        if ods == Ods(OdfVersion::V1_2) {
            expected.scale = PrintScale::Fit {
                width: 1,
                height: 1,
            };
        }
        let mut source = Session::default();
        let file = source.open_bytes(&bytes)?;
        let snapshot = source.document(file)?.snapshot()?;
        for target in [Xlsx(Strict), Xlsx(Transitional)] {
            let output = source
                .plan_conversion(&snapshot, target)?
                .encode_confirmed()?;
            let (book, opened) = Package::open(&output)?;
            assert_eq!(book.input(), Input::Document(target));
            verify(&opened.snapshot()?, &[(ORIGINAL_TAB, 17.0, &expected)])?;
        }
    }
    Ok(())
}

fn refuses(
    format: FileFormat,
    settings: SheetPrintSettings,
    targets: impl Iterator<Item = FileFormat>,
) -> Result<()> {
    let bytes = sample(format, &settings)?;
    let mut source = Session::default();
    let file = source.open_bytes(&bytes)?;
    let doc = source.document(file)?;
    let state = doc.snapshot()?;
    verify(&state, &[(ORIGINAL_TAB, 17.0, &settings)])?;
    for target in targets {
        let encoded = source
            .plan_conversion(&state, target)
            .and_then(|plan| plan.encode_confirmed());
        assert_eq!(
            encoded,
            Err(Error::Unrepresentable),
            "{format:?} -> {target:?}"
        );
        assert_eq!(doc.snapshot()?.version(), state.version());
        assert!(!doc.is_modified()?);
    }
    Ok(())
}

#[test]
fn confirmation_cannot_discard_disabled_printing_or_approximate_a_page_limit() -> Result<()> {
    for ods in formats().filter(|f| matches!(f, Ods(_))) {
        for setting in [
            SheetPrintSettings {
                print: false,
                ..original()
            },
            projection(PrintScale::Pages(2)),
        ] {
            refuses(ods, setting, [Xlsx(Strict), Xlsx(Transitional)].into_iter())?;
        }
    }
    for xlsx in [Xlsx(Strict), Xlsx(Transitional)] {
        refuses(
            xlsx,
            projection(PrintScale::Fit {
                width: 0,
                height: 3,
            }),
            std::iter::once(Ods(OdfVersion::V1_2)),
        )?;
        refuses(
            xlsx,
            projection(PrintScale::Fit {
                width: 0,
                height: 0,
            }),
            formats().filter(|f| matches!(f, Ods(_))),
        )?;
    }
    Ok(())
}

fn check_layout_guard(source: &Session<'_>, state: &Snapshot, target: FileFormat) -> Result<()> {
    use eoc::model::DiagnosticKind;
    let id = state.model().order()[0];
    assert!(
        state
            .model()
            .diagnostics()
            .any(|d| d.kind == DiagnosticKind::UnknownLayoutOption
                && d.location.object() == Some(id))
    );
    // The sheet still prints, without the settings that could not be read.
    eoc::table::print::paginate(state, id, 64).unwrap();
    assert_eq!(
        source.plan_conversion(state, target).err(),
        Some(Error::ReadOnly)
    );
    Ok(())
}

fn keeps_native(bytes: &[u8], target: FileFormat, path: &str, marker: &str) -> Result<()> {
    let mut source = Session::default();
    let file = source.open_bytes(bytes)?;
    let doc = source.document(file)?;
    let initial = doc.snapshot()?;
    let id = initial.model().order()[0];
    check_layout_guard(&source, &initial, target)?;
    assert!(!doc.is_modified()?);
    let edited = doc.edit(initial.version(), |tx| {
        edit::set_value(
            tx,
            CellAddress {
                table: id,
                row: 4,
                column: 3,
            },
            CellValue::Number(29.0),
        )
    })?;
    check_layout_guard(&source, &edited, target)?;
    assert_eq!(doc.snapshot()?.version(), edited.version());
    let saved = source.encode(&edited, SaveTarget::NewFile)?;
    assert!(part(&saved, path)?.contains(marker));
    source.close(file)?;
    let opened = source.open_bytes(&saved)?;
    let state = source.document(opened)?.snapshot()?;
    let table = workbook::table(state.model(), state.model().order()[0])?;
    assert_eq!(table.value(4, 3), CellValue::Number(29.0));
    check_layout_guard(&source, &state, target)
}

#[test]
fn dynamic_print_areas_and_inexact_scales_cannot_be_converted_as_automatic_layout() -> Result<()> {
    const BOOK: &str = "xl/workbook.xml";
    const SHEET: &str = "xl/worksheets/sheet1.xml";
    const STYLES: &str = "styles.xml";
    let dynamic = r#"<definedName name="_xlnm.Print_Area" localSheetId="0">OFFSET(EOC!$A$1,0,0,8,9)</definedName>"#;
    for class in [Strict, Transitional] {
        let target = Ods(OdfVersion::V1_4);
        let bytes = sample(Xlsx(class), &SheetPrintSettings::default())?;
        let book = part(&bytes, BOOK)?.replace(
            "</sheets>",
            &format!("</sheets><definedNames>{dynamic}</definedNames>"),
        );
        let packed = with_parts(&bytes, &[(BOOK, book.as_bytes())])?;
        keeps_native(&packed, target, BOOK, dynamic)?;
        let bytes = sample(Xlsx(class), &projection(PrintScale::Percent(93)))?;
        for (from, to) in [
            (r#"scale="93""#, r#"scale="0""#),
            (r#"paperSize="1""#, r#"paperSize="4096""#),
            (r#"scale="93""#, r#"usePrinterDefaults="true""#),
        ] {
            let sheet = part(&bytes, SHEET)?.replace(from, to);
            let packed = with_parts(&bytes, &[(SHEET, sheet.as_bytes())])?;
            keeps_native(&packed, target, SHEET, to)?;
        }
    }
    for format in formats().filter(|f| matches!(f, Ods(_))) {
        let bytes = sample(format, &original())?;
        let fractional = r#"style:scale-to="87.125%""#;
        let styles = part(&bytes, STYLES)?.replace(r#"style:scale-to="93%""#, fractional);
        let packed = with_parts(&bytes, &[(STYLES, styles.as_bytes())])?;
        keeps_native(&packed, Xlsx(Strict), STYLES, fractional)?;
    }
    Ok(())
}

#[test]
fn only_the_worksheet_bound_to_an_opaque_printer_requires_its_native_package() -> Result<()> {
    const SHEET: &str = "xl/worksheets/sheet1.xml";
    const CONNECTION: &str = "xl/worksheets/_rels/sheet1.xml.rels";
    const DRIVER: &str = "xl/printerSettings/printerSettings1.bin";
    const TYPES_PART: &str = "[Content_Types].xml";
    let settings = projection(PrintScale::Percent(93));
    for class in [Strict, Transitional] {
        let bytes = sample(Xlsx(class), &settings)?;
        let rel = match class {
            Strict => "http://purl.oclc.org/ooxml/officeDocument/relationships",
            Transitional => "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
        };
        let types = part(&bytes,TYPES_PART)?.replace("</Types>", &format!(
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
        let defaults = r#"usePrinterDefaults="false" scale="93""#;
        let normal = part(&bytes, SHEET)?.replace(r#"scale="93""#, defaults);
        let baseline = with_parts(
            &bytes,
            &[
                (CONNECTION, relation.as_bytes()),
                (DRIVER, b"EOC"),
                (TYPES_PART, types.as_bytes()),
                (SHEET, normal.as_bytes()),
            ],
        )?;
        let (_, doc) = Package::open(&baseline)?;
        let ready = doc.snapshot()?;
        verify(&ready, &[(ORIGINAL_TAB, 17.0, &settings)])?;
        assert!(eoc::table::print::paginate(&ready, ready.model().order()[0], 256).is_ok());
        let bound = normal.replace(
            defaults,
            &format!(r#"xmlns:r="{rel}" r:id="p1" {defaults}"#),
        );
        let packed = with_parts(&baseline, &[(SHEET, bound.as_bytes())])?;
        let (_, doc) = Package::open(&packed)?;
        verify(&doc.snapshot()?, &[(ORIGINAL_TAB, 17.0, &settings)])?;
        keeps_native(&packed, Ods(OdfVersion::V1_4), DRIVER, "EOC")?;
    }
    Ok(())
}
