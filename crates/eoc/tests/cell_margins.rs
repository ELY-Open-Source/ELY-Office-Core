//! Where the text of a cell lies on paper, against the pages that Microsoft Excel 16.0.20625 prints.
use std::collections::BTreeMap;
use std::num::NonZeroU16;

use eoc::Session;
use eoc::export::PageSelection;
use eoc::export::sheet::{SheetOptions, SheetOutput, SheetPages};
use eoc::table::eval::Context;
use eoc::table::format::Locale;
use eoc::table::grid::ColumnMetrics;
use eoc::table::print::Ruler;
use eoc::text::{Fonts, Paragraph, TextStyle};
use eoc_io::Result;

const BOOK: &[u8] = include_bytes!("../../../tests/excel/look/align.xlsx");
const ANSWERS: &str = include_str!("../../../tests/excel/look/align.tsv");
const UNIT: f64 = 914_400. / 600.;
const LEFT: &str = "-4131";
const RIGHT: &str = "-4152";
const CENTER: &str = "-4108";

/// Kind, alignment, indent and wrapping of a cell.
type Kind = (&'static str, &'static str, &'static str, bool);
/// How far each line begins from the left border, in units of 1/600 inch.
type Places = BTreeMap<Kind, Vec<f64>>;
/// Sheet and font.
type Group = (usize, &'static str);

/// What does not depend on the widths of a font. `plain` are the places on a sheet from left to right.
fn differences(places: &Places, plain: &Places, indent: f64) -> Vec<(String, f64)> {
    let mut found = Vec::new();
    let margin = plain[&("word", LEFT, "0", false)][0];
    for kind in ["word", "lines", "number"] {
        for wrap in [false, true] {
            let at = |align, steps| places.get(&(kind, align, steps, wrap));
            let Some(lefts) = at(LEFT, "0") else { continue };
            let mut note = |name: &str, value| found.push((format!("{name} {kind} {wrap}"), value));
            for (line, left) in lefts.iter().enumerate() {
                let right = at(RIGHT, "0").unwrap()[line];
                note("left", left - margin);
                note(
                    "center",
                    at(CENTER, "0").unwrap()[line] - (left + right) / 2.,
                );
                note("left indent", at(LEFT, "2").unwrap()[line] - left - indent);
                note(
                    "right indent",
                    right - at(RIGHT, "2").unwrap()[line] - indent,
                );
            }
            if let (true, Some(single)) = (wrap, places.get(&(kind, RIGHT, "0", false))) {
                note("right wrapped", at(RIGHT, "0").unwrap()[0] - single[0]);
            }
        }
    }
    found
}

#[test]
fn texts_keep_the_distances_of_excel_at_every_scale_and_in_both_directions() -> Result<()> {
    let mut session = Session::default();
    let file = session.open_bytes(BOOK)?;
    let state = session.document(file)?.snapshot()?;
    let mut fonts = Fonts::default();
    let data = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
    fonts.add_embedded(data.as_slice().into()).unwrap();
    let style = TextStyle {
        families: vec!["EOC-Latn".into()],
        ..TextStyle::default()
    };
    let options = SheetOptions {
        style: style.clone(),
        ..SheetOptions::default()
    };
    let context = Context {
        now: 45_000.,
        seed: 1,
        cell_limit: 4096,
    };
    let mut drawn: BTreeMap<(usize, u32), Vec<f64>> = BTreeMap::new();
    for (sheet, &id) in state.model().order().iter().enumerate() {
        // Only a print with fonts has the units of paper.
        let metrics = ColumnMetrics::paper(state.model(), &mut fonts, &options.style, 144).unwrap();
        let mut ruler = Ruler {
            metrics: &metrics,
            fonts: &mut fonts,
            style: &options.style,
        };
        let locale = Locale::EnUs;
        let output =
            SheetOutput::measured(&state, id, locale, &context, &mut ruler, 64, &mut || false);
        let output = [output.unwrap()];
        let all = PageSelection::default();
        let pages = SheetPages::new(&output, &mut fonts, &options, &all, &mut || false).unwrap();
        for page in pages.pages() {
            let upright = page.cells.lines.iter().map(|line| line.frame);
            let border = upright
                .filter(|frame| frame.left == frame.right)
                .map(|frame| frame.left)
                .fold(f64::INFINITY, f64::min);
            for text in &page.texts {
                let places = text
                    .lines
                    .iter()
                    .map(|(origin, _)| (origin[0] as f64 - border) / UNIT);
                drawn.insert((sheet, text.address.row), places.collect());
            }
        }
    }
    // A level is three spaces of the Normal font. Excel had Aptos Narrow with 11 points there.
    let normal = TextStyle {
        size_emu: 11 * 12_700,
        ..style
    };
    let mut paragraph = Paragraph::new(i64::from(i32::MAX), 200_000);
    paragraph.print_percent = NonZeroU16::new(100);
    let space = fonts.layout(" ", &normal, &[], &paragraph).unwrap();
    let level = 3. * (space.lines[0].advance as f64 / UNIT).round();

    let mut excel: BTreeMap<Group, Places> = BTreeMap::new();
    let mut own: BTreeMap<Group, Places> = BTreeMap::new();
    for line in ANSWERS.lines().skip(1) {
        let fields: Vec<&'static str> = line.split('\t').collect();
        let group = (fields[0].parse().unwrap(), fields[4]);
        let kind = (fields[6], fields[7], fields[8], fields[9] == "True");
        let places: Vec<_> = fields[10].split(' ').map(|v| v.parse().unwrap()).collect();
        let row = fields[3].parse::<u32>().unwrap() - 1;
        let shown = drawn.remove(&(group.0, row)).unwrap();
        assert_eq!(shown.len(), places.len(), "{line}");
        excel.entry(group).or_default().insert(kind, places);
        own.entry(group).or_default().insert(kind, shown);
    }
    let (mut compared, mut wrong) = (0, Vec::new());
    for (group, places) in &excel {
        // Every sheet from left to right has one from right to left behind it.
        let plain = (group.0 / 2 * 2, group.1);
        let answers = differences(places, &excel[&plain], 2. * 78.);
        let ours = differences(&own[group], &own[&plain], 2. * level);
        for ((name, answer), (_, own)) in answers.iter().zip(&ours) {
            compared += 1;
            if (answer - own).abs() > 1.3 {
                wrong.push(format!("{group:?} {name}: {own:.1} | {answer:.1}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
    assert_eq!(compared, 252);
    Ok(())
}
