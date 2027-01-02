use super::*;
use eoc_model::{Orientation, PageAlignment};

fn body(page: &OutputPage) -> String {
    page.lines
        .iter()
        .filter(|line| line.source.is_some())
        .map(|line| &line.text[line.line.bytes.clone()])
        .collect()
}

fn running(page: &OutputPage) -> Vec<&str> {
    page.lines
        .iter()
        .filter(|line| line.source.is_none())
        .map(|line| &line.text[line.line.bytes.clone()])
        .collect()
}

fn top(page: &OutputPage, line: usize) -> i64 {
    page.lines[line].baseline - page.lines[line].line.ascent
}

fn columns(rows: u32) -> Section {
    let mut paper = section(rows, 3600);
    paper.columns = vec![
        Column {
            width: 1000,
            gap_after: 300,
        },
        Column {
            width: 2300,
            gap_after: 0,
        },
    ];
    paper
}

fn add(model: &mut Model, text: &str, flow: ParagraphFlow) -> Result<ObjectId> {
    let id = model.insert(Object::Paragraph(text.into()))?;
    properties(model, id, flow)?;
    Ok(id)
}

#[test]
fn parity_sheets_count_physically_but_print_no_running_text_and_restarts_use_the_new_section()
-> Result<()> {
    // Pages V and VI: the printed number decides about even headers in Word, not the sheet.
    for (kind, prefix, headers) in [
        (SectionBreak::OddPage, "A", ["F", "O", "E"]),
        (SectionBreak::EvenPage, "A\nB", ["F", "O", "E"]),
    ] {
        let mut model = Model::default();
        let mut first = section(1, 2400);
        first.number_start = Some(10);
        first.different_first = true;
        first.different_even = true;
        first.header.first = Some(vec![HeaderRun::Text("F".into())]);
        first.header.odd = Some(vec![HeaderRun::Text("O".into())]);
        first.header.even = Some(vec![HeaderRun::Text("E".into())]);
        first.footer.first = Some(vec![HeaderRun::Field(Field::Page)]);
        first.footer.odd = first.footer.first.clone();
        first.footer.even = first.footer.first.clone();
        let a = paragraph(&mut model, prefix, first)?;
        let mut second = section(1, 3000);
        second.start = kind;
        second.number_start = Some(4);
        second.number_format = NumberFormat::UpperRoman;
        second.different_first = true;
        second.different_even = true;
        let b = paragraph(&mut model, "C\nD\nE", second)?;
        let mut third = section(2, 3000);
        third.number_format = NumberFormat::LowerLetter;
        third.different_first = true;
        third.different_even = true;
        third.header.first = Some(Vec::new());
        let c = paragraph(&mut model, "G", third)?;
        let output = pages(model)?;
        let preceding = prefix.lines().count();
        assert_eq!(output.len(), preceding + 5);
        for (i, page) in output.iter().enumerate() {
            assert_eq!(page.physical as usize, i + 1);
            assert_eq!(page.parity_blank, i == preceding);
        }
        assert_eq!(running(&output[0]), ["F", "10"]);
        let blank = &output[preceding];
        assert_eq!(blank.section, Some(a));
        assert_eq!(blank.in_section as usize, preceding + 1);
        assert_eq!(blank.displayed, (10 + preceding).to_string());
        assert_eq!(blank.width, output[0].width);
        assert!(blank.lines.is_empty() && blank.rects.is_empty() && blank.images.is_empty());
        for (i, number) in ["IV", "V", "VI"].into_iter().enumerate() {
            let page = &output[preceding + 1 + i];
            assert_eq!(page.section, Some(b));
            assert_eq!(page.in_section as usize, i + 1);
            assert_eq!(page.displayed, number);
            assert_eq!(running(page), [headers[i], number]);
        }
        let last = output.last().unwrap();
        assert_eq!(last.section, Some(c));
        assert_eq!(last.in_section, 1);
        assert_eq!(last.displayed, "g");
        assert_eq!(running(last), ["g"]);
        assert_eq!(body(last), "G");
    }
    Ok(())
}

#[test]
fn a_continuous_section_balances_between_two_single_column_blocks_and_changed_paper_starts_a_page()
-> Result<()> {
    let mut model = Model::default();
    let mut initial = section(8, 3600);
    initial.number_start = Some(7);
    initial.header.odd = Some(vec![HeaderRun::Text("H".into())]);
    let first = paragraph(&mut model, "A", initial)?;
    let mut middle = columns(8);
    middle.start = SectionBreak::Continuous;
    middle.separator = true;
    middle.header.odd = Some(vec![HeaderRun::Text("X".into())]);
    let p = paragraph(&mut model, "B\nC\nD\nE", middle)?;
    let mut tail = section(8, 3600);
    tail.start = SectionBreak::Continuous;
    paragraph(&mut model, "F", tail)?;
    let mut landscape = section(4, 4800);
    landscape.start = SectionBreak::Continuous;
    landscape.page.orientation = Orientation::Landscape;
    let last = paragraph(&mut model, "G", landscape)?;
    let output = pages(model)?;
    assert_eq!(output.len(), 2);
    let page = &output[0];
    assert_eq!(page.section, Some(first));
    assert_eq!(page.displayed, "7");
    assert_eq!(running(page), ["H"]);
    assert_eq!(body(page), "AB\nC\nD\nEF");
    let right = MARGIN + 1300 * EMU_PER_TWIP;
    for (index, (x, row)) in [
        (MARGIN, 0),
        (MARGIN, 1),
        (MARGIN, 2),
        (right, 1),
        (right, 2),
        (MARGIN, 3),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(page.lines[index].x, x);
        assert_eq!(top(page, index), MARGIN + row * ROW);
    }
    assert_eq!(page.rects.len(), 1);
    let separator = &page.rects[0];
    assert_eq!(separator.x, MARGIN + 1150 * EMU_PER_TWIP);
    assert_eq!(separator.y, MARGIN + ROW);
    assert_eq!(separator.height, 2 * ROW);
    assert_eq!(output[1].section, Some(last));
    assert_eq!(output[1].in_section, 1);
    assert_eq!(output[1].displayed, "8");
    assert_eq!(output[1].width, (1440 + 4800) * EMU_PER_TWIP);
    assert_eq!(
        output[1].height,
        2 * MARGIN + 4 * i64::from(ROW_TWIPS) * EMU_PER_TWIP
    );
    assert_eq!(running(&output[1]), ["X"]);
    assert_eq!(body(&output[1]), "G");
    mapping(&output, p, "B\nC\nD\nE");
    Ok(())
}

#[test]
fn next_column_sections_share_the_sheet_until_the_last_column_and_mirror_the_binding_on_page_two()
-> Result<()> {
    let mut model = word(&["noColumnBalance"])?;
    let mut paper = columns(4);
    paper.page.mirror = true;
    paper.page.gutter = 120;
    paper.page.right = 480;
    let first = paragraph(&mut model, "A\nB", paper.clone())?;
    paper.start = SectionBreak::NextColumn;
    paragraph(&mut model, "C\nD", paper.clone())?;
    let third = paragraph(&mut model, "E", paper)?;
    let output = pages(model)?;
    assert_eq!(output.len(), 2);
    assert_eq!(output[0].section, Some(first));
    assert_eq!(output[1].section, Some(third));
    assert_eq!(body(&output[0]), "A\nBC\nD");
    assert_eq!(body(&output[1]), "E");
    assert_eq!(output[0].lines[0].x, (720 + 120) * EMU_PER_TWIP);
    assert_eq!(output[0].lines[2].x, (720 + 120 + 1300) * EMU_PER_TWIP);
    assert_eq!(output[1].lines[0].x, 480 * EMU_PER_TWIP);
    assert_eq!(top(&output[0], 0), top(&output[0], 2));
    assert_eq!(top(&output[1], 0), MARGIN);
    Ok(())
}

#[test]
fn only_the_final_sheet_rebalances_and_no_column_balance_retains_normal_flow() -> Result<()> {
    let text = "A\nB\nC\nD\nE\nF\nG\nH\nI\nJ\nK\nL\nM";
    // Word levels the columns only above a continuous section, and mode 15 ignores the exception.
    for (disabled, mode, next, level) in [
        (false, 12, Some(SectionBreak::Continuous), true),
        (true, 12, Some(SectionBreak::Continuous), false),
        (true, 15, Some(SectionBreak::Continuous), true),
        (false, 15, Some(SectionBreak::NextPage), false),
        (false, 15, Some(SectionBreak::NextColumn), false),
        (false, 12, None, false),
        (false, 15, None, false),
    ] {
        let off: &[&str] = if disabled { &["noColumnBalance"] } else { &[] };
        let mut model = word(off)?;
        let mut settings = model.word_settings().clone();
        settings.compatibility_mode = Some(mode);
        model.set_word_settings(settings)?;
        let p = paragraph(&mut model, text, columns(4))?;
        if let Some(start) = next {
            let mut tail = section(4, 3600);
            tail.start = start;
            paragraph(&mut model, "Z", tail)?;
        }
        properties(
            &mut model,
            p,
            ParagraphFlow {
                widow_control: Some(false),
                ..ParagraphFlow::default()
            },
        )?;
        let output = pages(model)?;
        // A column filled to its end leaves no room below the columns.
        assert_eq!(output.len(), if level || next.is_none() { 2 } else { 3 });
        assert_eq!(printed(&output, p), text);
        mapping(&output, p, text);
        for (page, count, left) in [
            (&output[0], 8, 4),
            (&output[1], 5, if level { 3 } else { 4 }),
        ] {
            let lines: Vec<_> = page.lines.iter().filter(|line| line.object == p).collect();
            assert_eq!(lines.len(), count);
            for (i, line) in lines.into_iter().enumerate() {
                let column = usize::from(i >= left);
                assert_eq!(line.x, MARGIN + column as i64 * 1300 * EMU_PER_TWIP);
                assert_eq!(top(page, i), MARGIN + (i - column * left) as i64 * ROW);
            }
        }
    }
    Ok(())
}

fn three_columns(rows: u32) -> Section {
    let mut paper = section(rows, 3600);
    paper.columns = vec![
        Column {
            width: 900,
            gap_after: 200,
        },
        Column {
            width: 1100,
            gap_after: 200,
        },
        Column {
            width: 1200,
            gap_after: 0,
        },
    ];
    paper.separator = true;
    paper
}

/// Word 16.0.20625 draws them 0.75 points wide around the middle of the gap, with both edges on dots of 1/600 inch.
fn column_rules(page: &OutputPage, word: bool, count: usize, y: i64, height: i64) {
    assert_eq!(page.rects.len(), count);
    for (rule, x) in page.rects.iter().zip([1000, 2300]) {
        let middle = MARGIN + x * EMU_PER_TWIP;
        let (from, to) = if word {
            let dot = |at: f64| (at / 1524.).round() as i64 * 1524;
            (dot(middle as f64 - 4762.5), dot(middle as f64 + 4762.5))
        } else {
            (middle, middle + EMU_PER_TWIP)
        };
        assert_eq!((rule.x, rule.width), (from, to - from));
        assert_eq!((rule.y, rule.height), (y, height));
    }
}

/// Word 16.0.20625: they end with the longest column, its spacing included, and none stands beside an empty column.
#[test]
fn lines_between_columns_are_as_long_as_the_longest_column() -> Result<()> {
    for (after, height) in [(200, 2 * ROW), (400, ROW + 400 * EMU_PER_TWIP)] {
        let mut model = word(&[])?;
        let id = paragraph(&mut model, "A\nB\nC", three_columns(6))?;
        let mut props = model.paragraph_properties(id)?.clone();
        props.breaks = vec![(3, Break::Column)];
        props.flow.after = Some(after);
        model.set_paragraph_properties(id, props)?;
        let output = pages(model)?;
        assert_eq!(output.len(), 1);
        column_rules(&output[0], true, 1, MARGIN, height);
    }
    Ok(())
}

#[test]
fn next_column_sections_draw_each_rule_once_for_the_whole_shared_sheet() -> Result<()> {
    for (word, mut model) in [
        (false, Model::default()),
        (true, word(&["noColumnBalance"])?),
    ] {
        let mut paper = three_columns(4);
        let first = paragraph(&mut model, "A", paper.clone())?;
        paper.start = SectionBreak::NextColumn;
        paragraph(&mut model, "B", paper.clone())?;
        paragraph(&mut model, "C", paper)?;
        let output = pages(model)?;
        assert_eq!(output.len(), 1);
        let page = &output[0];
        assert_eq!(page.section, Some(first));
        assert_eq!(body(page), "ABC");
        for (i, offset) in [0, 1100, 2400].into_iter().enumerate() {
            assert_eq!(page.lines[i].x, MARGIN + offset * EMU_PER_TWIP);
            assert_eq!(top(page, i), MARGIN);
        }
        let whole = page.height - 2 * MARGIN;
        column_rules(page, word, 2, MARGIN, if word { ROW } else { whole });
    }
    Ok(())
}

#[test]
fn continuous_tail_starts_after_the_tallest_column_and_limits_all_previous_alignments() -> Result<()>
{
    let mut model = word(&["noColumnBalance"])?;
    paragraph(&mut model, "P", section(8, 3600))?;
    let mut paper = three_columns(8);
    paper.start = SectionBreak::Continuous;
    paper.vertical_alignment = PageAlignment::Bottom;
    paragraph(&mut model, "A\nB\nC", paper.clone())?;
    paper.start = SectionBreak::NextColumn;
    paper.vertical_alignment = PageAlignment::Center;
    paragraph(&mut model, "D", paper.clone())?;
    paper.vertical_alignment = PageAlignment::Bottom;
    paragraph(&mut model, "E\nF", paper)?;
    let mut tail = section(8, 3600);
    tail.start = SectionBreak::Continuous;
    paragraph(&mut model, "G", tail)?;
    let output = pages(model)?;
    assert_eq!(output.len(), 1);
    let page = &output[0];
    assert_eq!(body(page), "PA\nB\nCDE\nFG");
    for (i, row) in [0, 1, 2, 3, 2, 2, 3, 4].into_iter().enumerate() {
        assert_eq!(top(page, i), MARGIN + row * ROW);
    }
    column_rules(page, true, 2, MARGIN + ROW, 3 * ROW);
    Ok(())
}

#[test]
fn exhausting_columns_changing_paper_and_padding_for_parity_each_close_their_own_sheet()
-> Result<()> {
    let mut model = word(&["noColumnBalance"])?;
    let mut paper = three_columns(4);
    paragraph(&mut model, "A", paper.clone())?;
    paper.start = SectionBreak::NextColumn;
    for value in ["B", "C", "D", "E"] {
        paragraph(&mut model, value, paper.clone())?;
    }
    let mut taller = three_columns(6);
    taller.start = SectionBreak::NextColumn;
    let changed = paragraph(&mut model, "F", taller.clone())?;
    taller.start = SectionBreak::OddPage;
    let last = paragraph(&mut model, "G", taller)?;
    let output = pages(model)?;
    assert_eq!(
        output.iter().map(body).collect::<Vec<_>>(),
        ["ABC", "DE", "F", "", "G"]
    );
    for (i, page) in output.iter().enumerate() {
        assert_eq!(page.physical as usize, i + 1);
        assert_eq!(page.parity_blank, i == 3);
        let rows = if i < 2 { 4 } else { 6 };
        let height = rows * i64::from(ROW_TWIPS) * EMU_PER_TWIP;
        assert_eq!(page.height, 2 * MARGIN + height);
        if page.parity_blank {
            assert!(page.rects.is_empty() && page.lines.is_empty());
        } else {
            // One line between each two columns that hold a letter.
            column_rules(page, true, body(page).len() - 1, MARGIN, ROW);
            assert_eq!(page.lines[0].x, MARGIN);
            assert_eq!(top(page, 0), MARGIN);
        }
    }
    assert_eq!(output[2].section, Some(changed));
    assert_eq!(output[3].section, Some(changed));
    assert_eq!(output[4].section, Some(last));
    Ok(())
}

#[test]
fn next_column_separator_changes_preserve_the_previous_extent_without_overpainting() -> Result<()> {
    for (flags, rows) in [
        ([true, false, false], 1),
        ([false, true, false], 2),
        ([true, false, true], 2),
    ] {
        let mut model = word(&["noColumnBalance"])?;
        let mut paper = three_columns(4);
        for (value, enabled) in ["A", "B\nC", "D"].into_iter().zip(flags) {
            paper.separator = enabled;
            paragraph(&mut model, value, paper.clone())?;
            paper.start = SectionBreak::NextColumn;
        }
        let output = pages(model)?;
        assert_eq!(output.len(), 1);
        let page = &output[0];
        assert_eq!(body(page), "AB\nCD");
        column_rules(page, true, 2, MARGIN, rows * ROW);
    }
    Ok(())
}

#[test]
fn vertical_alignment_distributes_only_the_unused_height_inside_the_page_margins() -> Result<()> {
    for mode in [
        PageAlignment::Top,
        PageAlignment::Center,
        PageAlignment::Bottom,
        PageAlignment::Justify,
    ] {
        let mut paper = section(8, 2400);
        paper.vertical_alignment = mode;
        let mut model = Model::default();
        paragraph(&mut model, "A", paper)?;
        model.insert(Object::Paragraph("B".into()))?;
        model.insert(Object::Paragraph("C".into()))?;
        let output = pages(model)?;
        assert_eq!(output.len(), 1);
        let page = &output[0];
        let spare = 8 * i64::from(ROW_TWIPS) * EMU_PER_TWIP - 3 * ROW;
        for i in 0..3 {
            let shift = match mode {
                PageAlignment::Top => 0,
                PageAlignment::Center => spare / 2,
                PageAlignment::Bottom => spare,
                PageAlignment::Justify => spare * i as i64 / 2,
            };
            assert_eq!(top(page, i), MARGIN + i as i64 * ROW + shift);
        }
    }
    Ok(())
}

/// Word 16.0.20625: the spacing after the last paragraph counts as text, in modes 12 and 15.
#[test]
fn vertical_alignment_keeps_the_spacing_after_the_last_paragraph() -> Result<()> {
    for mode in [
        PageAlignment::Center,
        PageAlignment::Bottom,
        PageAlignment::Justify,
    ] {
        let mut paper = section(8, 2400);
        paper.vertical_alignment = mode;
        let mut model = word(&[])?;
        paragraph(&mut model, "A", paper)?;
        model.insert(Object::Paragraph("B".into()))?;
        model.insert(Object::Paragraph("C".into()))?;
        let after = ParagraphFlow {
            after: Some(200),
            ..ParagraphFlow::default()
        };
        for id in model.order().to_vec() {
            properties(&mut model, id, after.clone())?;
        }
        let output = pages(model)?;
        let page = &output[0];
        let step = ROW + 200 * EMU_PER_TWIP;
        let spare = 8 * i64::from(ROW_TWIPS) * EMU_PER_TWIP - 3 * step;
        for i in 0..3 {
            let shift = match mode {
                PageAlignment::Center => spare / 2,
                PageAlignment::Justify => spare * i as i64 / 2,
                _ => spare,
            };
            assert_eq!(top(page, i), MARGIN + i as i64 * step + shift);
        }
    }
    Ok(())
}

/// Word 16.0.20625: footnotes keep the text of their page at the top, only a stretched page stays stretched.
#[test]
fn a_page_with_footnotes_is_stretched_but_neither_centered_nor_lowered() -> Result<()> {
    for (mode, moved) in [
        (PageAlignment::Center, false),
        (PageAlignment::Bottom, false),
        (PageAlignment::Justify, true),
    ] {
        let mut paper = section(8, 2400);
        paper.vertical_alignment = mode;
        let mut model = word(&[])?;
        let id = paragraph(&mut model, "A", paper)?;
        let mut props = model.paragraph_properties(id)?.clone();
        props.references = vec![TextReference {
            bytes: 1..1,
            kind: ReferenceKind::Footnote(eoc_model::Note {
                citation: None,
                body: "F".into(),
                format: Default::default(),
            }),
        }];
        model.set_paragraph_properties(id, props)?;
        let last = model.insert(Object::Paragraph("B".into()))?;
        let output = pages(model)?;
        let lines = &output[0].lines;
        assert_eq!(top(&output[0], 0), MARGIN);
        let b = lines.iter().position(|line| line.object == last).unwrap();
        assert_eq!(top(&output[0], b) > MARGIN + ROW, moved);
    }
    Ok(())
}

#[test]
fn nonfinal_vertical_alignment_cannot_push_a_closed_region_through_the_next_section() -> Result<()>
{
    for mode in [
        PageAlignment::Center,
        PageAlignment::Bottom,
        PageAlignment::Justify,
    ] {
        let mut model = Model::default();
        let mut first = section(8, 2400);
        first.vertical_alignment = mode;
        paragraph(&mut model, "A\nB", first)?;
        let mut next = section(8, 2400);
        next.start = SectionBreak::Continuous;
        paragraph(&mut model, "C", next)?;
        let output = pages(model)?;
        assert_eq!(output.len(), 1);
        let page = &output[0];
        assert_eq!(body(page), "A\nBC");
        assert_eq!(top(page, 0), MARGIN);
        assert_eq!(top(page, 1), MARGIN + ROW);
        assert_eq!(top(page, 2), MARGIN + 2 * ROW);
    }
    Ok(())
}

fn keep() -> ParagraphFlow {
    ParagraphFlow {
        keep_next: Some(true),
        ..ParagraphFlow::default()
    }
}

#[test]
fn keeping_the_next_paragraph_respects_its_first_legal_split() -> Result<()> {
    for widow in [false, true] {
        let mut model = Model::default();
        paragraph(&mut model, "A\nB", section(4, 2400))?;
        add(&mut model, "C", keep())?;
        let next = add(
            &mut model,
            "D\nE\nF",
            ParagraphFlow {
                widow_control: Some(widow),
                ..ParagraphFlow::default()
            },
        )?;
        let output = pages(model)?;
        assert_eq!(output.len(), 2);
        let expected = if widow {
            ["A\nB", "CD\nE\nF"]
        } else {
            ["A\nBCD\n", "E\nF"]
        };
        assert_eq!(output.iter().map(body).collect::<Vec<_>>(), expected);
        mapping(&output, next, "D\nE\nF");
    }
    Ok(())
}

#[test]
fn keep_lines_moves_a_whole_paragraph_and_an_overheight_one_starts_on_a_fresh_page_once()
-> Result<()> {
    for (value, expected) in [
        ("C\nD\nE", vec!["A\nB", "C\nD\nE"]),
        ("C\nD\nE\nF\nG\nH", vec!["A\nB", "C\nD\nE\nF\n", "G\nH"]),
    ] {
        let mut model = Model::default();
        paragraph(&mut model, "A\nB", section(4, 2400))?;
        let p = add(
            &mut model,
            value,
            ParagraphFlow {
                keep_lines: Some(true),
                widow_control: Some(false),
                ..ParagraphFlow::default()
            },
        )?;
        let output = pages(model)?;
        assert_eq!(output.iter().map(body).collect::<Vec<_>>(), expected);
        assert_eq!(printed(&output, p), value);
        mapping(&output, p, value);
        assert!(output.iter().all(|page| top(page, 0) == MARGIN));
    }
    Ok(())
}

#[test]
fn keeping_a_chain_rolls_back_the_first_attempt_including_footnote_numbers_and_separators()
-> Result<()> {
    let mut model = Model::default();
    paragraph(&mut model, "A\nB\nC", section(6, 2400))?;
    let d = add(&mut model, "D", keep())?;
    let mut props = model.paragraph_properties(d)?.clone();
    props.references.push(TextReference {
        bytes: 1..1,
        kind: ReferenceKind::Footnote(eoc_model::Note {
            citation: None,
            body: "F".into(),
            format: Default::default(),
        }),
    });
    model.set_paragraph_properties(d, props)?;
    add(&mut model, "E", keep())?;
    add(
        &mut model,
        "G\nH",
        ParagraphFlow {
            keep_lines: Some(true),
            ..ParagraphFlow::default()
        },
    )?;
    let output = pages(model)?;
    assert_eq!(
        output.iter().map(body).collect::<Vec<_>>(),
        ["A\nB\nC", "DEG\nH"]
    );
    assert_eq!(printed(&output, d), "D11 F");
    assert!(running(&output[0]).is_empty() && output[0].rects.is_empty());
    assert_eq!(running(&output[1]), ["1", "1 F"]);
    assert_eq!(output[1].rects.len(), 1);
    assert_eq!(top(&output[1], 0), MARGIN);
    Ok(())
}

#[test]
fn an_oversized_keep_next_chain_flows_across_pages_without_a_blank_first_page_or_lost_text()
-> Result<()> {
    for prefix in [false, true] {
        let mut model = Model::default();
        if prefix {
            paragraph(&mut model, "A\nB", section(3, 2400))?;
        }
        let first = if prefix {
            add(&mut model, "C", keep())?
        } else {
            let p = paragraph(&mut model, "C", section(3, 2400))?;
            properties(&mut model, p, keep())?;
            p
        };
        for text in ["D", "E", "F"] {
            add(&mut model, text, keep())?;
        }
        model.insert(Object::Paragraph("G".into()))?;
        let output = pages(model)?;
        let start = usize::from(prefix);
        assert_eq!(output.len(), start + 2);
        if prefix {
            assert_eq!(body(&output[0]), "A\nB");
        }
        assert_eq!(body(&output[start]), "CDE");
        assert_eq!(body(&output[start + 1]), "FG");
        assert_eq!(output[start].lines[0].object, first);
        assert!(output.iter().all(|page| !page.lines.is_empty()));
    }
    Ok(())
}

#[test]
fn explicit_page_and_column_boundaries_override_automatic_keep_requests() -> Result<()> {
    let mut model = word(&["noColumnBalance"])?;
    let first = paragraph(&mut model, "A", columns(5))?;
    properties(&mut model, first, keep())?;
    let p = add(
        &mut model,
        "B\nC",
        ParagraphFlow {
            page_break_before: Some(true),
            keep_lines: Some(true),
            keep_next: Some(true),
            ..ParagraphFlow::default()
        },
    )?;
    let mut props = model.paragraph_properties(p)?.clone();
    props.breaks.push((1, Break::Column));
    model.set_paragraph_properties(p, props)?;
    add(
        &mut model,
        "D",
        ParagraphFlow {
            column_break_before: Some(true),
            ..ParagraphFlow::default()
        },
    )?;
    let output = pages(model)?;
    assert_eq!(
        output.iter().map(body).collect::<Vec<_>>(),
        ["A", "B\nC", "D"]
    );
    assert_eq!(output[1].lines[0].x, MARGIN);
    assert_eq!(output[1].lines[1].x, MARGIN + 1300 * EMU_PER_TWIP);
    assert_eq!(output[1].lines[0].baseline, output[1].lines[1].baseline);
    assert_eq!(output[2].lines[0].x, MARGIN);
    Ok(())
}

#[test]
fn widow_control_protects_both_edges_and_three_lines_move_together_when_they_fit() -> Result<()> {
    for (prefix, value, first, last) in [
        ("A\nB\nC", "D\nE\nF\nG", "A\nB\nC", "D\nE\nF\nG"),
        ("A", "B\nC\nD\nE", "AB\nC\n", "D\nE"),
        ("A\nB", "C\nD\nE", "A\nB", "C\nD\nE"),
        ("A\nB\nC", "D\nE", "A\nB\nC", "D\nE"),
    ] {
        let mut model = Model::default();
        paragraph(&mut model, prefix, section(4, 2400))?;
        let p = add(
            &mut model,
            value,
            ParagraphFlow {
                widow_control: Some(true),
                ..ParagraphFlow::default()
            },
        )?;
        let output = pages(model)?;
        assert_eq!(output.iter().map(body).collect::<Vec<_>>(), [first, last]);
        assert_eq!(printed(&output, p), value);
        mapping(&output, p, value);
    }
    Ok(())
}

#[test]
fn implicit_word_widow_control_does_not_turn_into_direct_formatting_or_change_other_inputs()
-> Result<()> {
    for (word_input, explicit, carry) in [
        (true, None, true),
        (true, Some(false), false),
        (false, None, false),
        (false, Some(true), true),
    ] {
        let mut model = if word_input {
            word(&[])?
        } else {
            Model::default()
        };
        paragraph(&mut model, "A\nB", section(4, 2400))?;
        let p = add(
            &mut model,
            "C\nD\nE",
            ParagraphFlow {
                widow_control: explicit,
                ..ParagraphFlow::default()
            },
        )?;
        let snapshot = Document::new(model)?.snapshot()?;
        let output = paginate(&snapshot, &mut fonts(), &options())?;
        assert_eq!(output.len(), 2);
        assert_eq!(body(&output[0]), if carry { "A\nB" } else { "A\nBC\nD\n" });
        assert_eq!(body(&output[1]), if carry { "C\nD\nE" } else { "E" });
        assert_eq!(
            snapshot.model().paragraph_properties(p)?.flow.widow_control,
            explicit
        );
    }
    Ok(())
}

#[test]
fn widow_control_carries_the_penultimate_line_on_later_pages_and_degrades_on_one_line_paper()
-> Result<()> {
    let value = "A\nB\nC\nD\nE\nF\nG\nH\nI";
    for rows in [1, 4] {
        let mut model = Model::default();
        let p = paragraph(&mut model, value, section(rows, 2400))?;
        properties(
            &mut model,
            p,
            ParagraphFlow {
                widow_control: Some(true),
                ..ParagraphFlow::default()
            },
        )?;
        let output = pages(model)?;
        if rows == 4 {
            assert_eq!(
                output.iter().map(body).collect::<Vec<_>>(),
                ["A\nB\nC\nD\n", "E\nF\nG\n", "H\nI"]
            );
        } else {
            assert_eq!(output.len(), 9);
            assert!(output.iter().all(|page| page.lines.len() == 1));
        }
        assert_eq!(printed(&output, p), value);
        mapping(&output, p, value);
    }
    Ok(())
}

#[test]
fn balancing_does_not_split_an_indivisible_unit_that_fits_the_full_column() -> Result<()> {
    for (keep_lines, widow_control) in [(true, false), (false, true)] {
        let mut model = Model::default();
        let id = paragraph(&mut model, "A\nB\nC", columns(5))?;
        properties(
            &mut model,
            id,
            ParagraphFlow {
                keep_lines: Some(keep_lines),
                widow_control: Some(widow_control),
                ..ParagraphFlow::default()
            },
        )?;
        let output = pages(model)?;
        assert_eq!(output.len(), 1);
        assert_eq!(body(&output[0]), "A\nB\nC");
        assert!(output[0].lines.iter().all(|l| l.x == MARGIN));
    }
    let mut model = Model::default();
    let id = paragraph(&mut model, "A", columns(5))?;
    properties(&mut model, id, keep())?;
    add(&mut model, "B", keep())?;
    add(&mut model, "C", ParagraphFlow::default())?;
    let output = pages(model)?;
    assert_eq!(output.len(), 1);
    assert!(output[0].lines.iter().all(|l| l.x == MARGIN));
    assert_eq!(body(&output[0]), "ABC");
    Ok(())
}
