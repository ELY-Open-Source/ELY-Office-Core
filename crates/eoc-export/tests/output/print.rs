use super::*;
use eoc_export::image::{ColorMode, PageError, PageSet};
use eoc_export::print::{Duplex, Medium, PrintError, PrintPlan, Scaling, Side, Ticket, Turn};
use eoc_export::show::{self, Output};
use eoc_export::{DocumentOutput, PageSelection};
use std::num::NonZeroU32;

fn medium(width: u64, height: u64, edge: u64) -> Medium {
    Medium {
        size: [width, height],
        unprintable: [edge; 4],
        tray: None,
    }
}

fn slides<'a>(state: &'a Snapshot, ids: &[SlideId], fonts: &'a mut Fonts) -> PageSet<'a> {
    let output = Output::new(state, ids, fonts, &show::Options::default()).unwrap();
    PageSet::slides(output, &PageSelection::default()).unwrap()
}

fn order(plan: &PrintPlan) -> Vec<(u64, bool, u32, Option<usize>)> {
    plan.sides()
        .map(|s| (s.sheet, s.back, s.copy, s.page.map(|p| p.0)))
        .collect()
}

#[test]
fn copies_collate_and_two_sided_jobs_start_every_copy_on_a_new_front() {
    let (state, ids) = deck([INCH, 2 * INCH], &[RED, BLUE, RED]);
    let mut fonts = fonts();
    let set = slides(&state, &ids, &mut fonts);
    let mut ticket = Ticket::new(medium(INCH, 2 * INCH, 0));
    ticket.copies = NonZeroU32::new(2).unwrap();
    let plan = PrintPlan::new(&set, ticket.clone()).unwrap();
    assert_eq!(plan.sheet_count(), 6);
    let pages: Vec<_> = order(&plan)
        .into_iter()
        .map(|s| (s.2, s.3.unwrap()))
        .collect();
    assert_eq!(pages, [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2)]);
    ticket.collate = false;
    let plan = PrintPlan::new(&set, ticket.clone()).unwrap();
    let pages: Vec<_> = order(&plan)
        .into_iter()
        .map(|s| (s.2, s.3.unwrap()))
        .collect();
    assert_eq!(pages, [(0, 0), (1, 0), (0, 1), (1, 1), (0, 2), (1, 2)]);
    ticket.duplex = Duplex::LongEdge;
    let plan = PrintPlan::new(&set, ticket.clone()).unwrap();
    assert_eq!(plan.sheet_count(), 4);
    let fronts: Vec<_> = order(&plan)
        .chunks(2)
        .map(|pair| {
            assert!(!pair[0].1 && pair[1].1 && pair[0].0 == pair[1].0);
            (pair[0].2, pair[0].3, pair[1].3)
        })
        .collect();
    let first = (0, Some(0), Some(1));
    assert_eq!(
        fronts,
        [
            first,
            (1, Some(0), Some(1)),
            (0, Some(2), None),
            (1, Some(2), None)
        ]
    );
    ticket.collate = true;
    let plan = PrintPlan::new(&set, ticket).unwrap();
    assert_eq!(
        order(&plan)[..5],
        [
            (0, false, 0, Some(0)),
            (0, true, 0, Some(1)),
            (1, false, 0, Some(2)),
            (1, true, 0, None),
            (2, false, 1, Some(0))
        ]
    );
}

#[test]
fn each_page_takes_the_paper_of_its_size_and_a_change_of_paper_never_shares_a_sheet() {
    use eoc_model::{Page, ParagraphProperties, Section};
    let mut model = Model::default();
    let small = Page {
        width: 5_760,
        height: 7_200,
        ..Page::default()
    };
    for (index, page) in [Page::default(), small, small].into_iter().enumerate() {
        let id = model.insert(Object::Paragraph("EOC".into())).unwrap();
        model
            .set_paragraph_properties(
                id,
                ParagraphProperties {
                    section: Some(Box::new(Section {
                        page,
                        ..Section::default()
                    })),
                    ..ParagraphProperties::default()
                },
            )
            .unwrap();
        assert_eq!(model.order().len(), index + 1);
    }
    let state = snapshot(model);
    let mut fonts = fonts();
    let output = DocumentOutput::new(&state, &mut fonts, &options()).unwrap();
    let set = PageSet::document(&output, &PageSelection::default()).unwrap();
    let pages = set.pages();
    assert_eq!(pages.len(), 3);
    let size = |i: usize| [pages[i].width_emu, pages[i].height_emu];
    let mut other = medium(size(1)[1], size(1)[0] + 50_000, 0);
    other.tray = Some("2".into());
    let mut ticket = Ticket::new(medium(size(0)[0], size(0)[1], 0));
    ticket.media.push(other);
    ticket.duplex = Duplex::ShortEdge;
    let plan = PrintPlan::new(&set, ticket).unwrap();
    let sides: Vec<_> = plan
        .sides()
        .map(|s| (s.sheet, s.medium, s.page.map(|p| (p.0, p.1.turned))))
        .collect();
    assert_eq!(
        sides,
        [
            (0, 0, Some((0, false))),
            (0, 0, None),
            (1, 1, Some((1, true))),
            (1, 1, Some((2, true)))
        ]
    );
    assert_eq!(plan.ticket().media[1].tray.as_deref(), Some("2"));
}

/// A wide slide with a red left half, so turns can be told apart.
fn marked() -> (Snapshot, Vec<SlideId>) {
    let mut model = Model::default();
    let id = model.begin_slide().unwrap();
    model
        .set_slide_size(SlideSize {
            width_emu: 2 * INCH,
            height_emu: INCH,
        })
        .unwrap();
    let object = model
        .insert_on_slide(
            id,
            Drawing {
                left_emu: 0,
                top_emu: 0,
                width_emu: INCH,
                height_emu: INCH,
                shape: Shape::Rectangle,
            },
        )
        .unwrap();
    let [r, g, b] = RED;
    model
        .set_drawing_style(
            object,
            eoc_model::DrawingStyle {
                fill: Some(eoc_model::Fill::Solid([r, g, b, 255])),
                ..Default::default()
            },
        )
        .unwrap();
    (snapshot(model), vec![id])
}

#[test]
fn a_turned_page_reports_content_the_device_cannot_mark_and_preview_matches_the_job() {
    let (state, ids) = marked();
    let mut fonts = fonts();
    let mut set = slides(&state, &ids, &mut fonts);
    let mut ticket = Ticket::new(medium(INCH, 2 * INCH, INCH / 10));
    let side = |plan: &PrintPlan| plan.sides().next().unwrap();
    for (turn, top) in [(Turn::Clockwise, true), (Turn::Counterclockwise, false)] {
        ticket.turn = turn;
        let plan = PrintPlan::new(&set, ticket.clone()).unwrap();
        for dpi in [50, 200] {
            let shot = plan
                .render(&mut set, &side(&plan), dpi, &mut || false)
                .unwrap();
            assert!(shot.clipped);
            let edge = dpi / 10;
            let (area, image) = (shot.printable, &shot.image);
            assert_eq!((image.width, image.height), (dpi, 2 * dpi));
            assert_eq!(
                (area.x, area.y, area.width, area.height),
                (edge, edge, dpi - 2 * edge, 2 * dpi - 2 * edge)
            );
            let ink = |x, y| pixel(image, x, y) == RED;
            assert_eq!(ink(dpi / 2, edge), top);
            assert_eq!(ink(dpi / 2, dpi - 1), top);
            assert_eq!(ink(dpi / 2, dpi), !top);
            assert_eq!(ink(dpi / 2, 2 * dpi - edge - 1), !top);
            for (x, y) in [
                (edge - 1, dpi / 2),
                (dpi / 2, edge - 1),
                (dpi / 2, 2 * dpi - edge),
            ] {
                assert_eq!(pixel(image, x, y), [255; 3]);
            }
        }
    }
    // Fitting keeps all of it, centered in the printable area.
    ticket.turn = Turn::Clockwise;
    for scaling in [Scaling::Fit, Scaling::Shrink] {
        ticket.scaling = scaling;
        ticket.color = ColorMode::Grayscale;
        let plan = PrintPlan::new(&set, ticket.clone()).unwrap();
        let placement = side(&plan).page.unwrap().1;
        assert!((placement.scale - 0.8).abs() < 1e-9);
        assert_eq!(placement.x, (INCH / 10) as i64);
        assert_eq!(placement.y, (INCH / 5) as i64);
        let shot = plan
            .render(&mut set, &side(&plan), 100, &mut || false)
            .unwrap();
        assert!(!shot.clipped);
        assert_eq!(shot.image.layout, PixelLayout::Gray);
        assert_eq!(pixel(&shot.image, 50, 19), [255]);
        assert_eq!(pixel(&shot.image, 50, 20), [102]);
        assert_eq!(pixel(&shot.image, 50, 99), [102]);
        assert_eq!(pixel(&shot.image, 50, 100), [255]);
    }
    ticket.scaling = Scaling::Percent(50);
    let plan = PrintPlan::new(&set, ticket.clone()).unwrap();
    let shot = plan
        .render(&mut set, &side(&plan), 100, &mut || false)
        .unwrap();
    assert!(!shot.clipped);
    assert_eq!(pixel(&shot.image, 24, 60), [255]);
    assert_eq!(pixel(&shot.image, 25, 60), [102]);
    assert_eq!(pixel(&shot.image, 50, 50), [102]);
    assert_eq!(pixel(&shot.image, 50, 100), [255]);
}

#[test]
fn invalid_devices_and_pages_of_another_layout_are_refused() {
    let (state, ids) = marked();
    let (mut a, mut b) = (fonts(), fonts());
    let set = slides(&state, &ids, &mut a);
    let mut other = slides(&state, &ids, &mut b);
    let good = medium(INCH, 2 * INCH, 0);
    let mut ticket = Ticket::new(good.clone());
    ticket.media.push(medium(INCH, INCH, INCH / 2));
    let error = |ticket: &Ticket| PrintPlan::new(&set, ticket.clone()).err();
    assert_eq!(error(&ticket), Some(PrintError::InvalidMedium(1)));
    ticket.media.clear();
    assert_eq!(error(&ticket), Some(PrintError::NoMedium));
    ticket.media.push(good);
    ticket.scaling = Scaling::Percent(0);
    assert_eq!(error(&ticket), Some(PrintError::InvalidScale));
    ticket.scaling = Scaling::Actual;
    let plan = PrintPlan::new(&set, ticket).unwrap();
    let side = plan.sides().next().unwrap();
    assert!(matches!(
        plan.render(&mut other, &side, 50, &mut || false),
        Err(PageError::Print(PrintError::StalePages))
    ));
    let plan = PrintPlan::new(&other, plan.ticket().clone()).unwrap();
    let blank = Side { page: None, ..side };
    let shot = plan.render(&mut other, &blank, 50, &mut || false).unwrap();
    assert!(shot.image.pixels.iter().all(|&v| v == 255));
    let mut calls = 0;
    assert!(matches!(
        plan.render(&mut other, &side, 50, &mut || {
            calls += 1;
            calls == 4
        }),
        Err(PageError::Cancelled)
    ));
}
