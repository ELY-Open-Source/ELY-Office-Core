//! Cell fills, borders and alignment through both workbook formats.
use std::io::{Cursor, Read, Write};
use std::sync::Arc;

use eoc::model::{
    BorderLine, CellAlignment, CellBorders, CellFill, CellHorizontal, CellLook, CellRange,
    CellValue, CellVertical, FillPattern, GradientStop, LineStyle, ObjectId, Snapshot,
};
use eoc::table::{
    edit::{self, BorderEdit},
    workbook,
};
use eoc::{SaveTarget, Session};
use eoc_io::{
    Conformance, ConversionEffect, ConversionSubject, DocumentApp, Error, FileFormat, OdfVersion,
    Result,
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const PIXEL: u32 = 9525;
const CONTENT: &str = "content.xml";
const SHEET: &str = "xl/worksheets/sheet1.xml";

fn xlsx() -> [FileFormat; 2] {
    [Conformance::Strict, Conformance::Transitional].map(|class| DocumentApp::Table.ooxml(class))
}

fn ods() -> [FileFormat; 4] {
    [
        OdfVersion::V1_2,
        OdfVersion::V1_3,
        OdfVersion::V1_4,
        OdfVersion::V1_4Extended,
    ]
    .map(|version| DocumentApp::Table.odf(version))
}

fn part(bytes: &[u8], path: &str) -> String {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    archive
        .by_name(path)
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    text
}

fn with_parts(bytes: &[u8], changes: &[(&str, &str)]) -> Vec<u8> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let file = archive.by_index(index).unwrap();
        let name = file.name().unwrap().into_owned();
        if changes.iter().any(|(path, _)| *path == name) {
            continue;
        }
        zip.raw_copy_file(file).unwrap();
    }
    for (path, text) in changes {
        zip.start_file(*path, SimpleFileOptions::default()).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn range(table: ObjectId, rows: [u32; 2], columns: [u32; 2]) -> CellRange {
    CellRange {
        table,
        first_row: rows[0],
        first_column: columns[0],
        row_count: rows[1] - rows[0],
        column_count: columns[1] - columns[0],
    }
}

fn line(pixels: u32, style: LineStyle, rgb: [u8; 3]) -> Option<BorderLine> {
    Some(BorderLine {
        width_emu: pixels * PIXEL,
        style,
        rgb,
    })
}

fn look(state: &Snapshot, row: u32, column: u32) -> CellLook {
    let id = state.model().order()[0];
    workbook::table(state.model(), id)
        .unwrap()
        .grid()
        .and_then(|grid| grid.look(row, column))
        .cloned()
        .unwrap_or_default()
}

fn fill(state: &Snapshot, row: u32, column: u32) -> Option<[u8; 3]> {
    match look(state, row, column).fill {
        None => None,
        Some(CellFill::Solid(rgb)) => Some(rgb),
        other => panic!("{other:?}"),
    }
}

/// Looks that every format stores without loss.
fn common() -> Vec<CellLook> {
    let plain = CellLook::default();
    let aligned = |horizontal, vertical, rotation, shrink| CellLook {
        alignment: CellAlignment {
            horizontal,
            vertical,
            indent_emu: if horizontal == CellHorizontal::Left {
                18 * PIXEL
            } else {
                0
            },
            rotation,
            stacked: false,
            shrink,
        },
        ..CellLook::default()
    };
    vec![
        CellLook {
            fill: Some(CellFill::Solid([1, 2, 3])),
            ..plain.clone()
        },
        CellLook {
            borders: CellBorders {
                left: line(1, LineStyle::Solid, [255, 0, 0]),
                top: line(2, LineStyle::Solid, [0, 255, 0]),
                right: line(3, LineStyle::Solid, [0, 0, 255]),
                bottom: line(3, LineStyle::Double, [9, 9, 9]),
                down: line(1, LineStyle::Dotted, [7, 0, 7]),
                up: line(1, LineStyle::Dotted, [7, 0, 7]),
            },
            ..plain.clone()
        },
        CellLook {
            fill: Some(CellFill::Solid([250, 240, 230])),
            borders: CellBorders {
                bottom: line(2, LineStyle::Dashed, [40, 50, 60]),
                up: line(1, LineStyle::Solid, [1, 1, 1]),
                ..CellBorders::default()
            },
            ..aligned(CellHorizontal::Center, CellVertical::Center, 45, false)
        },
        aligned(CellHorizontal::Left, CellVertical::Top, 0, false),
        aligned(CellHorizontal::Right, CellVertical::Bottom, -30, true),
        aligned(CellHorizontal::Justify, CellVertical::Bottom, 0, false),
        aligned(CellHorizontal::Fill, CellVertical::Bottom, 0, false),
    ]
}

#[test]
fn authored_looks_reopen_and_clear_in_every_format() -> Result<()> {
    for format in xlsx().into_iter().chain(ods()) {
        let mut session = Session::default();
        let file = session.create(format)?;
        let doc = session.document(file)?;
        let blank = doc.snapshot()?;
        let id = blank.model().order()[0];
        let looks = common();
        let state = doc.edit(blank.version(), |tx| {
            edit::set_value(
                tx,
                eoc::model::CellAddress {
                    table: id,
                    row: 0,
                    column: 0,
                },
                CellValue::Number(4.5),
            )?;
            edit::configure(tx, id, |grid| {
                for (i, look) in looks.iter().enumerate() {
                    let i = i as u32;
                    grid.set_look(i..i + 1, 0..1, Some(Arc::new(look.clone())))?;
                    // Whole tracks and a far cell without a value use the same records.
                    grid.set_look(0..1_048_576, 4 + i..5 + i, Some(Arc::new(look.clone())))?;
                }
                grid.set_look(90_000..90_001, 300..301, Some(Arc::new(looks[1].clone())))
            })
        })?;
        let bytes = session.encode(&state, SaveTarget::NewFile)?;
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let saved = doc.snapshot()?;
        for (i, expected) in looks.iter().enumerate() {
            let i = i as u32;
            for (r, c) in [(i, 0), (0, 4 + i), (70, 4 + i), (1_048_575, 4 + i)] {
                assert_eq!(&look(&saved, r, c), expected, "{format:?} {r},{c}");
            }
        }
        assert_eq!(look(&saved, 90_000, 300), looks[1], "{format:?}");
        assert_eq!(look(&saved, 90_000, 299), CellLook::default());
        // An unrelated edit keeps the package's own style records.
        let id = saved.model().order()[0];
        let cleared = doc.edit(saved.version(), |tx| {
            edit::update_look(tx, range(id, [0, 1_048_576], [0, 16_384]), |look| {
                *look = CellLook::default();
            })
        })?;
        let bytes = session.encode(&cleared, SaveTarget::NewFile)?;
        let file = session.open_bytes(&bytes)?;
        let empty = session.document(file)?.snapshot()?;
        for (r, c) in [(1, 0), (0, 5), (1_048_575, 5), (90_000, 300)] {
            assert_eq!(
                look(&empty, r, c),
                CellLook::default(),
                "{format:?} {r},{c}"
            );
        }
    }
    Ok(())
}

#[test]
fn spreadsheet_only_looks_reopen_and_are_listed_before_a_conversion_flattens_them() -> Result<()> {
    let stop = |offset, rgb| GradientStop { offset, rgb };
    let looks = [
        CellLook {
            fill: Some(CellFill::Pattern {
                pattern: FillPattern::MediumGray,
                ink: [200, 0, 0],
                paper: [0, 0, 100],
            }),
            ..CellLook::default()
        },
        CellLook {
            fill: Some(CellFill::Linear {
                angle: 45 * 60_000,
                stops: vec![
                    stop(0, [0; 3]),
                    stop(50_000, [9; 3]),
                    stop(100_000, [200; 3]),
                ],
            }),
            ..CellLook::default()
        },
        CellLook {
            fill: Some(CellFill::Path {
                inner: [20_000, 30_000, 70_000, 100_000],
                stops: vec![stop(0, [1; 3]), stop(100_000, [3; 3])],
            }),
            ..CellLook::default()
        },
        CellLook {
            borders: CellBorders {
                left: line(1, LineStyle::Hair, [0; 3]),
                top: line(2, LineStyle::DashDot, [0; 3]),
                right: line(1, LineStyle::DashDotDot, [0; 3]),
                bottom: line(2, LineStyle::SlantDashDot, [0; 3]),
                ..CellBorders::default()
            },
            alignment: CellAlignment {
                horizontal: CellHorizontal::CenterAcross,
                vertical: CellVertical::Distributed,
                stacked: true,
                ..CellAlignment::default()
            },
            ..CellLook::default()
        },
    ];
    for format in xlsx() {
        let mut session = Session::default();
        let file = session.create(format)?;
        let doc = session.document(file)?;
        let blank = doc.snapshot()?;
        let id = blank.model().order()[0];
        let state = doc.edit(blank.version(), |tx| {
            edit::configure(tx, id, |grid| {
                for (i, look) in looks.iter().enumerate() {
                    let i = i as u32;
                    grid.set_look(i..i + 1, 1..2, Some(Arc::new(look.clone())))?;
                }
                Ok(())
            })
        })?;
        let bytes = session.encode(&state, SaveTarget::NewFile)?;
        let file = session.open_bytes(&bytes)?;
        let saved = session.document(file)?.snapshot()?;
        for (i, expected) in looks.iter().enumerate() {
            assert_eq!(&look(&saved, i as u32, 1), expected, "{format:?} {i}");
        }
        for target in ods() {
            let plan = session.plan_conversion(&saved, target)?;
            let listed: Vec<_> = plan
                .differences()
                .iter()
                .filter_map(|change| match &change.subject {
                    ConversionSubject::CellLook(range) => {
                        assert_eq!(change.effect, ConversionEffect::Flatten);
                        Some((range.first_row, range.first_column))
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(listed, [(0, 1), (1, 1), (2, 1), (3, 1)]);
            assert!(matches!(plan.encode(), Err(Error::ConfirmationRequired)));
            let bytes = plan.encode_confirmed()?;
            let file = session.open_bytes(&bytes)?;
            let open = session.document(file)?.snapshot()?;
            assert_eq!(fill(&open, 0, 1), Some([100, 0, 50]));
            assert_eq!(fill(&open, 1, 1), Some([100; 3]));
            let last = look(&open, 3, 1);
            assert_eq!(last.borders.left, line(1, LineStyle::Dotted, [0; 3]));
            assert_eq!(last.borders.top, line(2, LineStyle::Dashed, [0; 3]));
            assert_eq!(last.alignment.horizontal, CellHorizontal::Center);
        }
    }
    Ok(())
}

#[test]
fn looks_both_formats_share_convert_without_a_listed_loss() -> Result<()> {
    let all: Vec<_> = xlsx().into_iter().chain(ods()).collect();
    for &source in &all {
        let mut session = Session::default();
        let file = session.create(source)?;
        let doc = session.document(file)?;
        let blank = doc.snapshot()?;
        let id = blank.model().order()[0];
        let looks = common();
        let state = doc.edit(blank.version(), |tx| {
            edit::configure(tx, id, |grid| {
                for (i, look) in looks.iter().enumerate() {
                    let i = i as u32;
                    grid.set_look(i..i + 1, 0..1, Some(Arc::new(look.clone())))?;
                }
                Ok(())
            })?;
            edit::merge(tx, range(id, [10, 13], [2, 5]))?;
            let outline = BorderEdit::outline(line(2, LineStyle::Solid, [5, 6, 7]));
            edit::set_borders(tx, range(id, [10, 13], [2, 5]), outline)
        })?;
        for &target in all.iter().filter(|&&target| target != source) {
            let plan = session.plan_conversion(&state, target)?;
            assert!(
                !plan
                    .differences()
                    .iter()
                    .any(|change| matches!(change.subject, ConversionSubject::CellLook(_))),
                "{source:?} {target:?}"
            );
            let bytes = plan.encode_confirmed()?;
            let file = session.open_bytes(&bytes)?;
            let doc = session.document(file)?;
            let output = doc.snapshot()?;
            for (i, expected) in looks.iter().enumerate() {
                assert_eq!(
                    &look(&output, i as u32, 0),
                    expected,
                    "{source:?} {target:?} {i}"
                );
            }
            let id = output.model().order()[0];
            let table = workbook::table(output.model(), id)?;
            let edges = table.with_anchor_borders(false)?.0;
            let corner = edges.look(12, 4).unwrap().borders;
            assert_eq!(corner.right, line(2, LineStyle::Solid, [5, 6, 7]));
            assert_eq!((corner.bottom, corner.left), (corner.right, None));
        }
    }
    Ok(())
}

const THEME: [&str; 12] = [
    "101010", "F0F0F0", "202020", "E0E0E0", "4F81BD", "C0504D", "9BBB59", "8064A2", "4BACC6",
    "F79646", "0000FF", "800080",
];

fn source(class: Conformance, theme: Option<&str>) -> Vec<u8> {
    let mut session = Session::default();
    let file = session.create(DocumentApp::Table.ooxml(class)).unwrap();
    let blank = session.document(file).unwrap().snapshot().unwrap();
    let bytes = session.encode(&blank, SaveTarget::NewFile).unwrap();
    let book = part(&bytes, "xl/workbook.xml");
    let (_, rest) = book.split_once("xmlns=\"").unwrap();
    let ns = rest.split_once('"').unwrap().0;
    let (_, rest) = book.split_once("xmlns:r=\"").unwrap();
    let rel = rest.split_once('"').unwrap().0;
    let a = match class {
        Conformance::Strict => "http://purl.oclc.org/ooxml/drawingml/main",
        Conformance::Transitional => "http://schemas.openxmlformats.org/drawingml/2006/main",
    };
    let names = [
        "dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3", "accent4", "accent5",
        "accent6", "hlink", "folHlink",
    ];
    let scheme: String = names
        .iter()
        .zip(THEME)
        .map(|(name, rgb)| format!(r#"<{name}><srgbClr val="{rgb}"/></{name}>"#))
        .collect();
    let default = format!(
        r#"<theme xmlns="{a}" name=""><themeElements><clrScheme name="">{scheme}</clrScheme></themeElements></theme>"#
    );
    let (left, right) = match class {
        Conformance::Strict => ("start", "end"),
        Conformance::Transitional => ("left", "right"),
    };
    let styles = format!(
        r#"<styleSheet xmlns="{ns}" xmlns:v="urn:eoc:test"><fonts count="1"><font/></fonts>
<fills count="8"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill>
<fill><patternFill patternType="solid"><fgColor theme="4" tint="0.5"/><bgColor indexed="64"/></patternFill></fill>
<fill><patternFill patternType="solid"><fgColor theme="0"/></patternFill></fill>
<fill><patternFill patternType="solid"><fgColor indexed="10"/></patternFill></fill>
<fill><patternFill patternType="solid"><fgColor theme="1" tint="-0.25"/></patternFill></fill>
<fill><patternFill patternType="lightUp"><fgColor rgb="FF010203"/></patternFill></fill>
<fill><gradientFill degree="90"><stop position="0"><color theme="5"/></stop><stop position="1"><color rgb="FFFFFFFF"/></stop></gradientFill></fill></fills>
<borders count="2"><border/><border diagonalDown="1"><{left} style="thin"><color theme="5"/></{left}><{right} style="mediumDashed"><color indexed="12"/></{right}><top/><bottom style="double"><color auto="1"/></bottom><diagonal style="hair"/><vertical style="thin"/></border></borders>
<cellStyleXfs count="2"><xf/><xf fillId="4" borderId="1"/></cellStyleXfs>
<cellXfs count="9"><xf/><xf fillId="2" borderId="1" v:note="keep"/><xf fillId="3"/><xf fillId="4" applyFill="0"/><xf fillId="5"/><xf fillId="6"/><xf fillId="7"/><xf xfId="1"/>
<xf><alignment horizontal="right" vertical="top" indent="2" textRotation="120" shrinkToFit="1" readingOrder="2" relativeIndent="3"/></xf></cellXfs></styleSheet>"#
    );
    let sheet = format!(
        r#"<worksheet xmlns="{ns}"><cols><col min="3" max="3" width="9" style="1"/></cols><sheetData>
<row r="1"><c r="A1" s="1"/><c r="B1" s="1"><v>7</v></c><c r="D1" s="2"/><c r="E1" s="3"/><c r="F1" s="4"/><c r="G1" s="5"/><c r="H1" s="6"/><c r="I1" s="7"/><c r="J1" s="8"/></row>
<row r="2" s="2" customFormat="1"><c r="B2"/></row><row r="3" s="2"/></sheetData></worksheet>"#
    );
    let rels = part(&bytes, "xl/_rels/workbook.xml.rels").replace(
        "</Relationships>",
        &format!(
            r#"<Relationship Id="s" Type="{rel}/styles" Target="styles.xml"/><Relationship Id="t" Type="{rel}/theme" Target="theme.xml"/></Relationships>"#
        ),
    );
    let types = part(&bytes, "[Content_Types].xml").replace(
        "</Types>",
        r#"<Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/><Override PartName="/xl/theme.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/></Types>"#,
    );
    with_parts(
        &bytes,
        &[
            (SHEET, &sheet),
            ("xl/styles.xml", &styles),
            ("xl/theme.xml", theme.unwrap_or(&default)),
            ("xl/_rels/workbook.xml.rels", &rels),
            ("[Content_Types].xml", &types),
        ],
    )
}

#[test]
fn theme_and_indexed_colors_resolve_through_cells_rows_and_columns() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let bytes = source(class, None);
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let state = session.document(file)?.snapshot()?;
        // 4F81BD lightened by half in Excel's color steps.
        let blue = Some([0xa7, 0xbf, 0xde]);
        for (r, c) in [(0, 0), (0, 1), (0, 2), (2, 2), (1_048_575, 2)] {
            assert_eq!(fill(&state, r, c), blue, "{class:?} {r},{c}");
        }
        assert_eq!(fill(&state, 0, 3), Some([0xf0; 3]));
        // The record applies although its apply flag is off.
        assert_eq!(fill(&state, 0, 4), Some([255, 0, 0]));
        assert_eq!(fill(&state, 0, 5), Some([0x0c; 3]));
        assert_eq!(
            look(&state, 0, 6).fill,
            Some(CellFill::Pattern {
                pattern: FillPattern::LightUp,
                ink: [1, 2, 3],
                paper: [255; 3],
            })
        );
        assert_eq!(
            look(&state, 0, 7).fill,
            Some(CellFill::Linear {
                angle: 90 * 60_000,
                stops: vec![
                    GradientStop {
                        offset: 0,
                        rgb: [0xc0, 0x50, 0x4d],
                    },
                    GradientStop {
                        offset: 100_000,
                        rgb: [255; 3],
                    },
                ],
            })
        );
        // The named style supplies what the cell format leaves out.
        assert_eq!(fill(&state, 0, 8), Some([255, 0, 0]));
        let borders = CellBorders {
            left: line(1, LineStyle::Solid, [0xc0, 0x50, 0x4d]),
            right: line(2, LineStyle::Dashed, [0, 0, 255]),
            bottom: line(3, LineStyle::Double, [0; 3]),
            down: line(1, LineStyle::Hair, [0; 3]),
            ..CellBorders::default()
        };
        assert_eq!(look(&state, 0, 8).borders, borders);
        assert_eq!(look(&state, 500, 2).borders, borders);
        assert_eq!(fill(&state, 1, 9_000), Some([0xf0; 3]));
        assert_eq!((fill(&state, 1, 1), fill(&state, 2, 1)), (None, None));
        assert_eq!(
            look(&state, 0, 9).alignment,
            CellAlignment {
                horizontal: CellHorizontal::Right,
                vertical: CellVertical::Top,
                indent_emu: 18 * PIXEL,
                rotation: -30,
                stacked: false,
                shrink: true,
            }
        );
    }
    Ok(())
}

#[test]
fn one_edited_cell_gets_its_own_format_and_every_source_record_stays() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let bytes = source(class, None);
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let state = doc.edit(before.version(), |tx| {
            edit::update_look(tx, range(id, [0, 1], [1, 2]), |look| {
                look.borders.top = line(1, LineStyle::Solid, [1, 2, 3]);
            })?;
            edit::update_look(tx, range(id, [0, 1], [9, 10]), |look| {
                look.alignment.vertical = CellVertical::Center;
            })
        })?;
        let saved = session.encode(&state, SaveTarget::NewFile)?;
        let styles = part(&saved, "xl/styles.xml");
        let original = part(&bytes, "xl/styles.xml");
        for record in original.lines().flat_map(|line| line.split("</xf>")) {
            for piece in record.split("<xf").skip(1) {
                let piece = piece.split('>').next().unwrap();
                assert!(styles.contains(piece), "{piece}");
            }
        }
        // The new border keeps the theme color, the inner line and the diagonal of its source.
        let added = styles.split("<border").last().unwrap();
        for kept in [
            r#"<color theme="5"/>"#,
            r#"<vertical style="thin"/>"#,
            r#"<diagonal style="hair"/>"#,
            r#"style="thin"><color rgb="FF010203"/></top>"#,
        ] {
            assert!(added.contains(kept), "{class:?} {kept}\n{added}");
        }
        assert!(styles.contains(r#"relativeIndent="3""#));
        assert_eq!(styles.matches(r#"v:note="keep""#).count(), 2);
        let sheet = part(&saved, SHEET);
        assert!(sheet.contains(r#"<c r="A1" s="1"/>"#));
        assert!(sheet.contains(r#"<col min="3" max="3" width="9" style="1"/>"#));
        let file = session.open_bytes(&saved)?;
        let doc = session.document(file)?;
        let reopened = doc.snapshot()?;
        for (r, c) in [(0, 0), (0, 2), (0, 3), (1, 5), (700, 2)] {
            assert_eq!(look(&reopened, r, c), look(&before, r, c), "{r},{c}");
        }
        assert_eq!(look(&reopened, 0, 1), look(&state, 0, 1));
        assert_eq!(look(&reopened, 0, 9), look(&state, 0, 9));
        assert_eq!(look(&reopened, 0, 9).alignment.rotation, -30);
    }
    Ok(())
}

#[test]
fn a_damaged_theme_matters_only_to_the_cells_that_refer_to_it() -> Result<()> {
    let bytes = source(
        Conformance::Transitional,
        Some(r#"<theme xmlns="http://schemas.openxmlformats.org/drawingml/2006/main"/>"#),
    );
    let mut session = Session::default();
    assert!(matches!(
        session.open_bytes(&bytes),
        Err(Error::InvalidPackage)
    ));
    let styles = part(&bytes, "xl/styles.xml")
        .replace("theme=\"0\"", "rgb=\"FF000000\"")
        .replace("theme=\"1\"", "rgb=\"FF000000\"")
        .replace("theme=\"4\"", "rgb=\"FF000000\"")
        .replace("theme=\"5\"", "rgb=\"FF000000\"");
    let file = session.open_bytes(&with_parts(&bytes, &[("xl/styles.xml", &styles)]))?;
    let state = session.document(file)?.snapshot()?;
    assert_eq!(fill(&state, 0, 3), Some([0; 3]));
    Ok(())
}

const STYLES: &str = r##"<office:automatic-styles>
<style:style style:name="a" style:family="table-cell" style:parent-style-name="Named"><style:table-cell-properties fo:border-top="none" style:diagonal-tl-br="0.75pt solid #0000ff" style:rotation-align="bottom" fo:padding="0.1cm"/><style:text-properties fo:font-style="italic"/></style:style>
<style:style style:name="b" style:family="table-cell"><style:table-cell-properties fo:background-color="transparent" fo:border="none" style:rotation-angle="270"/></style:style>
<style:style style:name="c" style:family="table-cell"><style:table-cell-properties style:text-align-source="value-type" style:vertical-align="middle"/><style:paragraph-properties fo:text-align="end" fo:margin-left="0.5in"/></style:style>
<style:style style:name="m" style:family="table-cell"><style:table-cell-properties fo:border="1.5pt double #112233"/></style:style>
</office:automatic-styles>"##;

fn open_source(format: FileFormat) -> Vec<u8> {
    let mut session = Session::default();
    let file = session.create(format).unwrap();
    let blank = session.document(file).unwrap().snapshot().unwrap();
    let bytes = session.encode(&blank, SaveTarget::NewFile).unwrap();
    let content = part(&bytes, CONTENT);
    let start = content.find("<office:document-content").unwrap();
    let head = content[start..].find('>').unwrap() + start;
    let names = r#" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0""#;
    let table = content.find("<table:table ").unwrap();
    let table_head = content[table..].find('>').unwrap() + table;
    let end = content.find("</table:table>").unwrap();
    let body = content.find("<office:body>").unwrap();
    let names: String = names
        .split_inclusive("\" ")
        .filter(|name| !content[start..head].contains(name.trim().split('=').next().unwrap()))
        .map(|name| format!(" {}", name.trim()))
        .collect();
    let rows = r#"<table:table-column table:default-cell-style-name="a"/><table:table-column table:number-columns-repeated="16383"/>
<table:table-row><table:table-cell table:number-columns-repeated="3"/><table:table-cell table:style-name="b"/><table:table-cell table:style-name="c"/><table:table-cell table:style-name="a" table:number-columns-repeated="4"/></table:table-row>
<table:table-row><table:table-cell/><table:table-cell table:style-name="m" table:number-columns-spanned="2" table:number-rows-spanned="2"/><table:covered-table-cell/></table:table-row>
<table:table-row><table:table-cell/><table:covered-table-cell table:number-columns-repeated="2"/></table:table-row>"#;
    let content = format!(
        "{}{names}{}{STYLES}{}{rows}{}",
        &content[..head],
        &content[head..body],
        &content[body..=table_head],
        &content[end..]
    );
    let styles = r##"<office:styles xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0"><style:default-style style:family="table-cell"><style:table-cell-properties fo:background-color="#eeeeee"/></style:default-style><style:style style:name="Named" style:family="table-cell"><style:table-cell-properties fo:border="2.25pt dashed #ff0000" fo:background-color="#00ff00"/></style:style></office:styles>"##;
    let version = part(&bytes, CONTENT);
    let (_, version) = version.split_once("office:version=\"").unwrap();
    let version = version.split_once('"').unwrap().0;
    let styles = format!(
        r#"<office:document-styles xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" office:version="{version}">{styles}</office:document-styles>"#
    );
    let index = "META-INF/manifest.xml";
    let manifest = part(&bytes, index);
    assert!(!manifest.contains("styles.xml"));
    let close = manifest.rfind("</").unwrap();
    let prefix = manifest[close + 2..].split_once("manifest>").unwrap().0;
    let manifest = format!(
        r#"{}<{prefix}file-entry {prefix}full-path="styles.xml" {prefix}media-type="text/xml"/>{}"#,
        &manifest[..close],
        &manifest[close..]
    );
    with_parts(
        &bytes,
        &[
            (CONTENT, &content),
            ("styles.xml", &styles),
            (index, &manifest),
        ],
    )
}

#[test]
fn open_document_styles_inherit_by_property_and_an_edit_keeps_the_rest() -> Result<()> {
    for format in ods() {
        let bytes = open_source(format);
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let red = line(3, LineStyle::Dashed, [255, 0, 0]);
        let named = CellBorders {
            left: red,
            right: red,
            bottom: red,
            down: line(1, LineStyle::Solid, [0, 0, 255]),
            ..CellBorders::default()
        };
        for (r, c) in [(0, 0), (0, 5), (0, 8), (900_000, 0)] {
            let look = look(&before, r, c);
            assert_eq!(look.fill, Some(CellFill::Solid([0, 255, 0])), "{r},{c}");
            assert_eq!(look.borders, named, "{r},{c}");
        }
        // Without a style of its own a cell uses the default style.
        assert_eq!(fill(&before, 0, 1), Some([0xee; 3]));
        assert_eq!(fill(&before, 5_000, 12_000), Some([0xee; 3]));
        assert_eq!(look(&before, 0, 3), CellLook::default());
        let grid = workbook::table(before.model(), id)?.grid().unwrap();
        assert_eq!(grid.direction(0, 3), eoc::model::CellDirection::TopToBottom);
        let aligned = look(&before, 0, 4).alignment;
        assert_eq!(aligned.horizontal, CellHorizontal::General);
        assert_eq!(aligned.vertical, CellVertical::Center);
        assert_eq!(aligned.indent_emu, 457_200);
        assert!(grid.anchor_borders);
        assert_eq!(
            look(&before, 1, 1).borders.right,
            line(2, LineStyle::Double, [0x11, 0x22, 0x33])
        );

        let state = doc.edit(before.version(), |tx| {
            edit::update_look(tx, range(id, [0, 1], [6, 7]), |look| {
                look.fill = Some(CellFill::Solid([9, 8, 7]));
                look.borders.left = line(1, LineStyle::Solid, [1; 3]);
                look.alignment.horizontal = CellHorizontal::Center;
            })?;
            edit::set_borders(
                tx,
                range(id, [1, 3], [1, 3]),
                BorderEdit {
                    bottom: Some(line(1, LineStyle::Dotted, [4; 3])),
                    ..BorderEdit::default()
                },
            )
        })?;
        let saved = session.encode(&state, SaveTarget::NewFile)?;
        let content = part(&saved, CONTENT);
        let original = part(&bytes, CONTENT);
        for record in STYLES.lines() {
            assert!(
                original.contains(record) && content.contains(record),
                "{record}"
            );
        }
        let copy = content
            .split("<style:style")
            .find(|s| s.contains("#090807"))
            .unwrap();
        for kept in [
            "rotation-align=\"bottom\"",
            "padding=\"0.1cm\"",
            "italic",
            "Named",
        ] {
            assert!(copy.contains(kept), "{format:?} {kept}\n{copy}");
        }
        let file = session.open_bytes(&saved)?;
        let reopened = session.document(file)?.snapshot()?;
        for (r, c) in [
            (0, 0),
            (0, 1),
            (0, 3),
            (0, 4),
            (0, 5),
            (0, 7),
            (0, 8),
            (900_000, 0),
        ] {
            assert_eq!(
                look(&reopened, r, c),
                look(&before, r, c),
                "{format:?} {r},{c}"
            );
        }
        assert_eq!(look(&reopened, 0, 6), look(&state, 0, 6));
        let merged = look(&reopened, 1, 1).borders;
        assert_eq!(merged.bottom, line(1, LineStyle::Dotted, [4; 3]));
        assert_eq!(merged.top, look(&before, 1, 1).borders.top);
    }
    Ok(())
}

#[test]
fn a_pattern_or_an_uneven_merge_outline_is_refused_when_ods_cannot_hold_it() -> Result<()> {
    for format in ods() {
        let mut session = Session::default();
        let file = session.create(format)?;
        let doc = session.document(file)?;
        let blank = doc.snapshot()?;
        let id = blank.model().order()[0];
        let pattern = doc.edit(blank.version(), |tx| {
            edit::update_look(tx, range(id, [0, 1], [0, 1]), |look| {
                look.fill = Some(CellFill::Pattern {
                    pattern: FillPattern::DarkUp,
                    ink: [0; 3],
                    paper: [255; 3],
                });
            })
        })?;
        assert!(matches!(
            session.encode(&pattern, SaveTarget::NewFile),
            Err(Error::Unrepresentable)
        ));
        let blank = doc.undo(pattern.version())?;
        let uneven = doc.edit(blank.version(), |tx| {
            edit::merge(tx, range(id, [0, 2], [0, 2]))?;
            edit::configure(tx, id, |grid| {
                grid.update_look(1..2, 1..2, |look| {
                    look.borders.right = line(1, LineStyle::Solid, [0; 3]);
                })
            })
        })?;
        assert!(matches!(
            session.encode(&uneven, SaveTarget::NewFile),
            Err(Error::Unrepresentable)
        ));
    }
    Ok(())
}
