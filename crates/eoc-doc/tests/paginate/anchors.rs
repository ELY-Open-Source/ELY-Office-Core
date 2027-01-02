use super::*;
use eoc_model::{DrawingStyle, EditTarget};

fn attach(
    model: &mut Model,
    owner: ObjectId,
    at: usize,
    wrap: WrapMode,
    horizontal: HorizontalOrigin,
    vertical: VerticalOrigin,
) -> Result<ObjectId> {
    let id = model.insert(Object::Drawing(picture()))?;
    model.set_picture_layout(
        id,
        PictureLayout {
            wrap,
            horizontal,
            vertical,
            locked: wrap != WrapMode::Inline,
            ..PictureLayout::default()
        },
    )?;
    model.set_picture_anchor(id, owner, at)?;
    Ok(id)
}

#[test]
fn utf8_anchor_uses_the_measured_character_and_follows_a_manual_break() -> Result<()> {
    let mut model = Model::default();
    let owner = paragraph(&mut model, "ABC\nDE中", section(5, 2600))?;
    let mut props = model.paragraph_properties(owner)?.clone();
    props.breaks = vec![(3, Break::Page)];
    model.set_paragraph_properties(owner, props)?;
    let id = attach(
        &mut model,
        owner,
        6,
        WrapMode::InFront,
        HorizontalOrigin::Character,
        VerticalOrigin::Line,
    )?;
    let document = Document::new(model)?;
    let base = document.snapshot()?;
    let check = |snapshot: &eoc_model::Snapshot, at: usize| -> Result<i64> {
        let out = paginate(snapshot, &mut fonts(), &options())?;
        assert_eq!(out.len(), 2);
        assert!(out[0].images.is_empty());
        assert_eq!(out[1].images.len(), 1);
        let img = out[1].images[0];
        let (line, c) = out[1]
            .lines
            .iter()
            .flat_map(|l| l.line.clusters.iter().map(move |c| (l, c)))
            .find(|(_, c)| c.bytes.start == at)
            .unwrap();
        assert_eq!(img.object, id);
        assert_eq!(img.x, line.x + c.start);
        assert_eq!(img.y, line.baseline - line.line.ascent);
        Ok(img.x)
    };
    let old = check(&base, 6)?;
    let changed = document.edit(base.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(owner), &[(4..5, "")])
    })?;
    assert_eq!(changed.model().picture_anchor(id)?, Some((owner, 5)));
    assert!(check(&changed, 5)? < old);
    assert_eq!(check(&base, 6)?, old);
    Ok(())
}

#[test]
fn square_wrap_reflows_owner_its_following_table_and_next_page_after_resizing() -> Result<()> {
    let mut model = Model::default();
    let owner = paragraph(&mut model, "A", section(3, 2200))?;
    let pic = attach(
        &mut model,
        owner,
        0,
        WrapMode::Square,
        HorizontalOrigin::Column,
        VerticalOrigin::Paragraph,
    )?;
    let mut table = Table::new(1, 1)?;
    table.set(
        0,
        0,
        Cell {
            text: "B".into(),
            ..Cell::default()
        },
    )?;
    table.set_document_layout(TableLayout {
        fixed: true,
        widths: vec![2200],
        ..TableLayout::default()
    })?;
    let tab = model.insert(Object::Table(table))?;
    let last = model.insert(Object::Paragraph("C".into()))?;
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    let original = paginate(&before, &mut fonts(), &options())?;
    assert_eq!(original.len(), 1);
    assert_eq!(original[0].lines[0].x, MARGIN + ROW);
    assert_eq!(original[0].lines[1].object, tab);
    assert_eq!(original[0].lines[1].baseline, MARGIN + ROW + ASCENT);
    let mut resized = picture();
    resized.height_emu = 2 * ROW as u64;
    let after = doc.edit(before.version(), |tx| {
        tx.replace(pic, Object::Drawing(resized))
    })?;
    let output = paginate(&after, &mut fonts(), &options())?;
    assert_eq!(output.len(), 2);
    assert_eq!(output[0].lines[1].baseline, MARGIN + 2 * ROW + ASCENT);
    assert_eq!(output[1].lines[0].object, last);
    assert_eq!(output[1].lines[0].baseline, MARGIN + ASCENT);
    Ok(())
}

#[test]
fn removing_preceding_text_moves_the_whole_locked_group_to_the_previous_page() -> Result<()> {
    let mut model = Model::default();
    let prior = paragraph(&mut model, "A\nB", section(2, 2200))?;
    let owner = model.insert(Object::Paragraph("C".into()))?;
    let id = attach(
        &mut model,
        owner,
        1,
        WrapMode::Behind,
        HorizontalOrigin::Column,
        VerticalOrigin::Line,
    )?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let original = paginate(&base, &mut fonts(), &options())?;
    assert_eq!(original.len(), 2);
    assert!(original[0].images.is_empty());
    assert_eq!(original[1].images[0].y, MARGIN);
    let updated = doc.edit(base.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(prior), &[(1..3, "")])
    })?;
    let output = paginate(&updated, &mut fonts(), &options())?;
    assert_eq!(output.len(), 1);
    let img = output[0].images[0];
    assert_eq!(img.object, id);
    assert!(img.behind);
    assert_eq!(img.y, MARGIN + ROW);
    let moved = doc.edit(updated.version(), |tx| tx.move_to(owner, 0))?;
    assert_eq!(moved.model().order(), &[owner, id, prior]);
    let after_move = paginate(&moved, &mut fonts(), &options())?;
    // The page setup stays with the text, so what moves to its front gets no page of its own.
    assert_eq!(after_move.len(), 1);
    assert_eq!(after_move[0].images[0].y, MARGIN);
    assert_eq!(
        after_move[0].lines[0].baseline - after_move[0].lines[0].line.ascent,
        after_move[0].images[0].y
    );
    assert_eq!(after_move[0].section, Some(owner));
    Ok(())
}

#[test]
fn rotation_uses_visual_bounds_but_keeps_the_pivot_and_source_layer_order() -> Result<()> {
    let mut model = Model::default();
    let owner = paragraph(&mut model, "A", section(5, 2400))?;
    let mut ids = Vec::new();
    for level in [90, 10, 10] {
        let id = attach(
            &mut model,
            owner,
            0,
            WrapMode::InFront,
            HorizontalOrigin::Column,
            VerticalOrigin::Paragraph,
        )?;
        model.set_picture_layer(id, level)?;
        ids.push(id);
    }
    let mut drawing = picture();
    drawing.width_emu = 400_000;
    drawing.height_emu = 100_000;
    model.replace(ids[1], Object::Drawing(drawing))?;
    model.set_drawing_style(
        ids[1],
        DrawingStyle {
            angle: 90 * 60_000,
            flip_y: true,
            ..Default::default()
        },
    )?;
    let doc = Document::new(model)?;
    let snap = doc.snapshot()?;
    let result = paginate(&snap, &mut fonts(), &options())?;
    let images = &result[0].images;
    assert_eq!(
        images.iter().map(|p| p.object).collect::<Vec<_>>(),
        [ids[1], ids[2], ids[0]]
    );
    assert_eq!(snap.model().order()[1..], ids);
    let img = images[0];
    assert_eq!(
        (img.x, img.y, img.width, img.height),
        (MARGIN, MARGIN, 400_000, 100_000)
    );
    assert_eq!(
        (img.bounds.left, img.bounds.top),
        (MARGIN + 150_000, MARGIN - 150_000)
    );
    assert_eq!(
        (img.bounds.right, img.bounds.bottom),
        (MARGIN + 250_000, MARGIN + 250_000)
    );
    Ok(())
}

#[test]
fn top_bottom_on_the_last_line_retries_with_its_anchor_without_an_orphan_or_duplicate() -> Result<()>
{
    let mut model = Model::default();
    paragraph(&mut model, "A\nB", section(3, 2100))?;
    let owner = model.insert(Object::Paragraph("C".into()))?;
    let pic = attach(
        &mut model,
        owner,
        0,
        WrapMode::TopBottom,
        HorizontalOrigin::Column,
        VerticalOrigin::Paragraph,
    )?;
    let output = pages(model)?;
    assert_eq!(output.len(), 2);
    assert!(output[0].images.is_empty());
    assert_eq!(output[1].images.len(), 1);
    assert_eq!(output[1].images[0].object, pic);
    assert_eq!(output[1].images[0].y, MARGIN);
    assert_eq!(output[1].lines[0].baseline, MARGIN + ROW + ASCENT);
    Ok(())
}

#[test]
fn inline_width_includes_both_distances_and_the_next_line_keeps_source_offsets() -> Result<()> {
    let mut model = Model::default();
    let p = paragraph(&mut model, "AB", section(5, 585))?;
    let id = model.insert(Object::Drawing(picture()))?;
    model.set_picture_layout(
        id,
        PictureLayout {
            distances: [14_000, 12_000, 9_000, 15_000],
            ..Default::default()
        },
    )?;
    model.set_picture_anchor(id, p, 1)?;
    let output = pages(model)?;
    assert_eq!(output.len(), 1);
    let page = &output[0];
    assert_eq!(page.images.len(), 1);
    let img = page.images[0];
    let text: Vec<_> = page.lines.iter().filter(|l| l.source.is_some()).collect();
    assert_eq!(text.len(), 2);
    assert_eq!(text[0].source, Some(0..1));
    assert_eq!(text[1].source, Some(1..2));
    assert_eq!(img.y, MARGIN + 14_000);
    assert_eq!(img.y + ROW, text[0].baseline);
    assert_eq!(img.x, text[0].x + text[0].line.advance + 15_000);
    assert!(text[1].baseline > text[0].baseline);
    assert_eq!(text[1].x, MARGIN);
    assert_eq!(printed(&output, p), "AB");
    mapping(&output, p, "AB");
    Ok(())
}

#[test]
fn float_inline_and_note_share_a_paragraph_without_turning_an_image_into_text() -> Result<()> {
    let mut model = Model::default();
    let p = paragraph(&mut model, "ABCD", section(8, 3000))?;
    let mut props = model.paragraph_properties(p)?.clone();
    props.references = vec![TextReference {
        bytes: 1..1,
        kind: ReferenceKind::Footnote(eoc_model::Note {
            citation: None,
            body: "N".into(),
            format: Default::default(),
        }),
    }];
    model.set_paragraph_properties(p, props)?;
    let i = attach(
        &mut model,
        p,
        2,
        WrapMode::Inline,
        HorizontalOrigin::Page,
        VerticalOrigin::Page,
    )?;
    let f = attach(
        &mut model,
        p,
        3,
        WrapMode::Behind,
        HorizontalOrigin::Character,
        VerticalOrigin::Line,
    )?;
    let output = pages(model)?;
    assert_eq!(output.len(), 1);
    let page = &output[0];
    assert_eq!(page.images.len(), 2);
    let inline = page.images.iter().find(|v| v.object == i).unwrap();
    let float = page.images.iter().find(|v| v.object == f).unwrap();
    let b = page
        .lines
        .iter()
        .find(|l| l.source.as_ref().is_some_and(|r| r.contains(&1)))
        .unwrap();
    let c = page
        .lines
        .iter()
        .find(|l| l.source.as_ref().is_some_and(|r| r.contains(&2)))
        .unwrap();
    assert_eq!(b.baseline, c.baseline);
    assert_eq!(b.x + b.line.advance, inline.x);
    assert_eq!(c.x, inline.x + inline.width);
    assert_eq!(
        float.x,
        c.x + c
            .line
            .clusters
            .iter()
            .find(|k| &c.text[k.bytes.clone()] == "D")
            .unwrap()
            .start
    );
    assert!(
        page.lines
            .iter()
            .any(|l| l.source.is_none() && l.text[l.line.bytes.clone()].contains('1'))
    );
    assert!(
        page.lines
            .iter()
            .all(|l| !l.text[l.line.bytes.clone()].contains('\u{fffc}'))
    );
    Ok(())
}

#[test]
fn a_top_bottom_picture_that_would_leave_the_page_moves_with_its_anchor_line() -> Result<()> {
    let build = |rows: i64| -> Result<(Model, ObjectId)> {
        let mut model = Model::default();
        paragraph(&mut model, "A\nB\nC\nD", section(5, 2100))?;
        let owner = model.insert(Object::Paragraph("E".into()))?;
        let pic = attach(
            &mut model,
            owner,
            0,
            WrapMode::TopBottom,
            HorizontalOrigin::Column,
            VerticalOrigin::Paragraph,
        )?;
        let mut drawing = picture();
        drawing.height_emu = (rows * ROW) as u64;
        model.replace(pic, Object::Drawing(drawing))?;
        Ok((model, pic))
    };
    let output = pages(build(4)?.0)?;
    assert_eq!(output.len(), 2);
    assert!(output[0].images.is_empty());
    assert_eq!(output[1].images[0].y, MARGIN);
    assert_eq!(output[1].lines[0].baseline, MARGIN + 4 * ROW + ASCENT);
    let (model, pic) = build(12)?;
    assert!(matches!(pages(model), Err(PaginationError::Overflow(id)) if id == pic));
    Ok(())
}

#[test]
fn a_top_bottom_picture_of_its_own_moves_to_the_next_page_instead_of_leaving_it() -> Result<()> {
    let build = |rows: i64| -> Result<(Model, ObjectId)> {
        let mut model = Model::default();
        paragraph(&mut model, "A\nB", section(3, 2100))?;
        let mut drawing = picture();
        drawing.height_emu = (rows * ROW) as u64;
        let pic = model.insert(Object::Drawing(drawing))?;
        model.set_picture_layout(
            pic,
            PictureLayout {
                wrap: WrapMode::TopBottom,
                horizontal: HorizontalOrigin::Column,
                vertical: VerticalOrigin::Paragraph,
                ..PictureLayout::default()
            },
        )?;
        model.insert(Object::Paragraph("C".into()))?;
        Ok((model, pic))
    };
    let (model, pic) = build(4)?;
    let output = pages(model)?;
    assert!(output[0].images.is_empty());
    assert_eq!(output[1].images.len(), 1);
    assert_eq!(
        (output[1].images[0].object, output[1].images[0].y),
        (pic, MARGIN)
    );
    let (model, pic) = build(12)?;
    assert!(matches!(pages(model), Err(PaginationError::Overflow(id)) if id == pic));
    Ok(())
}

/// Measured in Word 16.0.20625.
#[test]
fn equations_without_text_are_centred_in_full_size_and_others_stand_in_their_line() -> Result<()> {
    let column = 2600 * EMU_PER_TWIP;
    let indents = (400 * EMU_PER_TWIP, 200 * EMU_PER_TWIP);
    let mut sizes = Vec::new();
    for (text, count) in [("", 1), ("", 2), ("\n", 1), ("A", 1), (" ", 1)] {
        let mut model = Model::default();
        let owner = paragraph(&mut model, text, section(20, 2600))?;
        let mut props = model.paragraph_properties(owner)?.clone();
        props.flow.start = Some(400);
        props.flow.end = Some(200);
        props.flow.first_line = Some(300);
        model.set_paragraph_properties(owner, props)?;
        model.set_paragraph_format(
            owner,
            ParagraphFormat {
                alignment: Some(Alignment::End),
                ..ParagraphFormat::default()
            },
        )?;
        for _ in 0..count {
            let id = model.insert(Object::Equation(fraction()))?;
            model.set_picture_anchor(id, owner, 0)?;
        }
        let output = pages(model)?;
        let printed = &output[0].equations;
        assert_eq!(printed.len(), count, "{text:?}");
        let (first, last) = (&printed[0], &printed[count - 1]);
        let left = first.x - MARGIN - indents.0;
        let right = MARGIN + column - indents.1 - last.x - last.layout.width_emu();
        let alone = text.trim_end_matches('\n').is_empty();
        assert_eq!((left - right).abs() <= 1, alone, "{text:?} {left} {right}");
        sizes.push(first.layout.height_emu());
    }
    assert_eq!(sizes[0], sizes[1]);
    assert_eq!(sizes[0], sizes[2]);
    assert!(sizes[3] < sizes[0] && sizes[4] == sizes[3]);
    Ok(())
}

/// Measured in Word 16.0.20625.
#[test]
fn an_equation_wider_than_its_column_starts_at_its_edge_and_is_named_once_it_leaves_the_page()
-> Result<()> {
    let wide = |letters: usize| Equation::Fraction {
        numerator: Box::new(Equation::Atom("A".repeat(letters))),
        denominator: Box::new(Equation::Atom("2".into())),
    };
    for (text, at) in [("", 0), ("AB", 1)] {
        for anchored in [true, false] {
            // Beside text the letters of a fraction are smaller.
            let few = if anchored && !text.is_empty() { 26 } else { 18 };
            for (letters, named) in [(few, false), (80, true)] {
                let mut model = Model::default();
                let equation = Object::Equation(wide(letters));
                let id = if anchored {
                    let owner = paragraph(&mut model, text, section(20, 2600))?;
                    let id = model.insert(equation)?;
                    model.set_picture_anchor(id, owner, at)?;
                    id
                } else {
                    let id = model.insert(equation)?;
                    paragraph(&mut model, text, section(20, 2600))?;
                    id
                };
                let output = pages(model)?;
                let printed = &output[0].equations[0];
                let width = printed.layout.width_emu();
                let (column, page) = (2600 * EMU_PER_TWIP, 4040 * EMU_PER_TWIP);
                assert!(width > column, "{letters} {width}");
                assert_eq!(MARGIN + width > page, named, "{letters} {width}");
                assert_eq!(printed.x, MARGIN);
                let cut: Vec<_> = output[0]
                    .overflow
                    .iter()
                    .map(|o| (o.object, o.cause))
                    .collect();
                let expected = [(id, eoc_doc::OverflowCause::BesidePage)];
                assert_eq!(cut, expected[..usize::from(named)], "{text:?} {anchored}");
            }
        }
    }
    Ok(())
}

/// Measured in Word 16.0.20625.
#[test]
fn an_equation_alone_is_drawn_lower_by_the_space_before_it_once_more() -> Result<()> {
    let build = |text: &str, before: u32, first: bool| -> Result<(i64, i64)> {
        let mut model = word(&[])?;
        let flow = |before, after| ParagraphFlow {
            before: Some(before),
            after: Some(after),
            ..ParagraphFlow::default()
        };
        if !first {
            let id = paragraph(&mut model, "A", section(20, 2600))?;
            let mut props = model.paragraph_properties(id)?.clone();
            props.flow = flow(0, 100);
            model.set_paragraph_properties(id, props)?;
        }
        let owner = model.insert(Object::Paragraph(text.into()))?;
        let mut props = model.paragraph_properties(owner)?.clone();
        props.flow = flow(before, 0);
        if first {
            props.section = Some(Box::new(section(20, 2600)));
        }
        model.set_paragraph_properties(owner, props)?;
        let id = model.insert(Object::Equation(fraction()))?;
        model.set_picture_anchor(id, owner, 0)?;
        let last = model.insert(Object::Paragraph("B".into()))?;
        let output = pages(model)?;
        let line = output[0].lines.iter().find(|line| line.object == last);
        Ok((output[0].equations[0].baseline, line.unwrap().baseline))
    };
    let twips = |n: i64| n * EMU_PER_TWIP;
    // The space after the paragraph above is 100, so 240 adds 140.
    for (text, first, added) in [("", false, 280), ("C", false, 140), ("", true, 140)] {
        let (small, below) = build(text, 100, first)?;
        let (large, lower) = build(text, 240, first)?;
        assert_eq!(large - small, twips(added), "{text:?} {first}");
        assert_eq!(lower - below, twips(140), "{text:?} {first}");
    }
    Ok(())
}

#[test]
fn an_equation_has_the_size_and_the_color_of_its_paragraph_style() -> Result<()> {
    let printed = |text: &str, half_points: Option<u32>| -> Result<(i64, [u8; 3])> {
        let mut model = word(&[])?;
        let owner = paragraph(&mut model, text, section(20, 2600))?;
        if let Some(size) = half_points {
            let style = model.insert_style(Style {
                parent: None,
                format: Format {
                    font_size_hundredths_pt: NonZeroU32::new(size * 50),
                    color_rgb: Some([1, 2, 3]),
                    ..Format::default()
                },
            })?;
            model.set_style(owner, Some(style))?;
        }
        let id = model.insert(Object::Equation(fraction()))?;
        model.set_picture_anchor(id, owner, 0)?;
        let output = pages(model)?;
        let equation = &output[0].equations[0];
        Ok((equation.layout.width_emu(), equation.color))
    };
    for text in ["", "A"] {
        let (small, color) = printed(text, Some(40))?;
        let (large, _) = printed(text, Some(80))?;
        assert_eq!(color, [1, 2, 3]);
        assert!((large - 2 * small).abs() <= 4, "{text:?} {small} {large}");
        assert_eq!(printed(text, None)?.1, [0; 3]);
    }
    Ok(())
}

#[test]
fn touching_equations_stand_as_far_apart_as_two_parts_of_one() -> Result<()> {
    let gap = |text: &str, second: usize| -> Result<(i64, i64)> {
        let mut model = word(&[])?;
        let owner = paragraph(&mut model, text, section(20, 2600))?;
        for byte in [0, second] {
            let id = model.insert(Object::Equation(fraction()))?;
            model.set_picture_anchor(id, owner, byte)?;
        }
        let output = pages(model)?;
        let [left, right] = &output[0].equations[..] else {
            panic!("two equations");
        };
        let wide = left.layout.width_emu();
        let (start, end) = (left.x, right.x + right.layout.width_emu());
        Ok((right.x - left.x - wide, start + end))
    };
    let (apart, middle) = gap("", 0)?;
    assert!(apart > 0);
    // Both together stand in the middle of the paragraph.
    let (width, edge) = (2600 * EMU_PER_TWIP, 2 * MARGIN);
    assert!((middle - edge - width).abs() <= 2);
    assert_eq!(gap("A", 0)?.0, apart);
    assert!(gap(" ", 1)?.0 != apart);
    Ok(())
}

/// Measured in Word 16.0.20625.
#[test]
fn an_equation_without_text_stands_where_it_or_the_document_says() -> Result<()> {
    use EquationAlignment::{Center, Left, Right};
    let edges = |own: Option<EquationAlignment>,
                 usual: Option<EquationAlignment>,
                 tied: bool|
     -> Result<_> {
        let mut model = Model::default();
        model.set_word_settings(WordSettings {
            equation_alignment: usual,
            equation_margins: [500, 300],
            ..WordSettings::default()
        })?;
        let owner = paragraph(&mut model, "", section(20, 2600))?;
        let mut props = model.paragraph_properties(owner)?.clone();
        props.flow.start = Some(400);
        props.flow.end = Some(200);
        props.flow.first_line = Some(300);
        props.flow.bidi = Some(own == Some(Left));
        model.set_paragraph_properties(owner, props)?;
        let id = model.insert(Object::Equation(fraction()))?;
        model.set_equation_alignment(id, own)?;
        if tied {
            model.set_picture_anchor(id, owner, 0)?;
        }
        let output = pages(model)?;
        let equation = &output[0].equations[0];
        let left = equation.x - MARGIN;
        let right = 2600 * EMU_PER_TWIP - left - equation.layout.width_emu();
        Ok((left, right))
    };
    for (tied, [left, right]) in [(true, [900, 500]), (false, [500, 300])] {
        let (left, right) = (left * EMU_PER_TWIP, right * EMU_PER_TWIP);
        for usual in [None, Some(Center), Some(Right)] {
            assert_eq!(edges(Some(Left), usual, tied)?.0, left);
        }
        assert_eq!(edges(None, Some(Left), tied)?.0, left);
        assert_eq!(edges(Some(Right), Some(Left), tied)?.1, right);
        for (own, usual) in [(None, None), (Some(Center), Some(Left))] {
            let (before, after) = edges(own, usual, tied)?;
            assert!((before - left - after + right).abs() <= 1, "{own:?} {tied}");
        }
    }
    Ok(())
}

/// Measured in Word 16.0.20625 with fractions, lowered and raised text.
#[test]
fn spacing_below_single_takes_its_share_from_below_an_equation() -> Result<()> {
    let below = |line: u32| -> Result<(i64, i64)> {
        let mut model = word(&[])?;
        let owner = paragraph(&mut model, "", section(20, 2600))?;
        let mut props = model.paragraph_properties(owner)?.clone();
        props.flow.line = Some(LineSpacing::Auto(line));
        model.set_paragraph_properties(owner, props)?;
        let id = model.insert(Object::Equation(fraction()))?;
        model.set_picture_anchor(id, owner, 0)?;
        let last = model.insert(Object::Paragraph("B".into()))?;
        let output = pages(model)?;
        let equation = &output[0].equations[0];
        let next = output[0].lines.iter().find(|line| line.object == last);
        let depth = equation.layout.height_emu() - equation.layout.baseline_emu();
        Ok((next.unwrap().baseline - equation.baseline, depth))
    };
    let (single, depth) = below(240)?;
    for line in [120, 180] {
        let less = depth * i64::from(240 - line) / 240;
        assert!((single - below(line)?.0 - less).abs() <= 2, "{line}");
    }
    Ok(())
}

/// Measured in Word 16.0.20625 in 36 files.
#[test]
fn a_wide_equation_takes_several_lines_with_an_indent_and_goes_on_to_the_next_page() -> Result<()> {
    use EquationAlignment::{Center, Group, Left, Right};
    let letters: Vec<String> = ('a'..='z').map(String::from).collect();
    let wide = Equation::Atom(format!("y={}", letters.join("+")));
    let print = |own: EquationAlignment, rows: u32, tied: bool| -> Result<Vec<OutputPage>> {
        let mut model = Model::default();
        model.set_word_settings(WordSettings {
            equation_indent: Some(300),
            ..WordSettings::default()
        })?;
        let owner = paragraph(&mut model, "", section(rows, 2600))?;
        let id = model.insert(Object::Equation(wide.clone()))?;
        model.set_equation_alignment(id, Some(own))?;
        if tied {
            model.set_picture_anchor(id, owner, 0)?;
        }
        pages(model)
    };
    let (column, indent) = (2600 * EMU_PER_TWIP, 300 * EMU_PER_TWIP);
    for tied in [true, false] {
        for own in [Left, Right, Center, Group] {
            let output = print(own, 40, tied)?;
            let lines = &output[0].equations;
            assert!(lines.len() > 2, "{own:?} {tied}");
            let left = |n: usize| lines[n].x - MARGIN;
            let right = |n: usize| column - left(n) - lines[n].layout.width_emu();
            for n in 0..lines.len() {
                assert!(left(n) >= 0 && right(n) >= 0, "{own:?} {tied} {n}");
                assert_eq!(lines[n].object, lines[0].object);
            }
            for n in 1..lines.len() {
                assert!(lines[n].baseline > lines[n - 1].baseline);
                assert_eq!(left(n), left(1));
            }
            match own {
                Left => assert_eq!((left(0), left(1)), (0, indent)),
                Right => assert_eq!((right(0), left(1)), (0, indent)),
                Center => {
                    assert!((left(0) - right(0)).abs() <= 1);
                    assert_eq!(left(1), indent);
                }
                Group => {
                    assert_eq!(left(1) - left(0), indent);
                    let least = (0..lines.len()).map(right).min().unwrap();
                    assert!((left(0) - least).abs() <= 1);
                }
            }
        }
        // No line is lost or stands over the edge where a page ends.
        let whole = print(Group, 40, tied)?[0].equations.len();
        let output = print(Group, 3, tied)?;
        assert!(output.len() > 1);
        let all: usize = output.iter().map(|page| page.equations.len()).sum();
        assert_eq!(all, whole);
    }
    Ok(())
}

/// Measured in Word 16.0.20625.
#[test]
fn an_equation_in_text_ends_a_line_behind_an_operator() -> Result<()> {
    let print = |letters: &str| -> Result<(OutputPage, ObjectId)> {
        let mut model = word(&[])?;
        let owner = paragraph(&mut model, "AB ", section(20, 2600))?;
        let parts: Vec<String> = letters.chars().map(String::from).collect();
        let id = model.insert(Object::Equation(Equation::Atom(parts.join("+"))))?;
        model.set_picture_anchor(id, owner, 3)?;
        Ok((pages(model)?.remove(0), id))
    };
    // In one line it stays in one piece.
    let (page, _) = print("abc")?;
    assert_eq!((page.equations.len(), page.lines.len()), (1, 1));
    let (page, id) = print("abcdefghijklmnopqrstuvwxyz")?;
    let (whole, edge) = (&page.equations, MARGIN + 2600 * EMU_PER_TWIP);
    assert!(whole.len() > 2 && whole.iter().all(|part| part.object == id));
    // It begins beside the text, and every other line at the edge.
    assert!(whole[0].x > MARGIN);
    let first = whole[0].baseline;
    let rows = whole
        .iter()
        .map(|part| part.baseline)
        .collect::<std::collections::BTreeSet<_>>();
    assert!(rows.len() > 1 && rows.first() == Some(&first));
    for row in rows {
        let parts: Vec<_> = whole.iter().filter(|part| part.baseline == row).collect();
        assert_eq!(parts[0].x == MARGIN, row != first);
        let last = parts.last().unwrap();
        assert!(last.x + last.layout.width_emu() <= edge);
        for pair in parts.windows(2) {
            assert!(pair[1].x > pair[0].x + pair[0].layout.width_emu());
        }
    }
    Ok(())
}
