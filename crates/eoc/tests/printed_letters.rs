//! Letters, rows and columns of a printed worksheet take whole units of 1/600 inch, as in Excel.
use std::num::NonZeroU32;

use eoc::export::PageSelection;
use eoc::export::sheet::{SheetOptions, SheetOutput, SheetPages};
use eoc::model::{
    CellAddress, CellRange, CellValue, Format, PrintScale, SheetPrintSettings, width_from_digits,
};
use eoc::table::edit::{configure, set_font, set_value};
use eoc::table::eval::Context;
use eoc::table::format::Locale;
use eoc::table::grid::{ColumnMetrics, GridView};
use eoc::table::print::{Ruler, set_settings};
use eoc::text::{Fonts, TextStyle};
use eoc::{SaveTarget, Session};
use eoc_io::{Conformance, DocumentApp, Result};

const UNIT: i64 = 914_400 / 600;

/// Whether a length is a whole number of units once the page is printed at this scale.
fn whole(emu: i64, percent: i64) -> bool {
    let printed = (emu * percent + 50).div_euclid(100);
    let rest = printed.rem_euclid(UNIT);
    rest.min(UNIT - rest) <= 2
}

#[test]
fn a_scaled_page_gives_letters_and_tracks_whole_units_and_the_screen_none() -> Result<()> {
    let mut session = Session::default();
    let file = session.create(DocumentApp::Table.ooxml(Conformance::Transitional))?;
    let doc = session.document(file)?;
    let blank = doc.snapshot()?;
    let id = blank.model().order()[0];
    let at = |row, column| CellAddress {
        table: id,
        row,
        column,
    };
    for percent in [100, 90, 63, 50, 130] {
        let base = doc.snapshot()?;
        let state = doc.edit(base.version(), |tx| {
            set_value(tx, at(0, 0), CellValue::Text("AVAV Taxi, office".into()))?;
            set_value(tx, at(3, 2), CellValue::Number(1234.5))?;
            let whole_sheet = CellRange {
                table: id,
                first_row: 0,
                first_column: 0,
                row_count: 4,
                column_count: 3,
            };
            let font = Format {
                font_size_hundredths_pt: NonZeroU32::new(1100),
                ..Format::default()
            };
            set_font(tx, whole_sheet, &font)?;
            configure(tx, id, |grid| {
                grid.columns.set_size(1..2, width_from_digits(3000))
            })?;
            let settings = SheetPrintSettings {
                scale: PrintScale::Percent(percent),
                ..SheetPrintSettings::default()
            };
            set_settings(tx, id, settings)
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
        // A new workbook counts its columns in digits like one from Excel once it was saved.
        let bytes = session.encode(&state, SaveTarget::NewFile)?;
        let mut other = Session::default();
        let file = other.open_bytes(&bytes)?;
        let state = other.document(file)?.snapshot()?;
        let id = state.model().order()[0];
        let metrics = ColumnMetrics::paper(state.model(), &mut fonts, &options.style, 144).unwrap();
        let context = Context {
            now: 45_000.,
            seed: 1,
            cell_limit: 4096,
        };
        let mut ruler = Ruler {
            metrics: &metrics,
            fonts: &mut fonts,
            style: &options.style,
        };
        let locale = Locale::EnUs;
        let output =
            SheetOutput::measured(&state, id, locale, &context, &mut ruler, 8, &mut || false);
        let output = [output.unwrap()];
        let all = PageSelection::default();
        let pages = SheetPages::new(&output, &mut fonts, &options, &all, &mut || false).unwrap();
        let page = &pages.pages()[0];
        let scale = i64::from(percent);
        let mut letters = std::collections::BTreeMap::new();
        for item in &page.texts {
            for cluster in item.lines.iter().flat_map(|(_, line)| &line.clusters) {
                assert!(whole(cluster.advance, scale), "{percent} {cluster:?}");
                let letter = &item.text[cluster.bytes.clone()];
                assert_eq!(letter.chars().count(), 1, "no ligatures");
                // The same letter is as wide before every other one.
                let known = *letters.entry(letter).or_insert(cluster.advance);
                assert_eq!(known, cluster.advance, "{percent} {letter}");
            }
        }
        assert!(letters.len() > 10);
        for cell in &output[0].preview()[0].cells {
            for length in [cell.rect.width, cell.rect.height] {
                assert!(whole(length as i64, 100), "{percent} {:?}", cell.rect);
            }
        }

        let mut view = GridView::new(600, 100, 1., 1.).unwrap();
        view.columns =
            ColumnMetrics::screen(state.model(), &mut fonts, &options.style, 96).unwrap();
        let layout = view.layout(&state, id).unwrap();
        let first = layout
            .visible()
            .iter()
            .position(|cell| (cell.address.row, cell.address.column) == (0, 0));
        let placed = layout.formatted_text(first.unwrap(), &mut fonts, &options.style);
        let (_, shown) = placed.unwrap().unwrap();
        let clusters = shown.lines.iter().flat_map(|line| &line.clusters);
        assert!(clusters.clone().any(|cluster| !whole(cluster.advance, 100)));
    }
    Ok(())
}
