//! Borders, patterns and leaning cells on paper against the pages that Microsoft Excel 16.0.20625 prints.
use std::ops::Range;

use eoc::Session;
use eoc::export::PageSelection;
use eoc::export::sheet::{PlacedPage, SheetOptions, SheetOutput, SheetPages};
use eoc::model::{CellFill, Document, LineStyle, PrintArea, PrintScale, SheetPrintSettings};
use eoc::render::{CellScene, CellSurface, CellTarget, DeviceRect, LineRun};
use eoc::table::eval::Context;
use eoc::table::format::Locale;
use eoc::table::grid::ColumnMetrics;
use eoc::table::print::{self, Ruler};
use eoc::table::{edit, workbook};
use eoc::text::{Fonts, TextStyle};
use eoc_io::{Conformance, DocumentApp, Result};

const BOOK: &[u8] = include_bytes!("../../../tests/excel/look/line_styles.xlsx");
const ANSWERS: &str = include_str!("../../../tests/excel/look/line_styles.tsv");
const PATTERNS: &[u8] = include_bytes!("../../../tests/excel/look/patterns.xlsx");
const TILES: &str = include_str!("../../../tests/excel/look/patterns.tsv");
const SLANTED: &[u8] = include_bytes!("../../../tests/excel/look/slanted.xlsx");
const LEANING: &str = include_str!("../../../tests/excel/look/slanted.tsv");
const UNIT: f64 = 914_400. / 600.;

/// The cells of the first page of a sheet, printed at this percentage.
fn scene(doc: &Document, sheet: usize, percent: u16) -> Result<CellScene> {
    let change = |settings: &mut SheetPrintSettings| settings.scale = PrintScale::Percent(percent);
    printed(doc, sheet, change, |_, page| page.cells.clone())
}

fn printed<T>(
    doc: &Document,
    sheet: usize,
    change: impl FnOnce(&mut SheetPrintSettings),
    read: impl FnOnce(&SheetOutput, &PlacedPage) -> T,
) -> Result<T> {
    let state = doc.edit(doc.snapshot()?.version(), |tx| {
        let id = tx.model().order()[sheet];
        let table = workbook::table(tx.model(), id)?;
        let mut settings = table.print_settings().clone();
        change(&mut settings);
        print::set_settings(tx, id, settings)
    })?;
    let mut fonts = Fonts::default();
    let data = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
    fonts.add_embedded(data.as_slice().into()).unwrap();
    let options = SheetOptions {
        style: TextStyle {
            families: vec!["EOC-Latn".into()],
            ..TextStyle::default()
        },
        ..SheetOptions::default()
    };
    let context = Context {
        now: 45_000.,
        seed: 1,
        cell_limit: 4096,
    };
    let metrics = ColumnMetrics::paper(state.model(), &mut fonts, &options.style, 144).unwrap();
    let mut ruler = Ruler {
        metrics: &metrics,
        fonts: &mut fonts,
        style: &options.style,
    };
    let id = state.model().order()[sheet];
    let locale = Locale::EnUs;
    let output = SheetOutput::measured(&state, id, locale, &context, &mut ruler, 4, &mut || false);
    let output = [output.unwrap()];
    let all = PageSelection::default();
    let pages = SheetPages::new(&output, &mut fonts, &options, &all, &mut || false).unwrap();
    Ok(read(&output[0], &pages.pages()[0]))
}

/// The pixels of a window at one pixel for each unit, by rows.
fn window(scene: &CellScene, percent: u16, area: DeviceRect) -> Vec<[u8; 4]> {
    let surface = CellSurface {
        scale: 1. / UNIT,
        emu: f64::from(percent) / 100. / UNIT,
        mirror: false,
    };
    let mut pixels = vec![[255; 4]; (area.width * area.height) as usize];
    let mut target = CellTarget {
        pixels: &mut pixels,
        area,
        clip: area,
    };
    assert!(surface.paint(scene, &mut target, || false).unwrap());
    pixels
}

/// Drawn parts along the upper borders of the page, in units of 1/600 inch, with the style of each.
fn parts(scene: &CellScene, percent: u16) -> Vec<(LineStyle, Vec<Range<i64>>)> {
    let mut lines: Vec<_> = scene.lines.iter().collect();
    lines.retain(|line| line.run == LineRun::Horizontal);
    lines.sort_by(|a, b| a.frame.top.total_cmp(&b.frame.top));
    // A hairline comes with its pen.
    lines.dedup_by(|a, b| a.frame == b.frame);
    let upper = lines.iter().step_by(2);
    upper
        .map(|line| {
            let [left, right, y] = [line.frame.left, line.frame.right, line.frame.top]
                .map(|place| (place / UNIT).round() as u32);
            // A line of one unit lies just above its place.
            let area = DeviceRect {
                x: left,
                y: y - 1,
                width: right - left,
                height: 1,
            };
            let pixels = window(scene, percent, area);
            let mut found: Vec<Range<i64>> = Vec::new();
            for (x, _) in (i64::from(left)..)
                .zip(&pixels)
                .filter(|(_, pixel)| pixel[0] < 128)
            {
                match found.last_mut() {
                    Some(part) if part.end == x => part.end += 1,
                    _ => found.push(x..x + 1),
                }
            }
            (line.line.style, found)
        })
        .collect()
}

#[test]
fn borders_are_interrupted_where_excel_interrupts_them_on_paper() -> Result<()> {
    let mut session = Session::default();
    let file = session.open_bytes(BOOK)?;
    let doc = session.document(file)?;
    let mut compared = 0;
    for percent in [50, 60, 63, 70, 75, 85, 90, 100, 110, 130, 150, 175] {
        let own = parts(&scene(doc, 0, percent)?, percent);
        let answers = ANSWERS
            .lines()
            .filter(|line| line.starts_with(&format!("{percent}\t")));
        for (answer, (style, found)) in answers.zip(&own) {
            let excel: Vec<_> = answer
                .split('\t')
                .nth(3)
                .unwrap()
                .split(' ')
                .map(|part| {
                    let (start, length) = part.split_once('+').unwrap();
                    let start: i64 = start.parse().unwrap();
                    start..start + length.parse::<i64>().unwrap()
                })
                .collect();
            // Columns are as wide as the font makes them, and the corners belong to the other lines.
            let corner = 30 * i64::from(percent) / 100;
            let from = excel[0].start.max(found[0].start) + corner;
            let to = excel[excel.len() - 1].end.min(found[found.len() - 1].end) - corner;
            assert!(to - from > 4 * corner, "{answer}");
            let inner = |parts: &[Range<i64>]| -> Vec<i64> {
                let cut = parts
                    .iter()
                    .map(|part| part.start.max(from)..part.end.min(to));
                let kept = cut.filter(|part| part.end - part.start > 2);
                kept.flat_map(|part| [part.start, part.end]).collect()
            };
            let (wanted, shown) = (inner(&excel), inner(found));
            // The pen around slanted dashes adds a unit at both ends.
            let near = if *style == LineStyle::SlantDashDot {
                2
            } else {
                1
            };
            let fits = wanted.len() == shown.len()
                && wanted
                    .iter()
                    .zip(&shown)
                    .all(|(a, b)| a.abs_diff(*b) <= near);
            assert!(fits, "{percent} {style:?}\n{wanted:?}\n{shown:?}");
            compared += 1;
        }
    }
    // Rows follow the font, so the page at 175 percent can hold one row less than that of Excel.
    assert!(compared > 140, "{compared}");
    Ok(())
}

#[test]
fn patterns_have_the_tiles_of_excel_on_paper_at_every_scale() -> Result<()> {
    let mut session = Session::default();
    let file = session.open_bytes(PATTERNS)?;
    let doc = session.document(file)?;
    for percent in [60, 100, 130] {
        let scene = scene(doc, 0, percent)?;
        assert_eq!(scene.areas.len(), 17);
        for (line, cell) in TILES.lines().skip(1).zip(&scene.areas) {
            let tile: Vec<_> = line
                .split('\t')
                .nth(1)
                .unwrap()
                .split(' ')
                .map(|row| u8::from_str_radix(row, 16).unwrap())
                .collect();
            let [x, y] = [cell.rect.left, cell.rect.top].map(|v| (v / UNIT) as u32 + 20);
            let area = DeviceRect {
                x,
                y,
                width: 24,
                height: 24,
            };
            let pixels = window(&scene, percent, area);
            for (index, pixel) in (0..).zip(&pixels) {
                let (column, row) = ((x + index % 24) % 8, (y + index / 24) % 8);
                let ink = tile[row as usize] & (128 >> column) != 0;
                assert_eq!(pixel[0] < 128, ink, "{percent} {line} {column} {row}");
            }
        }
    }
    Ok(())
}

#[test]
fn borders_lean_with_a_text_at_an_angle_as_in_excel() -> Result<()> {
    let mut session = Session::default();
    let file = session.open_bytes(SLANTED)?;
    let doc = session.document(file)?;
    let color = |rgb: [u8; 3]| match rgb {
        [255, 0, 0] => Some("red"),
        [0, 0, 255] => Some("blue"),
        [255, 0, 255] => Some("pink"),
        _ => None,
    };
    for (sheet, answer) in LEANING.lines().skip(1).enumerate() {
        let lines = scene(doc, sheet, 100)?.lines;
        let upright = lines
            .iter()
            .filter(|line| line.run != LineRun::Horizontal)
            .filter_map(|line| {
                let frame = &line.frame;
                let way = (frame.right - frame.left) / (frame.bottom - frame.top);
                let way = if line.run == LineRun::Down { -way } else { way };
                Some((color(line.line.rgb)?, (way * 100.).round() as i64))
            });
        let mut own: Vec<_> = upright.collect();
        let mut excel: Vec<_> = answer
            .split('\t')
            .nth(1)
            .unwrap()
            .split(' ')
            .map(|line| {
                let (color, way) = line.split_once(':').unwrap();
                (color, (way.parse::<f64>().unwrap() / 10.).round() as i64)
            })
            .collect();
        own.sort_unstable();
        excel.sort_unstable();
        assert_eq!(own, excel, "sheet {sheet}");
    }
    Ok(())
}

#[test]
fn a_page_ends_seven_units_before_its_margins() -> Result<()> {
    let mut session = Session::default();
    let file = session.create(DocumentApp::Table.ooxml(Conformance::Transitional))?;
    let doc = session.document(file)?;
    doc.edit(doc.snapshot()?.version(), |tx| {
        let id = tx.model().order()[0];
        edit::configure(tx, id, |grid| {
            grid.update_look(0..90, 0..1, |look| {
                look.fill = Some(CellFill::Solid([0; 3]))
            })
        })
    })?;
    let unit = UNIT as u64;
    let mut turns = 0;
    for percent in [60, 75, 100, 130] {
        let mut before = None;
        for step in 0..40 {
            let margin = (450 + 4 * step) * unit;
            let change = |settings: &mut SheetPrintSettings| {
                settings.scale = PrintScale::Percent(percent);
                settings.margins = [450 * unit, 0, margin, 0];
                settings.areas = vec![PrintArea {
                    rows: 0..90,
                    columns: 0..2,
                }];
            };
            let (last, bottom, next, paper) = printed(doc, 0, change, |_, page| {
                let cells = &page.cells.areas;
                let last = cells[cells.len() - 1].rect;
                // Fills lie four units lower than their cells.
                let bottom = last.bottom - 4. * UNIT;
                let next = bottom + last.bottom - last.top;
                (cells.len(), bottom, next, page.height as f64)
            })?;
            let limit = paper - margin as f64;
            assert!(bottom + 6. * UNIT <= limit, "{percent} {step}");
            assert!(next + 8. * UNIT > limit, "{percent} {step}");
            turns += u32::from(before.is_some_and(|before| before != last));
            before = Some(last);
        }
    }
    assert!(turns > 3, "{turns}");
    Ok(())
}
