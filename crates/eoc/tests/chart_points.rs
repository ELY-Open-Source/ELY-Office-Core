//! Colors of single points when the cells of their chart are deleted, moved or sorted, as Excel shows them.
use eoc::model::{
    CellAddress, CellRange, CellValue, Chart, ChartColor, ChartFill, ChartKind, ModelError,
    ObjectId, SheetGraphic, Snapshot, Theme,
};
use eoc::table::edit::{
    self,
    Axis::Rows,
    Resize::{Delete, Insert},
};
use eoc::table::{remap, workbook};
use eoc_io::{Package, Result};

const EXCEL: &str = include_str!("../../../tests/fixtures/chart_points/excel.tsv");

fn file(name: &str) -> &'static [u8] {
    match name {
        "pie-follow" => include_bytes!("../../../tests/fixtures/chart_points/pie-follow.xlsx"),
        "pie-stay" => include_bytes!("../../../tests/fixtures/chart_points/pie-stay.xlsx"),
        "column-follow" => {
            include_bytes!("../../../tests/fixtures/chart_points/column-follow.xlsx")
        }
        "column-stay" => include_bytes!("../../../tests/fixtures/chart_points/column-stay.xlsx"),
        other => panic!("{other}"),
    }
}

fn change(
    package: &(Package, eoc::model::Document),
    case: &str,
) -> std::result::Result<Snapshot, ModelError> {
    let state = package.1.snapshot()?;
    let table = state.model().order()[0];
    let area = |rows: std::ops::Range<u32>| CellRange {
        table,
        first_row: rows.start,
        first_column: 0,
        row_count: rows.end - rows.start,
        column_count: 2,
    };
    package.1.edit(state.version(), |tx| match case {
        "none" => Ok(()),
        "delete-3" => edit::resize(tx, table, Rows, 2, 1, Delete),
        "delete-2" => edit::resize(tx, table, Rows, 1, 1, Delete),
        "delete-3-4" => edit::resize(tx, table, Rows, 2, 2, Delete),
        "insert-4" => edit::resize(tx, table, Rows, 3, 1, Insert),
        "move-3-out" => {
            let (row, column) = (11, 0);
            remap::move_range(tx, area(2..3), CellAddress { table, row, column })
        }
        "sort" => {
            let descending = true;
            let key = remap::SortKey {
                column: 1,
                descending,
            };
            remap::sort_rows(tx, area(1..5), &[key])
        }
        other => panic!("{other}"),
    })
}

fn chart(state: &Snapshot, id: ObjectId) -> (Chart, Theme) {
    let drawings = workbook::table(state.model(), id).unwrap().drawings();
    let [drawing] = drawings else {
        panic!("{drawings:?}")
    };
    let SheetGraphic::Chart(chart) = &drawing.graphic else {
        panic!("{drawing:?}")
    };
    let own = drawing.theme.as_ref().map(|own| &own.theme);
    let theme = own.or(state.model().theme()).expect("a theme");
    (chart.clone(), theme.clone())
}

/// Each value with the color of its point, in the words of the script.
fn shown(state: &Snapshot) -> String {
    let id = state.model().order()[0];
    let (chart, theme) = chart(state, id);
    let series = &chart.series[0];
    let cells = workbook::table(state.model(), id).unwrap();
    let area = series.values.unwrap();
    let points = (0..area.row_count).map(|point| {
        let value = match cells.value(area.first_row + point, 1) {
            CellValue::Number(value) => value.to_string(),
            _ => String::new(),
        };
        let own = series.look.points.get(&point);
        let fill = own.and_then(|own| own.shape.fill.clone());
        let fill = fill.unwrap_or_else(|| match series.kind {
            ChartKind::Pie => ChartFill::Solid(ChartColor::automatic(point as usize)),
            _ => series.look.shape.fill.clone().unwrap(),
        });
        let ChartFill::Solid(color) = fill else {
            panic!("{fill:?}")
        };
        let [r, g, b, _] = color.resolve(Some(&theme)).unwrap();
        format!("{value}={r:02x}{g:02x}{b:02x}")
    });
    points.collect::<Vec<_>>().join(" ")
}

#[test]
fn colors_of_points_go_with_their_cells_only_where_the_workbook_says_so() -> Result<()> {
    assert_eq!(EXCEL.lines().count(), 28);
    for line in EXCEL.lines() {
        let [name, case, wanted] = line.split('\t').collect::<Vec<_>>()[..] else {
            panic!("{line}")
        };
        let opened = Package::open(file(name))?;
        let next = change(&opened, case)?;
        assert_eq!(shown(&next), wanted, "{name} {case}");
        let saved = Package::open(&opened.0.encode(&next)?)?.1.snapshot()?;
        assert_eq!(shown(&saved), wanted, "{name} {case} stored");
    }
    Ok(())
}
