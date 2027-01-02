//! Sparklines against the pictures that Microsoft Excel 16.0.20625 prints of them.
use std::collections::BTreeMap;

use eoc::export::PageSelection;
use eoc::export::sheet::{SheetOptions, SheetOutput, SheetPages};
use eoc::model::{Snapshot, SparkGaps, SparkKind, SparkLimit, Sparkline};
use eoc::render::{DeviceRect, Rect};
use eoc::table::eval::Context;
use eoc::table::format::Locale;
use eoc::table::grid::GridView;
use eoc::table::workbook;
use eoc::text::{Fonts, TextStyle};
use eoc::{SaveTarget, Session};
use eoc_io::Result;

const BOOK: &[u8] = include_bytes!("../../../tests/excel/look/sparklines.xlsx");
const ANSWERS: &str = include_str!("../../../tests/excel/look/sparklines.tsv");
/// The same numbers in rows of many heights, and with limits of their own or shared ones.
const HEIGHTS: &[u8] = include_bytes!("../../../tests/excel/look/spark_heights.xlsx");
const LENGTHS: &str = include_str!("../../../tests/excel/look/spark_heights.tsv");
/// Pixels per inch of the pictures.
const DENSITY: f64 = 200.;
const UNIT: f64 = DENSITY / 600.;
/// Width of every picture.
const WIDTH: f64 = 316.;
const EMU_PER_INCH: f64 = 914_400.;

fn open(bytes: &[u8]) -> Result<Snapshot> {
    let mut session = Session::default();
    let file = session.open_bytes(bytes)?;
    Ok(session.document(file)?.snapshot()?)
}

fn fonts() -> (Fonts, TextStyle) {
    let mut fonts = Fonts::default();
    let data = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
    fonts.add_embedded(data.as_slice().into()).unwrap();
    let style = TextStyle {
        families: vec!["EOC-Latn".into()],
        ..TextStyle::default()
    };
    (fonts, style)
}

#[test]
fn every_point_lies_where_excel_draws_it() -> Result<()> {
    let mut session = Session::default();
    let file = session.open_bytes(BOOK)?;
    let doc = session.document(file)?;
    let first = doc.snapshot()?;
    let id = first.model().order()[0];
    // Excel drew the rows without a height of their own 102 units high. Our test font is another one.
    let state = doc.edit(first.version(), |tx| {
        eoc::table::edit::configure(tx, id, |grid| {
            for row in 0..102 {
                // The pictures of the rows with 60 and with 6 points are 491 and 46 units high.
                let units = match grid.rows.own_size(row) {
                    Some(762_000) => 491,
                    Some(_) => 46,
                    None => 102,
                };
                grid.rows.set_size(row..row + 1, Some(units * 1524))?;
            }
            Ok(())
        })
    })?;
    let area = DeviceRect {
        x: 0,
        y: 0,
        width: 620,
        height: 5200,
    };
    let view = GridView::new(area.width, area.height, 1., DENSITY / 96.).unwrap();
    let layout = view.layout(&state, id).unwrap();
    let (mut fonts, style) = fonts();
    let tile = layout.paint(&mut fonts, &style, area, 1 << 26).unwrap();
    assert!(tile.undrawn().is_empty());
    let pixels = tile.pixels().as_chunks::<4>().0;
    let (mut compared, mut wrong) = (0, Vec::new());
    for answer in ANSWERS.lines().skip(1) {
        let fields: Vec<_> = answer.split('\t').collect();
        let [row, count, point] = [0, 4, 5].map(|i| fields[i].parse::<u32>().unwrap());
        let sheet = layout.bounds(row - 1, 1).unwrap().unwrap();
        let pixel = EMU_PER_INCH / DENSITY;
        let cell = Rect {
            left: sheet.left / pixel,
            top: sheet.top / pixel,
            right: sheet.right / pixel,
            bottom: sheet.bottom / pixel,
        };
        let (side, edge) = (8. * UNIT, 16. * UNIT);
        let step = (cell.right - cell.left - 2. * side) / f64::from(count);
        let exact = cell.left + side + step * (f64::from(point) + 0.5);
        let x = exact as usize;
        // The lines between the cells stay out.
        let rows = cell.top as usize + 1..cell.bottom as usize - 1;
        let at = |x: usize, y: usize| &pixels[y * area.width as usize + x];
        let dark = |pixel: &[u8; 4]| 255 - pixel[..3].iter().copied().min().unwrap();
        let line = fields[1] == "1";
        // A line ends in the middle of its first and last place, where a pixel can be half empty.
        let shown = |x: usize, y: usize| {
            let inner = match point {
                _ if !line => x,
                0 => x + 1,
                _ if point + 1 == count => x - 1,
                _ => x,
            };
            [at(x, y), at(inner, y)]
                .into_iter()
                .max_by_key(|pixel| dark(pixel))
                .unwrap()
        };
        let room = cell.bottom - cell.top - 2. * edge;
        // The pixels that are more than half full, and the shares of both ends.
        let column = |x: usize| {
            let ink = |y: usize| f64::from(dark(shown(x, y)));
            let most = rows.clone().map(ink).fold(0., f64::max);
            let full: Vec<_> = rows.clone().filter(|&y| ink(y) > 0.5 * most).collect();
            let (&first, &last) = (full.first()?, full.last()?);
            let upper = first as f64 + 1. - ink(first) / most;
            let lower = last as f64 + ink(last) / most;
            let shares = [lower, upper].map(|y| (cell.bottom - edge - y) / room);
            Some((most, full, shares))
        };
        compared += 1;
        let Some((most, full, mut shares)) = column(x) else {
            if fields[6] != "-" {
                wrong.push(format!("{answer} | nothing"));
            }
            continue;
        };
        if fields[6] == "-" {
            if most > 128. {
                wrong.push(format!("{answer} | ink {most}"));
            }
            continue;
        }
        if line {
            // The pixels of the two pictures begin at other places. A steep line is that much higher or lower.
            let excel = side + (WIDTH - 2. * side) / f64::from(count) * (f64::from(point) + 0.5);
            let apart = (excel.floor() - excel) - (exact.floor() - exact);
            let next = if apart < 0. { x - 1 } else { x + 1 };
            if let Some((_, _, other)) = column(next) {
                for (share, other) in shares.iter_mut().zip(other) {
                    *share += (other - *share) * apart.abs();
                }
            }
        }
        // Excel shows its color here, or in the next pixel where the edges round another way.
        let place = cell.bottom - edge - fields[9].parse::<f64>().unwrap() * room;
        let tones = full
            .iter()
            .filter(|&&y| (y as f64 + 0.5 - place).abs() <= 1.5);
        let tones: Vec<_> = tones.map(|&y| shown(x, y)).collect();
        let expected = u32::from_str_radix(fields[6], 16).unwrap().to_be_bytes();
        // A thin line covers its pixels only in part, which leaves the mixture of its color.
        let mixture = |color: &[u8]| {
            let parts = [0, 1, 2].map(|i| 255. - f64::from(color[i]));
            let most = parts.iter().copied().fold(1., f64::max);
            parts.map(|part| part / most)
        };
        let excel = mixture(&expected[1..]);
        let same = tones.iter().any(|tone| {
            let own = mixture(&tone[..3]);
            own.iter().zip(excel).all(|(a, b)| (a - b).abs() <= 0.12)
        });
        // A pixel and a half of the picture, since neither side has whole edges.
        let near = |index: usize| {
            let share: f64 = fields[7 + index].parse().unwrap();
            (share - shares[index]).abs() * room <= 1.5
        };
        if !same || !near(0) || !near(1) {
            wrong.push(format!("{answer} | {tones:?} {shares:.3?}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {compared}:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    assert_eq!(compared, 607);
    Ok(())
}

#[test]
fn columns_are_as_long_as_in_excel_whatever_limits_they_have() -> Result<()> {
    let state = open(HEIGHTS)?;
    let id = state.model().order()[0];
    let (mut fonts, style) = fonts();
    let context = Context {
        now: 45_000.,
        seed: 1,
        cell_limit: 4096,
    };
    let output = [SheetOutput::new(&state, id, Locale::EnUs, &context, 64, &mut || false).unwrap()];
    let options = SheetOptions {
        style,
        ..SheetOptions::default()
    };
    let all = PageSelection::default();
    let pages = SheetPages::new(&output, &mut fonts, &options, &all, &mut || false).unwrap();
    // The cells from top to bottom, each with the left edges and the lengths of its columns.
    let mut cells: Vec<Vec<(f64, f64)>> = Vec::new();
    for page in pages.pages() {
        let mut place = f64::NEG_INFINITY;
        for shape in &page.cells.shapes {
            let &[from, _, to, _] = shape.corners.as_slice() else {
                continue;
            };
            if shape.clip.top != place {
                assert!(shape.clip.top > place);
                place = shape.clip.top;
                cells.push(Vec::new());
            }
            cells.last_mut().unwrap().push((from[0], to[1] - from[1]));
        }
    }
    // Every case stands once with lines and once with columns.
    assert_eq!(cells.len(), 59);
    let mut answers: BTreeMap<u32, Vec<f64>> = BTreeMap::new();
    for answer in LENGTHS.lines().skip(1) {
        let fields: Vec<_> = answer.split('\t').collect();
        let length: f64 = fields[6].parse().unwrap();
        // A column without length is none.
        if length > 0. {
            answers
                .entry(fields[0].parse().unwrap())
                .or_default()
                .push(length);
        }
    }
    let first = cells.len() - answers.len();
    let longest = |lengths: &[f64]| lengths.iter().copied().fold(0., f64::max);
    for ((row, excel), own) in answers.iter().zip(&cells[first..]) {
        let own: Vec<_> = own.iter().map(|column| column.1).collect();
        assert_eq!(own.len(), excel.len(), "row {row}");
        let scale = longest(excel) / longest(&own);
        for (length, units) in own.iter().zip(excel) {
            // Excel rounds both lengths to whole units.
            assert!(
                (length * scale - units).abs() < 1.1,
                "row {row}: {} {units}",
                length * scale
            );
        }
    }
    Ok(())
}

#[test]
fn groups_keep_their_look_in_a_saved_file_and_reach_the_pages() -> Result<()> {
    let mut session = Session::default();
    let file = session.open_bytes(BOOK)?;
    let first = session.document(file)?.snapshot()?;
    let id = first.model().order()[0];
    let looks = |state: &Snapshot| {
        let id = state.model().order()[0];
        let table = workbook::table(state.model(), id).unwrap();
        table.annotations().sparklines.clone()
    };
    // Every opening numbers the sheets anew.
    let plain = |lines: &[Sparkline]| -> Vec<_> {
        let places = lines.iter().map(|line| {
            let source = line.source;
            let from = (source.first_row, source.first_column);
            let size = (source.row_count, source.column_count);
            let anchor = (line.anchor.row, line.anchor.column);
            (anchor, from, size, line.absolute, line.look.clone())
        });
        places.collect()
    };
    let read = looks(&first);
    assert_eq!(read.len(), 102);
    let look = |row: u32| {
        let mut lines = read.iter();
        let found = lines.find(|line| line.anchor.row + 1 == row).unwrap();
        found.look.clone().unwrap()
    };
    assert_eq!(look(1).kind, SparkKind::Line);
    assert_eq!(look(12).kind, SparkKind::Column);
    assert_eq!(look(23).kind, SparkKind::WinLoss);
    assert_eq!(
        (look(1).gaps, look(37).gaps),
        (SparkGaps::Gap, SparkGaps::Zero)
    );
    assert_eq!(look(38).gaps, SparkGaps::Connect);
    assert_eq!(look(99).low, SparkLimit::Group);
    assert!(std::sync::Arc::ptr_eq(&look(99), &look(100)));
    let saved = session.encode(&first, SaveTarget::NewFile)?;
    assert_eq!(plain(&looks(&open(&saved)?)), plain(&read));

    let (mut fonts, style) = fonts();
    let context = Context {
        now: 45_000.,
        seed: 1,
        cell_limit: 4096,
    };
    let output = [SheetOutput::new(&first, id, Locale::EnUs, &context, 8, &mut || false).unwrap()];
    let options = SheetOptions {
        style,
        ..SheetOptions::default()
    };
    let all = PageSelection::default();
    let pages = SheetPages::new(&output, &mut fonts, &options, &all, &mut || false).unwrap();
    assert!(pages.omissions().is_empty());
    let shapes = pages.pages().iter().map(|page| page.cells.shapes.len());
    assert!(shapes.sum::<usize>() > 300);
    assert!(!pages.pdf(&mut || false).unwrap().is_empty());
    Ok(())
}
