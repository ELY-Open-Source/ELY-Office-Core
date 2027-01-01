//! Long texts run on over empty neighbors and the next printed pages, as Microsoft Excel shows them.
//! bench/office/excel_overflow.ps1 asks Excel for the same cases.
use eoc::Session;
use eoc::export::PageSelection;
use eoc::export::sheet::{SheetOptions, SheetOutput, SheetPages};
use eoc::model::{
    CellAddress, CellFill, CellHorizontal, CellRange, CellValue, ModelError, ObjectId, PrintArea,
    PrintScale, SheetPrintSettings, Transaction,
};
use eoc::table::edit::{configure, set_value, update_look};
use eoc::table::eval::Context;
use eoc::table::format::Locale;
use eoc::table::grid::ColumnMetrics;
use eoc::table::print::{Ruler, set_settings};
use eoc::text::{Fonts, TextStyle};
use eoc_io::{Conformance, DocumentApp, Result};

type Change = fn(&mut Transaction<'_>, ObjectId) -> std::result::Result<(), ModelError>;

/// One page: its columns and the characters of the long text with the start of its line, counted from
/// the left edge of the sheet.
struct Part {
    columns: std::ops::Range<u32>,
    text: Option<(String, i64)>,
}

struct Shown {
    parts: Vec<Part>,
    truncated: usize,
}

fn words() -> String {
    let words: Vec<_> = (1..=40).map(|number| format!("word{number}")).collect();
    words.join(" ")
}

fn range(table: ObjectId, row: u32, column: u32) -> CellRange {
    CellRange {
        table,
        first_row: row,
        first_column: column,
        row_count: 1,
        column_count: 1,
    }
}

fn write(
    tx: &mut Transaction<'_>,
    (table, row, column): (ObjectId, u32, u32),
    text: &str,
) -> std::result::Result<(), ModelError> {
    let at = CellAddress { table, row, column };
    set_value(tx, at, CellValue::Text(text.into()))
}

fn aligned(
    tx: &mut Transaction<'_>,
    (table, column): (ObjectId, u32),
    horizontal: CellHorizontal,
) -> std::result::Result<(), ModelError> {
    write(tx, (table, 0, column), &words())?;
    update_look(tx, range(table, 0, column), |look| {
        look.alignment.horizontal = horizontal;
    })
}

fn show(change: Change) -> Result<Shown> {
    let mut session = Session::default();
    let file = session.create(DocumentApp::Table.ooxml(Conformance::Transitional))?;
    let doc = session.document(file)?;
    let blank = doc.snapshot()?;
    let id = blank.model().order()[0];
    let state = doc.edit(blank.version(), |tx| change(tx, id))?;
    let bytes = session.encode(&state, eoc::SaveTarget::NewFile)?;
    let file = session.open_bytes(&bytes)?;
    let state = session.document(file)?.snapshot()?;
    let id = state.model().order()[0];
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
    let output = SheetOutput::measured(&state, id, locale, &context, &mut ruler, 64, &mut || false);
    let output = [output.unwrap()];
    let all = PageSelection::default();
    let pages = SheetPages::new(&output, &mut fonts, &options, &all, &mut || false).unwrap();
    assert!(!pages.pdf(&mut || false).unwrap().is_empty());
    let left = SheetPrintSettings::default().margins[3] as i64;
    let parts = pages.pages().iter().map(|page| {
        let columns = page.source.columns.clone();
        let mut long = page.texts.iter().filter(|item| item.text.len() > 1);
        let text = long.next().map(|item| {
            let ([x, _], line) = &item.lines[0];
            let clusters = line.clusters.iter();
            let text = clusters.map(|cluster| &item.text[cluster.bytes.clone()]);
            let start = i64::from(columns.start) * metrics.standard() as i64;
            (text.collect(), start + x - left)
        });
        assert!(long.next().is_none());
        Part { columns, text }
    });
    Ok(Shown {
        parts: parts.collect(),
        truncated: pages.truncated().len(),
    })
}

/// The pages with the text show all of it, each character where the page before would have it.
fn continuous(shown: &Shown) {
    let texts: Vec<_> = shown.parts.iter().filter_map(|p| p.text.as_ref()).collect();
    assert!(texts.len() > 2);
    assert!(
        texts
            .iter()
            .all(|(_, start)| (start - texts[0].1).abs() < 200)
    );
    let mut whole = String::new();
    for (text, _) in &texts {
        // A character over the edge is on both pages.
        let twice = whole.chars().last().filter(|&last| text.starts_with(last));
        whole.push_str(&text[twice.map_or(0, char::len_utf8)..]);
    }
    assert_eq!(whole.replace(' ', ""), words().replace(' ', ""));
    assert_eq!(shown.truncated, 0);
}

#[test]
fn a_long_text_adds_the_pages_that_it_reaches() -> Result<()> {
    let plain = show(|tx, id| write(tx, (id, 0, 0), &words()))?;
    continuous(&plain);
    assert_eq!(plain.parts[0].columns.start, 0);
    assert!(plain.parts.iter().all(|part| part.text.is_some()));
    // A fill does not stop it.
    let filled = show(|tx, id| {
        write(tx, (id, 0, 0), &words())?;
        update_look(tx, range(id, 0, 3), |look| {
            look.fill = Some(CellFill::Solid([255, 255, 0]));
        })
    })?;
    continuous(&filled);
    assert_eq!(filled.parts.len(), plain.parts.len());
    let fit = show(|tx, id| {
        write(tx, (id, 0, 0), &words())?;
        let settings = SheetPrintSettings {
            scale: PrintScale::Fit {
                width: 1,
                height: 1,
            },
            ..SheetPrintSettings::default()
        };
        set_settings(tx, id, settings)
    })?;
    assert_eq!(fit.parts.len(), 1);
    assert_eq!(
        fit.parts[0].columns.end,
        plain.parts.last().unwrap().columns.end
    );
    assert_eq!(fit.parts[0].text.as_ref().unwrap().0, words());
    Ok(())
}

#[test]
fn right_and_centered_texts_go_on_over_the_pages_before() -> Result<()> {
    let right = show(|tx, id| aligned(tx, (id, 29), CellHorizontal::Right))?;
    continuous(&right);
    assert_eq!(right.parts.last().unwrap().columns.end, 30);
    let centered = show(|tx, id| aligned(tx, (id, 15), CellHorizontal::Center))?;
    continuous(&centered);
    assert!(centered.parts.last().unwrap().columns.end > 17);
    Ok(())
}

#[test]
fn values_areas_and_wrapping_stop_a_text() -> Result<()> {
    let blocked = show(|tx, id| {
        write(tx, (id, 0, 0), &words())?;
        write(tx, (id, 0, 11), "x")
    })?;
    assert_eq!(blocked.parts.last().unwrap().columns.end, 12);
    assert_eq!(blocked.truncated, 1);
    let area = show(|tx, id| {
        write(tx, (id, 0, 0), &words())?;
        let settings = SheetPrintSettings {
            areas: vec![PrintArea {
                rows: 0..4,
                columns: 0..3,
            }],
            ..SheetPrintSettings::default()
        };
        set_settings(tx, id, settings)
    })?;
    assert_eq!(area.parts.len(), 1);
    assert_eq!(area.parts[0].columns, 0..3);
    let wrapped = show(|tx, id| {
        write(tx, (id, 0, 0), &words())?;
        configure(tx, id, |grid| grid.set_wrap(0..1, 0..1, true))
    })?;
    assert_eq!(wrapped.parts[0].columns, 0..1);
    let fill = show(|tx, id| aligned(tx, (id, 0), CellHorizontal::Fill))?;
    assert_eq!(fill.parts[0].columns, 0..1);
    Ok(())
}
