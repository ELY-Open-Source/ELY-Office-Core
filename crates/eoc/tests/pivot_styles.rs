//! Built-in styles of pivot tables against the cells that Microsoft Excel 16.0.20625 shows.
use std::collections::BTreeMap;

use eoc::model::{
    BorderLine, CellAddress, EMU_PER_LOGICAL_PX, LineStyle, ObjectId, PivotLook, Snapshot, Table,
};
use eoc::table::edit::{self, Axis, Resize};
use eoc::table::workbook;
use eoc::{SaveTarget, Session};
use eoc_io::Result;

const BOOK: &[u8] = include_bytes!("../../../tests/excel/look/pivots.xlsx");
const ANSWERS: &str = include_str!("../../../tests/excel/look/pivots.tsv");

/// More shapes, each shown in nine styles. Cells without any look are left out.
const SHAPES: &[u8] = include_bytes!("../../../tests/excel/look/pivot_looks.xlsx");
const SHOWN: &str = include_str!("../../../tests/excel/look/pivot_looks.tsv");

/// What Excel shows in each cell.
type Looks = BTreeMap<(u32, u32), String>;

fn open(bytes: &[u8]) -> Result<Snapshot> {
    let mut session = Session::default();
    let file = session.open_bytes(bytes)?;
    Ok(session.document(file)?.snapshot()?)
}

fn sheet<'a>(state: &'a Snapshot, name: &str) -> (ObjectId, &'a Table) {
    let id = state.model().sheet_by_name(name).unwrap();
    (id, workbook::table(state.model(), id).unwrap())
}

fn hex([r, g, b]: [u8; 3]) -> String {
    format!("{r:02X}{g:02X}{b:02X}")
}

/// Written as the frozen answers have it: line style, weight and color.
fn drawn(line: Option<BorderLine>) -> String {
    let Some(line) = line else { return "-".into() };
    let kind = match (line.style, line.width_emu / EMU_PER_LOGICAL_PX as u32) {
        (LineStyle::Solid, 1) => "1:2",
        (LineStyle::Solid, 2) => "1:-4138",
        (LineStyle::Solid, 3) => "1:4",
        (LineStyle::Double, 3) => "-4119:4",
        other => panic!("{other:?}"),
    };
    format!("{kind}:{}", hex(line.rgb))
}

#[test]
fn every_cell_of_thirty_pivot_tables_looks_as_in_excel() -> Result<()> {
    let state = open(BOOK)?;
    let mut compared = 0;
    for line in ANSWERS.lines().skip(1) {
        let fields: Vec<_> = line.split('\t').collect();
        let [row, column] = [1, 2].map(|i| fields[i].parse::<u32>().unwrap() - 1);
        let (id, table) = sheet(&state, fields[0]);
        let looks = state.model().table_looks(table);
        let fill = looks.fill(row, column).map_or("-".into(), hex);
        assert_eq!(format!("fill={fill}"), fields[3], "{line}");
        let format = state.model().cell_format(CellAddress {
            table: id,
            row,
            column,
        })?;
        let bold = if format.bold == Some(true) {
            "True"
        } else {
            "False"
        };
        let color = hex(format.color_rgb.unwrap_or_default());
        assert_eq!(format!("font={bold}:{color}"), fields[4], "{line}");
        let here = Some((row, column));
        let left = column.checked_sub(1).map(|column| (row, column));
        let above = row.checked_sub(1).map(|row| (row, column));
        let lines = [
            looks.line(left, here, false),
            looks.line(above, here, true),
            looks.line(here, Some((row + 1, column)), true),
            looks.line(here, Some((row, column + 1)), false),
        ];
        assert_eq!(lines.map(drawn).join(" "), fields[5], "{line}");
        compared += 1;
    }
    assert_eq!(compared, 3531);
    Ok(())
}

/// Three filters in two columns. Excel gives each column a block that is as tall as its filters.
#[test]
fn filters_beside_each_other_look_as_in_excel() -> Result<()> {
    let none = "- - - -";
    let below = "- - 1:2:8ED973 -";
    let above = "- 1:2:8ED973 - -";
    let green = Some("DAF2D0");
    let expected = [
        [
            (green, none),
            (green, none),
            (None, none),
            (green, below),
            (green, below),
        ],
        [
            (green, below),
            (green, below),
            (None, none),
            (None, above),
            (None, above),
        ],
        [
            (None, above),
            (None, above),
            (None, none),
            (None, none),
            (None, none),
        ],
    ];
    for name in ["pages_down_2", "pages_over_2"] {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/pivots/");
        let state = open(&std::fs::read(format!("{folder}{name}.xlsx")).unwrap())?;
        let (_, table) = sheet(&state, "Report");
        let mut look = table.pivot_looks()[0].clone();
        assert_eq!(look.page_columns, [2, 1], "{name}");
        look.style = "PivotStyleLight21".into();
        let mut table = table.clone();
        table.set_pivot_looks(vec![look]).unwrap();
        let looks = state.model().table_looks(&table);
        for (row, cells) in (4..).zip(expected) {
            for (column, (fill, lines)) in (0_u32..).zip(cells) {
                let here = Some((row, column));
                let left = column.checked_sub(1).map(|column| (row, column));
                let shown = [
                    looks.line(left, here, false),
                    looks.line(Some((row - 1, column)), here, true),
                    looks.line(here, Some((row + 1, column)), true),
                    looks.line(here, Some((row, column + 1)), false),
                ];
                assert_eq!(shown.map(drawn).join(" "), lines, "{name} {row} {column}");
                let shown = looks.fill(row, column).map(hex);
                assert_eq!(shown.as_deref(), fill, "{name} {row} {column}");
            }
        }
    }
    Ok(())
}

#[test]
fn fourteen_shapes_look_as_in_excel_in_nine_styles() -> Result<()> {
    let state = open(SHAPES)?;
    let mut answers: BTreeMap<_, Looks> = BTreeMap::new();
    for line in SHOWN.lines().skip(1) {
        let mut fields = line.splitn(4, '\t');
        let [sheet, style, at, look] = [(); 4].map(|()| fields.next().unwrap());
        let (row, column) = at.split_once(',').unwrap();
        let at = [row, column].map(|part| part.parse::<u32>().unwrap() - 1);
        let cells = answers.entry((sheet, style)).or_default();
        cells.insert((at[0], at[1]), look.to_uppercase());
    }
    assert_eq!(answers.len(), 14 * 9);
    let (mut compared, mut wrong) = (0, Vec::new());
    for ((name, style), cells) in answers {
        let (_, table) = sheet(&state, name);
        let mut table = table.clone();
        let mut look = table.pivot_looks()[0].clone();
        look.style = style.into();
        let (rows, columns) = look.rows_and_columns();
        table.set_pivot_looks(vec![look]).unwrap();
        let looks = state.model().table_looks(&table);
        for row in rows.start - 1..rows.end + 1 {
            for column in columns.start - 1..columns.end + 1 {
                let here = Some((row, column));
                let left = column.checked_sub(1).map(|column| (row, column));
                let above = row.checked_sub(1).map(|row| (row, column));
                let font = looks.format(row, column);
                let lines = [
                    looks.line(left, here, false),
                    looks.line(above, here, true),
                    looks.line(here, Some((row + 1, column)), true),
                    looks.line(here, Some((row, column + 1)), false),
                ];
                let own = [
                    looks.fill(row, column).map_or("-".into(), hex),
                    u8::from(font.bold == Some(true)).to_string(),
                    hex(font.color_rgb.unwrap_or_default()),
                ];
                let own = [own.join("\t"), lines.map(drawn).join("\t")].join("\t");
                let plain = "-\t0\t000000\t-\t-\t-\t-";
                let excel = cells.get(&(row, column)).map_or(plain, String::as_str);
                compared += 1;
                if own != excel {
                    wrong.push(format!("{name} {style} {row},{column}: {own} | {excel}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
    assert_eq!(compared, 9144);
    Ok(())
}

#[test]
fn a_pivot_look_moves_with_its_report_and_survives_saving() -> Result<()> {
    let mut session = Session::default();
    let file = session.open_bytes(BOOK)?;
    let doc = session.document(file)?;
    let first = doc.snapshot()?;
    let looks = |state: &Snapshot| -> Vec<PivotLook> {
        let (_, table) = sheet(state, "page");
        table.pivot_looks().to_vec()
    };
    let before = looks(&first);
    assert_eq!(before.len(), 1);
    assert_eq!((before[0].first, before[0].page_rows), ((4, 1), 1));
    let saved = session.encode(&first, SaveTarget::NewFile)?;
    assert_eq!(looks(&open(&saved)?), before);
    let (id, _) = sheet(&first, "page");
    let moved = doc.edit(first.version(), |tx| {
        edit::resize(tx, id, Axis::Rows, 0, 3, Resize::Insert)
    })?;
    let after = looks(&moved);
    assert_eq!(after[0].first, (7, 1));
    assert_eq!(after[0].rows, before[0].rows);
    let (_, table) = sheet(&moved, "page");
    let shown = moved.model().table_looks(table);
    assert!(shown.fill(4, 1).is_none() && shown.fill(5, 1).is_some());
    Ok(())
}

#[test]
fn a_refreshed_report_has_the_shape_that_excel_stored() -> Result<()> {
    let mut session = Session::default();
    let file = session.open_bytes(BOOK)?;
    let doc = session.document(file)?;
    let first = doc.snapshot()?;
    let (data, _) = sheet(&first, "Data");
    // An amount only changes values, so every report keeps its rows and columns.
    let changed = doc.edit(first.version(), |tx| {
        let at = CellAddress {
            table: data,
            row: 1,
            column: 5,
        };
        edit::set_value(tx, at, eoc::model::CellValue::Number(1000.))
    })?;
    let mut compared = 0;
    let mut state = changed;
    let names: Vec<_> = first.model().order().to_vec();
    for id in names {
        let table = workbook::table(first.model(), id).unwrap();
        let Some(anchor) = table.pivots().first().map(|pivot| pivot.layout.anchor) else {
            continue;
        };
        let fresh = eoc::table::pivot::refresh(doc, &state, anchor).unwrap();
        let after = workbook::table(fresh.model(), id).unwrap();
        let name = &first.model().sheet(id).unwrap().name;
        assert_eq!(after.pivot_looks(), table.pivot_looks(), "{name}");
        state = fresh;
        compared += 1;
    }
    assert!(compared > 20, "{compared}");
    Ok(())
}
