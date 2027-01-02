//! Workbooks whose Normal font is missing, against the pages of Microsoft Excel 16.0.20625.
use std::io::{Cursor, Read, Write};
use std::sync::Arc;

use eoc::Session;
use eoc::export::PageSelection;
use eoc::export::sheet::{SheetOptions, SheetOutput, SheetPages};
use eoc::table::eval::Context;
use eoc::table::format::Locale;
use eoc::table::grid::ColumnMetrics;
use eoc::table::print::Ruler;
use eoc::text::{FontId, FontStyle, Fonts};
use eoc_io::Result;
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

/// One sheet with printed headings. The test states its font in all the ways of the answers.
const BOOK: &[u8] = include_bytes!("../../../tests/excel/look/missing_normal.xlsx");
const ANSWERS: &str = include_str!("../../../tests/excel/look/missing_normal.tsv");
/// What the computer of the answers had of the fonts that they name.
const INSTALLED: [&str; 9] = [
    "Arial",
    "Times New Roman",
    "Courier New",
    "Segoe UI",
    "Calibri",
    "SimSun",
    "MS PGothic",
    "Gadugi",
    "Leelawadee UI",
];
const UNIT: f64 = 914_400. / 600.;

/// The workbook with this record for its only font, and with its name in the theme.
fn stated(record: &str, name: &str) -> Vec<u8> {
    let mut archive = ZipArchive::new(Cursor::new(BOOK)).unwrap();
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let mut part = archive.by_index(index).unwrap();
        let path = part.name().unwrap().into_owned();
        let mut text = String::new();
        part.read_to_string(&mut text).unwrap();
        if path.ends_with("styles.xml") {
            let [start, end] = ["<font>", "</font>"].map(|tag| text.find(tag).unwrap());
            text.replace_range(start + 6..end, record);
        }
        if path.ends_with("theme1.xml") {
            text = text.replace("Aptos Narrow", name);
        }
        out.start_file(path, SimpleFileOptions::default()).unwrap();
        out.write_all(text.as_bytes()).unwrap();
    }
    out.finish().unwrap().into_inner()
}

/// Copies of one font under other names, each with bytes of its own.
fn install(fonts: &mut Fonts) {
    let data = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
    for name in INSTALLED {
        let copy: Arc<[u8]> = [data, name.as_bytes()].concat().into();
        fonts.add_embedded_as(name, copy).unwrap();
    }
}

#[test]
fn headings_and_cells_take_the_fonts_of_excel_where_the_normal_font_is_missing() -> Result<()> {
    let context = Context {
        now: 45_000.,
        seed: 1,
        cell_limit: 4096,
    };
    let (mut compared, mut wrong) = (0, Vec::new());
    for answer in ANSWERS.lines().skip(1) {
        let fields: Vec<_> = answer.split('\t').collect();
        let [name, size, family, charset] = [1, 2, 3, 4].map(|i| fields[i]);
        let mut record = format!(r#"<sz val="{size}"/>"#);
        if fields[7] == "True" {
            record += r#"<color theme="1"/>"#;
        }
        record += &format!(r#"<name val="{name}"/>"#);
        for (key, value) in [
            ("family", family),
            ("charset", charset),
            ("scheme", fields[6]),
        ] {
            if value != "-" {
                record += &format!(r#"<{key} val="{value}"/>"#);
            }
        }
        let mut session = Session::default();
        let file = session.open_bytes(&stated(&record, name))?;
        let state = session.document(file)?.snapshot()?;
        let mut fonts = session.document_fonts(file).unwrap();
        install(&mut fonts);
        let options = SheetOptions::default();
        let metrics = ColumnMetrics::paper(state.model(), &mut fonts, &options.style, 144).unwrap();
        let mut ruler = Ruler {
            metrics: &metrics,
            fonts: &mut fonts,
            style: &options.style,
        };
        let (id, locale) = (state.model().order()[0], Locale::EnUs);
        let output =
            SheetOutput::measured(&state, id, locale, &context, &mut ruler, 4, &mut || false);
        let output = [output.unwrap()];
        let all = PageSelection::default();
        let pages = SheetPages::new(&output, &mut fonts, &options, &all, &mut || false).unwrap();
        let page = &pages.pages()[0];
        let label = page
            .marks
            .iter()
            .find(|mark| mark.text == "A")
            .unwrap()
            .clone();
        let cell = page.texts[0].lines[0].1.clusters[0].font;
        let level = page.cells.lines.iter().map(|line| line.frame);
        let level = level.filter(|frame| frame.top == frame.bottom);
        let mut level: Vec<_> = level.map(|frame| frame.top / UNIT).collect();
        drop(pages);
        let first = &label.lines[0].1.clusters[0];
        let named = |font: FontId| fonts.info(font).unwrap().names.last().unwrap().clone();
        let found = [
            named(first.font),
            (first.size_emu / 12_700).to_string(),
            named(cell),
        ];
        if found != [8, 9, 10].map(|i| fields[i]) {
            wrong.push(format!("{answer} | {found:?}"));
        }
        // The heading row is as high as the first one, but for the font of a new workbook.
        level.sort_unstable_by(f64::total_cmp);
        level.dedup_by(|a, b| (*a - *b).abs() < 0.5);
        let higher = (level[1] - level[0]) - (level[2] - level[1]);
        let special = fields[11] != fields[12];
        let leading = if special {
            let cells = [fields[10].to_owned()];
            let size = size.parse::<u32>().unwrap() * 100;
            let font = fonts.pixel_metrics(&cells, FontStyle::default(), size, 600);
            f64::from(font.unwrap().leading)
        } else {
            0.
        };
        if (higher - leading).abs() > 0.5 {
            wrong.push(format!("{answer} | {higher:.1} higher, not {leading}"));
        }
        // A font that is not there stays named, whatever stands in for it.
        let missing = !INSTALLED.contains(&name);
        let reported = label
            .issues
            .iter()
            .any(|issue| issue.requested.as_deref() == Some(name));
        if missing != reported {
            wrong.push(format!("{answer} | reported {reported}"));
        }
        compared += 1;
    }
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
    assert_eq!(compared, 91);
    Ok(())
}
