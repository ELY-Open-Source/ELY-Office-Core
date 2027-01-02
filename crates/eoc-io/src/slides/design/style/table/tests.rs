//! Expected values are what PowerPoint 16.0.20625 reports for the same tables.
use super::*;
use crate::{DocumentApp, Package, Parts};
use eoc_model::{Cell, CellAddress, SlideRect};

const CLASS: Conformance = Conformance::Transitional;
const THEME: &str = "ppt/theme/theme1.xml";
const SLIDE: &str = "ppt/slides/slide1.xml";

fn line(side: &str, width: u32, color: &str) -> String {
    format!(
        r#"<a:{side}><a:ln w="{width}"><a:solidFill><a:srgbClr val="{color}"/></a:solidFill></a:ln></a:{side}>"#
    )
}

/// One color for the cells of each part and one for its lines.
fn markup(corners: bool) -> String {
    let all = |color| ["left", "right", "top", "bottom"].map(|side| line(side, 38_100, color));
    let whole = all("000000").concat()
        + &line("insideH", 25_400, "FF0000")
        + &line("insideV", 25_400, "0000FF");
    let parts = [
        ("wholeTbl", "00", whole, r#"><a:srgbClr val="404040"/>"#),
        ("band1H", "01", String::new(), ""),
        ("band2H", "02", String::new(), ""),
        ("band1V", "03", String::new(), ""),
        ("band2V", "04", String::new(), ""),
        (
            "lastCol",
            "05",
            line("left", 50_800, "400080"),
            r#" b="on"><a:srgbClr val="FFFFFF"/>"#,
        ),
        (
            "firstCol",
            "06",
            line("right", 50_800, "800040"),
            r#" b="on"><a:srgbClr val="00FFFF"/>"#,
        ),
        (
            "lastRow",
            "07",
            line("top", 50_800, "008080"),
            r#" i="on"><a:srgbClr val="FFFF00"/>"#,
        ),
        ("seCell", "08", String::new(), ""),
        ("swCell", "09", String::new(), ""),
        (
            "firstRow",
            "0A",
            line("bottom", 50_800, "806000"),
            r#" b="on"><a:srgbClr val="FF00FF"/>"#,
        ),
        ("neCell", "0B", String::new(), ""),
        ("nwCell", "0C", String::new(), ""),
    ];
    parts
        .iter()
        .filter(|(name, ..)| corners || !name.ends_with("Cell"))
        .map(|(name, fill, lines, text)| {
            let text = if text.is_empty() {
                String::new()
            } else {
                format!("<a:tcTxStyle{text}</a:tcTxStyle>")
            };
            format!(
                r#"<a:{name}>{text}<a:tcStyle><a:tcBdr>{lines}</a:tcBdr><a:fill><a:solidFill><a:srgbClr val="0000{fill}"/></a:solidFill></a:fill></a:tcStyle></a:{name}>"#
            )
        })
        .collect()
}

/// A deck with a table of `size` rows and columns. `cells` replaces the markup of single cells.
fn deck(styles: &str, props: &str, size: [u32; 2], cells: &[((u32, u32), &str)]) -> Result<Parts> {
    let [rows, columns] = size;
    let mut parts = crate::opc::blank(DocumentApp::Show, CLASS)?;
    let a = CLASS.drawing();
    let body: String = (0..rows)
        .map(|r| {
            let row: String = (0..columns)
                .map(|c| {
                    let own = cells.iter().find(|(at, _)| *at == (r, c));
                    own.map_or(
                        "<a:tc><a:txBody><a:bodyPr/><a:p/></a:txBody><a:tcPr/></a:tc>",
                        |(_, xml)| xml,
                    )
                })
                .collect();
            format!(r#"<a:tr h="635000">{row}</a:tr>"#)
        })
        .collect();
    let grid = r#"<a:gridCol w="635000"/>"#.repeat(columns as usize);
    let frame = format!(
        r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="9" name="9"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="635" y="635"/><a:ext cx="{}" cy="{}"/></p:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl>{props}<a:tblGrid>{grid}</a:tblGrid>{body}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>"#,
        columns * 635_000,
        rows * 635_000
    );
    let slide = parts
        .text(SLIDE)?
        .replace("<p:sld ", &format!(r#"<p:sld xmlns:a="{a}" "#))
        .replace("</p:spTree>", &format!("{frame}</p:spTree>"));
    parts.set(SLIDE, slide)?;
    if !styles.is_empty() {
        let list = format!(r#"<a:tblStyleLst xmlns:a="{a}" def="{MINE}">{styles}</a:tblStyleLst>"#);
        parts.add("ppt/tableStyles.xml", list)?;
        let rels = "ppt/_rels/presentation.xml.rels";
        let text = parts.text(rels)?.replace(
            "</Relationships>",
            r#"<Relationship Id="rTS" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/tableStyles" Target="tableStyles.xml"/></Relationships>"#,
        );
        parts.set(rels, text)?;
        let types = parts.text("[Content_Types].xml")?.replace(
            "</Types>",
            r#"<Override PartName="/ppt/tableStyles.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.tableStyles+xml"/></Types>"#,
        );
        parts.set("[Content_Types].xml", types)?;
    }
    Ok(parts)
}

/// For a look at a written file in PowerPoint: EOC_KEEP names a folder.
fn keep(name: &str, bytes: &[u8]) -> Result<()> {
    if let Some(folder) = std::env::var_os("EOC_KEEP") {
        let path = std::path::Path::new(&folder).join(name);
        std::fs::write(path, bytes).map_err(|_| Error::InvalidPackage)?;
    }
    Ok(())
}

fn table(model: &Model) -> Result<(ObjectId, &Table)> {
    let mut found = model
        .order()
        .iter()
        .filter_map(|&id| match model.object(id) {
            Ok(Object::Table(table)) => Some((id, table)),
            _ => None,
        });
    found.next().ok_or(Error::InvalidPackage)
}

/// Fill, lines at the top, left, bottom and right, and text of every cell, one line for each row.
fn shown(table: &Table) -> Vec<String> {
    let blank = CellLayout::default();
    let cells = &table.document_layout().unwrap().cells;
    let name = |line: Option<CellBorder>| match line.map(|line| (line.color, line.width_eighth_pt))
    {
        None => '-',
        Some(([0, 0, 0], 24)) => 'k',
        Some(([255, 0, 0], 16)) => 'h',
        Some(([0, 0, 255], 16)) => 'v',
        Some(([0x40, 0, 0x80], 32)) => 'L',
        Some(([0x80, 0, 0x40], 32)) => 'F',
        Some(([0, 0x80, 0x80], 32)) => 'B',
        Some(([0x80, 0x60, 0], 32)) => 'T',
        Some(([0, 0xC0, 0], 8)) => 'g',
        Some(([0xC0, 0, 0xC0], 8)) => 'p',
        Some(_) => '?',
    };
    (0..table.rows())
        .map(|r| {
            let row = (0..table.columns()).map(|c| {
                let cell = cells.get(&(r, c)).unwrap_or(&blank);
                let [top, right, bottom, left] = cell.borders;
                let lines: String = [top, left, bottom, right].map(name).iter().collect();
                let fill = cell.fill.map_or(99, |[_, _, part]| part);
                let bold = if cell.format.bold == Some(true) {
                    "b"
                } else {
                    ""
                };
                let italic = if cell.format.italic == Some(true) {
                    "i"
                } else {
                    ""
                };
                format!("{fill}{lines}{bold}{italic}")
            });
            row.collect::<Vec<_>>().join(" ")
        })
        .collect()
}

const MINE: &str = "{11111111-1111-4111-8111-111111111111}";

fn styled(corners: bool, props: &str, cells: &[((u32, u32), &str)]) -> Result<Vec<String>> {
    let styles = format!(
        r#"<a:tblStyle styleId="{MINE}" styleName="1">{}</a:tblStyle>"#,
        markup(corners)
    );
    let props = format!("<a:tblPr{props}><a:tableStyleId>{MINE}</a:tableStyleId></a:tblPr>");
    let (_, doc) = Package::open(&deck(&styles, &props, [6, 6], cells)?.encode()?)?;
    let state = doc.snapshot()?;
    assert_eq!(state.model().diagnostics().count(), 0);
    Ok(shown(table(state.model())?.1))
}

#[test]
fn the_parts_of_a_table_style_lie_over_each_other_as_in_powerpoint() -> Result<()> {
    let ends = r#" firstRow="1" lastRow="1" firstCol="1" lastCol="1""#;
    assert_eq!(
        styled(true, &format!(r#"{ends} bandRow="1""#), &[])?,
        [
            "12kkTFb 10kFTvb 10kvTvb 10kvTvb 10kvTLb 11kLTkb",
            "6TkhFb 1TFhv 1Tvhv 1Tvhv 1TvhL 5TLhkb",
            "6hkhFb 2hFhv 2hvhv 2hvhv 2hvhL 5hLhkb",
            "6hkhFb 1hFhv 1hvhv 1hvhv 1hvhL 5hLhkb",
            "6hkBFb 2hFBv 2hvBv 2hvBv 2hvBL 5hLBkb",
            "9BkkFbi 7BFkvi 7Bvkvi 7Bvkvi 7BvkLi 8BLkkbi",
        ]
    );
    // Without corners of their own the rows lie over the columns, and the bands of the columns
    // over those of the rows.
    assert_eq!(
        styled(false, &format!(r#"{ends} bandRow="1" bandCol="1""#), &[])?,
        [
            "10kkTFb 10kFTvb 10kvTvb 10kvTvb 10kvTLb 10kLTkb",
            "6TkhFb 3TFhv 4Tvhv 3Tvhv 4TvhL 5TLhkb",
            "6hkhFb 3hFhv 4hvhv 3hvhv 4hvhL 5hLhkb",
            "6hkhFb 3hFhv 4hvhv 3hvhv 4hvhL 5hLhkb",
            "6hkBFb 3hFBv 4hvBv 3hvBv 4hvBL 5hLBkb",
            "7BkkFbi 7BFkvi 7Bvkvi 7Bvkvi 7BvkLi 7BLkkbi",
        ]
    );
    // From right to left the first column is the right one, and the sides of the parts change.
    assert_eq!(
        styled(true, &format!(r#" rtl="1"{ends}"#), &[])?[..2],
        [
            "12kFTkb 10kvTFb 10kvTvb 10kvTvb 10kLTvb 11kkTLb",
            "6TFhkb 0TvhF 0Tvhv 0Tvhv 0TLhv 5TkhLb",
        ]
    );
    Ok(())
}

#[test]
fn a_line_between_two_cells_is_that_of_the_first_as_in_powerpoint() -> Result<()> {
    let cell = |props: &str| {
        format!("<a:tc><a:txBody><a:bodyPr/><a:p/></a:txBody><a:tcPr>{props}</a:tcPr></a:tc>")
    };
    let own = |side: &str, color: &str| {
        format!(
            r#"<a:{side} w="12700"><a:solidFill><a:srgbClr val="{color}"/></a:solidFill></a:{side}>"#
        )
    };
    let none = |side: &str| format!("<a:{side}><a:noFill/></a:{side}>");
    let marked = [
        ((1, 1), cell(&own("lnB", "00C000"))),
        ((2, 1), cell(&own("lnT", "C000C0"))),
        ((2, 3), cell(&own("lnT", "00C000"))),
        ((3, 1), cell(&none("lnB"))),
        ((4, 3), cell(&none("lnT"))),
        ((4, 4), cell(&own("lnR", "00C000"))),
        ((4, 5), cell(&own("lnL", "C000C0"))),
        ((3, 0), cell(&own("lnL", "00C000"))),
    ];
    let cells: Vec<_> = marked.iter().map(|(at, xml)| (*at, xml.as_str())).collect();
    assert_eq!(
        styled(true, "", &cells)?,
        [
            "0kkhv 0kvhv 0kvhv 0kvhv 0kvhv 0kvhk",
            "0hkhv 0hvgv 0hvhv 0hvhv 0hvhv 0hvhk",
            "0hkhv 0gvhv 0hvhv 0hvhv 0hvhv 0hvhk",
            "0hghv 0hv-v 0hvhv 0hvhv 0hvhv 0hvhk",
            "0hkhv 0-vhv 0hvhv 0hvhv 0hvhg 0hghk",
            "0hkkv 0hvkv 0hvkv 0hvkv 0hvkv 0hvkk",
        ]
    );
    Ok(())
}

#[test]
fn a_built_in_style_needs_no_definition_and_a_table_without_one_gets_a_grid() -> Result<()> {
    // The text color of the theme in a new deck.
    let dark = CellBorder {
        width_eighth_pt: 8,
        style: BorderStyle::Single,
        color: [20, 47, 67],
    };
    let black = CellBorder {
        color: [0; 3],
        ..dark
    };
    let white = CellBorder {
        color: [255; 3],
        ..dark
    };
    let wide = CellBorder {
        width_eighth_pt: 24,
        ..white
    };
    let id = |id| {
        format!(
            r#"<a:tblPr firstRow="1" bandRow="1"><a:tableStyleId>{id}</a:tableStyleId></a:tblPr>"#
        )
    };
    let accent = [21, 96, 130];
    for (props, fills, lines) in [
        (String::new(), [None; 2], [Some(black); 2]),
        (
            id("{99999999-9999-4999-8999-999999999999}"),
            [None; 2],
            [Some(black); 2],
        ),
        (
            id("{5940675A-B579-460E-94D1-54222C63F5DA}"),
            [None; 2],
            [Some(dark); 2],
        ),
        (
            id("{2D5ABB26-0587-4C30-8999-92F81FD0307C}"),
            [None; 2],
            [None; 2],
        ),
        // Medium Style 2 - Accent 1, also with small letters.
        (
            id("{5c22544a-7ee6-4342-b048-85bdc9fd1c3a}"),
            [Some(accent), Some([204, 210, 216])],
            [Some(white), Some(wide)],
        ),
    ] {
        let mut parts = deck("", &props, [3, 2], &[])?;
        let theme = parts.text(THEME)?.replace("00756B", "156082");
        parts.set(THEME, theme)?;
        let (_, doc) = Package::open(&parts.encode()?)?;
        let state = doc.snapshot()?;
        let blank = CellLayout::default();
        let cells = table(state.model())?
            .1
            .document_layout()
            .map(|layout| &layout.cells);
        let cell = |row| {
            cells
                .and_then(|cells| cells.get(&(row, 0)))
                .unwrap_or(&blank)
        };
        for (row, fill) in fills.into_iter().enumerate() {
            let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 1);
            match (cell(row as u32).fill, fill) {
                (Some(found), Some(fill)) => assert!(near(found, fill), "{props} {found:?}"),
                (found, fill) => assert_eq!(found, fill, "{props}"),
            }
        }
        assert_eq!([cell(0).borders[0], cell(0).borders[2]], lines, "{props}");
        assert_eq!(cell(0).format.bold, fills[0].map(|_| true), "{props}");
    }
    Ok(())
}

#[test]
fn a_cell_keeps_its_text_settings_margins_and_look_when_it_is_written_again() -> Result<()> {
    let styles = "";
    let props = r#"<a:tblPr rtl="1" firstRow="1" bandRow="1"><a:tableStyleId>{9D7B26C5-4107-4FEC-AEDC-1716B250A1EF}</a:tableStyleId></a:tblPr>"#;
    let cell = r#"<a:tc><a:txBody><a:bodyPr/><a:p><a:pPr algn="ctr"><a:lnSpc><a:spcPct val="150000"/></a:lnSpc></a:pPr><a:r><a:rPr lang="en-US" sz="1400" b="1"><a:solidFill><a:srgbClr val="00A000"/></a:solidFill></a:rPr><a:t>EOC</a:t></a:r></a:p></a:txBody><a:tcPr marL="63500" marT="0" anchor="ctr" vert="vert270"/></a:tc>"#;
    let wide = r#"<a:tc gridSpan="2"><a:txBody><a:bodyPr/><a:p><a:endParaRPr lang="en-US" sz="900"/></a:p></a:txBody><a:tcPr/></a:tc>"#;
    let rest = r#"<a:tc hMerge="1"><a:txBody><a:bodyPr/><a:p/></a:txBody><a:tcPr/></a:tc>"#;
    let cells = [((1, 0), cell), ((2, 0), wide), ((2, 1), rest)];
    let parts = deck(styles, props, [3, 3], &cells)?;
    let (_, doc) = Package::open(&parts.encode()?)?;
    let state = doc.snapshot()?;
    let (id, source) = table(state.model())?;
    let layout = source.document_layout().unwrap();
    let own = &layout.cells[&(1, 0)];
    assert_eq!(own.margins, [Some(0), None, None, Some(100)]);
    assert_eq!(
        (own.vertical, own.direction),
        (VerticalAlign::Center, CellDirection::BottomToTop)
    );
    assert_eq!(own.horizontal, Some(Alignment::Center));
    assert_eq!(own.line, Some(LineSpacing::Auto(360)));
    assert_eq!(
        own.format.font_size_hundredths_pt.map(|size| size.get()),
        Some(1_400)
    );
    assert_eq!(
        (own.format.bold, own.format.color_rgb),
        (Some(true), Some([0, 160, 0]))
    );
    // A fifth of the text color, over whatever lies below the table.
    assert_eq!((own.fill, own.transparency), (Some([20, 47, 67]), 204));
    assert_eq!(
        layout.cells[&(2, 0)]
            .format
            .font_size_hundredths_pt
            .map(|size| size.get()),
        Some(900)
    );

    let text = state.model().slide_cell(
        CellAddress {
            table: id,
            row: 1,
            column: 0,
        },
        "EOC".into(),
        [635_000; 2],
    )?;
    assert_eq!(text.margins, [0, 91_440, 45_720, 63_500]);
    let plain = state.model().slide_cell(
        CellAddress {
            table: id,
            row: 1,
            column: 1,
        },
        "EOC".into(),
        [635_000; 2],
    )?;
    let run = &plain.paragraphs[0].formats[0].format;
    // This deck states no size, so the slide draws its usual 18 pt.
    assert_eq!(run.font_size_hundredths_pt, None);

    // In a new file the table states all of this itself.
    let (package, doc) = Package::create(crate::FileFormat::Pptx(CLASS))?;
    let start = doc.snapshot()?;
    let frame = SlideRect {
        left_emu: 635,
        top_emu: 635,
        width_emu: 1_905_000,
        height_emu: 1_905_000,
    };
    let copy = source.clone();
    let changed = doc.edit(start.version(), |tx| {
        tx.insert_slide_structure(start.model().slides()[0], frame, Object::Table(copy))?;
        Ok(())
    })?;
    let bytes = package.encode(&changed)?;
    keep("table-copied.pptx", &bytes)?;
    let (package, doc) = Package::open(&bytes)?;
    let again = doc.snapshot()?;
    let (id, written) = table(again.model())?;
    assert_eq!(written, source);
    // What the program wrote itself may change its rows.
    let mut longer = Table::new(1, 1)?;
    longer.set(
        0,
        0,
        Cell {
            text: "ABC".into(),
            ..Cell::default()
        },
    )?;
    let changed = doc.edit(again.version(), |tx| {
        tx.replace(id, Object::Table(longer.clone()))
    })?;
    let last = Package::open(&package.encode(&changed)?)?.1.snapshot()?;
    assert_eq!(table(last.model())?.1.cell(0, 0), longer.cell(0, 0));
    Ok(())
}

#[test]
fn a_cell_keeps_every_run_and_paragraph_when_it_is_copied_and_when_its_text_changes() -> Result<()>
{
    let props = r#"<a:tblPr firstRow="1"><a:tableStyleId>{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}</a:tableStyleId></a:tblPr>"#;
    let cell = r#"<a:tc><a:txBody><a:bodyPr/><a:p><a:r><a:rPr lang="en-US" dirty="0"/><a:t>one </a:t></a:r><a:r><a:rPr lang="en-US" sz="2400" b="0" u="sng"><a:solidFill><a:schemeClr val="accent2"/></a:solidFill></a:rPr><a:t>two</a:t></a:r></a:p><a:p><a:pPr algn="r"/><a:r><a:rPr lang="en-US" strike="sngStrike"/><a:t>three</a:t></a:r></a:p></a:txBody><a:tcPr/></a:tc>"#;
    let parts = deck("", props, [2, 2], &[((0, 0), cell)])?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let state = doc.snapshot()?;
    assert_eq!(state.model().diagnostics().count(), 0);
    let accent = state
        .model()
        .slide_color(state.model().slides()[0], ThemeColor::Accent2)?;
    // Size, bold, color, underline and strike of every run, and the alignment of its paragraph.
    let look = |model: &Model| -> Result<Vec<String>> {
        let (table, source) = table(model)?;
        let at = CellAddress {
            table,
            row: 0,
            column: 0,
        };
        let text = source.cell(0, 0).ok_or(Error::InvalidPackage)?.text.clone();
        let shown = model.slide_cell(at, text, [1_270_000; 2])?;
        let mut runs = Vec::new();
        for paragraph in &shown.paragraphs {
            for run in &paragraph.formats {
                let bytes =
                    paragraph.bytes.start + run.bytes.start..paragraph.bytes.start + run.bytes.end;
                let format = &run.format;
                runs.push(format!(
                    "{} {} {} {} {} {} {:?}",
                    &shown.text()[bytes],
                    format.font_size_hundredths_pt.map_or(0, |size| size.get()),
                    format.bold == Some(true),
                    format.color_rgb == Some(accent),
                    format.underline.is_some(),
                    format.strike.is_some(),
                    paragraph.alignment,
                ));
            }
        }
        Ok(runs)
    };
    let expected = [
        "one  0 true false false false Start",
        "two 2400 false true true false Start",
        "three 0 true false false true End",
    ];
    assert_eq!(look(state.model())?, expected);

    let (id, source) = table(state.model())?;
    let mut changed = source.clone();
    let text = "one two2\nthree".to_owned();
    changed.set(
        0,
        0,
        Cell {
            text,
            ..Cell::default()
        },
    )?;
    let edited = doc.edit(state.version(), |tx| tx.replace(id, Object::Table(changed)))?;
    let bytes = package.encode(&edited)?;
    keep("cells-changed.pptx", &bytes)?;
    let slide = Parts::read(&bytes)?.text(SLIDE)?.to_owned();
    assert!(slide.contains(r#"dirty="0""#) && slide.contains(r#"<a:schemeClr val="accent2"/>"#));
    let after = Package::open(&bytes)?.1.snapshot()?;
    let longer = expected.map(|run| run.replace("two", "two2"));
    assert_eq!(look(edited.model())?, longer);
    assert_eq!(look(after.model())?, longer);

    let (package, doc) = Package::create(crate::FileFormat::Pptx(CLASS))?;
    let start = doc.snapshot()?;
    let frame = SlideRect {
        left_emu: 635,
        top_emu: 635,
        width_emu: 1_270_000,
        height_emu: 1_270_000,
    };
    let copy = source.clone();
    let copied = doc.edit(start.version(), |tx| {
        tx.insert_slide_structure(start.model().slides()[0], frame, Object::Table(copy))?;
        Ok(())
    })?;
    let bytes = package.encode(&copied)?;
    keep("cells-copied.pptx", &bytes)?;
    let (package, doc) = Package::open(&bytes)?;
    let again = doc.snapshot()?;
    assert_eq!(look(again.model())?, expected);
    // A table of this program may still change its rows.
    let (id, _) = table(again.model())?;
    let mut shorter = table(again.model())?.1.clone();
    shorter.delete_rows(1, 1)?;
    let last = doc.edit(again.version(), |tx| tx.replace(id, Object::Table(shorter)))?;
    let last = Package::open(&package.encode(&last)?)?.1.snapshot()?;
    assert_eq!(table(last.model())?.1.rows(), 1);
    assert_eq!(look(last.model())?, look(again.model())?);
    Ok(())
}

#[test]
fn a_table_is_as_large_as_its_columns_and_rows_also_after_it_was_resized() -> Result<()> {
    let mut parts = deck("", "", [2, 2], &[])?;
    let slide = parts.text(SLIDE)?.replace(
        r#"cx="1270000" cy="1270000""#,
        r#"cx="900000" cy="2000000""#,
    );
    assert!(slide.contains(r#"cx="900000""#));
    parts.set(SLIDE, slide)?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let state = doc.snapshot()?;
    let (id, _) = table(state.model())?;
    let frame = state
        .model()
        .slide_frame(id)?
        .ok_or(Error::InvalidPackage)?;
    assert_eq!((frame.width_emu, frame.height_emu), (1_270_000, 1_270_000));
    let wide = SlideRect {
        width_emu: 1_270_001,
        height_emu: 2_540_000,
        ..frame
    };
    let changed = doc.edit(state.version(), |tx| tx.set_slide_frame(id, wide))?;
    let bytes = package.encode(&changed)?;
    keep("table-resized.pptx", &bytes)?;
    let slide = Parts::read(&bytes)?.text(SLIDE)?.to_owned();
    assert!(slide.contains(r#"w="635001""#) && slide.matches(r#"h="1270000""#).count() == 2);
    let again = Package::open(&bytes)?.1.snapshot()?;
    let (id, _) = table(again.model())?;
    assert_eq!(again.model().slide_frame(id)?, Some(wide));
    Ok(())
}

#[test]
fn a_fill_behind_the_table_comes_from_the_table_before_its_style_and_is_written_again() -> Result<()>
{
    let red = r#"<a:solidFill><a:srgbClr val="C00000"/></a:solidFill>"#;
    let mixed = r#"<a:gradFill rotWithShape="1"><a:gsLst><a:gs pos="0"><a:srgbClr val="FFFF00"/></a:gs><a:gs pos="100000"><a:srgbClr val="0000FF"/></a:gs></a:gsLst><a:lin ang="5400000" scaled="0"/></a:gradFill>"#;
    let style = "{D113A9D2-9D6B-4929-AA2D-F23B5EE8CBE7}";
    let linear = Fill::Linear {
        angle: 5_400_000,
        stops: [(0, [255, 255, 0, 255]), (100_000, [0, 0, 255, 255])]
            .map(|(offset, rgba)| eoc_model::ColorStop { offset, rgba })
            .into(),
    };
    let solid = Fill::Solid([192, 0, 0, 255]);
    for (fill, expected) in [
        (red, Some(Some(solid))),
        (mixed, Some(Some(linear))),
        ("<a:noFill/>", Some(None)),
        // The style has a fill from the list of the theme.
        ("", None),
    ] {
        let props = format!("<a:tblPr>{fill}<a:tableStyleId>{style}</a:tableStyleId></a:tblPr>");
        let (_, doc) = Package::open(&deck("", &props, [2, 2], &[])?.encode()?)?;
        let state = doc.snapshot()?;
        let (_, source) = table(state.model())?;
        let ground = &source
            .document_layout()
            .ok_or(Error::InvalidPackage)?
            .ground;
        match &expected {
            Some(expected) => assert_eq!(ground, expected, "{fill}"),
            None => assert!(ground.is_some()),
        }
        let (package, doc) = Package::create(crate::FileFormat::Pptx(CLASS))?;
        let start = doc.snapshot()?;
        let frame = SlideRect {
            left_emu: 635,
            top_emu: 635,
            width_emu: 1_270_000,
            height_emu: 1_270_000,
        };
        let copied = doc.edit(start.version(), |tx| {
            let page = start.model().slides()[0];
            tx.insert_slide_structure(page, frame, Object::Table(source.clone()))?;
            Ok(())
        })?;
        let again = Package::open(&package.encode(&copied)?)?.1.snapshot()?;
        assert_eq!(table(again.model())?.1, source, "{fill}");
    }
    Ok(())
}
