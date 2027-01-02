use super::*;
use eoc_model::{EndnotePosition, FootnotePosition, Note, NoteNumbering, NoteRestart};

fn reference(byte: usize, text: &str, footnote: bool, custom: Option<&str>) -> TextReference {
    let note = Note {
        citation: custom.map(str::to_owned),
        body: text.to_owned(),
        format: Default::default(),
    };
    TextReference {
        bytes: byte..byte,
        kind: if footnote {
            ReferenceKind::Footnote(note)
        } else {
            ReferenceKind::Endnote(note)
        },
    }
}

fn foot(byte: usize, text: &str) -> TextReference {
    reference(byte, text, true, None)
}

fn end(byte: usize, text: &str) -> TextReference {
    reference(byte, text, false, None)
}

fn attach(model: &mut Model, id: ObjectId, references: Vec<TextReference>) -> Result<()> {
    let mut props = model.paragraph_properties(id)?.clone();
    props.references = references;
    model.set_paragraph_properties(id, props)?;
    Ok(())
}

fn pages(model: Model) -> Result<Vec<OutputPage>> {
    paginate(&Document::new(model)?.snapshot()?, &mut fonts(), &options())
}

fn rows(page: &OutputPage) -> Vec<&str> {
    page.lines
        .iter()
        .map(|line| &line.text[line.line.bytes.clone()])
        .collect()
}

#[test]
fn generated_citations_keep_source_bytes_and_reserve_space_above_the_footer() -> Result<()> {
    let mut model = Model::default();
    let p = paragraph(&mut model, "A中B", section(5, 3000))?;
    attach(
        &mut model,
        p,
        vec![
            foot(1, "F"),
            reference(4, "G", true, Some("*")),
            foot(5, "H"),
        ],
    )?;
    let snapshot = Document::new(model)?.snapshot()?;
    let output = paginate(&snapshot, &mut fonts(), &options())?;
    assert_eq!(output.len(), 1);
    let page = &output[0];
    assert_eq!(
        rows(page),
        ["A", "1", "中", "*", "B", "2", "1 F", "* G", "2 H"]
    );
    mapping(&output, p, "A中B");
    let ranges: Vec<_> = page.lines.iter().filter_map(|l| l.source.clone()).collect();
    assert_eq!(ranges, [0..1, 1..4, 4..5]);
    let marker = &page.lines[1];
    assert!(marker.line.clusters[0].size_emu < page.lines[0].line.clusters[0].size_emu);
    assert_eq!(marker.baseline, page.lines[0].baseline);
    let rule = &page.rects[0];
    assert_eq!(rule.x, MARGIN);
    assert_eq!(rule.width, 1000 * EMU_PER_TWIP);
    assert!(rule.y >= marker.baseline - marker.line.ascent + marker.line.thickness);
    let last = page.lines.last().unwrap();
    assert_eq!(
        last.baseline - last.line.ascent + last.line.thickness,
        page.height - MARGIN
    );
    assert_eq!(
        snapshot.model().paragraph_properties(p)?.references.len(),
        3
    );
    Ok(())
}

#[test]
fn page_restart_updates_display_length_without_moving_manual_breaks_or_source_bytes() -> Result<()>
{
    let mut model = Model::default();
    let mut paper = section(5, 3000);
    paper.notes.footnotes.start = Some(9);
    paper.notes.footnotes.restart = Some(NoteRestart::EachPage);
    let p = paragraph(&mut model, "A\nB\nC", paper)?;
    let mut props = model.paragraph_properties(p)?.clone();
    props.breaks = vec![(1, Break::Page), (3, Break::Page)];
    props.references = vec![foot(1, "D"), foot(3, "E"), foot(5, "F")];
    model.set_paragraph_properties(p, props)?;
    let output = pages(model)?;
    assert_eq!(output.len(), 3);
    assert_eq!(rows(&output[0]), ["A", "9", "\n", "9 D"]);
    assert_eq!(rows(&output[1]), ["B", "9", "\n", "9 E"]);
    assert_eq!(rows(&output[2]), ["C", "9", "9 F"]);
    mapping(&output, p, "A\nB\nC");
    Ok(())
}

#[test]
fn a_reference_moves_with_its_first_note_line_without_consuming_a_number_on_retry() -> Result<()> {
    let mut model = Model::default();
    paragraph(&mut model, "A", section(2, 2400))?;
    let p = model.insert(Object::Paragraph("B".into()))?;
    attach(&mut model, p, vec![foot(1, "F")])?;
    let output = pages(model)?;
    assert_eq!(output.len(), 2);
    assert_eq!(rows(&output[0]), ["A"]);
    assert_eq!(rows(&output[1]), ["B", "1", "1 F"]);
    assert!(output[0].rects.is_empty());
    Ok(())
}

#[test]
fn a_multiline_note_continues_without_repeating_the_number_even_on_one_line_pages() -> Result<()> {
    for count in [1, 2, 3] {
        let mut model = Model::default();
        let p = paragraph(&mut model, "A", section(count, 2400))?;
        attach(&mut model, p, vec![foot(1, "B\nC\nD\nE\nF\nG\nH")])?;
        let output = pages(model)?;
        assert_eq!(printed(&output, p), "A11 B\nC\nD\nE\nF\nG\nH");
        assert_eq!(output.len(), 8_usize.div_ceil(count as usize));
        let first = usize::from(count == 1);
        for (index, page) in output.iter().enumerate() {
            assert!(!page.lines.is_empty());
            if index < first {
                assert!(page.rects.is_empty());
                continue;
            }
            let width = if index == first { 800 } else { 2400 };
            assert_eq!(page.rects.len(), 1);
            assert_eq!(page.rects[0].width, width * EMU_PER_TWIP);
            assert!(page.lines.iter().all(|line| {
                let y = line.baseline - line.line.ascent;
                y >= MARGIN && y + line.line.thickness <= page.height - MARGIN
            }));
        }
    }
    Ok(())
}

fn columns() -> Section {
    let mut paper = section(6, 3000);
    paper.columns = vec![
        Column {
            width: 1400,
            gap_after: 200,
        },
        Column {
            width: 1400,
            gap_after: 0,
        },
    ];
    paper
}

#[test]
fn column_breaks_keep_the_page_counter_and_allow_a_shared_full_width_note_area() -> Result<()> {
    for shared in [false, true] {
        let mut model = Model::default();
        let mut settings = WordSettings::default();
        settings
            .compatibility
            .insert("noColumnBalance".into(), true);
        model.set_word_settings(settings)?;
        let mut paper = columns();
        paper.notes.footnotes.restart = Some(NoteRestart::EachPage);
        paper.notes.footnote_columns = shared.then_some(1);
        let p = paragraph(&mut model, "A\nB", paper)?;
        let mut props = model.paragraph_properties(p)?.clone();
        props.breaks = vec![(1, Break::Column)];
        props.references = vec![foot(1, "F"), foot(3, "G")];
        model.set_paragraph_properties(p, props)?;
        let output = pages(model)?;
        assert_eq!(output.len(), 1);
        let page = &output[0];
        let row = |value: &str| {
            page.lines
                .iter()
                .find(|line| &line.text[line.line.bytes.clone()] == value)
                .unwrap()
        };
        let f = row("1 F");
        let g = row("2 G");
        assert_eq!(f.x, MARGIN);
        assert_eq!(row("B").x, MARGIN + 1600 * EMU_PER_TWIP);
        if shared {
            assert_eq!(page.rects.len(), 1);
            // The separator of Word is two inches long.
            assert_eq!(page.rects[0].width, 2880 * EMU_PER_TWIP);
            assert_eq!(f.x, g.x);
            assert_eq!(g.baseline - f.baseline, ROW);
        } else {
            assert_eq!(page.rects.len(), 2);
            assert_eq!(g.x, row("B").x);
            assert_eq!(g.baseline, f.baseline);
        }
    }
    Ok(())
}

#[test]
fn explicit_footnote_columns_balance_independently_beneath_all_following_text() -> Result<()> {
    let mut model = Model::default();
    let mut paper = section(8, 3000);
    paper.notes.footnote_columns = Some(2);
    paper.notes.footnote_position = Some(FootnotePosition::BeneathText);
    let p = paragraph(&mut model, "A", paper)?;
    attach(&mut model, p, vec![foot(1, "F"), foot(1, "G")])?;
    model.insert(Object::Paragraph("B".into()))?;
    let output = pages(model)?;
    assert_eq!(output.len(), 1);
    let page = &output[0];
    assert_eq!(page.rects.len(), 2);
    assert_eq!(page.rects[0].y, MARGIN + 2 * ROW);
    let notes: Vec<_> = page
        .lines
        .iter()
        .filter(|line| matches!(line.text.as_ref(), "1 F" | "2 G"))
        .collect();
    assert_eq!(notes.len(), 2);
    assert_eq!(notes[0].baseline, notes[1].baseline);
    assert_eq!(notes[1].x - notes[0].x, 1500 * EMU_PER_TWIP);
    Ok(())
}

/// What a page of a few lines needs more in twips, so that a separator of one twip fits.
const THIN: u32 = 2;

/// Separators of almost no height. They leave the lines of a small page to the text and its notes.
fn thin_separators(settings: &mut WordSettings) {
    let rules = vec![eoc_model::NoteRule {
        flow: exact(1),
        ..Default::default()
    }];
    settings.note_rules.footnote = rules.clone();
    settings.note_rules.footnote_continuation = rules;
}

/// Word 16.0.20625, asked with pages that fill up in steps of half a point.
#[test]
fn spacing_after_a_paragraph_needs_room_above_notes_from_mode_15_on() -> Result<()> {
    for (mode, after, contextual, expected) in [
        (15, 100, false, &["A", "1", "B", "1 F"][..]),
        (15, 400, false, &["A", "1", "1 F"]),
        (15, 400, true, &["A", "1", "B", "C", "1 F"]),
        (14, 400, false, &["A", "1", "B", "1 F"]),
    ] {
        let mut model = Model::default();
        let mut settings = WordSettings {
            compatibility_mode: Some(mode),
            ..WordSettings::default()
        };
        thin_separators(&mut settings);
        model.set_word_settings(settings)?;
        let mut paper = section(4, 3000);
        paper.page.height += THIN;
        let first = paragraph(&mut model, "A", paper)?;
        attach(&mut model, first, vec![foot(1, "F")])?;
        let second = model.insert(Object::Paragraph("B".into()))?;
        let mut props = model.paragraph_properties(second)?.clone();
        props.flow.after = Some(after);
        props.flow.contextual_spacing = Some(contextual);
        model.set_paragraph_properties(second, props)?;
        model.insert(Object::Paragraph("C".into()))?;
        let output = pages(model)?;
        assert_eq!(
            rows(&output[0]),
            expected,
            "mode {mode}, {after}, {contextual}"
        );
    }
    Ok(())
}

#[test]
fn shared_notes_leave_the_other_body_column_available_before_continuation() -> Result<()> {
    let mut model = Model::default();
    let mut settings = WordSettings::default();
    settings
        .compatibility
        .insert("noColumnBalance".into(), true);
    thin_separators(&mut settings);
    model.set_word_settings(settings)?;
    let mut paper = columns();
    paper.page.height = section(4, 3000).page.height + THIN;
    paper.notes.footnote_columns = Some(1);
    let p = paragraph(&mut model, "A\nB\nC\nD", paper)?;
    let mut props = model.paragraph_properties(p)?.clone();
    props.breaks = vec![(3, Break::Column)];
    props.references = vec![foot(3, "F\nG\nH")];
    model.set_paragraph_properties(p, props)?;
    let output = pages(model)?;
    assert_eq!(output.len(), 2);
    assert_eq!(
        rows(&output[0]),
        ["A\n", "B", "1", "\n", "C\n", "D", "1 F\n", "G\n"]
    );
    assert_eq!(rows(&output[1]), ["H"]);
    assert_eq!(output[1].rects[0].width, 3000 * EMU_PER_TWIP);
    assert_eq!(output[0].lines[4].x, MARGIN + 1600 * EMU_PER_TWIP);
    Ok(())
}

#[test]
fn beneath_text_respects_the_final_vertical_alignment_of_the_reference() -> Result<()> {
    for alignment in [
        eoc_model::PageAlignment::Center,
        eoc_model::PageAlignment::Bottom,
    ] {
        let mut model = Model::default();
        let mut paper = section(8, 3000);
        paper.notes.footnote_position = Some(FootnotePosition::BeneathText);
        paper.vertical_alignment = alignment;
        let p = paragraph(&mut model, "A", paper)?;
        attach(&mut model, p, vec![foot(1, "F")])?;
        let output = pages(model)?;
        let page = &output[0];
        let body = &page.lines[0];
        assert!(body.baseline > MARGIN + ASCENT);
        assert_eq!(
            page.rects[0].y,
            body.baseline - body.line.ascent + body.line.thickness
        );
        assert!(page.lines[2].baseline > page.rects[0].y);
    }
    Ok(())
}

#[test]
fn balanced_body_columns_use_the_same_footnote_bottom_on_the_last_page() -> Result<()> {
    let mut model = Model::default();
    let p = paragraph(&mut model, "A\nB", columns())?;
    let mut props = model.paragraph_properties(p)?.clone();
    props.breaks = vec![(1, Break::Column)];
    props.references = vec![foot(1, "F"), foot(3, "G")];
    model.set_paragraph_properties(p, props)?;
    let output = pages(model)?;
    assert_eq!(output.len(), 1);
    let rules = &output[0].rects;
    assert_eq!(rules.len(), 2);
    assert_eq!(rules[0].y, rules[1].y);
    assert!(rules[0].y >= MARGIN + ROW);
    Ok(())
}

#[test]
fn a_continuation_in_an_unequal_column_reflows_only_the_unprinted_suffix() -> Result<()> {
    let mut model = Model::default();
    let mut settings = WordSettings::default();
    settings
        .compatibility
        .insert("noColumnBalance".into(), true);
    thin_separators(&mut settings);
    model.set_word_settings(settings)?;
    let mut paper = section(2, 3000);
    paper.page.height += THIN;
    paper.columns = vec![
        Column {
            width: 800,
            gap_after: 200,
        },
        Column {
            width: 2000,
            gap_after: 0,
        },
    ];
    let body = "A B C D E F G H I J K L M N O P Q R S T";
    let p = paragraph(&mut model, "A", paper)?;
    attach(&mut model, p, vec![foot(1, body)])?;
    let output = pages(model)?;
    assert_eq!(printed(&output, p), format!("A11 {body}"));
    assert_eq!(output[0].rects.len(), 2);
    assert_eq!(output[0].rects[1].width, 2000 * EMU_PER_TWIP);
    let second = output[0]
        .lines
        .iter()
        .find(|line| line.x == MARGIN + 1000 * EMU_PER_TWIP)
        .unwrap();
    assert!(second.line.advance > 800 * EMU_PER_TWIP);
    let mut end = 0;
    for line in output
        .iter()
        .flat_map(|page| &page.lines)
        .filter(|l| l.text.ends_with(body))
    {
        assert_eq!(line.line.bytes.start, end);
        end = line.line.bytes.end;
    }
    assert_eq!(end, body.len() + 2);
    Ok(())
}

#[test]
fn a_note_row_taller_than_a_blank_page_fails_at_its_reference() -> Result<()> {
    let mut model = Model::default();
    let mut settings = WordSettings::default();
    settings.default_format.font_size_hundredths_pt = NonZeroU32::new(3600);
    model.set_word_settings(settings)?;
    let p = paragraph(&mut model, "A", section(1, 3000))?;
    let mut props = model.paragraph_properties(p)?.clone();
    props.flow.line = Some(LineSpacing::Exact(ROW_TWIPS));
    props.references = vec![foot(1, "F")];
    model.set_paragraph_properties(p, props)?;
    assert!(matches!(pages(model), Err(PaginationError::Overflow(id)) if id == p));
    Ok(())
}

#[test]
fn section_end_document_end_and_independent_numbering_resolve_at_their_own_boundaries() -> Result<()>
{
    let mut model = Model::default();
    let endnotes = NoteNumbering {
        format: Some(NumberFormat::LowerRoman),
        start: Some(4),
        restart: Some(NoteRestart::EachSection),
    };
    let mut paper = section(8, 3000);
    let mut second = paper.clone();
    second.notes.endnotes = endnotes;
    paper.notes.endnotes = endnotes;
    paper.notes.endnote_position = Some(EndnotePosition::SectionEnd);
    paper.notes.footnote_position = Some(FootnotePosition::DocumentEnd);
    let a = paragraph(&mut model, "A", paper)?;
    attach(&mut model, a, vec![end(1, "E"), foot(1, "F")])?;
    let b = paragraph(&mut model, "B", second)?;
    attach(&mut model, b, vec![end(1, "G")])?;
    model.insert(Object::Paragraph("C".into()))?;
    let output = pages(model)?;
    assert_eq!(output.len(), 2);
    assert_eq!(rows(&output[0]), ["A", "iv1", "iv E"]);
    assert_eq!(rows(&output[1]), ["B", "iv", "C", "1 F", "iv G"]);
    Ok(())
}

#[test]
fn endnotes_use_a_continuation_rule_and_first_section_suppression_is_document_wide() -> Result<()> {
    for hidden in [true, false] {
        let mut model = Model::default();
        let mut paper = section(2, 2400);
        paper.notes.suppress_endnotes = hidden;
        let a = paragraph(&mut model, "A", paper)?;
        attach(&mut model, a, vec![end(1, "C\nD\nE")])?;
        let mut next = section(2, 2400);
        next.notes.suppress_endnotes = !hidden;
        let b = paragraph(&mut model, "B", next)?;
        attach(&mut model, b, vec![end(1, "F")])?;
        let output = pages(model)?;
        if hidden {
            assert_eq!(output.len(), 2);
            assert_eq!(rows(&output[1]), ["B", "2"]);
        } else {
            assert_eq!(output.len(), 4);
            assert_eq!(printed(&output, a), "A11 C\nD\nE");
            assert_eq!(printed(&output, b), "B22 F");
            assert_eq!(output[2].rects[0].width, 2400 * EMU_PER_TWIP);
        }
    }
    Ok(())
}

/// Height of a line through text of 12 points above its baseline in the test font.
const STRIKE: i64 = 49_073;

fn exact(twips: u32) -> ParagraphFlow {
    ParagraphFlow {
        line: Some(LineSpacing::Exact(twips)),
        ..ParagraphFlow::default()
    }
}

/// Five body lines of 400 twips, notes of 240 and a separator of 200.
fn measured_notes(body: &str, format: eoc_model::NoteFormat) -> Result<(Model, ObjectId)> {
    let mut model = Model::default();
    let mut settings = WordSettings {
        default_flow: exact(400),
        ..WordSettings::default()
    };
    settings.note_rules.footnote = vec![eoc_model::NoteRule {
        flow: exact(200),
        ..Default::default()
    }];
    settings.note_rules.footnote_continuation = vec![eoc_model::NoteRule {
        flow: exact(300),
        ..Default::default()
    }];
    model.set_word_settings(settings)?;
    let mut style = eoc_model::NamedStyle::new("N", eoc_model::StyleKind::Paragraph);
    style.flow = exact(240);
    model.insert_named_style(
        style,
        Style {
            parent: None,
            format: Format {
                font_size_hundredths_pt: NonZeroU32::new(800),
                ..Format::default()
            },
        },
    )?;
    let mut paper = section(1, 3000);
    paper.page.height = 1440 + 2000;
    paragraph(&mut model, "A", paper)?;
    let p = model.insert(Object::Paragraph("B".into()))?;
    let mut note = foot(1, body);
    if let ReferenceKind::Footnote(note) = &mut note.kind {
        note.format = format;
    }
    attach(&mut model, p, vec![note])?;
    for text in ["C", "D"] {
        model.insert(Object::Paragraph(text.into()))?;
    }
    Ok((model, p))
}

fn styled(starts: &[usize]) -> eoc_model::NoteFormat {
    eoc_model::NoteFormat {
        paragraphs: starts
            .iter()
            .map(|&start| eoc_model::NoteParagraph {
                start,
                style: Some("N".into()),
                ..Default::default()
            })
            .collect(),
        runs: Vec::new(),
    }
}

#[test]
fn notes_take_the_height_of_their_style_below_the_separator_paragraph() -> Result<()> {
    let (model, _) = measured_notes("F", styled(&[0]))?;
    let output = pages(model)?;
    assert_eq!(output.len(), 2);
    assert_eq!(rows(&output[0]), ["A", "B", "1", "C", "1 F"]);
    assert_eq!(rows(&output[1]), ["D"]);
    let note = output[0].lines.last().unwrap();
    assert_eq!(note.line.thickness, 240 * EMU_PER_TWIP);
    let bottom = output[0].height - MARGIN;
    let top = note.baseline - note.line.ascent;
    assert_eq!(top + note.line.thickness, bottom);
    // The rule stands where a line through text would in its own 200 twip paragraph, as in Word.
    assert_eq!(output[0].rects[0].y, top - 40 * EMU_PER_TWIP - STRIKE);
    let size = |line: &eoc_doc::PrintedLine| line.line.clusters.last().unwrap().size_emu;
    assert_eq!(size(note) * 3, size(&output[0].lines[0]) * 2);
    Ok(())
}

#[test]
fn a_changed_note_style_moves_the_page_boundary_and_matches_a_full_layout() -> Result<()> {
    let (model, _) = measured_notes("F", styled(&[0]))?;
    let style = model.style_by_key("N").unwrap();
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    let mut layout = eoc_doc::Pagination::default();
    layout.finish(&before, &mut fonts(), &options())?;
    let after = doc.edit(before.version(), |tx| {
        let mut name = tx.model().named_style(style)?.unwrap().clone();
        name.flow = exact(1000);
        let value = tx.model().style(style)?.clone();
        tx.update_named_style(style, name, value)
    })?;
    let changed = layout.finish(&after, &mut fonts(), &options())?.to_vec();
    assert_eq!(changed, paginate(&after, &mut fonts(), &options())?);
    assert_eq!(rows(&changed[0]), ["A", "B", "1", "1 F"]);
    Ok(())
}

#[test]
fn note_paragraphs_keep_their_own_spacing_and_continue_below_a_continuation_separator() -> Result<()>
{
    let mut format = styled(&[0, 2, 4, 6]);
    format.paragraphs[1].flow.before = Some(100);
    format.paragraphs[1].alignment = Some(Alignment::End);
    let (model, p) = measured_notes("F\nG\nH\nI", format)?;
    let output = pages(model)?;
    // 800 of text leave room for 200, 240, 100 + 240 and 240, but not for a fourth line.
    assert_eq!(rows(&output[0]), ["A", "B", "1", "1 F\n", "G\n", "H\n"]);
    assert_eq!(rows(&output[1]), ["C", "D", "I"]);
    assert_eq!(printed(&output, p), "B11 F\nG\nH\nI");
    let line = |index: usize| &output[0].lines[index];
    assert_eq!(line(4).baseline - line(3).baseline, 340 * EMU_PER_TWIP);
    assert_eq!(line(5).baseline - line(4).baseline, 240 * EMU_PER_TWIP);
    assert!(line(4).x > line(3).x);
    let rest = output[1].lines.last().unwrap();
    let top = rest.baseline - rest.line.ascent;
    assert_eq!(output[1].rects[0].y, top - 60 * EMU_PER_TWIP - STRIKE);
    assert_eq!(output[1].rects[0].width, 3000 * EMU_PER_TWIP);
    Ok(())
}

#[test]
fn malformed_note_formats_are_refused() -> Result<()> {
    for format in [
        styled(&[1]),
        styled(&[0, 1]),
        styled(&[0, 2, 2]),
        eoc_model::NoteFormat {
            paragraphs: Vec::new(),
            runs: vec![eoc_model::TextFormat {
                bytes: 2..9,
                format: Format::default(),
            }],
        },
    ] {
        assert!(matches!(
            measured_notes("F\nG", format),
            Err(PaginationError::Model(
                eoc_model::ModelError::InvalidLocation
            ))
        ));
    }
    Ok(())
}

/// Word prints the number after a Chinese word in the Latin font of the text, which also has other
/// proportions for raised text than the Chinese one.
#[test]
fn a_note_number_after_chinese_text_takes_the_latin_font() -> Result<()> {
    let mut model = word(&[])?;
    let id = paragraph(&mut model, "\u{6c49}", section(5, 3000))?;
    attach(&mut model, id, vec![foot(3, "F")])?;
    let faces = eoc_model::WordFonts {
        ascii: Some("Latin".into()),
        ansi: Some("Latin".into()),
        asian: Some("Chinese".into()),
        ..eoc_model::WordFonts::default()
    };
    model.record_word_fonts(id, 0..3, faces)?;
    let mut fonts = Fonts::default();
    for (name, data) in [("Latin", LATN), ("Chinese", HANS)] {
        fonts.add_embedded_as(name, data.into()).unwrap();
    }
    let output = paginate(&Document::new(model)?.snapshot()?, &mut fonts, &options())?;
    let lines = &output[0].lines;
    assert_eq!(rows(&output[0])[..2], ["\u{6c49}", "1"]);
    for (line, family) in lines.iter().zip(["Chinese", "Latin"]) {
        let font = fonts.info(line.line.clusters[0].font).unwrap();
        assert_eq!(font.names.last().unwrap(), family);
        assert!(line.issues.is_empty(), "{:?}", line.issues);
    }
    Ok(())
}

fn mode(mode: u32) -> WordSettings {
    WordSettings {
        compatibility_mode: Some(mode),
        ..WordSettings::default()
    }
}

/// Word 16.0.20625: two inches long, aligned and indented as its paragraph, in its color and size.
#[test]
fn the_separator_follows_its_paragraph_and_the_line_through_its_font() -> Result<()> {
    use eoc_model::NoteRule;
    let rule = |flow: ParagraphFlow, alignment| NoteRule {
        flow,
        alignment,
        ..NoteRule::default()
    };
    let indent = ParagraphFlow {
        start: Some(720),
        first_line: Some(360),
        ..exact(200)
    };
    let bidi = ParagraphFlow {
        bidi: Some(true),
        ..exact(200)
    };
    // The body is 6000 twips wide.
    for (rule, left) in [
        (rule(exact(200), None), 0),
        (rule(exact(200), Some(Alignment::Center)), 1560),
        (rule(exact(200), Some(Alignment::End)), 3120),
        (rule(indent, None), 1080),
        (rule(bidi, None), 3120),
    ] {
        let mut settings = mode(15);
        settings.note_rules.footnote = vec![rule];
        let mut model = Model::default();
        model.set_word_settings(settings)?;
        let id = paragraph(&mut model, "A", section(8, 6000))?;
        attach(&mut model, id, vec![foot(1, "F")])?;
        let output = pages(model)?;
        let line = &output[0].rects[0];
        assert_eq!(line.x, MARGIN + left * EMU_PER_TWIP);
        assert_eq!(line.width, 2880 * EMU_PER_TWIP);
        assert_eq!(line.height, 7_620);
    }
    let large = NoteRule {
        format: Format {
            font_size_hundredths_pt: NonZeroU32::new(2400),
            color_rgb: Some([255, 0, 0]),
            ..Format::default()
        },
        flow: ParagraphFlow {
            after: Some(160),
            ..exact(200)
        },
        ..NoteRule::default()
    };
    let blank = NoteRule {
        blank: true,
        ..large.clone()
    };
    for (rule, lines) in [(large, 1), (blank, 0)] {
        let mut settings = mode(15);
        settings.note_rules.footnote = vec![rule];
        let mut model = Model::default();
        model.set_word_settings(settings)?;
        let id = paragraph(&mut model, "A", section(8, 6000))?;
        attach(&mut model, id, vec![foot(1, "F")])?;
        let output = pages(model)?;
        assert_eq!(output[0].rects.len(), lines);
        let note = output[0].lines.last().unwrap();
        let top = note.baseline - note.line.ascent;
        for line in &output[0].rects {
            assert_eq!(line.y, top - 200 * EMU_PER_TWIP - 2 * STRIKE);
            assert_eq!((line.height, line.color), (15_240, [255, 0, 0]));
        }
    }
    Ok(())
}

/// Word takes numbers and the place of footnotes from the section, the place of endnotes from the document.
#[test]
fn word_reads_each_note_setting_in_one_place_only() -> Result<()> {
    let numbers = NoteNumbering {
        format: Some(NumberFormat::UpperRoman),
        start: Some(3),
        restart: None,
    };
    for (document, labels) in [(true, ["1", "i"]), (false, ["III", "III"])] {
        let mut settings = mode(15);
        let mut paper = section(8, 3000);
        let notes = if document {
            &mut settings.notes
        } else {
            &mut paper.notes
        };
        notes.footnotes = numbers;
        notes.endnotes = numbers;
        let mut model = Model::default();
        model.set_word_settings(settings)?;
        let id = paragraph(&mut model, "AB", paper)?;
        attach(&mut model, id, vec![foot(1, "F"), end(2, "E")])?;
        let output = pages(model)?;
        let text = rows(&output[0]);
        assert_eq!(text[..4], ["A", labels[0], "B", labels[1]]);
    }
    for document in [true, false] {
        let mut settings = mode(15);
        let mut paper = section(8, 3000);
        let notes = if document {
            &mut settings.notes
        } else {
            &mut paper.notes
        };
        notes.endnote_position = Some(EndnotePosition::SectionEnd);
        notes.footnote_position = Some(FootnotePosition::BeneathText);
        let mut model = Model::default();
        model.set_word_settings(settings)?;
        let id = paragraph(&mut model, "AB", paper)?;
        attach(&mut model, id, vec![foot(1, "F"), end(2, "E")])?;
        paragraph(&mut model, "C", section(8, 3000))?;
        let output = pages(model)?;
        let page = |text: &str| {
            let found = output.iter().position(|page| rows(page).contains(&text));
            found.unwrap()
        };
        assert_eq!(page("i E"), usize::from(!document));
        let note = output[0]
            .lines
            .iter()
            .find(|line| &line.text[line.line.bytes.clone()] == "1 F")
            .unwrap();
        let bottom = note.baseline - note.line.ascent + note.line.thickness;
        assert_eq!(bottom == output[0].height - MARGIN, document);
    }
    Ok(())
}

/// Word up to mode 14 keeps each note below its column. From mode 15 on the notes fill the columns in turn.
#[test]
fn notes_beside_columns_stand_at_the_page_end_in_every_mode() -> Result<()> {
    for (number, x, separators) in [(14, [0, 0], 1), (15, [0, 1600], 1)] {
        let mut model = Model::default();
        model.set_word_settings(mode(number))?;
        let id = paragraph(&mut model, "A", columns())?;
        attach(&mut model, id, vec![foot(1, "F"), foot(1, "G")])?;
        let output = pages(model)?;
        assert_eq!(output.len(), 1);
        let page = &output[0];
        assert_eq!(page.rects.len(), separators);
        let found = |text: &str| {
            page.lines
                .iter()
                .find(|line| &line.text[line.line.bytes.clone()] == text)
                .unwrap()
        };
        let notes = ["1 F", "2 G"].map(found);
        assert_eq!(notes.map(|n| n.x), x.map(|x| MARGIN + x * EMU_PER_TWIP));
        let last = notes[1];
        let bottom = last.baseline - last.line.ascent + last.line.thickness;
        assert_eq!(bottom, page.height - MARGIN);
    }
    Ok(())
}

/// Above a footnote that goes on, mode 15 draws the short line and earlier modes one across the text.
#[test]
fn the_separator_above_a_continued_footnote_depends_on_the_mode() -> Result<()> {
    for (number, width) in [(12, 6000), (14, 6000), (15, 2880)] {
        let mut model = Model::default();
        model.set_word_settings(mode(number))?;
        let id = paragraph(&mut model, "A", section(4, 6000))?;
        attach(&mut model, id, vec![foot(1, "F\nG\nH\nI\nJ")])?;
        let output = pages(model)?;
        assert!(output.len() > 1);
        assert_eq!(output[0].rects[0].width, 2880 * EMU_PER_TWIP);
        assert_eq!(output[1].rects[0].width, width * EMU_PER_TWIP);
    }
    Ok(())
}
