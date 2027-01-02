//! Pictures, shapes and charts above the cells, from the package to the grid and the page.
#[path = "../../eoc-export/tests/support/plain.rs"]
mod plain;
use std::io::{Cursor, Read, Write};

use eoc::export::PageSelection;
use eoc::export::batch::{self, Notice, Signal};
use eoc::export::image::{Format, ImageOptions, PageError, PageImage, PageSet, PixelLayout};
use eoc::export::sheet::{SheetError, SheetOptions, SheetOutput, SheetPages};
use eoc::model::{
    CellAddress, CellRange, CellValue, Chart, ChartColor, ChartFill, ChartKind, DrawingAnchor,
    Fill, LegendPosition, Location, ModelError, Object, ObjectId, PrintArea, PrintPaper, Series,
    Shape, SheetGraphic, SheetPrintSettings, Snapshot, Table,
};
use eoc::render::{DeviceRect, Point};
use eoc::table::eval::Context;
use eoc::table::format::Locale;
use eoc::table::grid::GridView;
use eoc::table::{edit, print::set_settings, remap::move_range, workbook};
use eoc::text::{Fonts, TextStyle};
use eoc::{SaveTarget, Session};
use eoc_io::{
    Conformance, ConversionSubject, DocumentApp, FileFormat, OdfVersion, Package, Result,
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const PIXEL: u64 = 9525;
const RED: [u8; 3] = [255, 0, 0];
const TEAL: [u8; 3] = [0, 128, 128];
const CONTEXT: Context = Context {
    now: 45_000.,
    seed: 1,
    cell_limit: 4096,
};

fn part(bytes: &[u8], path: &str) -> String {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    let mut file = archive.by_name(path).unwrap();
    file.read_to_string(&mut text).unwrap();
    text
}

fn with_parts(bytes: &[u8], changes: &[(&str, &[u8])]) -> Vec<u8> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let file = archive.by_index(index).unwrap();
        let name = file.name().unwrap().into_owned();
        if changes.iter().all(|(path, _)| *path != name) {
            zip.raw_copy_file(file).unwrap();
        }
    }
    for (path, data) in changes {
        zip.start_file(*path, SimpleFileOptions::default()).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// The left half is red and the right half teal.
fn png() -> Vec<u8> {
    let image = PageImage {
        width: 8,
        height: 4,
        dpi: 96,
        background: [255; 4],
        layout: PixelLayout::Rgb,
        pixels: (0..32)
            .flat_map(|i| if i % 8 < 4 { RED } else { TEAL })
            .collect(),
        room: Default::default(),
    };
    let mut data = Vec::new();
    image.encode(Format::Png, &mut data, &mut || false).unwrap();
    data
}

/// Two worksheets, with numbers for a chart on the second.
fn base(format: FileFormat) -> Vec<u8> {
    let mut session = Session::default();
    let file = session.create(format).unwrap();
    let doc = session.document(file).unwrap();
    let state = doc
        .edit(doc.snapshot().unwrap().version(), |tx| {
            let id = workbook::add_sheet(tx, "Data")?;
            for row in 0..3 {
                let at = CellAddress {
                    table: id,
                    row,
                    column: 0,
                };
                edit::set_value(tx, at, CellValue::Number(f64::from(row + 1)))?;
            }
            Ok(())
        })
        .unwrap();
    session.encode(&state, SaveTarget::NewFile).unwrap()
}

/// A column chart of the second worksheet, and that worksheet's ID and name.
fn chart() -> (Snapshot, ObjectId, [(ObjectId, String); 2]) {
    let mut session = Session::default();
    let file = session
        .open_bytes(&base(DocumentApp::Table.ooxml(Conformance::Transitional)))
        .unwrap();
    let state = session.document(file).unwrap().snapshot().unwrap();
    let order = [state.model().order()[0], state.model().order()[1]];
    let names = order.map(|id| (id, state.model().sheet(id).unwrap().name.clone()));
    let mut id = None;
    let state = state
        .preview_edit(|tx| {
            let values = CellRange {
                table: order[1],
                first_row: 0,
                first_column: 0,
                row_count: 3,
                column_count: 1,
            };
            let chart = Chart {
                title: String::new(),
                series: vec![Series::new("S".into(), ChartKind::Column, values)],
                primary: Default::default(),
                secondary: Default::default(),
                legend: None,
                look: Default::default(),
            };
            id = Some(tx.insert(Object::Chart(chart))?);
            Ok(())
        })
        .unwrap();
    (state, id.unwrap(), names)
}

fn sheets(names: &[(ObjectId, String); 2]) -> [(ObjectId, &str); 2] {
    [
        (names[0].0, names[0].1.as_str()),
        (names[1].0, names[1].1.as_str()),
    ]
}

/// A cropped picture, a themed shape, a group, a chart and a shape without a drawn form.
fn xlsx(class: Conformance) -> Vec<u8> {
    let bytes = base(DocumentApp::Table.ooxml(class));
    let sheet = "xl/worksheets/sheet1.xml";
    let old = part(&bytes, sheet);
    let book = part(&bytes, "xl/workbook.xml");
    let rel = book.split_once("xmlns:r=\"").unwrap().1;
    let rel = rel.split_once('"').unwrap().0;
    let (x, a) = match class {
        Conformance::Strict => (
            "http://purl.oclc.org/ooxml/drawingml/spreadsheetDrawing",
            "http://purl.oclc.org/ooxml/drawingml/main",
        ),
        Conformance::Transitional => (
            "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing",
            "http://schemas.openxmlformats.org/drawingml/2006/main",
        ),
    };
    let (state, id, names) = chart();
    let graph = eoc_io::chart::write_ooxml(&state, id, &sheets(&names), class, None).unwrap();
    let c = a.replace("/main", "/chart");
    let point = |name: &str, row: u32, column: u32, dx: u64, dy: u64| {
        format!(
            "<x:{name}><x:col>{column}</x:col><x:colOff>{}</x:colOff><x:row>{row}</x:row><x:rowOff>{}</x:rowOff></x:{name}>",
            dx * PIXEL,
            dy * PIXEL
        )
    };
    let xfrm = |x: u64, y: u64, w: u64, h: u64| {
        let [x, y, w, h] = [x, y, w, h].map(|v| v * PIXEL);
        format!(r#"<a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{w}" cy="{h}"/></a:xfrm>"#)
    };
    let shape = |name: &str, frame: String, preset: &str, paint: &str| {
        format!(
            r#"<x:sp><x:nvSpPr><x:cNvPr id="3" name="{name}"/><x:cNvSpPr/></x:nvSpPr><x:spPr>{frame}<a:prstGeom prst="{preset}"><a:avLst/></a:prstGeom>{paint}</x:spPr></x:sp>"#
        )
    };
    let solid = |rgb: &str| {
        format!(r#"<a:solidFill><a:srgbClr val="{rgb}"/></a:solidFill><a:ln><a:noFill/></a:ln>"#)
    };
    let end = "<x:clientData/>";
    let drawing = format!(
        r#"<x:wsDr xmlns:x="{x}" xmlns:a="{a}" xmlns:r="{rel}">
<x:twoCellAnchor>{}{}<x:pic><x:nvPicPr><x:cNvPr id="2" name="Photo" descr="Two colors"/><x:cNvPicPr/></x:nvPicPr><x:blipFill><a:blip r:embed="rId1"/><a:stretch><a:fillRect/></a:stretch></x:blipFill><x:spPr>{}<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></x:spPr></x:pic>{end}</x:twoCellAnchor>
<x:oneCellAnchor>{}<x:ext cx="{}" cy="{}"/>{}{end}</x:oneCellAnchor>
<x:absoluteAnchor><x:pos x="{}" y="{}"/><x:ext cx="{}" cy="{}"/><x:grpSp><x:nvGrpSpPr><x:cNvPr id="4" name="Group"/><x:cNvGrpSpPr/></x:nvGrpSpPr><x:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{}" cy="{}"/><a:chOff x="0" y="0"/><a:chExt cx="{}" cy="{}"/></a:xfrm></x:grpSpPr>{}{}</x:grpSp>{end}</x:absoluteAnchor>
<x:twoCellAnchor>{}{}<x:graphicFrame macro=""><x:nvGraphicFramePr><x:cNvPr id="6" name="Chart"/><x:cNvGraphicFramePr/></x:nvGraphicFramePr><x:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/></x:xfrm><a:graphic><a:graphicData uri="{c}"><c:chart xmlns:c="{c}" r:id="rId2"/></a:graphicData></a:graphic></x:graphicFrame>{end}</x:twoCellAnchor>
<x:oneCellAnchor>{}<x:ext cx="{}" cy="{}"/>{}{end}</x:oneCellAnchor></x:wsDr>"#,
        point("from", 1, 1, 0, 0),
        point("to", 3, 2, 0, 0),
        xfrm(64, 20, 64, 40),
        point("from", 0, 3, 10, 5),
        20 * PIXEL,
        10 * PIXEL,
        shape("Box", xfrm(202, 5, 20, 10), "ellipse", &solid("0000FF")),
        8 * PIXEL,
        70 * PIXEL,
        40 * PIXEL,
        20 * PIXEL,
        40 * PIXEL,
        20 * PIXEL,
        20 * PIXEL,
        10 * PIXEL,
        shape("L", xfrm(0, 0, 10, 10), "rect", &solid("00FF00")),
        shape("R", xfrm(10, 0, 10, 10), "rect", &solid("FF00FF")),
        point("from", 6, 0, 0, 0),
        point("to", 16, 4, 0, 0),
        point("from", 4, 3, 0, 0),
        64 * PIXEL,
        20 * PIXEL,
        shape("Cloud", xfrm(192, 80, 64, 20), "cloud", &solid("123456")),
    );
    let link = |id: &str, kind: &str, target: &str| {
        format!(r#"<Relationship Id="{id}" Type="{rel}/{kind}" Target="{target}"/>"#)
    };
    let list = |body: String| {
        format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{body}</Relationships>"#
        )
    };
    let new = old.replace(
        "</worksheet>",
        &format!(r#"<drawing xmlns:r="{rel}" r:id="rId1"/></worksheet>"#),
    );
    let types = part(&bytes, "[Content_Types].xml").replace(
        "</Types>",
        r#"<Default Extension="png" ContentType="image/png"/><Override PartName="/xl/drawings/drawing1.xml" ContentType="application/vnd.openxmlformats-officedocument.drawing+xml"/><Override PartName="/xl/charts/chart1.xml" ContentType="application/vnd.openxmlformats-officedocument.drawingml.chart+xml"/></Types>"#,
    );
    let drawn = list(
        link("rId1", "image", "../media/image1.png")
            + &link("rId2", "chart", "../charts/chart1.xml"),
    );
    with_parts(
        &bytes,
        &[
            (sheet, new.as_bytes()),
            (
                "xl/worksheets/_rels/sheet1.xml.rels",
                list(link("rId1", "drawing", "../drawings/drawing1.xml")).as_bytes(),
            ),
            ("xl/drawings/drawing1.xml", drawing.as_bytes()),
            ("xl/drawings/_rels/drawing1.xml.rels", drawn.as_bytes()),
            ("xl/media/image1.png", &png()),
            ("xl/charts/chart1.xml", graph.as_bytes()),
            ("[Content_Types].xml", types.as_bytes()),
        ],
    )
}

fn ods(version: OdfVersion) -> Vec<u8> {
    let bytes = base(DocumentApp::Table.odf(version));
    let content = part(&bytes, "content.xml");
    let ns = r#"xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0" xmlns:xlink="http://www.w3.org/1999/xlink" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0""#;
    let (state, id, names) = chart();
    let graph = eoc_io::chart::write_odf(&state, id, &sheets(&names), version).unwrap();
    let start = content.find("<table:table ").unwrap();
    let head = start + content[start..].find('>').unwrap() + 1;
    let end = head + content[head..].find("</table:table>").unwrap();
    let first = &content[start..head];
    let sheet = first.split_once("table:name=\"").unwrap().1;
    let sheet = sheet.split_once('"').unwrap().0;
    let body = format!(
        r#"<table:shapes><draw:rect {ns} draw:style-name="gr1" draw:name="Box" svg:x="6px" svg:y="70px" svg:width="20px" svg:height="10px"/><draw:frame {ns} draw:name="Chart" svg:x="0px" svg:y="120px" svg:width="256px" svg:height="200px"><draw:object xlink:href="./Object 1" xlink:type="simple"/></draw:frame></table:shapes><table:table-column table:number-columns-repeated="16384"/><table:table-row><table:table-cell table:number-columns-repeated="16384"/></table:table-row><table:table-row><table:table-cell/><table:table-cell><draw:frame {ns} draw:name="Photo" table:end-cell-address="{sheet}.C4" table:end-x="0px" table:end-y="0px" svg:x="0px" svg:y="0px" svg:width="64px" svg:height="40px"><draw:image xlink:href="Pictures/a.png" xlink:type="simple"/><svg:desc>Two colors</svg:desc></draw:frame></table:table-cell><table:table-cell table:number-columns-repeated="16382"/></table:table-row><table:table-row><table:table-cell table:number-columns-repeated="3"/><table:table-cell><draw:custom-shape {ns} draw:name="Cloud" svg:x="0px" svg:y="0px" svg:width="64px" svg:height="20px"><draw:enhanced-geometry draw:type="cloud"/></draw:custom-shape></table:table-cell></table:table-row>"#
    );
    let style = format!(
        r##"<office:automatic-styles {ns}><style:style style:name="gr1" style:family="graphic"><style:graphic-properties draw:fill="solid" draw:fill-color="#00ff00" draw:stroke="none"/></style:style></office:automatic-styles>"##
    );
    assert!(!content.contains("automatic-styles"));
    let at = content.find("<office:body>").unwrap();
    let content = format!(
        "{}{style}{}{body}{}",
        &content[..at],
        &content[at..head],
        &content[end..]
    );
    let index = "META-INF/manifest.xml";
    let manifest = part(&bytes, index);
    let close = manifest.rfind("</").unwrap();
    let prefix = manifest[close + 2..].split_once("manifest>").unwrap().0;
    let entry = |path: &str, kind: &str| {
        format!(r#"<{prefix}file-entry {prefix}full-path="{path}" {prefix}media-type="{kind}"/>"#)
    };
    let manifest = format!(
        "{}{}{}{}{}",
        &manifest[..close],
        entry("Pictures/a.png", "image/png"),
        entry("Object 1/", "application/vnd.oasis.opendocument.chart"),
        entry("Object 1/content.xml", "text/xml"),
        &manifest[close..]
    );
    with_parts(
        &bytes,
        &[
            ("content.xml", content.as_bytes()),
            ("Pictures/a.png", &png()),
            ("Object 1/content.xml", graph.as_bytes()),
            (index, manifest.as_bytes()),
        ],
    )
}

fn sources() -> Vec<(FileFormat, Vec<u8>)> {
    let mut list: Vec<_> = [Conformance::Strict, Conformance::Transitional]
        .map(|class| (DocumentApp::Table.ooxml(class), xlsx(class)))
        .into();
    for version in [
        OdfVersion::V1_2,
        OdfVersion::V1_3,
        OdfVersion::V1_4,
        OdfVersion::V1_4Extended,
    ] {
        list.push((DocumentApp::Table.odf(version), ods(version)));
    }
    list
}

fn table(state: &Snapshot) -> &Table {
    workbook::table(state.model(), state.model().order()[0]).unwrap()
}

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    let data = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
    fonts.add_embedded(data.as_slice().into()).unwrap();
    fonts
}

fn style() -> TextStyle {
    TextStyle {
        families: vec!["EOC-Latn".into()],
        ..TextStyle::default()
    }
}

fn near(actual: &[u8], expected: [u8; 3]) -> bool {
    actual.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 3)
}

#[test]
fn drawings_reach_the_grid_and_the_page_at_the_same_place() -> Result<()> {
    for (format, bytes) in sources() {
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let state = doc.snapshot()?;
        let id = state.model().order()[0];
        let names: Vec<_> = table(&state).drawings().iter().map(|d| &*d.name).collect();
        assert!(
            names.contains(&"Photo") && names.contains(&"Chart"),
            "{names:?}"
        );
        let find = |name| {
            let all = table(&state).drawings();
            all.iter().find(|drawing| drawing.name == name).unwrap()
        };
        let photo = find("Photo");
        assert_eq!(photo.alt_text, "Two colors", "{format:?}");
        assert!(matches!(photo.anchor, DrawingAnchor::Cells([from, to])
            if (from.row, from.column, to.row, to.column) == (1, 1, 3, 2)));
        assert!(
            matches!(find("Chart").graphic, SheetGraphic::Chart(_)),
            "{format:?}"
        );
        assert_eq!(find("Cloud").graphic, SheetGraphic::Unsupported);

        let mut fonts = fonts();
        let (width, height) = (320u32, 340u32);
        let area = DeviceRect {
            x: 0,
            y: 0,
            width,
            height,
        };
        let mut view = GridView::new(width, height, 1., 1.).unwrap();
        view.calculation = CONTEXT;
        let layout = view.layout(&state, id).unwrap();
        let tile = layout.paint(&mut fonts, &style(), area, 1 << 24).unwrap();
        let grid = tile.pixels().as_chunks::<4>().0.to_vec();
        let at = |x: u32, y: u32| &grid[(y * width + x) as usize][..3];
        assert!(
            near(at(70, 30), RED) && near(at(120, 50), TEAL),
            "{format:?}"
        );
        assert!(near(at(15, 75), [0, 255, 0]), "{format:?} {:?}", at(15, 75));
        if matches!(format, FileFormat::Xlsx(_)) {
            assert!(near(at(38, 80), [255, 0, 255]));
            assert!(near(at(212, 10), [0, 0, 255]) && !near(at(203, 6), [0, 0, 255]));
        }
        let cloud = Location::Cells(CellRange {
            table: id,
            first_row: if matches!(format, FileFormat::Xlsx(_)) {
                4
            } else {
                2
            },
            first_column: 3,
            row_count: 1,
            column_count: 1,
        });
        assert_eq!(tile.undrawn(), std::slice::from_ref(&cloud), "{format:?}");
        // A grey box with a darker edge marks the place of the cloud.
        let middle = if matches!(format, FileFormat::Xlsx(_)) {
            90
        } else {
            50
        };
        assert!(near(at(224, middle), [238; 3]), "{:?}", at(224, middle));
        assert!(at(224, middle - 10)[0] < 220, "{:?}", at(224, middle - 10));
        // The bars of the chart color a good part of its area.
        let colored = (140..300)
            .flat_map(|y| (20..240).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let [r, g, b] = [at(x, y)[0], at(x, y)[1], at(x, y)[2]];
                r.max(g).max(b) - r.min(g).min(b) > 40
            })
            .count();
        assert!(colored > 500, "{format:?} {colored}");

        // Tiles and a scrolled view show the same pixels.
        for x in (0..width).step_by(37) {
            let part = DeviceRect {
                x,
                width: 37.min(width - x),
                ..area
            };
            let piece = layout.paint(&mut fonts, &style(), part, 1 << 24).unwrap();
            let piece = piece.pixels().as_chunks::<4>().0;
            for y in 0..height {
                let row = (y * part.width) as usize..((y + 1) * part.width) as usize;
                let whole = (y * width + x) as usize;
                assert_eq!(piece[row], grid[whole..whole + part.width as usize]);
            }
        }
        view.scroll = Point::from_logical_px(32., 20.).unwrap();
        let moved = view.layout(&state, id).unwrap();
        let moved = moved.paint(&mut fonts, &style(), area, 1 << 24).unwrap();
        let moved = moved.pixels().as_chunks::<4>().0;
        assert!(near(&moved[(15 * width + 40) as usize][..3], RED));

        // A worksheet with shapes is read-only in the open format, so it keeps the default page.
        let native = matches!(format, FileFormat::Xlsx(_));
        let printed = if native {
            doc.edit(state.version(), |tx| {
                set_settings(
                    tx,
                    id,
                    SheetPrintSettings {
                        paper: PrintPaper {
                            width: 320 * PIXEL,
                            height: 340 * PIXEL,
                        },
                        margins: [0; 4],
                        areas: vec![PrintArea {
                            rows: 0..17,
                            columns: 0..5,
                        }],
                        ..Default::default()
                    },
                )
            })?
        } else {
            state.clone()
        };
        // Without a print area the page starts at the first cell.
        let [left, top] = if native { [0, 0] } else { [67, 72] };
        let output =
            [SheetOutput::new(&printed, id, Locale::EnUs, &CONTEXT, 8, &mut || false).unwrap()];
        let mut options = SheetOptions {
            style: style(),
            allow_omissions: false,
            ..Default::default()
        };
        let all = PageSelection::default();
        let refused = SheetPages::new(&output, &mut fonts, &options, &all, &mut || false);
        assert!(matches!(
            refused.err(),
            Some(PageError::Sheet(SheetError::Unsupported(place))) if place == cloud
        ));
        options.allow_omissions = true;
        let pages = SheetPages::new(&output, &mut fonts, &options, &all, &mut || false).unwrap();
        assert_eq!(pages.omissions(), std::slice::from_ref(&cloud));
        let pdf = pages.pdf(&mut || false).unwrap();
        let pdf = plain::plain(&pdf);
        let pdf = String::from_utf8_lossy(&pdf);
        // Only the photo is an image. The chart keeps its axis labels as text.
        assert!(
            pdf.contains("/Figure") && pdf.contains("<FEFF0033>"),
            "{format:?}"
        );
        assert_eq!(pdf.matches("/Subtype /Image").count(), 1, "{format:?}");
        let mut set = PageSet::sheets(pages).unwrap();
        let options = ImageOptions {
            dpi: 96,
            ..Default::default()
        };
        let image = set.image(0, &options, &mut || false).unwrap();
        let page = |x: usize, y: usize| {
            let start = (y + top) * image.stride() + (x + left) * 3;
            &image.pixels[start..start + 3]
        };
        for (x, y) in [
            (70, 30),
            (120, 50),
            (15, 75),
            (91, 30),
            (66, 58),
            (224, middle),
        ] {
            let [r, g, b] = [0, 1, 2].map(|i| at(x, y)[i]);
            assert!(
                near(page(x as usize, y as usize), [r, g, b]),
                "{format:?} {x},{y}"
            );
        }
    }
    Ok(())
}

#[test]
fn every_drawing_moves_between_strict_and_transitional() -> Result<()> {
    use Conformance::{Strict, Transitional};
    let drawings = |bytes: &[u8]| -> Result<Vec<_>> {
        let mut session = Session::default();
        let file = session.open_bytes(bytes)?;
        let state = session.document(file)?.snapshot()?;
        let drawings = table(&state).drawings().iter();
        // The ranges of a chart name the tables of their own document.
        let shown = drawings.map(|drawing| match &drawing.graphic {
            SheetGraphic::Shapes { extent, items } => (
                drawing.name.clone(),
                drawing.anchor,
                Some((*extent, items.clone())),
            ),
            _ => (drawing.name.clone(), drawing.anchor, None),
        });
        Ok(shown.collect())
    };
    for (from, to) in [(Strict, Transitional), (Transitional, Strict)] {
        let bytes = xlsx(from);
        let (package, document) = Package::open(&bytes)?;
        let plan = package.plan_conversion(&document.snapshot()?, DocumentApp::Table.ooxml(to))?;
        let lost = plan.differences().iter().filter(|change| {
            matches!(&change.subject, ConversionSubject::Part(path)
                if ["drawings/", "charts/", "media/"].iter().any(|folder| path.contains(folder)))
        });
        assert_eq!(lost.count(), 0, "{from:?} {:?}", plan.differences());
        let moved = plan.encode_confirmed()?;
        let found = drawings(&moved)?;
        assert!(found.len() > 3);
        assert_eq!(found, drawings(&bytes)?, "{from:?}");
    }
    Ok(())
}

#[test]
fn sparklines_keep_their_look_between_strict_and_transitional() -> Result<()> {
    use Conformance::{Strict, Transitional};
    const GROUP: &str = r#"<x14:sparklineGroup type="column" displayEmptyCellsAs="gap" high="1"><x14:colorSeries theme="4" tint="-0.25"/><x14:sparklines><x14:sparkline><xm:f>Data!$B$1:$B$3</xm:f><xm:sqref>E1</xm:sqref></x14:sparkline></x14:sparklines></x14:sparklineGroup>"#;
    let path = "xl/worksheets/sheet1.xml";
    let lines = |bytes: &[u8]| -> Result<Vec<_>> {
        let mut session = Session::default();
        let file = session.open_bytes(bytes)?;
        let state = session.document(file)?.snapshot()?;
        let order = state.model().order().to_vec();
        let lines = table(&state).annotations().sparklines.iter();
        let places = lines.map(|line| {
            let sheet = order.iter().position(|&id| id == line.source.table);
            (
                line.anchor.row,
                line.anchor.column,
                sheet,
                line.source.row_count,
            )
        });
        Ok(places.collect())
    };
    for (from, to) in [(Strict, Transitional), (Transitional, Strict)] {
        let bytes = xlsx(from);
        let sheet = part(&bytes, path).replace(
            "</worksheet>",
            &format!(
                r#"<extLst><ext uri="{{05C60535-1F16-4fd2-B633-F4F36F0B64E0}}" xmlns:x14="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main"><x14:sparklineGroups xmlns:xm="http://schemas.microsoft.com/office/excel/2006/main">{GROUP}</x14:sparklineGroups></ext></extLst></worksheet>"#
            ),
        );
        let bytes = with_parts(&bytes, &[(path, sheet.as_bytes())]);
        assert_eq!(lines(&bytes)?, [(0, 4, Some(1), 3)]);
        let (package, document) = Package::open(&bytes)?;
        let plan = package.plan_conversion(&document.snapshot()?, DocumentApp::Table.ooxml(to))?;
        let named = |change: &eoc_io::ConversionDifference| {
            matches!(&change.subject, ConversionSubject::Markup { name, .. }
                if name.contains("parkline") || name == "ext" || name == "extLst")
        };
        assert!(
            !plan.differences().iter().any(named),
            "{:?}",
            plan.differences()
        );
        let moved = plan.encode_confirmed()?;
        assert_eq!(lines(&moved)?, lines(&bytes)?, "{from:?}");
        assert!(part(&moved, path).contains(GROUP), "{}", part(&moved, path));

        // ODF has no place for them, so the plan names the cell and the rest is written.
        let state = document.snapshot()?;
        let plan = package.plan_conversion(&state, FileFormat::Ods(OdfVersion::V1_4))?;
        let cell = ConversionSubject::Sparkline(CellAddress {
            table: state.model().order()[0],
            row: 0,
            column: 4,
        });
        assert!(
            plan.differences()
                .iter()
                .any(|change| change.subject == cell)
        );
        assert_eq!(
            plan.encode().err(),
            Some(eoc_io::Error::ConfirmationRequired)
        );
        assert_eq!(lines(&plan.encode_confirmed()?)?, []);
    }
    Ok(())
}

#[test]
fn a_page_shows_only_the_part_of_a_drawing_in_its_own_cells() -> Result<()> {
    let bytes = xlsx(Conformance::Transitional);
    let mut session = Session::default();
    let file = session.open_bytes(&bytes)?;
    let doc = session.document(file)?;
    let state = doc.snapshot()?;
    let id = state.model().order()[0];
    let state = doc.edit(state.version(), |tx| {
        set_settings(
            tx,
            id,
            SheetPrintSettings {
                paper: PrintPaper {
                    width: 140 * PIXEL,
                    height: 40 * PIXEL,
                },
                margins: [0; 4],
                areas: vec![PrintArea {
                    rows: 0..3,
                    columns: 0..2,
                }],
                row_breaks: vec![2],
                ..Default::default()
            },
        )
    })?;
    let output = [SheetOutput::new(&state, id, Locale::EnUs, &CONTEXT, 8, &mut || false).unwrap()];
    let mut fonts = fonts();
    let all = PageSelection::default();
    // The shapes without a drawn form lie on neither page.
    let options = SheetOptions::default();
    let pages = SheetPages::new(&output, &mut fonts, &options, &all, &mut || false).unwrap();
    assert_eq!(pages.pages().len(), 2);
    let mut set = PageSet::sheets(pages).unwrap();
    let options = ImageOptions {
        dpi: 96,
        ..Default::default()
    };
    for (index, inside, outside) in [(0, 30, 10), (1, 10, 25)] {
        let image = set.image(index, &options, &mut || false).unwrap();
        let pixel = |x: usize, y: usize| {
            let start = y * image.stride() + x * 3;
            &image.pixels[start..start + 3]
        };
        assert!(near(pixel(70, inside), RED) && near(pixel(120, inside), TEAL));
        assert_eq!(pixel(70, outside), [255; 3]);
    }
    Ok(())
}

#[test]
fn an_edit_keeps_every_drawing_part_and_a_batched_load_completes_a_chart_of_another_batch()
-> Result<()> {
    for (format, bytes) in sources() {
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let before = doc.snapshot()?;
        // A worksheet with shapes is read-only in the open format, so the other one changes there.
        let target = usize::from(matches!(format, FileFormat::Ods(_)));
        let id = before.model().order()[target];
        let at = CellAddress {
            table: id,
            row: 30,
            column: 0,
        };
        let state = doc.edit(before.version(), |tx| {
            edit::set_value(tx, at, CellValue::Number(7.))
        })?;
        let saved = session.encode(&state, SaveTarget::NewFile)?;
        let parts: &[&str] = match format {
            FileFormat::Xlsx(_) => &["xl/drawings/drawing1.xml", "xl/charts/chart1.xml"],
            _ => &["Object 1/content.xml"],
        };
        for path in parts {
            assert_eq!(part(&saved, path), part(&bytes, path));
        }
        let file = session.open_bytes(&saved)?;
        let reopened = session.document(file)?.snapshot()?;
        let shown = |state: &Snapshot| {
            let drawings = table(state).drawings().to_vec();
            let charts = drawings
                .iter()
                .filter(|d| matches!(d.graphic, SheetGraphic::Chart(_)))
                .count();
            let other: Vec<_> = drawings
                .into_iter()
                .filter(|d| !matches!(d.graphic, SheetGraphic::Chart(_)))
                .collect();
            (charts, other)
        };
        assert_eq!(shown(&reopened), shown(&before), "{format:?}");
        assert_eq!(shown(&before).0, 1);

        let mut session = Session::default();
        let file = session.open_first_bytes(&bytes, 1)?;
        while let Some(batch) = session.prepare_load(file, 1)? {
            session.publish_load(file, batch)?;
        }
        let loaded = session.document(file)?.snapshot()?;
        // The chart shows the second worksheet, which came with a later batch.
        assert_eq!(shown(&loaded), shown(&before), "{format:?}");
        assert_eq!(plotted(&loaded), plotted(&before));

        // An edit made before that batch and its undo both keep the chart.
        let mut session = Session::default();
        let file = session.open_first_bytes(&bytes, 1)?;
        let start = session.document(file)?.snapshot()?;
        let waiting = table(&start)
            .drawings()
            .iter()
            .find(|d| d.name == "Chart")
            .unwrap();
        assert!(waiting.untracked && waiting.graphic == SheetGraphic::Unsupported);
        let at = CellAddress {
            table: start.model().order()[0],
            row: 40,
            column: 1,
        };
        let early = session.document(file)?.edit(start.version(), |tx| {
            edit::set_value(tx, at, CellValue::Number(5.))
        });
        while let Some(batch) = session.prepare_load(file, 1)? {
            session.publish_load(file, batch)?;
        }
        let doc = session.document(file)?;
        let now = doc.snapshot()?;
        assert_eq!(plotted(&now), plotted(&before));
        if early.is_ok() {
            assert_eq!(table(&now).value(40, 1), CellValue::Number(5.));
            assert_eq!(plotted(&doc.undo(now.version())?), plotted(&before));
        }
    }
    Ok(())
}

#[test]
fn simple_shapes_keep_their_geometry_fill_and_marks_for_missing_effects() -> Result<()> {
    let bytes = xlsx(Conformance::Transitional);
    let path = "xl/drawings/drawing1.xml";
    let source = part(&bytes, path);
    let dashed = source.replace(
        r#"<a:solidFill><a:srgbClr val="0000FF"/></a:solidFill><a:ln><a:noFill/></a:ln>"#,
        r#"<a:solidFill><a:schemeClr val="accent1"><a:lumMod val="50000"/></a:schemeClr></a:solidFill><a:ln w="19050"><a:solidFill><a:srgbClr val="010203"/></a:solidFill><a:prstDash val="dash"/></a:ln>"#,
    );
    assert_ne!(source, dashed);
    let open = |xml: &str| -> Result<Snapshot> {
        let mut session = Session::default();
        let file = session.open_bytes(&with_parts(&bytes, &[(path, xml.as_bytes())]))?;
        Ok(session.document(file)?.snapshot()?)
    };
    // Without a theme part the scheme color has no value, so the shape has no drawn form.
    let state = open(&dashed)?;
    let shape = &table(&state).drawings()[1];
    assert_eq!(shape.graphic, SheetGraphic::Unsupported);
    let state = open(&dashed.replace(
        r#"<a:schemeClr val="accent1"><a:lumMod val="50000"/></a:schemeClr>"#,
        r#"<a:srgbClr val="804020"><a:lumMod val="50000"/></a:srgbClr>"#,
    ))?;
    let shape = &table(&state).drawings()[1];
    assert!(shape.partial);
    let SheetGraphic::Shapes { items, .. } = &shape.graphic else {
        panic!("{shape:?}");
    };
    let (drawing, style) = &items[0];
    assert_eq!(drawing.shape, Shape::Ellipse);
    assert_eq!(style.fill, Some(Fill::Solid([0x40, 0x20, 0x10, 255])));
    assert_eq!(style.stroke.unwrap().width_emu, 19_050);
    Ok(())
}

type Corner = (u32, u32);

fn cells(state: &Snapshot, name: &str) -> (Corner, Option<Corner>) {
    let all = table(state).drawings();
    let drawing = all.iter().find(|drawing| drawing.name == name).unwrap();
    match &drawing.anchor {
        DrawingAnchor::Cells([from, to]) => ((from.row, from.column), Some((to.row, to.column))),
        DrawingAnchor::Cell { from, .. } => ((from.row, from.column), None),
        DrawingAnchor::Sheet { .. } => panic!("{name} has no cell"),
    }
}

/// First row, first column and row count of the values that the chart shows.
fn plotted(state: &Snapshot) -> [u32; 3] {
    let all = table(state).drawings();
    let charts: Vec<_> = all
        .iter()
        .filter_map(|drawing| match &drawing.graphic {
            SheetGraphic::Chart(chart) => Some(chart),
            _ => None,
        })
        .collect();
    let [chart] = charts[..] else {
        panic!("{} charts", charts.len());
    };
    let range = chart.series[0].values.unwrap();
    assert_eq!(range.table, state.model().order()[1]);
    [range.first_row, range.first_column, range.row_count]
}

/// The chart's anchor gets this `editAs` value, and the photo is hidden on request.
fn anchored(class: Conformance, follow: &str, hidden: bool) -> Vec<u8> {
    let bytes = xlsx(class);
    let path = "xl/drawings/drawing1.xml";
    let mut xml = part(&bytes, path);
    let at = xml.rfind("<x:twoCellAnchor>").unwrap() + "<x:twoCellAnchor".len();
    xml.insert_str(at, &format!(r#" editAs="{follow}""#));
    if hidden {
        xml = xml.replace(r#"name="Photo""#, r#"name="Photo" hidden="1""#);
    }
    with_parts(&bytes, &[(path, xml.as_bytes())])
}

#[test]
fn drawings_follow_inserted_and_removed_rows_and_columns_into_the_file() -> Result<()> {
    use edit::{Axis, Resize};
    let photo = ((1, 1), Some((3, 2)));
    let chart = ((6, 0), Some((16, 4)));
    let steps = [
        // The photo stretches, the cloud moves, the chart keeps its size.
        (
            (Axis::Rows, 2, 2, Resize::Insert),
            ((1, 1), Some((5, 2))),
            (6, 3),
            ((8, 0), Some((18, 4))),
        ),
        (
            (Axis::Columns, 1, 1, Resize::Insert),
            ((1, 2), Some((3, 3))),
            (4, 4),
            chart,
        ),
        (
            (Axis::Rows, 1, 1, Resize::Delete),
            ((1, 1), Some((2, 2))),
            (3, 3),
            ((5, 0), Some((15, 4))),
        ),
    ];
    for class in [Conformance::Strict, Conformance::Transitional] {
        for (follow, hidden) in [("oneCell", false), ("absolute", true)] {
            let bytes = anchored(class, follow, hidden);
            for ((axis, at, count, op), new_photo, cloud, moved) in steps {
                let mut session = Session::default();
                let file = session.open_bytes(&bytes)?;
                let doc = session.document(file)?;
                let before = doc.snapshot()?;
                assert_eq!(cells(&before, "Photo"), photo);
                assert_eq!(table(&before).drawings()[0].visible, !hidden);
                let id = before.model().order()[0];
                let state = doc.edit(before.version(), |tx| {
                    edit::resize(tx, id, axis, at, count, op)
                })?;
                let moved = if follow == "absolute" { chart } else { moved };
                let check = |state: &Snapshot| {
                    assert_eq!(cells(state, "Photo"), new_photo, "{axis:?} {op:?}");
                    assert_eq!(cells(state, "Cloud"), (cloud, None), "{axis:?} {op:?}");
                    assert_eq!(cells(state, "Chart"), moved, "{follow} {axis:?} {op:?}");
                    assert_eq!(plotted(state), [0, 0, 3]);
                };
                check(&state);
                let undone = doc.undo(state.version())?;
                assert_eq!(table(&undone).drawings(), table(&before).drawings());

                let saved = session.encode(&state, SaveTarget::NewFile)?;
                let path = "xl/charts/chart1.xml";
                assert_eq!(part(&saved, path), part(&bytes, path));
                let path = "xl/drawings/drawing1.xml";
                assert_ne!(part(&saved, path), part(&bytes, path));
                let kept = session.encode(&undone, SaveTarget::NewFile)?;
                assert_eq!(part(&kept, path), part(&bytes, path));
                let file = session.open_bytes(&saved)?;
                let reopened = session.document(file)?.snapshot()?;
                check(&reopened);
                assert_eq!(table(&reopened).drawings()[0].visible, !hidden);
            }
        }
    }
    Ok(())
}

#[test]
fn a_hidden_drawing_is_neither_shown_nor_printed() -> Result<()> {
    for hidden in [false, true] {
        let bytes = anchored(Conformance::Transitional, "twoCell", hidden);
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let state = session.document(file)?.snapshot()?;
        let id = state.model().order()[0];
        assert_eq!(table(&state).drawings()[0].printed, !hidden);
        let mut fonts = fonts();
        let mut view = GridView::new(128, 60, 1., 1.).unwrap();
        view.calculation = CONTEXT;
        let layout = view.layout(&state, id).unwrap();
        let area = DeviceRect {
            x: 0,
            y: 0,
            width: 128,
            height: 60,
        };
        let tile = layout.paint(&mut fonts, &style(), area, 1 << 24).unwrap();
        let pixel = &tile.pixels()[(30 * 128 + 70) * 4..][..3];
        assert_eq!(near(pixel, RED), !hidden, "{pixel:?}");
    }
    Ok(())
}

#[test]
fn a_chart_on_a_worksheet_follows_its_cells() -> Result<()> {
    use edit::{Axis, Resize};
    let area = |table, row_count| CellRange {
        table,
        first_row: 0,
        first_column: 0,
        row_count,
        column_count: 1,
    };
    for class in [Conformance::Strict, Conformance::Transitional] {
        let bytes = xlsx(class);
        for (step, expected, reference) in [
            (0, [0, 0, 4], "$A$1:$A$4"),
            (1, [0, 2, 3], "$C$1:$C$3"),
            // A part of the values moves away, so the chart stays with its cells.
            (2, [0, 0, 3], "$A$1:$A$3"),
        ] {
            let mut session = Session::default();
            let file = session.open_bytes(&bytes)?;
            let doc = session.document(file)?;
            let before = doc.snapshot()?;
            let data = before.model().order()[1];
            let to = CellAddress {
                table: data,
                row: 0,
                column: 2,
            };
            let state = doc.edit(before.version(), |tx| match step {
                0 => edit::resize(tx, data, Axis::Rows, 1, 1, Resize::Insert),
                1 => move_range(tx, area(data, 3), to),
                _ => move_range(tx, area(data, 2), to),
            })?;
            assert_eq!(plotted(&state), expected);
            assert_eq!(cells(&state, "Chart"), cells(&before, "Chart"));
            let saved = session.encode(&state, SaveTarget::NewFile)?;
            let chart = part(&saved, "xl/charts/chart1.xml");
            assert!(chart.contains(reference), "{chart}");
            let path = "xl/drawings/drawing1.xml";
            assert_eq!(part(&saved, path), part(&bytes, path));
            let file = session.open_bytes(&saved)?;
            let reopened = session.document(file)?.snapshot()?;
            assert_eq!(plotted(&reopened), expected);
        }

        // Without any values left the series stay and show an error, as in Excel.
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let before = doc.snapshot()?;
        let data = before.model().order()[1];
        let empty = doc.edit(before.version(), |tx| {
            edit::resize(tx, data, Axis::Rows, 0, 3, Resize::Delete)
        })?;
        let saved = session.encode(&empty, SaveTarget::NewFile)?;
        let mut other = Session::default();
        let reopened = other.open_bytes(&saved)?;
        let reopened = other.document(reopened)?.snapshot()?;
        for state in [&empty, &reopened] {
            let sheet = workbook::table(state.model(), state.model().order()[0])?;
            let charts = sheet
                .drawings()
                .iter()
                .filter_map(|drawing| match &drawing.graphic {
                    SheetGraphic::Chart(chart) => Some(chart),
                    _ => None,
                });
            let series: Vec<_> = charts.flat_map(|chart| &chart.series).collect();
            assert!(!series.is_empty() && series.iter().all(|series| series.values.is_none()));
        }
        let before = doc.undo(empty.version())?;
        let removal = workbook::removal(&before, data)?;
        let sheet = before.model().order()[0];
        assert_eq!(removal.impacts(), [workbook::SheetImpact::Object(sheet)]);
        assert!(matches!(removal.confirm(doc), Err(ModelError::SheetInUse(id)) if id == data));
        let removed = doc.edit(before.version(), |tx| tx.remove(data).map(drop));
        assert!(matches!(
            removed,
            Err(ModelError::ObjectInUse { target, source }) if (target, source) == (data, sheet)
        ));
        assert_eq!(doc.snapshot()?.version(), before.version());
    }
    Ok(())
}

#[test]
fn an_open_format_chart_beside_shapes_follows_its_cells_into_the_file() -> Result<()> {
    use edit::{Axis, Resize};
    for version in [OdfVersion::V1_2, OdfVersion::V1_4] {
        let mut session = Session::default();
        let file = session.open_bytes(&ods(version))?;
        let doc = session.document(file)?;
        let before = doc.snapshot()?;
        let data = before.model().order()[1];
        assert_eq!(plotted(&before), [0, 0, 3]);
        let state = doc.edit(before.version(), |tx| {
            edit::resize(tx, data, Axis::Rows, 1, 1, Resize::Insert)
        })?;
        let saved = session.encode(&state, SaveTarget::NewFile)?;
        let file = session.open_bytes(&saved)?;
        let again = session.document(file)?.snapshot()?;
        assert_eq!(plotted(&again), [0, 0, 4]);
        let shapes = |state: &Snapshot| {
            let all = table(state).drawings().iter();
            let all = all.filter(|d| !matches!(d.graphic, SheetGraphic::Chart(_)));
            all.cloned().collect::<Vec<_>>()
        };
        assert_eq!(shapes(&again), shapes(&before));
    }
    Ok(())
}

#[test]
fn a_formatted_chart_takes_the_colors_of_the_workbook_and_marks_what_is_missing() -> Result<()> {
    let bytes = xlsx(Conformance::Transitional);
    let a = "http://schemas.openxmlformats.org/drawingml/2006/main";
    let slots = [
        "dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3", "accent4", "accent5",
        "accent6", "hlink", "folHlink",
    ];
    let color = |slot: &str| match slot {
        "accent1" => "C81E64",
        "lt1" => "FFFFFF",
        _ => "101010",
    };
    let colors: String = slots
        .map(|slot| format!(r#"<a:{slot}><a:srgbClr val="{}"/></a:{slot}>"#, color(slot)))
        .concat();
    let face = r#"<a:latin typeface="EOC-Latn"/><a:ea typeface=""/><a:cs typeface=""/>"#;
    let theme = format!(
        r#"<a:theme xmlns:a="{a}" name="T"><a:themeElements><a:clrScheme name="T">{colors}</a:clrScheme><a:fontScheme name="T"><a:majorFont>{face}</a:majorFont><a:minorFont>{face}</a:minorFont></a:fontScheme><a:fmtScheme name="T"/></a:themeElements></a:theme>"#
    );
    let links = "xl/_rels/workbook.xml.rels";
    let rels = part(&bytes, links).replace(
        "</Relationships>",
        r#"<Relationship Id="rIdTheme" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme" Target="theme/theme1.xml"/></Relationships>"#,
    );
    let types = part(&bytes, "[Content_Types].xml").replace(
        "</Types>",
        r#"<Override PartName="/xl/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/></Types>"#,
    );
    let path = "xl/charts/chart1.xml";
    let plain = part(&bytes, path);
    let filled = plain.replacen(
        "</c:tx>",
        r#"</c:tx><c:spPr><a:solidFill><a:schemeClr val="accent1"/></a:solidFill></c:spPr>"#,
        1,
    );
    let marked = filled.replacen(
        "<c:val>",
        r#"<c:errBars><c:errBarType val="both"/><c:errValType val="cust"/><c:plus><c:numRef><c:f>[1]Far!$A$1:$A$4</c:f></c:numRef></c:plus></c:errBars><c:val>"#,
        1,
    );
    assert!(plain != filled && filled != marked);
    for (xml, partial) in [(&filled, false), (&marked, true)] {
        let changes = [
            (path, xml.as_bytes()),
            ("xl/theme/theme1.xml", theme.as_bytes()),
            (links, rels.as_bytes()),
            ("[Content_Types].xml", types.as_bytes()),
        ];
        let mut session = Session::default();
        let file = session.open_bytes(&with_parts(&bytes, &changes))?;
        let state = session.document(file)?.snapshot()?;
        let id = state.model().order()[0];
        let drawings = table(&state).drawings();
        let chart = drawings.iter().find(|d| d.name == "Chart").unwrap();
        assert_eq!(chart.partial, partial);
        let mut view = GridView::new(320, 340, 1., 1.).unwrap();
        view.calculation = CONTEXT;
        let layout = view.layout(&state, id).unwrap();
        let area = DeviceRect {
            x: 0,
            y: 0,
            width: 320,
            height: 340,
        };
        let tile = layout.paint(&mut fonts(), &style(), area, 1 << 24).unwrap();
        let pixels = tile.pixels().as_chunks::<4>().0;
        let bars = pixels.iter().filter(|p| near(&p[..3], [0xC8, 0x1E, 0x64]));
        assert!(bars.count() > 500);
        assert_eq!(tile.undrawn().len(), 1 + usize::from(partial));
    }
    Ok(())
}

#[test]
fn a_worksheet_chart_follows_its_cells_its_ranges_and_its_own_edits_into_the_file() -> Result<()> {
    let path = "xl/charts/chart1.xml";
    for class in [Conformance::Strict, Conformance::Transitional] {
        let bytes = xlsx(class);
        let original = part(&bytes, path);
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let state = doc.snapshot()?;
        let [front, data] = [state.model().order()[0], state.model().order()[1]];
        let at = CellAddress {
            table: data,
            row: 1,
            column: 0,
        };
        let state = doc.edit(state.version(), |tx| {
            edit::set_value(tx, at, CellValue::Number(7.5))
        })?;
        let saved = session.encode(&state, SaveTarget::NewFile)?;
        let xml = part(&saved, path);
        assert_eq!(xml.replace("<c:v>7.5</c:v>", "<c:v>2</c:v>"), original);

        // The range moves with its cells and the points stay the same.
        let state = doc.edit(state.version(), |tx| {
            edit::resize(tx, data, edit::Axis::Rows, 0, 2, edit::Resize::Insert)
        })?;
        let shown = |state: &Snapshot| {
            let drawings = table(state).drawings();
            let chart = drawings.iter().find(|d| d.name == "Chart").unwrap();
            let SheetGraphic::Chart(chart) = &chart.graphic else {
                panic!()
            };
            chart.clone()
        };
        assert_eq!(shown(&state).series[0].values.unwrap().first_row, 2);
        let saved = session.encode(&state, SaveTarget::NewFile)?;
        let moved = part(&saved, path);
        assert!(original.contains("$A$1:$A$3") && moved.contains("$A$3:$A$5"));
        assert!(moved.contains("<c:v>7.5</c:v>"));

        let mut cells = table(&state).clone();
        let mut drawings = cells.drawings().to_vec();
        let mut wanted = shown(&state);
        wanted.title = "Edited".into();
        wanted.legend = Some(LegendPosition::Bottom);
        wanted.series[0].look.shape.fill =
            Some(ChartFill::Solid(ChartColor::rgb([0x12, 0x34, 0x56])));
        for drawing in &mut drawings {
            if drawing.name == "Chart" {
                drawing.graphic = SheetGraphic::Chart(wanted.clone());
            }
        }
        cells.set_drawings(drawings).unwrap();
        let edited = doc.edit(state.version(), |tx| {
            tx.replace(front, Object::Table(cells.clone()))
        })?;
        let saved = session.encode(&edited, SaveTarget::NewFile)?;
        let mut other = Session::default();
        let file = other.open_bytes(&saved)?;
        let again = other.document(file)?.snapshot()?;
        let mut read = shown(&again);
        read.series[0].values.as_mut().unwrap().table = data;
        assert_eq!(read, wanted, "{class:?}");

        // The file holds the anchor, and an edit of it is not dropped in silence.
        let mut drawings = cells.drawings().to_vec();
        drawings[0].name = "Other".into();
        cells.set_drawings(drawings).unwrap();
        let refused = doc.edit(edited.version(), |tx| {
            tx.replace(front, Object::Table(cells))
        })?;
        assert!(session.encode(&refused, SaveTarget::NewFile).is_err());
    }
    Ok(())
}

#[test]
fn a_chart_over_an_unconfirmed_formula_moves_its_ranges_and_keeps_its_points() -> Result<()> {
    let path = "xl/charts/chart1.xml";
    let bytes = xlsx(Conformance::Transitional);
    let original = part(&bytes, path);
    let mut session = Session::default();
    let file = session.open_bytes(&bytes)?;
    let doc = session.document(file)?;
    let before = doc.snapshot()?;
    let data = before.model().order()[1];
    let at = CellAddress {
        table: data,
        row: 1,
        column: 0,
    };
    let pending = doc.edit(before.version(), |tx| {
        edit::set_value(tx, at, CellValue::Formula("=1+6".into()))
    })?;
    let saved = session.encode(&pending, SaveTarget::NewFile)?;
    assert_eq!(part(&saved, path), original);
    let moved = doc.edit(pending.version(), |tx| {
        edit::resize(tx, data, edit::Axis::Rows, 0, 2, edit::Resize::Insert)
    })?;
    let saved = session.encode(&moved, SaveTarget::NewFile)?;
    let expected = original.replace("$A$1:$A$3", "$A$3:$A$5");
    assert_ne!(expected, original);
    assert_eq!(part(&saved, path), expected);
    Ok(())
}

/// The chart part with error bars from cells and a linked title, or as a kind without a drawn form.
fn linked_chart(bytes: &[u8], drawn: bool, title: &str) -> Vec<u8> {
    let path = "xl/charts/chart1.xml";
    let plain = part(bytes, path);
    let source = plain.split_once("<c:val>").unwrap().1;
    let formula = source.split_once("<c:f>").unwrap().1;
    let formula = formula.split_once("</c:f>").unwrap().0;
    let side =
        |side: &str| format!("<c:{side}><c:numRef><c:f>{formula}</c:f></c:numRef></c:{side}>");
    let bars = format!(
        r#"<c:errBars><c:errBarType val="both"/><c:errValType val="cust"/>{}{}</c:errBars><c:val>"#,
        side("plus"),
        side("minus")
    );
    let title =
        format!("<c:chart><c:title><c:tx><c:strRef><c:f>{title}</c:f></c:strRef></c:tx></c:title>");
    let mut xml = plain
        .replacen("<c:val>", &bars, 1)
        .replacen("<c:chart>", &title, 1);
    if !drawn {
        xml = xml.replace("c:barChart>", "c:bar3DChart>");
    }
    assert_ne!(xml, plain);
    with_parts(bytes, &[(path, xml.as_bytes())])
}

#[test]
fn every_reference_of_a_chart_part_follows_its_cells_even_without_a_drawn_form() -> Result<()> {
    use edit::{Axis, Resize};
    let path = "xl/charts/chart1.xml";
    for class in [Conformance::Strict, Conformance::Transitional] {
        for drawn in [true, false] {
            let bytes = linked_chart(&xlsx(class), drawn, "(Data!$C$2,Data!$C$5:$C$6)");
            let original = part(&bytes, path);
            let mut session = Session::default();
            let file = session.open_bytes(&bytes)?;
            let doc = session.document(file)?;
            let before = doc.snapshot()?;
            let [front, data] = [before.model().order()[0], before.model().order()[1]];
            let chart = |state: &Snapshot| {
                let all = table(state).drawings();
                all.iter().find(|d| d.name == "Chart").unwrap().clone()
            };
            let shown = chart(&before);
            assert_eq!(shown.graphic != SheetGraphic::Unsupported, drawn);
            assert!(!shown.untracked);
            assert_eq!(shown.references.len(), if drawn { 4 } else { 5 });

            let state = doc.edit(before.version(), |tx| {
                edit::resize(tx, data, Axis::Rows, 1, 2, Resize::Insert)
            })?;
            let saved = session.encode(&state, SaveTarget::NewFile)?;
            let moved = part(&saved, path);
            assert_eq!(original.matches("$A$1:$A$3").count(), 3);
            assert_eq!(
                moved.matches("$A$1:$A$5").count(),
                3,
                "{class:?} {drawn} {moved}"
            );
            assert!(
                moved.contains("$C$4,") && moved.contains("$C$7:$C$8)"),
                "{moved}"
            );
            if let SheetGraphic::Chart(now) = &chart(&state).graphic {
                let series = &now.series[0];
                assert!(series.error_ranges().eq([series.values.unwrap(); 2]));
            }

            // The rows in front of the chart change no reference, and the part keeps its bytes.
            let other = doc.edit(state.version(), |tx| {
                edit::resize(tx, front, Axis::Rows, 30, 1, Resize::Insert)
            })?;
            let saved = session.encode(&other, SaveTarget::NewFile)?;
            assert_eq!(part(&saved, path), moved);

            let mut again = Session::default();
            let file = again.open_bytes(&saved)?;
            let reopened = again.document(file)?.snapshot()?;
            assert_eq!(chart(&reopened).references.len(), shown.references.len());

            // The chart still needs the worksheet, drawn or not.
            let removed = doc.edit(other.version(), |tx| tx.remove(data).map(drop));
            assert!(matches!(removed, Err(ModelError::ObjectInUse { .. })));
        }
    }
    Ok(())
}

#[test]
fn a_reference_that_cannot_be_followed_keeps_rows_in_place() -> Result<()> {
    use edit::{Axis, Resize};
    let blank = xlsx(Conformance::Transitional);
    for (title, free) in [
        ("Data!$C$2:$C$X", false),
        ("Lost!$A$1", false),
        ("[1]Data!$C$2", true),
        ("Total", true),
    ] {
        let bytes = linked_chart(&blank, true, title);
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let before = doc.snapshot()?;
        let [front, data] = [before.model().order()[0], before.model().order()[1]];
        let result = doc.edit(before.version(), |tx| {
            edit::resize(tx, data, Axis::Rows, 1, 1, Resize::Insert)
        });
        if free {
            let saved = session.encode(&result?, SaveTarget::NewFile)?;
            assert!(part(&saved, "xl/charts/chart1.xml").contains(title));
        } else {
            assert!(
                matches!(result, Err(ModelError::Restricted { object: Some(id), .. }) if id == front),
                "{title}"
            );
            // Editing values stays possible.
            let at = CellAddress {
                table: data,
                row: 0,
                column: 0,
            };
            doc.edit(before.version(), |tx| {
                edit::set_value(tx, at, CellValue::Number(4.))
            })?;
        }
    }
    Ok(())
}

#[derive(Default)]
struct Shelf(Vec<u8>);

impl batch::Sink for Shelf {
    type Stream = Vec<u8>;
    type Error = ();

    fn open(&mut self, _: batch::File) -> std::result::Result<Vec<u8>, ()> {
        Ok(Vec::new())
    }

    fn close(&mut self, stream: Vec<u8>) -> std::result::Result<(), ()> {
        self.0 = stream;
        Ok(())
    }

    fn commit(&mut self, _: usize) -> std::result::Result<(), ()> {
        Ok(())
    }

    fn discard(&mut self, _: usize) -> std::result::Result<(), ()> {
        Ok(())
    }
}

#[test]
fn a_missing_character_in_a_chart_label_is_printed_and_named_with_sheet_and_chart() -> Result<()> {
    let mut session = Session::default();
    let file = session.open_bytes(&xlsx(Conformance::Transitional))?;
    let doc = session.document(file)?;
    let state = doc.snapshot()?;
    let front = state.model().order()[0];
    let mut cells = table(&state).clone();
    let mut drawings = cells.drawings().to_vec();
    let own = drawings.iter_mut().find(|d| d.name == "Chart").unwrap();
    let SheetGraphic::Chart(chart) = &mut own.graphic else {
        panic!()
    };
    chart.title = "AB形".into();
    cells.set_drawings(drawings).unwrap();
    let state = doc.edit(state.version(), |tx| {
        tx.replace(front, Object::Table(cells))
    })?;
    for target in [
        batch::Target::Pdf(Default::default()),
        batch::Target::Images {
            options: ImageOptions {
                dpi: 48,
                ..Default::default()
            },
            format: Format::Png,
        },
    ] {
        let mut shelf = Shelf::default();
        let load = |_| {
            Ok::<_, ()>(batch::Item {
                snapshot: state.clone(),
                fonts: fonts(),
                content: batch::Content::Workbook {
                    sheets: vec![front],
                    locale: Locale::EnUs,
                    context: CONTEXT,
                    page_limit: 8,
                    options: SheetOptions {
                        style: style(),
                        allow_omissions: true,
                        ..Default::default()
                    },
                },
                selection: PageSelection::default(),
                target: target.clone(),
            })
        };
        let outcomes = batch::run(1, load, &mut shelf, &mut |_| Signal::Continue);
        let [batch::Outcome::Written(receipt)] = outcomes.as_slice() else {
            panic!("{outcomes:?}")
        };
        let found: Vec<_> = receipt
            .notices
            .iter()
            .filter_map(|notice| match notice {
                Notice::ChartFont {
                    place: Location::Cells(cells),
                    chart,
                    label,
                    issue,
                } => Some((
                    cells.table,
                    chart.as_str(),
                    label.as_str(),
                    &label[issue.bytes.clone()],
                )),
                _ => None,
            })
            .collect();
        assert_eq!(found, [(front, "Chart", "AB形", "形")], "{target:?}");
        if matches!(target, batch::Target::Pdf(_)) {
            let pdf = plain::plain(&shelf.0);
            let pdf = String::from_utf8_lossy(&pdf);
            assert!(pdf.contains("<FEFF004100425F62>"));
        }
    }
    Ok(())
}

#[test]
fn a_changed_setting_of_a_chart_on_an_open_document_worksheet_is_refused_by_its_name() -> Result<()>
{
    use eoc::model::{ChartDetail, ChartLoss};
    type Change = fn(&mut Chart);
    let changes: [(Change, Option<u32>, ChartDetail); 3] = [
        (
            |chart| chart.title = "Other".into(),
            None,
            ChartDetail::Title,
        ),
        (
            |chart| chart.series[0].labels.value ^= true,
            Some(0),
            ChartDetail::SeriesLook,
        ),
        (
            |chart| chart.series[0].kind = ChartKind::Line,
            Some(0),
            ChartDetail::Kind,
        ),
    ];
    for (change, series, detail) in changes {
        let (_, doc) = Package::open(&ods(OdfVersion::V1_4))?;
        let state = doc.snapshot()?;
        let front = state.model().order()[0];
        let mut cells = table(&state).clone();
        let mut drawings = cells.drawings().to_vec();
        let at = drawings.iter().position(|d| d.name == "Chart").unwrap();
        let SheetGraphic::Chart(chart) = &mut drawings[at].graphic else {
            panic!("a chart")
        };
        change(chart);
        cells.set_drawings(drawings).unwrap();
        let refused = doc.edit(state.version(), |tx| {
            tx.replace(front, Object::Table(cells))
        });
        let loss = ChartLoss { series, detail };
        let wanted = ModelError::chart_loss(front, Some(at as u32), loss);
        assert_eq!(refused.err(), Some(wanted));
        assert_eq!(doc.snapshot()?.version(), state.version());
    }
    Ok(())
}
