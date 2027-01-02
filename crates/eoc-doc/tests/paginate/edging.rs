//! Page borders and line numbers. The numbers were read from PDFs of Word 16.0.20625.
use super::*;

use eoc_doc::Pagination;
use eoc_model::{
    BorderPages, EMU_PER_PT, LineNumbers, LineRestart, PageBorders, ParagraphBorder,
    ParagraphBorders, RuleStyle,
};

/// Word places these lines on dots of 1/600 inch.
const DOT: i64 = 1524;
const BLUE: [u8; 3] = [0, 51, 170];
/// Letter paper in dots.
const PAPER: [i64; 2] = [5100, 6600];

fn letter() -> Section {
    Section {
        page: Page {
            width: 12_240,
            height: 15_840,
            top: 1440,
            right: 1800,
            bottom: 1440,
            left: 1800,
            header: 720,
            footer: 720,
            ..Page::default()
        },
        ..Section::default()
    }
}

fn around(style: RuleStyle, width_eighth_pt: u16, space_pt: u8) -> ParagraphBorders {
    let line = Some(ParagraphBorder {
        style,
        width_eighth_pt,
        space_pt,
        color: Some(BLUE),
        shadow: false,
    });
    ParagraphBorders {
        top: line,
        left: line,
        bottom: line,
        right: line,
        ..ParagraphBorders::default()
    }
}

fn bordered(borders: PageBorders) -> Section {
    Section {
        borders: Some(borders),
        ..letter()
    }
}

/// From, to in dots, for x and y.
fn dots(page: &OutputPage, color: [u8; 3]) -> Vec<[i64; 4]> {
    let own = page.rects.iter().filter(|rect| rect.color == color);
    own.map(|rect| {
        let ends = [rect.x, rect.x + rect.width, rect.y, rect.y + rect.height];
        assert!(ends.iter().all(|end| end % DOT == 0), "{ends:?}");
        ends.map(|end| end / DOT)
    })
    .collect()
}

fn one_page(section: Section) -> Result<OutputPage> {
    let mut model = word(&[])?;
    paragraph(&mut model, "A", section)?;
    Ok(pages(model)?.remove(0))
}

#[test]
fn a_page_border_stands_on_the_dots_where_word_has_it() -> Result<()> {
    // Eighths of a point, points from the paper or the text, then the dots from the edge of the
    // paper to the outer and inner side, first above and below, then left and right.
    for (size, space, from_text, level, upright) in [
        (4, 1, false, [8, 12], [8, 12]),
        (18, 2, false, [16, 34], [16, 34]),
        (4, 5, false, [41, 45], [41, 45]),
        (4, 11, false, [91, 95], [91, 95]),
        (4, 31, false, [258, 262], [258, 262]),
        (18, 0, true, [582, 600], [732, 750]),
        (4, 1, true, [588, 592], [738, 742]),
        (18, 2, true, [565, 583], [715, 733]),
        (4, 5, true, [554, 558], [704, 708]),
        (4, 31, true, [338, 342], [488, 492]),
    ] {
        let page = one_page(bordered(PageBorders {
            lines: around(RuleStyle::Single, size, space),
            from_text,
            ..PageBorders::default()
        }))?;
        let ([x0, x1], [y0, y1]) = (upright, level);
        let [wide, high] = PAPER;
        assert_eq!(
            dots(&page, BLUE),
            [
                [x0, x1, y0, high - y0],
                [wide - x1, wide - x0, y0, high - y0],
                [x0, wide - x0, y0, y1],
                [x0, wide - x0, high - y1, high - y0],
            ],
            "{size} {space} {from_text}"
        );
    }
    Ok(())
}

#[test]
fn missing_sides_let_the_others_run_to_the_paper_or_the_text() -> Result<()> {
    let line = around(RuleStyle::Single, 4, 24);
    let lines = ParagraphBorders {
        bottom: None,
        right: None,
        ..line
    };
    let page = one_page(bordered(PageBorders {
        lines,
        ..PageBorders::default()
    }))?;
    assert_eq!(
        dots(&page, BLUE),
        [[200, 204, 200, 6600], [200, 5100, 200, 204]]
    );
    let line = around(RuleStyle::Single, 4, 4);
    let lines = ParagraphBorders {
        top: None,
        left: None,
        ..line
    };
    let page = one_page(bordered(PageBorders {
        lines,
        from_text: true,
        ..PageBorders::default()
    }))?;
    assert_eq!(
        dots(&page, BLUE),
        [[4383, 4387, 600, 6037], [750, 4387, 6033, 6037]]
    );
    Ok(())
}

#[test]
fn compound_lines_meet_in_the_corners_and_have_white_gaps() -> Result<()> {
    let page = one_page(bordered(PageBorders {
        lines: around(RuleStyle::ThinThickSmallGap, 12, 24),
        ..PageBorders::default()
    }))?;
    // From outside to inside 12, 6 and 6 dots. The right side keeps the order from left to right.
    let found = dots(&page, BLUE);
    assert_eq!(found[0], [200, 212, 200, 6400]);
    assert_eq!(found[1], [218, 224, 218, 6388]);
    assert_eq!(found[2], [4894, 4900, 200, 6400]);
    assert_eq!(found[3], [4876, 4888, 218, 6388]);
    assert_eq!(found.len(), 8);
    let gaps = dots(&page, [255; 3]);
    assert_eq!(gaps[0], [212, 218, 212, 6394]);
    assert_eq!(gaps.len(), 4);
    let page = one_page(bordered(PageBorders {
        lines: around(RuleStyle::ThinThickSmallGap, 12, 24),
        mirrored: true,
        ..PageBorders::default()
    }))?;
    assert_eq!(dots(&page, BLUE)[2], [4888, 4900, 200, 6400]);
    Ok(())
}

#[test]
fn unlike_lines_do_not_meet_in_a_corner() -> Result<()> {
    let plain = around(RuleStyle::Single, 12, 20);
    let sides = |top: [i64; 2], from: i64| {
        [
            [166, 178, from, 6434],
            [4922, 4934, from, 6434],
            [166, 4934, top[0], top[1]],
            [166, 4934, 6422, 6434],
        ]
    };
    for (style, size, space, top, from) in [
        // Another thickness or another kind of line above, then only another distance.
        (RuleStyle::Single, 24, 20, [166, 191], 191),
        (RuleStyle::Thick, 12, 20, [166, 178], 178),
        (RuleStyle::Single, 12, 10, [83, 95], 83),
    ] {
        let lines = ParagraphBorders {
            top: around(style, size, space).top,
            ..plain
        };
        let page = one_page(bordered(PageBorders {
            lines,
            ..PageBorders::default()
        }))?;
        assert_eq!(dots(&page, BLUE), sides(top, from), "{style:?} {size}");
    }
    let page = one_page(bordered(PageBorders {
        lines: ParagraphBorders {
            top: around(RuleStyle::Double, 12, 20).top,
            ..plain
        },
        ..PageBorders::default()
    }))?;
    let found = dots(&page, BLUE);
    assert_eq!(found[0], [166, 178, 202, 6434]);
    assert_eq!(found[2..4], [[166, 4934, 166, 178], [166, 4934, 190, 202]]);
    assert_eq!(dots(&page, [255; 3]), [[166, 4934, 178, 190]]);
    Ok(())
}

#[test]
fn a_border_around_the_text_takes_the_header_in_unless_the_document_forbids_it() -> Result<()> {
    for (leave_out, [top, bottom]) in [([false; 2], [271, 6329]), ([true; 2], [571, 6029])] {
        let mut model = word(&[])?;
        let mut settings = model.word_settings().clone();
        settings.borders_leave_out = leave_out;
        model.set_word_settings(settings)?;
        let text = |text: &str| HeaderFooter {
            odd: Some(vec![HeaderRun::Text(text.into())]),
            ..HeaderFooter::default()
        };
        let section = Section {
            header: text("H"),
            footer: text("F"),
            ..bordered(PageBorders {
                lines: around(RuleStyle::Single, 4, 3),
                from_text: true,
                ..PageBorders::default()
            })
        };
        paragraph(&mut model, "A", section)?;
        let page = pages(model)?.remove(0);
        let [left, ..] = dots(&page, BLUE)[..] else {
            panic!()
        };
        assert_eq!(left, [721, 725, top, bottom]);
    }
    Ok(())
}

#[test]
fn a_border_can_be_left_out_on_the_first_page_or_on_all_others() -> Result<()> {
    for (which, shown) in [
        (BorderPages::All, [true, true, true]),
        (BorderPages::First, [true, false, false]),
        (BorderPages::NotFirst, [false, true, true]),
    ] {
        let mut model = word(&[])?;
        let borders = PageBorders {
            lines: around(RuleStyle::Single, 4, 24),
            pages: which,
            ..PageBorders::default()
        };
        paragraph(&mut model, "A", bordered(borders))?;
        for _ in 0..2 {
            let id = model.insert(Object::Paragraph("B".into()))?;
            let flow = ParagraphFlow {
                page_break_before: Some(true),
                ..ParagraphFlow::default()
            };
            properties(&mut model, id, flow)?;
        }
        let found = pages(model)?;
        let found: Vec<_> = found.iter().map(|page| !page.rects.is_empty()).collect();
        assert_eq!(found, shown, "{which:?}");
    }
    Ok(())
}

fn numbered(rows: u32, every: u16, start: u32, restart: LineRestart) -> Section {
    Section {
        line_numbers: Some(LineNumbers {
            every,
            start,
            distance: None,
            restart,
        }),
        ..section(rows, 4000)
    }
}

/// The numbers of a page with their right end.
fn numbers(page: &OutputPage) -> Vec<(u32, i64)> {
    let lines = page.lines.iter().filter(|line| line.source.is_none());
    lines
        .filter_map(|line| Some((line.text.parse().ok()?, line.x + line.line.advance)))
        .collect()
}

fn values(pages: &[OutputPage]) -> Vec<Vec<u32>> {
    let page = |page| numbers(page).into_iter().map(|(value, _)| value);
    pages.iter().map(|p| page(p).collect()).collect()
}

#[test]
fn lines_count_from_the_page_the_section_or_through_the_document() -> Result<()> {
    let mut model = word(&[])?;
    let text = "A\nB\nC\nD\nE\nF";
    paragraph(&mut model, text, numbered(4, 1, 0, LineRestart::Page))?;
    // Word takes the start as the number before the first line.
    paragraph(&mut model, text, numbered(4, 2, 4, LineRestart::Section))?;
    paragraph(&mut model, text, numbered(4, 1, 0, LineRestart::Never))?;
    paragraph(&mut model, "A", section(4, 4000))?;
    paragraph(&mut model, "A", numbered(4, 1, 0, LineRestart::Never))?;
    let pages = pages(model)?;
    assert_eq!(
        values(&pages),
        [
            vec![1, 2, 3, 4],
            vec![1, 2],
            vec![6, 8],
            vec![10],
            vec![11, 12, 13, 14],
            vec![15, 16],
            vec![],
            vec![1],
        ]
    );
    // Word leaves 18 points to the text.
    let (_, end) = numbers(&pages[0])[0];
    assert_eq!(end, MARGIN - 18 * EMU_PER_PT);
    // An indent of the paragraph moves no number.
    let mut model = word(&[])?;
    let id = paragraph(&mut model, "A", numbered(4, 1, 0, LineRestart::Page))?;
    let flow = ParagraphFlow {
        start: Some(500),
        ..ParagraphFlow::default()
    };
    properties(&mut model, id, flow)?;
    let indented = super::pages(model)?;
    assert_eq!(numbers(&indented[0]), [(1, end)]);
    // A number stands on the baseline of its line.
    let line = |source: bool| {
        let mut lines = pages[0].lines.iter();
        lines.find(|line| line.source.is_some() == source).unwrap()
    };
    assert_eq!(line(true).baseline, line(false).baseline);
    Ok(())
}

#[test]
fn empty_lines_count_but_tables_and_marked_paragraphs_do_not() -> Result<()> {
    let mut model = word(&[])?;
    paragraph(&mut model, "A", numbered(12, 1, 0, LineRestart::Page))?;
    model.insert(Object::Paragraph(String::new()))?;
    let left_out = model.insert(Object::Paragraph("B".into()))?;
    let flow = ParagraphFlow {
        suppress_line_numbers: Some(true),
        ..ParagraphFlow::default()
    };
    properties(&mut model, left_out, flow)?;
    let mut table = Table::new(1, 1)?;
    let cell = Cell {
        text: "C".into(),
        ..Cell::default()
    };
    table.set(0, 0, cell)?;
    model.insert(Object::Table(table))?;
    model.insert(Object::Paragraph("D".into()))?;
    let pages = pages(model)?;
    assert_eq!(values(&pages), [[1, 2, 3]]);
    Ok(())
}

#[test]
fn columns_and_stated_distances_move_the_numbers() -> Result<()> {
    let mut wide = numbered(2, 1, 0, LineRestart::Page);
    wide.columns = vec![
        Column {
            width: 1500,
            gap_after: 1000,
        },
        Column {
            width: 1500,
            gap_after: 0,
        },
    ];
    let mut model = word(&[])?;
    paragraph(&mut model, "A\nB\nC\nD", wide)?;
    let found = numbers(&pages(model)?[0]);
    let second = MARGIN + 2500 * EMU_PER_TWIP;
    let (left, right) = (MARGIN - 9 * EMU_PER_PT, second - 9 * EMU_PER_PT);
    assert_eq!(found, [(1, left), (2, left), (3, right), (4, right)]);

    for (twips, shown) in [(100, true), (2400, false)] {
        let mut stated = numbered(4, 1, 0, LineRestart::Page);
        stated.line_numbers.as_mut().unwrap().distance = Some(twips);
        let mut model = word(&[])?;
        paragraph(&mut model, "A", stated)?;
        // A number that would stand beside the paper is left out.
        let found = numbers(&pages(model)?[0]);
        let place = MARGIN - i64::from(twips) * EMU_PER_TWIP;
        assert_eq!(found, if shown { vec![(1, place)] } else { Vec::new() });
    }
    Ok(())
}

#[test]
fn incremental_layout_counts_the_lines_behind_an_edit_again() -> Result<()> {
    let mut model = word(&[])?;
    let first = paragraph(&mut model, "A", numbered(4, 3, 0, LineRestart::Never))?;
    for _ in 0..20 {
        model.insert(Object::Paragraph("B".into()))?;
    }
    let document = Document::new(model)?;
    let (mut fonts, options) = (fonts(), options());
    let mut kept = Pagination::default();
    kept.finish(&document.snapshot()?, &mut fonts, &options)?;
    for change in [0, 1] {
        let now = document.snapshot()?;
        let mut next = now.model().paragraph_properties(first)?.clone();
        if change == 0 {
            // Every later number moves, though the lines stay where they are.
            next.flow.suppress_line_numbers = Some(true);
        } else {
            let section = next.section.as_mut().unwrap();
            section.borders = Some(PageBorders {
                lines: around(RuleStyle::Double, 4, 10),
                ..PageBorders::default()
            });
        }
        let edited = document.edit(now.version(), |tx| tx.set_paragraph_properties(first, next))?;
        let whole = paginate(&edited, &mut fonts, &options)?;
        let step = kept.finish(&edited, &mut fonts, &options)?;
        assert!(step == whole.as_slice(), "{change}");
    }
    Ok(())
}
