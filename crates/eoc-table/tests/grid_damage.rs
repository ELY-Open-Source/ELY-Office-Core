use eoc_model::{
    Cell, CellAddress, CellRange, CellValue, Condition, ConditionalRule, ConditionalStyle,
    Document, Format, ModelError, Object, ObjectId, RuleOperator, SheetRule, Snapshot, Style,
    Transaction,
};
use eoc_render::{DeviceRect, EMU_PER_LOGICAL_PX, Point};
use eoc_table::calculation::{Calculator, Command};
use eoc_table::edit::{self, set_value};
use eoc_table::eval::Context;
use eoc_table::grid::{GridView, Selection};
use eoc_table::workbook::{new_workbook, table};
use eoc_text::{Fonts, TextStyle};

const WIDTH: u32 = 640;
const HEIGHT: u32 = 200;
const AREA: DeviceRect = DeviceRect {
    x: 0,
    y: 0,
    width: WIDTH,
    height: HEIGHT,
};
const LIMIT: usize = (WIDTH * HEIGHT * 4) as usize;
const CONTEXT: Context = Context {
    now: 46_000.,
    seed: 1,
    cell_limit: 1 << 16,
};

fn cell(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

struct Screen {
    fonts: Fonts,
    style: TextStyle,
    /// Whether the last two pictures differ at all.
    moved: bool,
}

impl Screen {
    fn new() -> Self {
        let mut fonts = Fonts::default();
        let font = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
        fonts.add_embedded(font.as_slice().into()).unwrap();
        let style = TextStyle {
            families: vec!["EOC-Latn".into()],
            size_emu: 11 * EMU_PER_LOGICAL_PX,
            ..TextStyle::default()
        };
        Self {
            fonts,
            style,
            moved: false,
        }
    }

    /// Repaints the listed cells into the old picture and requires the picture of a full repaint.
    /// Returns the listed addresses, or `None` when everything has to be painted.
    fn check(
        &mut self,
        (old, old_view): (&Snapshot, &GridView),
        (new, new_view): (&Snapshot, &GridView),
        sheet: ObjectId,
    ) -> Option<Vec<(u32, u32)>> {
        let before = old_view.layout(old, sheet).unwrap();
        let after = new_view.layout(new, sheet).unwrap();
        let mut paint = |layout: &eoc_table::grid::GridLayout<'_>, area| {
            let tile = layout.paint(&mut self.fonts, &self.style, area, LIMIT);
            tile.unwrap().pixels().to_vec()
        };
        let changed = after.changed_since(&before).unwrap()?;
        let mut shown = paint(&before, AREA);
        let whole = paint(&after, AREA);
        let moved = shown != whole;
        for &index in &changed {
            let clip = after.visible()[index].clip;
            let part = paint(&after, clip);
            for (y, row) in part.chunks_exact(clip.width as usize * 4).enumerate() {
                let start = ((clip.y as usize + y) * WIDTH as usize + clip.x as usize) * 4;
                shown[start..start + row.len()].copy_from_slice(row);
            }
        }
        assert!(shown == whole, "{changed:?}");
        self.moved = moved;
        let at = |&index: &usize| after.visible()[index].address;
        Some(changed.iter().map(at).map(|a| (a.row, a.column)).collect())
    }
}

fn sheet() -> (Document, ObjectId, Calculator) {
    let doc = new_workbook().unwrap();
    let first = doc.snapshot().unwrap();
    let id = first.model().order()[0];
    doc.edit(first.version(), |tx| {
        for row in 0..8 {
            set_value(tx, cell(id, row, 0), CellValue::Number(f64::from(row)))?;
            set_value(tx, cell(id, row, 1), CellValue::Text(format!("EOC {row}")))?;
        }
        set_value(tx, cell(id, 1, 3), CellValue::Formula("=A2*2".into()))?;
        set_value(tx, cell(id, 2, 3), CellValue::Formula("=A3*2".into()))?;
        set_value(tx, cell(id, 60, 3), CellValue::Formula("=A2".into()))?;
        edit::configure(tx, id, |grid| grid.freeze(1, 1))
    })
    .unwrap();
    let mut calculator = Calculator::default();
    calculate(&doc, &mut calculator);
    (doc, id, calculator)
}

fn calculate(doc: &Document, calculator: &mut Calculator) -> Snapshot {
    let version = doc.snapshot().unwrap().version();
    let report = calculator.calculate(doc, version, Command::Edit, CONTEXT);
    assert!(report.unwrap().failures.is_empty());
    doc.snapshot().unwrap()
}

fn change(
    doc: &Document,
    apply: impl FnOnce(&mut Transaction<'_>) -> Result<(), ModelError>,
) -> (Snapshot, Snapshot) {
    let old = doc.snapshot().unwrap();
    let new = doc.edit(old.version(), apply).unwrap();
    (old, new)
}

#[test]
fn typing_into_one_cell_lists_that_cell_and_the_results_it_changes() {
    let mut screen = Screen::new();
    let view = GridView::new(WIDTH, HEIGHT, 1., 1.).unwrap();
    let (doc, id, mut calculator) = sheet();
    let mut check = |old: &Snapshot, new: &Snapshot| {
        let changed = screen.check((old, &view), (new, &view), id);
        // Here every listed cell also looks different.
        assert_eq!(
            screen.moved,
            changed.as_ref().is_some_and(|c| !c.is_empty())
        );
        changed
    };
    let (old, new) = change(&doc, |tx| {
        set_value(tx, cell(id, 4, 1), CellValue::Text("EO".into()))
    });
    assert_eq!(check(&old, &new), Some(vec![(4, 1)]));
    assert_eq!(check(&new, &new), Some(vec![]));
    let undone = doc.undo(new.version()).unwrap();
    assert_eq!(check(&new, &undone), Some(vec![(4, 1)]));

    let (old, new) = change(&doc, |tx| {
        set_value(tx, cell(id, 1, 0), CellValue::Number(9.))
    });
    let typed = check(&old, &new).unwrap();
    assert!(typed.contains(&(1, 0)) && typed.iter().all(|at| [(1, 0), (1, 3)].contains(at)));
    let done = calculate(&doc, &mut calculator);
    assert_eq!(check(&old, &done), Some(vec![(1, 0), (1, 3)]));

    // A cell outside the view changes nothing in it.
    let (old, new) = change(&doc, |tx| {
        set_value(tx, cell(id, 900, 9), CellValue::Text("E".into()))
    });
    assert_eq!(check(&old, &new), Some(vec![]));
}

#[test]
fn formats_and_rules_list_every_cell_whose_look_they_change() {
    let mut screen = Screen::new();
    let view = GridView::new(WIDTH, HEIGHT, 1., 1.).unwrap();
    let (doc, id, _) = sheet();
    let mut check = |old: &Snapshot, new: &Snapshot| {
        let changed = screen.check((old, &view), (new, &view), id);
        (changed, screen.moved)
    };
    let (old, new) = change(&doc, |tx| {
        edit::set_number_format(tx, cell(id, 5, 0), Some("0.00".into()))
    });
    assert_eq!(check(&old, &new), (Some(vec![(5, 0)]), true));
    let (old, new) = change(&doc, |tx| {
        edit::configure(tx, id, |grid| grid.set_bold(3..4, 0..2, true))
    });
    // The only test font has no bold face, and the text fits its line either way.
    assert_eq!(check(&old, &new).0, Some(vec![(3, 0), (3, 1)]));
    let (old, new) = change(&doc, |tx| {
        edit::configure(tx, id, |grid| grid.set_wrap(6..7, 1..2, true))
    });
    assert_eq!(check(&old, &new).0, Some(vec![(6, 1)]));

    // Row 7 turns red when the number in A8 passes the limit.
    let rule = SheetRule::conditional(
        CellRange {
            table: id,
            first_row: 0,
            first_column: 0,
            row_count: 8,
            column_count: 1,
        },
        ConditionalRule {
            condition: Condition::CellIs(RuleOperator::GreaterThan),
            priority: 1,
            style: ConditionalStyle {
                fill: Some([255, 0, 0].into()),
                font: Format::default(),
                ..ConditionalStyle::default()
            },
            stop_if_true: false,
        },
        vec!["=$B$20".into()],
    );
    let (old, new) = change(&doc, |tx| {
        set_value(tx, cell(id, 19, 1), CellValue::Number(6.))?;
        let mut rules = table(tx.model(), id)?.annotations().clone();
        rules.rules.push(rule);
        edit::set_annotations(tx, id, rules)
    });
    assert_eq!(check(&old, &new), (Some(vec![(7, 0)]), true));
    // The limit itself is below the view, yet it decides how four visible cells look.
    let (old, new) = change(&doc, |tx| {
        set_value(tx, cell(id, 19, 1), CellValue::Number(2.))
    });
    assert_eq!(
        check(&old, &new),
        (Some(vec![(3, 0), (4, 0), (5, 0), (6, 0)]), true)
    );
}

#[test]
fn shared_styles_and_moved_cells_repaint_the_whole_view() {
    let mut screen = Screen::new();
    let view = GridView::new(WIDTH, HEIGHT, 1., 1.).unwrap();
    let (doc, id, _) = sheet();
    let bold = Style {
        format: Format {
            bold: Some(true),
            ..Format::default()
        },
        ..Style::default()
    };
    let mut style = None;
    let (old, new) = change(&doc, |tx| {
        style = Some(tx.insert_style(Style::default())?);
        Ok(())
    });
    assert_eq!(screen.check((&old, &view), (&new, &view), id), None);
    // A cell that takes an existing style is still a single cell.
    let (old, new) = change(&doc, |tx| {
        let mut sheet = table(tx.model(), id)?.clone();
        let text = Cell {
            text: "EOC 2".into(),
            style,
            ..Cell::default()
        };
        sheet.set(2, 1, text).unwrap();
        tx.replace(id, Object::Table(sheet))
    });
    assert_eq!(
        screen.check((&old, &view), (&new, &view), id),
        Some(vec![(2, 1)])
    );
    let (old, new) = change(&doc, |tx| tx.update_style(style.unwrap(), bold));
    assert_eq!(screen.check((&old, &view), (&new, &view), id), None);
    let (old, new) = change(&doc, |tx| tx.set_style(id, style));
    assert_eq!(screen.check((&old, &view), (&new, &view), id), None);
    let (old, new) = change(&doc, |tx| {
        let wide = Some(90 * EMU_PER_LOGICAL_PX as u64);
        edit::configure(tx, id, |grid| grid.columns.set_size(1..2, wide))
    });
    assert_eq!(screen.check((&old, &view), (&new, &view), id), None);
    let range = CellRange {
        table: id,
        first_row: 4,
        first_column: 4,
        row_count: 2,
        column_count: 2,
    };
    let (old, new) = change(&doc, |tx| edit::merge(tx, range));
    assert_eq!(screen.check((&old, &view), (&new, &view), id), None);
}

#[test]
fn a_moved_selection_lists_both_places_and_another_view_lists_nothing() {
    let mut screen = Screen::new();
    let (doc, id, _) = sheet();
    let now = doc.snapshot().unwrap();
    let grid = table(now.model(), id).unwrap();
    let at = |place: (u32, u32)| {
        let mut view = GridView::new(WIDTH, HEIGHT, 1., 1.).unwrap();
        view.selection = Some(Selection::new(grid, place, place).unwrap());
        view
    };
    let (first, second) = (at((1, 1)), at((3, 2)));
    assert_eq!(
        screen.check((&now, &first), (&now, &second), id),
        Some(vec![(1, 1), (3, 2)])
    );
    let mut scrolled = first.clone();
    scrolled.scroll = Point {
        x: 0.,
        y: (40 * EMU_PER_LOGICAL_PX) as f64,
    };
    let zoomed = GridView::new(WIDTH, HEIGHT, 1.5, 1.).unwrap();
    for other in [scrolled, zoomed] {
        assert_eq!(screen.check((&now, &first), (&now, &other), id), None);
    }
}
