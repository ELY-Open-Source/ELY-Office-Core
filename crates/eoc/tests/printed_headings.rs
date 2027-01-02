//! Printed headings, gridlines and centered tables against the pages of Microsoft Excel 16.0.20625.
use eoc::Session;
use eoc::export::PageSelection;
use eoc::export::sheet::{PlacedPage, SheetOptions, SheetOutput, SheetPages};
use eoc::model::LineStyle;
use eoc::table::eval::Context;
use eoc::table::format::Locale;
use eoc::table::grid::ColumnMetrics;
use eoc::table::print::Ruler;
use eoc::text::{Fonts, TextStyle};
use eoc_io::Result;

const HEADINGS: &[u8] = include_bytes!("../../../tests/excel/look/headings.xlsx");
const PAGES: &str = include_str!("../../../tests/excel/look/headings.tsv");
const CENTERED: &[u8] = include_bytes!("../../../tests/excel/look/centered.xlsx");
const MIDDLES: &str = include_str!("../../../tests/excel/look/centered.tsv");
const FONT: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
const UNIT: f64 = 914_400. / 600.;

/// What a page shows, in units of 1/600 inch.
#[derive(Debug, Default)]
struct Shown {
    /// Middles of the frame and of the lines between the headings.
    upright: Vec<f64>,
    level: Vec<f64>,
    hair: usize,
    /// Text, left end, baseline and width.
    labels: Vec<(String, [f64; 3])>,
    size: [f64; 2],
}

fn shown(page: &PlacedPage) -> Shown {
    let mut shown = Shown {
        size: [page.width, page.height].map(|side| side as f64 / UNIT),
        ..Shown::default()
    };
    let scale = f64::from(page.source.percent) / 100.;
    let (mut hair, mut pens) = (Vec::new(), 0);
    for line in &page.cells.lines {
        let [x, y] = [line.frame.left, line.frame.top].map(|v| v / UNIT);
        let upright = line.frame.left == line.frame.right;
        let width = f64::from(line.line.width_emu) * scale / UNIT;
        if (width - 1.).abs() < 0.01 {
            assert_eq!(line.line.style, LineStyle::Solid);
            pens += 1;
            if upright {
                hair.push(x.round() as i64);
            }
        } else if (width - 0.14 * 600. / 72.).abs() < 0.01 {
            // Every gridline has such a pen along its middle.
            pens -= 1;
        } else if (width - 8.).abs() < 0.01 {
            let places = if upright {
                &mut shown.upright
            } else {
                &mut shown.level
            };
            places.push(if upright { x } else { y });
        }
    }
    assert_eq!(pens, 0);
    hair.sort_unstable();
    hair.dedup();
    shown.hair = hair.len();
    for places in [&mut shown.upright, &mut shown.level] {
        places.sort_unstable_by(f64::total_cmp);
        places.dedup_by(|a, b| (*a - *b).abs() < 0.5);
    }
    for mark in &page.marks {
        for ([x, y], line) in &mark.lines {
            let width = line.advance as f64 * f64::from(mark.percent) / 100.;
            let places = [*x as f64, *y as f64, width].map(|v| v / UNIT);
            shown.labels.push((mark.text.clone(), places));
        }
    }
    shown
}

/// The only page of every sheet, in a font that stands in for that of the workbook.
fn pages(book: &[u8]) -> Result<Vec<Shown>> {
    pages_in(book, FONT.into())
}

fn pages_in(book: &[u8], font: Vec<u8>) -> Result<Vec<Shown>> {
    let mut session = Session::default();
    let file = session.open_bytes(book)?;
    let state = session.document(file)?.snapshot()?;
    let mut fonts = Fonts::default();
    fonts.add_embedded(font.into()).unwrap();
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
    let mut found = Vec::new();
    for &id in state.model().order() {
        let mut ruler = Ruler {
            metrics: &metrics,
            fonts: &mut fonts,
            style: &options.style,
        };
        let locale = Locale::EnUs;
        let output =
            SheetOutput::measured(&state, id, locale, &context, &mut ruler, 4, &mut || false);
        let output = [output.unwrap()];
        let all = PageSelection::default();
        let pages = SheetPages::new(&output, &mut fonts, &options, &all, &mut || false).unwrap();
        assert_eq!(pages.pages().len(), 1);
        found.push(shown(&pages.pages()[0]));
    }
    Ok(found)
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1.1
}

#[test]
fn headings_have_the_lines_sizes_and_labels_of_excel() -> Result<()> {
    let own = pages(HEADINGS)?;
    let answers: Vec<Vec<_>> = PAGES
        .lines()
        .skip(1)
        .map(|line| line.split('\t').collect())
        .collect();
    assert_eq!((own.len(), answers.len()), (15, 15));
    let numbers =
        |field: &str| -> Vec<f64> { field.split(' ').map(|v| v.parse().unwrap()).collect() };
    for (page, answer) in own.iter().zip(&answers) {
        let [headings, grid, back] = [2, 3, 4].map(|i| answer[i] == "1");
        let [upright, level] = [7, 8].map(|i| numbers(answer[i]));
        // The frame begins at the margins, which do not follow the font.
        let corner = if back { upright.len() - 1 } else { 0 };
        let own_corner = if back { page.upright.len() - 1 } else { 0 };
        assert!(
            near(page.upright[own_corner], upright[corner]),
            "{answer:?} {page:?}"
        );
        assert!(near(page.level[0], level[0]), "{answer:?} {page:?}");
        assert_eq!(page.hair > 0, grid, "{answer:?}");
        let labels: Vec<_> = answer[10]
            .split(' ')
            .filter(|label| !label.is_empty())
            .collect();
        assert_eq!(page.labels.len(), labels.len());
        if !headings {
            continue;
        }
        let lines = [page.upright.len(), page.level.len()];
        assert_eq!(lines, [upright.len(), level.len()], "{answer:?}");
        for label in labels {
            let mut parts = label.split(':');
            let text = parts.next().unwrap();
            let (_, own) = page.labels.iter().find(|(own, _)| own == text).unwrap();
            let number = text.as_bytes()[0].is_ascii_digit();
            // Labels of a sheet from right to left lie on the other side of the middle.
            let (lines, at) = if number {
                let first = if back { page.upright.len() - 2 } else { 0 };
                (&page.upright, first)
            } else {
                let column = usize::from(text.as_bytes()[0] - b'A');
                let first = if back {
                    page.upright.len() - 3 - column
                } else {
                    1 + column
                };
                (&page.upright, first)
            };
            let middle = (lines[at] + lines[at + 1]) / 2. - 4.;
            let shift = own[0] + own[2] / 2. - middle;
            assert!(near(shift, if back { -7. } else { 8. }), "{label} {shift}");
        }
        // All numbers keep the same distance to the line below them, and so do the letters.
        let baselines = |digits: bool| {
            let of_kind = page
                .labels
                .iter()
                .filter(move |(text, _)| text.as_bytes()[0].is_ascii_digit() == digits);
            of_kind.map(|(_, place)| place[1]).collect::<Vec<_>>()
        };
        for (row, baseline) in baselines(true).into_iter().enumerate() {
            let below = page.level[row + 2] - baseline;
            assert!(near(below, page.level[2] - baselines(true)[0]), "{below}");
        }
        assert!(baselines(false).iter().all(|&y| y == baselines(false)[0]));
    }
    // One more digit makes the headings wider by its width, and three digits are the least. Both sides obey
    // the same rule with the digit of their font.
    let width = |lines: &[f64]| lines[1] - lines[0];
    let excel: Vec<_> = answers
        .iter()
        .map(|answer| width(&numbers(answer[7])))
        .collect();
    let own: Vec<_> = own.iter().map(|page| width(&page.upright)).collect();
    for widths in [excel, own] {
        let digit = widths[10] - widths[9];
        for (sheet, digits) in [(0, 3.), (8, 3.), (9, 3.), (10, 4.), (11, 5.), (12, 6.)] {
            let rule = digits * digit + 2. * (digit / 4.).ceil() + 8.;
            assert!(near(widths[sheet], rule), "{sheet} {widths:?} {rule}");
        }
    }
    Ok(())
}

#[test]
fn centered_tables_lie_where_excel_puts_them() -> Result<()> {
    let own = pages(CENTERED)?;
    let mut compared = 0;
    for answer in MIDDLES.lines().skip(1) {
        let fields: Vec<_> = answer.split('\t').collect();
        let page = &own[fields[0].parse::<usize>().unwrap()];
        let middle =
            |lines: &[f64], size: f64| (lines[0] + lines[lines.len() - 1] - size) / 2. - 4.;
        let found = [
            middle(&page.upright, page.size[0]),
            middle(&page.level, page.size[1]),
        ];
        for (found, excel) in found.into_iter().zip(&fields[6..]) {
            assert!(near(found, excel.parse().unwrap()), "{answer} | {found}");
            compared += 1;
        }
    }
    assert_eq!(compared, 40);
    Ok(())
}

/// Excel counts with the widest digit, as the answers of bench/office/excel_digits.ps1 show for four fonts.
#[test]
fn row_numbers_are_centered_as_if_all_digits_had_the_width_of_the_widest() -> Result<()> {
    // The advance of the digit four in the table hmtx, which becomes 700 of 1000 units.
    let mut font = FONT.to_vec();
    assert_eq!(font[652..654], 572u16.to_be_bytes());
    font[652..654].copy_from_slice(&700u16.to_be_bytes());
    let (even, uneven) = (pages(HEADINGS)?, pages_in(HEADINGS, font)?);
    let starts = |page: &Shown| -> Vec<f64> {
        let numbers = page.labels.iter().filter(|(text, _)| text.len() == 1);
        numbers
            .filter(|(text, _)| text.as_bytes()[0].is_ascii_digit())
            .map(|(_, place)| place[0] - page.upright[0])
            .collect()
    };
    let (before, after) = (starts(&even[0]), starts(&uneven[0]));
    assert!(before.len() > 3);
    assert!(before.iter().all(|&start| near(start, before[0])));
    assert!(
        after.iter().all(|&start| near(start, after[0])),
        "{after:?}"
    );
    let width = |page: &Shown| page.upright[1] - page.upright[0];
    // 10 points are 83 units, so the widest digit grows from 47 to 58 units.
    let wider = width(&uneven[0]) - width(&even[0]);
    assert!(near(wider, 3. * 11. + 2. * 3.), "{wider}");
    Ok(())
}
