//! Places of turned texts, upright letters and wrapped lines against the page that Microsoft Excel 16.0.20625 prints.
use eoc::model::{
    CellAddress, CellAlignment, CellDirection, CellHorizontal, CellReading, CellValue,
    CellVertical, EMU_PER_PT,
};
use eoc::table::edit;
use eoc::table::format::ValueKind;
use eoc::table::grid::{GridView, LinePlace, Margins, TextFrame, Turns, place};
use eoc::text::{Fonts, LineBox, Paragraph, TextStyle};
use eoc_io::{Conformance, DocumentApp};

const PLACES: &str = include_str!("../../../tests/excel/look/turned_place.tsv");
const JUSTIFIED: &str = include_str!("../../../tests/excel/look/justify.tsv");
const UNIT: i64 = 914_400 / 600;

/// Lines with the widths that Arial has at 10 points on a printer with 600 dpi.
fn lines(text: &str) -> Vec<LineBox> {
    let mut fonts = Fonts::default();
    let data = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
    fonts.add_embedded(data.as_slice().into()).unwrap();
    let style = TextStyle {
        families: vec!["EOC-Latn".into()],
        ..TextStyle::default()
    };
    let paragraph = Paragraph::new(EMU_PER_PT * 1000, style.size_emu);
    let layout = fonts.layout(text, &style, &[], &paragraph).unwrap();
    let mut lines = layout.lines;
    for (line, text) in lines.iter_mut().zip(text.split('\n')) {
        let wide = text.chars().filter(|&letter| letter == 'T').count() as i64;
        line.advance = (51 * wide + 46 * (text.len() as i64 - wide)) * UNIT;
    }
    lines
}

fn upright(text: &str) -> String {
    let columns = text.split('\n').map(|column| {
        let letters: Vec<_> = column.chars().map(String::from).collect();
        letters.join("\n")
    });
    columns.collect::<Vec<_>>().join("\n\n")
}

#[test]
fn turned_lines_and_upright_letters_stand_where_excel_puts_them() {
    let mut wrong = Vec::new();
    for answer in PLACES.lines().skip(1) {
        let fields: Vec<_> = answer.split('\t').collect();
        let number = |index: usize| fields[index].parse::<i64>().unwrap();
        let text = match fields[0] {
            "text" => "T12345",
            "number" => "12345",
            _ => "T12345\nend",
        };
        let turn = number(1);
        let alignment = CellAlignment {
            horizontal: match number(2) {
                1 => CellHorizontal::General,
                -4131 => CellHorizontal::Left,
                -4108 => CellHorizontal::Center,
                -4152 => CellHorizontal::Right,
                -4130 => CellHorizontal::Justify,
                -4117 => CellHorizontal::Distributed,
                _ => CellHorizontal::Fill,
            },
            vertical: match number(3) {
                -4160 => CellVertical::Top,
                -4108 => CellVertical::Center,
                -4107 => CellVertical::Bottom,
                -4130 => CellVertical::Justify,
                _ => CellVertical::Distributed,
            },
            rotation: if turn.abs() < 90 { turn as i16 } else { 0 },
            stacked: turn == -4166,
            ..CellAlignment::default()
        };
        // A filled cell repeats its text along the row, whatever its turn.
        if alignment.horizontal == CellHorizontal::Fill {
            continue;
        }
        let direction = match turn {
            90 => Some(CellDirection::BottomToTop),
            -90 => Some(CellDirection::TopToBottom),
            _ => None,
        };
        // A digit of this font is 46 units wide, so a quarter of it has 12.
        let units = |count: i64| count * UNIT;
        let frame = TextFrame {
            size: [number(4), number(5)].map(units),
            reading: CellReading::new(direction, None),
            kind: ValueKind::Text,
            right: false,
            alignment,
            lead: 0,
            margins: Margins {
                left: units(20),
                right: units(12),
                center: units(8),
                indent: 0,
                turns: Turns {
                    along: [20, 5].map(units),
                    beside: units(18),
                    aside: [2, 1, 5].map(units),
                    upright: [20, 9].map(units),
                    leaning: units(4),
                },
            },
            line: Some(LinePlace {
                bottom: units(21),
                top: units(85),
                middle: units(34),
                pitch: units(103),
                rise: units(78),
                fall: units(18),
                tall: units(93),
                last: units(18),
            }),
        };
        let shown = if alignment.stacked {
            upright(text)
        } else {
            text.to_owned()
        };
        let mut lines = lines(&shown);
        let placed = place(&frame, &mut lines, &shown).lines;
        let ends: Vec<_> = if alignment.stacked {
            let first = text.find('\n').unwrap_or(text.len());
            let all = placed.len();
            let mut ends = vec![0, first - 1];
            ends.extend([first, all - 1].into_iter().filter(|_| first < all));
            ends
        } else {
            (0..placed.len()).collect()
        };
        let excel: Vec<_> = fields[6].split(' ').collect();
        assert_eq!(excel.len(), ends.len(), "{answer}");
        let near = ends.iter().zip(&excel).all(|(&index, excel)| {
            let (x, y) = excel.split_once('/').unwrap();
            let [x, y] = [x, y].map(|v| v.parse::<i64>().unwrap());
            let (_, [own_x, own_y]) = placed[index];
            (own_x / UNIT - x).abs() <= 5 && (own_y / UNIT - y).abs() <= 5
        });
        if !near {
            let own: Vec<_> = ends
                .iter()
                .map(|&index| placed[index].1.map(|v| v / UNIT))
                .collect();
            wrong.push(format!("{answer} {own:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn wrapped_lines_stand_and_spread_as_in_excel() {
    let units = |count: i64| count * UNIT;
    let mut compared = 0;
    for answer in JUSTIFIED.lines().filter(|line| line.starts_with("Arial")) {
        let fields: Vec<_> = answer.split('\t').collect();
        let excel: Vec<i64> = fields[5].split(' ').map(|y| y.parse().unwrap()).collect();
        let alignment = CellAlignment {
            vertical: match fields[3] {
                "-4160" => CellVertical::Top,
                "-4108" => CellVertical::Center,
                "-4107" => CellVertical::Bottom,
                "-4130" => CellVertical::Justify,
                _ => CellVertical::Distributed,
            },
            ..CellAlignment::default()
        };
        let frame = TextFrame {
            size: [600, fields[4].parse().unwrap()].map(units),
            reading: None,
            kind: ValueKind::Text,
            right: false,
            alignment,
            lead: 0,
            margins: Margins::plain(&alignment),
            line: Some(LinePlace {
                bottom: units(25),
                top: units(85),
                middle: units(33),
                pitch: units(103),
                last: units(18),
                rise: units(78),
                fall: units(18),
                tall: units(93),
            }),
        };
        let text = vec!["a"; excel.len()].join("\n");
        let placed = place(&frame, &mut lines(&text), &text).lines;
        assert_eq!(placed.len(), excel.len());
        for ((_, [_, y]), excel) in placed.iter().zip(&excel) {
            assert!((y / UNIT - excel).abs() <= 2, "{answer} {}", y / UNIT);
        }
        compared += 1;
    }
    assert_eq!(compared, 20);
}

#[test]
fn spaces_at_the_end_of_a_wrapped_line_do_not_count() -> eoc_io::Result<()> {
    let mut session = eoc::Session::default();
    let file = session.create(DocumentApp::Table.ooxml(Conformance::Transitional))?;
    let doc = session.document(file)?;
    let id = doc.snapshot()?.model().order()[0];
    let state = doc.edit(doc.snapshot()?.version(), |tx| {
        let at = CellAddress {
            table: id,
            row: 0,
            column: 0,
        };
        edit::set_value(tx, at, CellValue::Text("aaaaaa bbbbbb cccc  ".into()))?;
        edit::configure(tx, id, |grid| {
            grid.set_wrap(0..1, 0..1, true)?;
            grid.update_look(0..1, 0..1, |look| {
                look.alignment.horizontal = CellHorizontal::Right;
            })
        })
    })?;
    let mut fonts = Fonts::default();
    let data = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
    fonts.add_embedded(data.as_slice().into()).unwrap();
    let style = TextStyle {
        families: vec!["EOC-Latn".into()],
        ..TextStyle::default()
    };
    let layout = GridView::new(400, 400, 1., 1.).unwrap();
    let layout = layout.layout(&state, id).unwrap();
    let placed = layout.placed_text(0, &mut fonts, &style).unwrap().unwrap();
    let text = &placed.text.value.text;
    let ends: Vec<_> = placed
        .lines
        .iter()
        .map(|&(index, at)| {
            let clusters = placed.text.layout.lines[index].clusters.iter();
            let letters = clusters.filter(|c| !text[c.bytes.clone()].trim().is_empty());
            let end = letters.map(|c| c.start + c.advance).max().unwrap();
            at.x + end as f64 * placed.scale
        })
        .collect();
    assert!(ends.len() > 1, "{ends:?}");
    assert!(
        ends.iter().all(|end| (end - ends[0]).abs() < 0.1),
        "{ends:?}"
    );
    Ok(())
}
