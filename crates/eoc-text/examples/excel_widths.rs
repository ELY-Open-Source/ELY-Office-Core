//! Compares the widths of letters on printed pages with Excel's, for the fonts of this computer.
use std::collections::BTreeMap;
use std::num::NonZeroU16;

use eoc_text::{Fonts, OfficeApp, OfficeFonts, Paragraph, TextStyle};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let paths: Vec<_> = std::env::args().skip(1).collect();
    if paths.is_empty() {
        return Err("usage: excel_widths <glyphs.tsv or glyph_scales.tsv>...".into());
    }
    let mut fonts = Fonts::default();
    fonts.discover_system();
    fonts.follow_office(OfficeFonts::new(OfficeApp::Excel, None));
    for path in paths {
        let data = std::fs::read_to_string(&path)?;
        let mut lines = data.lines();
        let heads: Vec<_> = lines.next().ok_or("empty file")?.split('\t').collect();
        let mut counts = BTreeMap::<&str, [u32; 2]>::new();
        for line in lines {
            let row: BTreeMap<_, _> = heads.iter().copied().zip(line.split('\t')).collect();
            let cell = |head: &str| row.get(head).copied().ok_or("a column is missing");
            let percent: u16 = row.get("scale").map_or(Ok(100), |value| value.parse())?;
            let code = cell("character")?.trim_start_matches("U+");
            let letter = char::from_u32(u32::from_str_radix(code, 16)?).ok_or("no character")?;
            let style = TextStyle {
                families: vec![cell("font")?.to_owned()],
                size_emu: (cell("size")?.parse::<f64>()? * 12_700.0) as i64,
                ..TextStyle::default()
            };
            let mut page = Paragraph::new(i64::from(i32::MAX), 200_000);
            page.print_percent = NonZeroU16::new(percent);
            let layout = fonts
                .layout(&letter.to_string(), &style, &[], &page)
                .map_err(|error| format!("{error:?}"))?;
            let line = layout.lines.first().ok_or("no line")?;
            let width = (line.advance as f64 * f64::from(percent) / 152_400.0).round() as u32;
            let excel: u32 = cell("width")?.parse()?;
            let count = counts.entry(cell("font")?).or_default();
            count[0] += 1;
            count[1] += u32::from(width == excel);
            if width != excel {
                println!("{percent}%\t{}\teoc {width}", described(&row));
            }
        }
        for (font, [all, same]) in counts {
            println!("== {path} {font}: {same} of {all} as in Excel");
        }
    }
    Ok(())
}

fn described(row: &BTreeMap<&str, &str>) -> String {
    let heads = ["font", "size", "character", "advance", "width", "hdmx"];
    heads.map(|head| row[head]).join(" ")
}
