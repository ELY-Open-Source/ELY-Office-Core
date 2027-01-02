//! Borders, shading and frames. Every distance was measured in Word 16.0.20625.
use super::*;
use std::sync::Arc;

use eoc_doc::{Pagination, PrintedRect};
use eoc_model::{
    DropCap, EMU_PER_PT, FrameHeight, FrameWrap, ParagraphBorder, ParagraphBorders, RuleStyle,
    Shading, TextFrame,
};

const HALF: i64 = EMU_PER_PT / 2;
/// Word draws boxes on dots of 1/600 inch. The margin of these pages is a whole number of them.
const DOT: i64 = 1524;

/// The nearest dot.
fn dot(place: i64) -> i64 {
    (place as f64 / DOT as f64).round() as i64 * DOT
}
const RED: [u8; 3] = [255, 0, 0];
const YELLOW: [u8; 3] = [255, 255, 0];
const CYAN: [u8; 3] = [0, 255, 255];

fn line(space_pt: u8) -> Option<ParagraphBorder> {
    Some(ParagraphBorder {
        style: RuleStyle::Single,
        width_eighth_pt: 4,
        space_pt,
        color: Some(RED),
        shadow: false,
    })
}

fn boxed() -> ParagraphFlow {
    ParagraphFlow {
        borders: Some(Arc::new(ParagraphBorders {
            top: line(1),
            left: line(4),
            bottom: line(1),
            right: line(4),
            ..ParagraphBorders::default()
        })),
        ..ParagraphFlow::default()
    }
}

fn shaded(color: [u8; 3]) -> Option<Shading> {
    Some(Shading {
        fill: Some(color),
        ..Shading::default()
    })
}

fn build(rows: u32, flows: &[(&str, ParagraphFlow)], mode: u32) -> Result<(Model, Vec<ObjectId>)> {
    let mut model = word(&[])?;
    let mut settings = model.word_settings().clone();
    settings.compatibility_mode = Some(mode);
    model.set_word_settings(settings)?;
    let mut ids = Vec::new();
    for (index, (text, flow)) in flows.iter().enumerate() {
        let id = if index == 0 {
            paragraph(&mut model, text, section(rows, 4000))?
        } else {
            model.insert(Object::Paragraph((*text).into()))?
        };
        properties(&mut model, id, flow.clone())?;
        ids.push(id);
    }
    Ok((model, ids))
}

fn lay_out(rows: u32, flows: &[(&str, ParagraphFlow)], mode: u32) -> Result<Vec<OutputPage>> {
    pages(build(rows, flows, mode)?.0)
}

/// x, y, width and height from the corner of the text area.
fn rects(page: &OutputPage, color: [u8; 3]) -> Vec<[i64; 4]> {
    let own = page.rects.iter().filter(|rect| rect.color == color);
    own.map(|rect: &PrintedRect| [rect.x - MARGIN, rect.y - MARGIN, rect.width, rect.height])
        .collect()
}

fn baselines(page: &OutputPage) -> Vec<i64> {
    let lines = page.lines.iter();
    lines.map(|line| line.baseline - MARGIN - ASCENT).collect()
}

const WIDTH: i64 = 4000 * EMU_PER_TWIP;

#[test]
fn a_box_stands_outside_the_text_and_takes_height() -> Result<()> {
    let flow = ParagraphFlow {
        shading: shaded(YELLOW),
        ..boxed()
    };
    let pages = lay_out(6, &[("A", flow), ("B", ParagraphFlow::default())], 15)?;
    let edge = 3 * HALF;
    assert_eq!(baselines(&pages[0]), [edge, 2 * edge + ROW]);
    // Word leaves 1.5 points beside the text in addition to the stated distance. It cuts these 45.8
    // dots off to 45, and the 4.2 dots of the line to 4.
    let (inner, outer, line) = (45 * DOT, 49 * DOT, 4 * DOT);
    let (right, top, bottom) = (dot(WIDTH), dot(HALF), dot(5 * HALF + ROW));
    assert_eq!(
        rects(&pages[0], YELLOW),
        [[-inner, top, right + 2 * inner, bottom - top]]
    );
    let across = right + 2 * outer;
    assert_eq!(
        rects(&pages[0], RED),
        [
            [-outer, top - line, across, line],
            [-outer, bottom, across, line],
            [-outer, top - line, line, bottom + 2 * line - top],
            [right + inner, top - line, line, bottom + 2 * line - top],
        ]
    );
    Ok(())
}

#[test]
fn equal_boxes_join_and_other_indents_part_them() -> Result<()> {
    let edge = 3 * HALF;
    let after = |twips| ParagraphFlow {
        after: Some(twips),
        ..boxed()
    };
    let joined = lay_out(6, &[("A", after(200)), ("B", boxed())], 15)?;
    let gap = 200 * EMU_PER_TWIP;
    assert_eq!(baselines(&joined[0]), [edge, edge + ROW + gap]);
    assert_eq!(rects(&joined[0], RED).len(), 4);

    let moved = ParagraphFlow {
        start: Some(360),
        ..boxed()
    };
    let parted = lay_out(6, &[("A", boxed()), ("B", moved)], 15)?;
    assert_eq!(baselines(&parted[0]), [edge, 3 * edge + ROW]);
    assert_eq!(rects(&parted[0], RED).len(), 8);

    // The line between them stands in the middle of its own two distances.
    let mut between = boxed();
    let lines = Arc::make_mut(between.borders.as_mut().unwrap());
    lines.between = line(1);
    let parts = lay_out(6, &[("A", between.clone()), ("B", between)], 15)?;
    assert_eq!(baselines(&parts[0]), [edge, edge + ROW + 5 * HALF]);
    let below = dot(edge + ROW + 3 * HALF);
    assert_eq!(rects(&parts[0], RED)[1][1], below - 4 * DOT);
    Ok(())
}

#[test]
fn a_box_over_two_pages_stays_open_and_its_last_line_needs_the_edge() -> Result<()> {
    let flow = ParagraphFlow {
        widow_control: Some(false),
        ..boxed()
    };
    let pages = lay_out(3, &[("A\nB\nC\nD", flow.clone())], 15)?;
    assert_eq!(baselines(&pages[1])[0], 0);
    let first = rects(&pages[0], RED);
    // The upper edge and two sides, but no lower edge.
    assert_eq!(first.len(), 3);
    assert_eq!(rects(&pages[1], RED).len(), 3);

    let plain = ParagraphFlow::default();
    let room = lay_out(3, &[("A", plain.clone()), ("B", plain), ("C", flow)], 15)?;
    assert_eq!(room.len(), 2);
    assert_eq!(baselines(&room[1]), [3 * HALF]);
    Ok(())
}

#[test]
fn shading_fills_the_gap_between_shaded_paragraphs() -> Result<()> {
    let flow = |color, before, after| ParagraphFlow {
        shading: shaded(color),
        before: Some(before),
        after: Some(after),
        ..ParagraphFlow::default()
    };
    let twips = EMU_PER_TWIP;
    let both = lay_out(
        8,
        &[("A", flow(YELLOW, 0, 120)), ("B", flow(CYAN, 200, 100))],
        12,
    )?;
    let (left, width) = (-12 * DOT, dot(WIDTH) + 24 * DOT);
    let (row, gap) = (dot(ROW), dot(ROW + 120 * twips));
    let ground = rects(&both[0], YELLOW);
    assert_eq!(
        ground,
        [[left, 0, width, row], [left, row, width, gap - row]]
    );
    // The larger spacing counts. The part that exceeds the one before belongs to the second.
    assert_eq!(
        rects(&both[0], CYAN),
        [[left, gap, width, dot(2 * ROW + 200 * twips) - gap]]
    );
    let plain = ParagraphFlow::default();
    let alone = lay_out(8, &[("A", flow(YELLOW, 0, 120)), ("B", plain)], 12)?;
    assert_eq!(rects(&alone[0], YELLOW), [[left, 0, width, row]]);
    Ok(())
}

#[test]
fn incremental_layout_follows_the_box_of_a_neighbour() -> Result<()> {
    let flows: Vec<_> = (0..30).map(|_| ("A", boxed())).collect();
    let (model, ids) = build(6, &flows, 15)?;
    let document = Document::new(model)?;
    let (mut fonts, options) = (fonts(), options());
    let mut kept = Pagination::default();
    let before = document.snapshot()?;
    kept.finish(&before, &mut fonts, &options)?;
    for at in [14, 15, 29, 0] {
        let now = document.snapshot()?;
        let mut next = now.model().paragraph_properties(ids[at])?.clone();
        next.flow.start = Some(360);
        let edited = document.edit(now.version(), |tx| {
            tx.set_paragraph_properties(ids[at], next)
        })?;
        let whole = paginate(&edited, &mut fonts, &options)?;
        let step = kept.finish(&edited, &mut fonts, &options)?;
        assert!(step == whole.as_slice(), "{at}");
    }
    Ok(())
}

fn framed(wrap: FrameWrap) -> TextFrame {
    TextFrame {
        width: Some(1000),
        height: FrameHeight::Content,
        horizontal_space: 100,
        wrap,
        horizontal: HorizontalOrigin::Column,
        vertical: VerticalOrigin::Paragraph,
        y: 1,
        ..TextFrame::default()
    }
}

fn in_frame(frame: TextFrame) -> ParagraphFlow {
    ParagraphFlow {
        frame: Some(Arc::new(frame)),
        ..ParagraphFlow::default()
    }
}

const WORDS: &str = "A B C D E F G H I J K L M N O P Q R S T U V W X Y Z A B C D E F G H I J K L M N O P Q R S T U V W X Y Z";

#[test]
fn text_runs_around_a_frame_and_keeps_it_on_its_page() -> Result<()> {
    let plain = ParagraphFlow::default();
    let flows = [
        ("A", plain.clone()),
        ("B", in_frame(framed(FrameWrap::Around))),
        (WORDS, plain.clone()),
    ];
    let pages = lay_out(8, &flows, 15)?;
    let lines = &pages[0].lines;
    let twips = EMU_PER_TWIP;
    assert_eq!(
        (lines[1].x, lines[1].baseline),
        (MARGIN, MARGIN + ROW + twips + ASCENT)
    );
    // One line of the frame is a twip lower than the line beside it, so two lines make room.
    let starts: Vec<_> = lines[2..].iter().map(|line| line.x - MARGIN).collect();
    assert_eq!(starts[..3], [1100 * twips, 1100 * twips, 0]);

    // No room for the frame: both go on.
    let flows = [("A\nB\nC", plain.clone()), flows[1].clone(), ("D", plain)];
    let pages = lay_out(3, &flows, 15)?;
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[1].lines.len(), 2);
    Ok(())
}

#[test]
fn both_sides_of_a_frame_take_text_if_they_are_wide_enough() -> Result<()> {
    let plain = ParagraphFlow::default();
    for (mode, x, sides) in [(15, 800, 2), (12, 800, 1), (12, 1600, 2), (15, 100, 1)] {
        let mut frame = framed(FrameWrap::Around);
        frame.x = x;
        frame.width = Some(500);
        let flows = [("B", in_frame(frame)), (WORDS, plain.clone())];
        let pages = lay_out(8, &flows, mode)?;
        let text = pages[0]
            .lines
            .iter()
            .filter(|line| line.baseline == MARGIN + ASCENT);
        assert_eq!(text.count(), sides, "mode {mode}, offset {x}");
    }
    Ok(())
}

#[test]
fn a_drop_cap_takes_the_width_of_its_letter() -> Result<()> {
    let cap = TextFrame {
        drop_cap: DropCap::Text,
        lines: 2,
        width: None,
        horizontal_space: 0,
        y: 0,
        ..framed(FrameWrap::Around)
    };
    let tall = ParagraphFlow {
        line: Some(LineSpacing::Exact(2 * ROW_TWIPS)),
        ..in_frame(cap)
    };
    let indented = ParagraphFlow {
        first_line: Some(200),
        ..ParagraphFlow::default()
    };
    let pages = lay_out(8, &[("T", tall), (WORDS, indented)], 15)?;
    let lines = &pages[0].lines;
    let twips = EMU_PER_TWIP;
    let edge = (lines[0].line.advance + twips - 1) / twips * twips;
    assert!((lines[1].x - MARGIN - lines[0].line.advance - 200 * twips).abs() <= twips);
    assert!((lines[2].x - MARGIN - edge).abs() <= twips);
    assert_eq!(
        lines[0].baseline,
        MARGIN + (i64::from(2 * ROW_TWIPS) * twips * 4 + 2) / 5
    );
    Ok(())
}

#[test]
fn automatic_spacing_is_14_points_and_none_between_list_entries() -> Result<()> {
    let automatic = ParagraphFlow {
        before_auto: Some(true),
        after_auto: Some(true),
        ..ParagraphFlow::default()
    };
    let entry = ParagraphFlow {
        numbering: Some(Numbering {
            instance: "1".into(),
            levels: [ListLevel {
                tab: None,
                alignment: None,
                format: Format::default(),
                marker: Marker::Number(NumberFormat::Decimal),
                pattern: "%1.".into(),
                start: 1,
                restart_after: None,
                suffix: ListSuffix::Tab,
                indent: Some(360),
                first_line: Some(-360),
            }]
            .into(),
            level: 0,
            restart: None,
        }),
        ..automatic.clone()
    };
    let gap = 14 * EMU_PER_PT;
    let plain = ParagraphFlow::default();
    let flows = [
        ("A", automatic.clone()),
        ("B", automatic),
        ("C", plain.clone()),
    ];
    let pages = lay_out(12, &flows, 15)?;
    assert_eq!(baselines(&pages[0]), [0, gap + ROW, 2 * (gap + ROW)]);
    let flows = [
        ("A", plain.clone()),
        ("B", entry.clone()),
        ("C", entry),
        ("D", plain),
    ];
    let pages = lay_out(12, &flows, 15)?;
    let mut rows = baselines(&pages[0]);
    rows.dedup();
    assert_eq!(rows, [0, gap + ROW, gap + 2 * ROW, 2 * gap + 3 * ROW]);
    Ok(())
}
