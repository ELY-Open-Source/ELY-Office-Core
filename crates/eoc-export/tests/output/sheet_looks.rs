use super::sheets::{CONTEXT, settings};
use super::*;
use eoc_export::PageSelection;
use eoc_export::image::{ImageOptions, PageSet};
use eoc_export::sheet::{SheetOptions, SheetOutput, SheetPages};
use eoc_model::{
    BorderLine, CellAddress, CellAlignment, CellDirection, CellFill, CellHorizontal, CellRange,
    CellValue, CellVertical, Condition, ConditionalRule, ConditionalStyle, FillPattern, Format,
    GradientStop, LineStyle, RuleKind, RuleSettings, SheetRule,
};
use eoc_render::DeviceRect;
use eoc_table::edit::{self, BorderEdit, set_value};
use eoc_table::format::Locale;
use eoc_table::grid::GridView;
use eoc_table::print::set_settings;
use eoc_table::workbook::new_workbook;

const WIDTH: u32 = 5 * 64;
const HEIGHT: u32 = 4 * 20 * 3;

fn range(table: ObjectId, rows: u32, columns: u32) -> CellRange {
    CellRange {
        table,
        first_row: 0,
        first_column: 0,
        row_count: rows,
        column_count: columns,
    }
}

fn alignments() -> Vec<CellAlignment> {
    use CellHorizontal::*;
    let base = CellAlignment::default();
    let mut list: Vec<_> = [
        General,
        Left,
        Center,
        Right,
        Fill,
        Justify,
        CenterAcross,
        Distributed,
    ]
    .map(|horizontal| CellAlignment {
        horizontal,
        indent_emu: 9525 * 5,
        ..base
    })
    .to_vec();
    for vertical in [
        CellVertical::Top,
        CellVertical::Center,
        CellVertical::Justify,
        CellVertical::Distributed,
    ] {
        list.push(CellAlignment { vertical, ..base });
    }
    for rotation in [30, -45, 60, 180] {
        list.push(CellAlignment { rotation, ..base });
    }
    list.push(CellAlignment {
        stacked: true,
        horizontal: Center,
        ..base
    });
    list.push(CellAlignment {
        shrink: true,
        ..base
    });
    list
}

fn workbook(rtl: bool) -> (Snapshot, ObjectId) {
    let doc = new_workbook().unwrap();
    let base = doc.snapshot().unwrap();
    let id = base.model().order()[0];
    let state = doc
        .edit(base.version(), |tx| {
            let mut page = settings(4, 5, 100);
            page.paper.height *= 3;
            set_settings(tx, id, page)?;
            let list = alignments();
            for i in 0..20u32 {
                let at = CellAddress {
                    table: id,
                    row: i / 5,
                    column: i % 5,
                };
                let value = match i {
                    3 => CellValue::Number(12.5),
                    7 => CellValue::Boolean(true),
                    i if list.get(i as usize).is_some_and(|a| a.shrink) => {
                        CellValue::Text("ab cd ef gh ij kl".into())
                    }
                    6 => CellValue::Text("ab cd".into()),
                    _ => CellValue::Text("a b c".into()),
                };
                set_value(tx, at, value)?;
            }
            edit::configure(tx, id, |grid| {
                grid.rtl = rtl;
                grid.rows.set_default_size(Some(60 * 9525))?;
                grid.set_direction(3..4, 3..4, CellDirection::BottomToTop)?;
                grid.set_direction(3..4, 4..5, CellDirection::TopToBottom)?;
                for i in 0..20u32 {
                    let (r, c) = (i / 5, i % 5);
                    let alignment = list.get(i as usize).copied().unwrap_or_default();
                    grid.update_look(r..r + 1, c..c + 1, |look| {
                        look.alignment = alignment;
                        look.fill = Some(match i % 4 {
                            0 => CellFill::Pattern {
                                pattern: FillPattern::LightGrid,
                                ink: [200, 220, 200],
                                paper: [250, 250, 200],
                            },
                            1 => CellFill::Linear {
                                angle: 60 * 60_000,
                                stops: vec![
                                    GradientStop {
                                        offset: 0,
                                        rgb: [255; 3],
                                    },
                                    GradientStop {
                                        offset: 100_000,
                                        rgb: [90, 180, 255],
                                    },
                                ],
                            },
                            _ => CellFill::Solid([240, 230, 250 - i as u8]),
                        });
                        if i % 7 == 0 {
                            look.borders.up = Some(BorderLine {
                                width_emu: 9525,
                                style: LineStyle::Solid,
                                rgb: [0, 120, 0],
                            });
                        }
                    })?;
                }
                Ok(())
            })?;
            for (i, style) in [
                LineStyle::Double,
                LineStyle::SlantDashDot,
                LineStyle::Dotted,
                LineStyle::Solid,
            ]
            .into_iter()
            .enumerate()
            {
                let line = Some(BorderLine {
                    width_emu: 9525 * (3 - i as u32 % 3),
                    style,
                    rgb: [i as u8 * 60, 0, 120],
                });
                let range = CellRange {
                    first_row: i as u32,
                    row_count: 1,
                    first_column: i as u32,
                    column_count: 2,
                    ..range(id, 4, 5)
                };
                edit::set_borders(tx, range, BorderEdit::all(line))?;
            }
            // Both surfaces have their own default ink, so a rule gives every cell the same one.
            eoc_table::rules::insert(
                tx,
                SheetRule {
                    origin: None,
                    kind: RuleKind::ConditionalFormat,
                    range: range(id, 4, 5),
                    formulas: vec!["=TRUE".into()],
                    settings: RuleSettings::Conditional(ConditionalRule {
                        condition: Condition::Expression,
                        style: ConditionalStyle {
                            font: Format {
                                color_rgb: Some([0, 0, 90]),
                                ..Default::default()
                            },
                            ..Default::default()
                        },
                        priority: 1,
                        stop_if_true: false,
                    }),
                },
            )?;
            Ok(())
        })
        .unwrap();
    (state, id)
}

#[test]
fn the_grid_and_the_printed_page_draw_the_same_cells() {
    for rtl in [false, true] {
        let (state, id) = workbook(rtl);
        let output =
            SheetOutput::new(&state, id, Locale::EnUs, &CONTEXT, 4, &mut || false).unwrap();
        let mut fonts = fonts();
        let mut view = GridView::new(WIDTH, HEIGHT, 1., 1.).unwrap();
        view.calculation = CONTEXT;
        let area = DeviceRect {
            x: 0,
            y: 0,
            width: WIDTH,
            height: HEIGHT,
        };
        let tile = view
            .layout(&state, id)
            .unwrap()
            .paint(&mut fonts, &style(), area, 1 << 24)
            .unwrap();
        let options = SheetOptions {
            screen: 96,
            style: style(),
            allow_omissions: false,
            values: Default::default(),
        };
        let outputs = [output];
        let all = PageSelection::default();
        let pages = SheetPages::new(&outputs, &mut fonts, &options, &all, &mut || false).unwrap();
        assert_eq!(pages.pages().len(), 1);
        let mut set = PageSet::sheets(pages).unwrap();
        let options = ImageOptions {
            dpi: 96,
            ..Default::default()
        };
        let image = set.image(0, &options, &mut || false).unwrap();
        assert_eq!((image.width, image.height), (WIDTH, HEIGHT));
        let mut inked = 0;
        let mut edges = 0;
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let [r, g, b, _] = tile.pixels().as_chunks::<4>().0[(y * WIDTH + x) as usize];
                let page = pixel(&image, x, y);
                // An origin on another canvas can move a glyph edge by one antialiasing sample.
                let cell = [r, g, b];
                let apart = cell.iter().zip(page).map(|(a, b)| a.abs_diff(*b));
                let apart = apart.max().unwrap();
                assert!(apart <= 40, "rtl={rtl} {x},{y} {:?} {page:?}", [r, g, b]);
                edges += u32::from(apart > 2);
                inked += u32::from(r < 60 && g < 60 && b < 130);
            }
        }
        assert!(inked > 200, "{inked}");
        assert!(edges <= 20, "{edges}");
    }
}
