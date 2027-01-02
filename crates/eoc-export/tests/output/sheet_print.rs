use super::sheets::{CONTEXT, settings};
use super::*;
use eoc_export::PageSelection;
use eoc_export::image::{ImageOptions, PageError, PageSet};
use eoc_export::sheet::{BannerValues, SheetError, SheetOptions, SheetOutput, SheetPages};
use eoc_model::{
    Banner, BannerItem, BannerRun, BannerStyle, CellAddress, CellFill, CellValue, Format, Location,
    PageBanners, SheetBanners, SheetPrintSettings, Underline,
};
use eoc_table::edit::{self, set_value};
use eoc_table::format::Locale;
use eoc_table::grid::{DEFAULT_COLUMN_WIDTH as W, DEFAULT_ROW_HEIGHT as H};
use eoc_table::print::set_settings;
use eoc_table::workbook::{add_sheet, new_workbook};

fn run(item: BannerItem) -> BannerRun {
    BannerRun {
        style: BannerStyle::default(),
        item,
    }
}

fn text(value: &str) -> BannerRun {
    run(BannerItem::Text(value.into()))
}

fn banner(left: Vec<BannerRun>, center: Vec<BannerRun>, right: Vec<BannerRun>) -> Banner {
    Banner {
        sections: [left, center, right],
    }
}

fn outputs(state: &Snapshot) -> Vec<SheetOutput> {
    let sheets = state.model().order().to_vec();
    sheets
        .into_iter()
        .map(|id| SheetOutput::new(state, id, Locale::EnUs, &CONTEXT, 64, &mut || false).unwrap())
        .collect()
}

fn options(values: BannerValues) -> SheetOptions {
    SheetOptions {
        screen: 96,
        style: style(),
        allow_omissions: false,
        values,
    }
}

fn values() -> BannerValues {
    BannerValues {
        now: Some(45_000.75),
        file: Some("Budget.xlsx".into()),
        folder: Some("C:\\Data\\".into()),
    }
}

/// Two worksheets with three pages each.
fn workbook(change: impl Fn(&mut SheetPrintSettings)) -> Snapshot {
    let doc = new_workbook().unwrap();
    let base = doc.snapshot().unwrap();
    let first = base.model().order()[0];
    doc.edit(base.version(), |tx| {
        let second = add_sheet(tx, "Second")?;
        for id in [first, second] {
            for row in 0..6 {
                let at = CellAddress {
                    table: id,
                    row,
                    column: 0,
                };
                set_value(tx, at, CellValue::Number(f64::from(row)))?;
            }
            let mut page = settings(6, 1, 100);
            page.paper.height = 6 * H;
            page.margins = [2 * H, W / 2, 2 * H, W / 2];
            page.banners.margins = [H / 4, H / 4];
            change(&mut page);
            set_settings(tx, id, page)?;
        }
        Ok(())
    })
    .unwrap()
}

fn marks(pages: &SheetPages<'_>) -> Vec<Vec<String>> {
    pages
        .pages()
        .iter()
        .map(|page| page.marks.iter().map(|mark| mark.text.clone()).collect())
        .collect()
}

#[test]
fn fields_use_the_callers_values_and_pages_count_through_the_output() {
    use BannerItem::*;
    let state = workbook(|page| {
        page.banners = SheetBanners {
            odd: PageBanners {
                header: banner(
                    vec![run(File), text(" & "), run(Folder)],
                    vec![run(Sheet)],
                    vec![run(Date), text("\n"), run(Time)],
                ),
                footer: banner(vec![], vec![run(Page(0)), text("/"), run(Pages)], vec![]),
            },
            even: Some(PageBanners {
                header: Banner::default(),
                footer: banner(vec![run(Page(10))], vec![], vec![]),
            }),
            ..page.banners.clone()
        };
    });
    let outputs = outputs(&state);
    let mut fonts = fonts();
    let all = PageSelection::default();
    let pages = SheetPages::new(&outputs, &mut fonts, &options(values()), &all, &mut || {
        false
    })
    .unwrap();
    let name = |sheet: usize| {
        let id = state.model().order()[sheet];
        state.model().sheet(id).unwrap().name.clone()
    };
    let odd = |sheet, page| {
        vec![
            "Budget.xlsx & C:\\Data\\".to_owned(),
            name(sheet),
            "3/15/2023\n6:00 PM".to_owned(),
            format!("{page}/6"),
        ]
    };
    assert_eq!(
        marks(&pages),
        [
            odd(0, 1),
            vec!["12".into()],
            odd(0, 3),
            vec!["14".into()],
            odd(1, 5),
            vec!["16".into()],
        ]
    );
    let first = &pages.pages()[0];
    let [left, center, right, footer] = [0, 1, 2, 3].map(|i| &first.marks[i].lines[0]);
    assert_eq!(left.0[0], W as i64 / 2);
    assert_eq!(left.0[1] - left.1.ascent, H as i64 / 4);
    let page = first.width as i64;
    assert!((2 * center.0[0] + center.1.advance - page).abs() <= 1);
    assert_eq!(right.0[0] + right.1.advance, page - W as i64 / 2);
    let below = footer.0[1] - footer.1.ascent + footer.1.thickness;
    assert_eq!(below, first.height as i64 - H as i64 / 4);

    // A selection keeps the numbers of the whole output.
    let some = PageSelection {
        ranges: vec![2..=2, 5..=5],
        ..Default::default()
    };
    let chosen = SheetPages::new(&outputs, &mut fonts, &options(values()), &some, &mut || {
        false
    })
    .unwrap();
    assert_eq!(marks(&chosen), [vec!["12".to_owned()], odd(1, 5)]);
}

#[test]
fn a_missing_value_or_a_picture_is_refused_and_never_left_out_silently() {
    for item in [
        BannerItem::Date,
        BannerItem::Time,
        BannerItem::File,
        BannerItem::Folder,
    ] {
        let state = workbook(|page| {
            page.banners.odd.header = banner(vec![run(item.clone())], vec![], vec![]);
        });
        let outputs = outputs(&state);
        let mut fonts = fonts();
        let all = PageSelection::default();
        let options = options(BannerValues::default());
        let result = SheetPages::new(&outputs, &mut fonts, &options, &all, &mut || false);
        assert!(matches!(
            result.err(),
            Some(PageError::Sheet(SheetError::MissingValue(found))) if found == item
        ));
    }
    let state = workbook(|page| {
        page.banners.first = Some(PageBanners {
            header: banner(vec![run(BannerItem::Picture)], vec![], vec![]),
            footer: Banner::default(),
        });
    });
    let id = state.model().order()[0];
    let outputs = outputs(&state);
    let mut fonts = fonts();
    let mut options = options(values());
    let all = PageSelection::default();
    let result = SheetPages::new(&outputs, &mut fonts, &options, &all, &mut || false);
    assert!(matches!(
        result.err(),
        Some(PageError::Sheet(SheetError::Unsupported(Location::Object(sheet)))) if sheet == id
    ));
    let later = PageSelection {
        ranges: std::iter::once(2..=3).collect(),
        ..Default::default()
    };
    let result = SheetPages::new(&outputs, &mut fonts, &options, &later, &mut || false);
    assert!(result.unwrap().omissions().is_empty());
    options.allow_omissions = true;
    let pages = SheetPages::new(&outputs, &mut fonts, &options, &all, &mut || false).unwrap();
    assert_eq!(
        pages.omissions(),
        state
            .model()
            .order()
            .iter()
            .map(|&id| Location::Object(id))
            .collect::<Vec<_>>()
    );
}

#[test]
fn first_page_numbers_and_banner_sizes_follow_the_settings() {
    let state = workbook(|page| {
        page.scale = eoc_model::PrintScale::Percent(50);
        page.row_breaks = vec![2, 4];
        page.first_page = Some(8);
        page.banners.scaled = true;
        page.banners.odd.header = banner(
            vec![BannerRun {
                style: BannerStyle {
                    format: Format {
                        color_rgb: Some(RED),
                        bold: Some(true),
                        ..Format::default()
                    },
                    underline: Underline::Double,
                    strike: true,
                },
                item: BannerItem::Page(0),
            }],
            vec![],
            vec![],
        );
    });
    let outputs = outputs(&state);
    let mut fonts = fonts();
    let all = PageSelection::default();
    let pages = SheetPages::new(&outputs, &mut fonts, &options(values()), &all, &mut || {
        false
    })
    .unwrap();
    let numbers: Vec<_> = marks(&pages).concat();
    assert_eq!(numbers, ["8", "9", "10", "8", "9", "10"]);
    let mark = &pages.pages()[0].marks[0];
    assert_eq!((mark.percent, mark.rules.len()), (50, 3));
    assert!(mark.rules.iter().all(|(_, color)| *color == RED));
}

#[test]
fn headings_grid_lines_and_centering_move_and_frame_the_cells() {
    let doc = new_workbook().unwrap();
    let base = doc.snapshot().unwrap();
    let id = base.model().order()[0];
    let blue = [0, 0, 255];
    for rtl in [false, true] {
        let state = doc
            .edit(doc.snapshot().unwrap().version(), |tx| {
                let mut page = settings(2, 2, 100);
                page.margins = [0; 4];
                page.gridlines = true;
                page.headings = true;
                page.centered = [true; 2];
                page.banners.margins = [0; 2];
                set_settings(tx, id, page)?;
                edit::configure(tx, id, |grid| {
                    grid.rtl = rtl;
                    grid.update_look(0..1, 0..1, |look| {
                        look.fill = Some(CellFill::Solid(blue));
                    })
                })
            })
            .unwrap();
        let outputs = outputs(&state);
        let mut fonts = fonts();
        let all = PageSelection::default();
        let options = options(BannerValues::default());
        let pages = SheetPages::new(&outputs, &mut fonts, &options, &all, &mut || false).unwrap();
        assert_eq!(marks(&pages), [["A", "B", "1", "2"]]);
        let mut set = PageSet::sheets(pages).unwrap();
        let options = ImageOptions {
            dpi: 96,
            ..Default::default()
        };
        let image = set.image(0, &options, &mut || false).unwrap();
        assert_eq!((image.width, image.height), (320, 80));
        // 24 pixels of row numbers and two columns of 64 in 320, 20 of letters and two rows in 80.
        let left = 84;
        let at = |x: u32, y: u32| {
            let x = if rtl { 319 - x } else { x };
            pixel(&image, x, y)
        };
        assert_eq!(at(left + 24 + 30, 10 + 20 + 10), blue);
        assert_eq!(at(left + 24 + 64 + 30, 10 + 20 + 10), [255; 3]);
        assert_eq!(at(left - 3, 40), [255; 3]);
        // Blue and white have a full channel, lines have none.
        let line = |x: u32, y: u32| {
            let dark = |d: &i32| at((x as i32 + d) as u32, y).iter().all(|&c| c < 200);
            [-1, 0].iter().any(dark)
        };
        // The frame around the page, and the line between the row numbers and the cells, are black.
        for (x, y) in [(left, 45), (left + 24, 15), (left + 24 + 128, 60)] {
            let black = [-1, 0]
                .iter()
                .any(|d| at((x as i32 + d) as u32, y) == [0; 3]);
            assert!(black, "{x} {y}");
        }
        assert!(
            !line(left + 24 + 64, 40),
            "a filled cell hides its grid line"
        );
        assert!(line(left + 24 + 64, 60));
    }
}
