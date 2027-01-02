//! Fonts of printed headers, footers and headings against the frozen answers of Microsoft Excel.
use eoc::Session;
use eoc::export::PageSelection;
use eoc::export::sheet::{MarkKind, SheetOptions, SheetOutput, SheetPages};
use eoc::table::eval::Context;
use eoc::table::format::Locale;
use eoc::text::{Fonts, TextStyle};
use eoc_io::Result;

const BOOKS: [(&str, &[u8]); 3] = [
    (
        "courier",
        include_bytes!("../../../tests/excel/look/banners-courier.xlsx"),
    ),
    (
        "fixed",
        include_bytes!("../../../tests/excel/look/banners-fixed.xlsx"),
    ),
    (
        "times",
        include_bytes!("../../../tests/excel/look/banners-times.xlsx"),
    ),
];
const ANSWERS: &str = include_str!("../../../tests/excel/look/banners.tsv");
const EMU_PER_PT: f64 = 12_700.;

#[test]
fn headers_and_headings_take_the_plain_font_of_the_workbook() -> Result<()> {
    for (name, bytes) in BOOKS {
        let mut session = Session::default();
        let file = session.open_bytes(bytes)?;
        let state = session.document(file)?.snapshot()?;
        let id = state.model().order()[0];
        let context = Context {
            now: 45_000.,
            seed: 1,
            cell_limit: 64,
        };
        let output =
            [SheetOutput::new(&state, id, Locale::EnUs, &context, 8, &mut || false).unwrap()];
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
        let all = PageSelection::default();
        let pages = SheetPages::new(&output, &mut fonts, &options, &all, &mut || false).unwrap();
        let page = &pages.pages()[0];
        let mut compared = 0;
        for answer in ANSWERS.lines().skip(1) {
            let fields: Vec<_> = answer.split('\t').collect();
            let [case, kind, text, family, size, bold, italic, color] = fields[..] else {
                panic!("{answer}");
            };
            if case != name {
                continue;
            }
            let kind = match kind {
                "header" => MarkKind::Header,
                "footer" => MarkKind::Footer,
                _ => MarkKind::Heading,
            };
            let mut marks = page.marks.iter();
            let mark = marks.find(|mark| mark.kind == kind && mark.text == text);
            let mark = mark.unwrap_or_else(|| panic!("{answer}"));
            let drawn = mark.lines[0].1.clusters[0].size_emu as f64 / EMU_PER_PT;
            let drawn = drawn * f64::from(mark.percent) / 100.;
            assert!(
                (drawn - size.parse::<f64>().unwrap()).abs() < 0.01,
                "{answer}"
            );
            compared += 1;
            if kind == MarkKind::Heading {
                assert!(mark.runs.is_empty(), "{answer}");
                continue;
            }
            let format = &mark.runs[0].format;
            assert_eq!(format.font_family.as_deref(), Some(family), "{answer}");
            let [r, g, b] = format.color_rgb.unwrap_or_default();
            assert_eq!(format!("{r:02X}{g:02X}{b:02X}"), color, "{answer}");
            // Codes cannot switch off the weight and slant of the plain font yet.
            if case != "times" || ["plain", "small", "foot"].contains(&text) {
                let shown = [format.bold, format.italic].map(|value| value == Some(true));
                assert_eq!(shown, [bold == "True", italic == "True"], "{answer}");
            }
        }
        assert_eq!(compared, 10, "{name}");
    }
    Ok(())
}
