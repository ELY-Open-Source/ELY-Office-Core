use super::*;
use eoc_model::{CharacterSpacingControl, EMU_PER_PT, TextFormat};

#[test]
fn spacing_between_paragraphs_uses_style_identity_automatic_and_line_units() -> Result<()> {
    let mut model = word(&["doNotUseHTMLParagraphAutoSpacing"])?;
    let first = paragraph(&mut model, "A", section(12, 2000))?;
    let second = model.insert(Object::Paragraph("B".into()))?;
    let third = model.insert(Object::Paragraph("C".into()))?;
    let fourth = model.insert(Object::Paragraph("D".into()))?;
    let style = model.insert_style(Style::default())?;
    let equivalent = model.insert_style(Style::default())?;
    model.set_style(first, Some(style))?;
    model.set_style(second, Some(style))?;
    model.set_style(third, Some(equivalent))?;
    properties(
        &mut model,
        first,
        ParagraphFlow {
            after: Some(200),
            contextual_spacing: Some(true),
            ..ParagraphFlow::default()
        },
    )?;
    properties(
        &mut model,
        second,
        ParagraphFlow {
            before: Some(240),
            after: Some(300),
            ..ParagraphFlow::default()
        },
    )?;
    properties(
        &mut model,
        third,
        ParagraphFlow {
            before: Some(120),
            contextual_spacing: Some(true),
            after_auto: Some(true),
            after_lines: Some(200),
            ..ParagraphFlow::default()
        },
    )?;
    properties(
        &mut model,
        fourth,
        ParagraphFlow {
            before: Some(10),
            before_lines: Some(100),
            ..ParagraphFlow::default()
        },
    )?;
    let output = pages(model)?;
    let lines = &output[0].lines;
    assert_eq!(
        lines[1].baseline - lines[0].baseline,
        ROW + 40 * EMU_PER_TWIP
    );
    assert_eq!(
        lines[2].baseline - lines[1].baseline,
        ROW + 300 * EMU_PER_TWIP
    );
    assert_eq!(lines[3].baseline - lines[2].baseline, 2 * ROW);
    Ok(())
}

#[test]
fn top_of_page_compatibility_distinguishes_minimum_exact_and_postponed_spacing() -> Result<()> {
    for (setting, expected) in [
        ("suppressSpacingAtTopOfPage", 500 * EMU_PER_TWIP),
        ("suppressTopSpacing", ROW),
    ] {
        let mut model = word(&[setting])?;
        let first = paragraph(&mut model, "A\nB", section(8, 2500))?;
        properties(
            &mut model,
            first,
            ParagraphFlow {
                line: Some(LineSpacing::AtLeast(500)),
                ..ParagraphFlow::default()
            },
        )?;
        let next = model.insert(Object::Paragraph("C".into()))?;
        properties(
            &mut model,
            next,
            ParagraphFlow {
                line: Some(LineSpacing::Exact(500)),
                page_break_before: Some(true),
                ..ParagraphFlow::default()
            },
        )?;
        let output = pages(model)?;
        assert_eq!(output[0].lines[0].line.thickness, ROW);
        assert_eq!(output[0].lines[1].line.thickness, 500 * EMU_PER_TWIP);
        assert_eq!(output[1].lines[0].line.thickness, expected);
    }
    for suppress in [false, true] {
        let mut model = if suppress {
            word(&["suppressSpBfAfterPgBrk"])?
        } else {
            word(&[])?
        };
        let id = paragraph(&mut model, "\nA", section(3, 2500))?;
        let mut props = model.paragraph_properties(id)?.clone();
        props.flow.before = Some(80);
        props.breaks.push((0, Break::Page));
        model.set_paragraph_properties(id, props)?;
        let output = pages(model)?;
        let expected = if suppress { 0 } else { 80 * EMU_PER_TWIP };
        assert_eq!(output[1].lines[0].baseline, MARGIN + ASCENT + expected);
    }
    Ok(())
}

#[test]
fn paragraph_top_spacing_is_omitted_on_overflow_and_the_empty_mark_can_be_smaller_than_the_default()
-> Result<()> {
    let mut model = word(&[])?;
    paragraph(&mut model, "A", section(2, 1400))?;
    let id = model.insert(Object::Paragraph("B".into()))?;
    properties(
        &mut model,
        id,
        ParagraphFlow {
            before: Some(180),
            ..ParagraphFlow::default()
        },
    )?;
    let blank = model.insert(Object::Paragraph(String::new()))?;
    model.set_paragraph_properties(
        blank,
        ParagraphProperties {
            mark: Format {
                font_size_hundredths_pt: NonZeroU32::new(600),
                ..Format::default()
            },
            ..ParagraphProperties::default()
        },
    )?;
    let output = pages(model)?;
    assert_eq!(output.len(), 2);
    assert_eq!(output[1].lines[0].baseline, MARGIN + ASCENT);
    assert_eq!(output[1].lines[1].line.thickness, 81_458 + 22_327);
    assert_eq!(output[1].lines[1].baseline, MARGIN + ROW + 81_458);
    Ok(())
}

/// Word lets marks hang only in documents whose defaults name an East Asian font, see tests/word/filled.
fn asian_defaults(model: &mut Model) -> Result<()> {
    let mut settings = model.word_settings().clone();
    settings.default_asian_font = Some("SimSun".into());
    Ok(model.set_word_settings(settings)?)
}

#[test]
fn word_hanging_punctuation_uses_real_overhang_and_distributed_text_fills_the_last_line()
-> Result<()> {
    for hanging in [false, true] {
        let mut model = word(&[])?;
        asian_defaults(&mut model)?;
        let id = paragraph(&mut model, "中日。", section(5, 480))?;
        properties(
            &mut model,
            id,
            ParagraphFlow {
                overflow_punct: Some(hanging),
                ..ParagraphFlow::default()
            },
        )?;
        let next = model.insert(Object::Paragraph("AB".into()))?;
        model.set_paragraph_format(
            next,
            ParagraphFormat {
                alignment: Some(Alignment::Distribute),
                ..ParagraphFormat::default()
            },
        )?;
        let output = pages(model)?;
        let lines = &output[0].lines;
        assert_eq!(lines.len(), if hanging { 2 } else { 3 });
        assert_eq!(lines[0].line.hanging > 0, hanging);
        assert_eq!(lines[0].line.bytes, if hanging { 0..9 } else { 0..3 });
        assert_eq!(lines.last().unwrap().line.advance, 480 * EMU_PER_TWIP);
        assert_eq!(printed(&output, id), "中日。");
    }
    Ok(())
}

#[test]
fn default_tab_grid_takes_over_when_the_virtual_numbering_tab_is_disabled() -> Result<()> {
    for disabled in [false, true] {
        let mut model = word(&[])?;
        let mut settings = model.word_settings().clone();
        settings
            .compatibility
            .insert("doNotUseIndentAsNumberingTabStop".into(), disabled);
        settings.default_tab_stop = Some(1440);
        model.set_word_settings(settings)?;
        let id = paragraph(&mut model, "A", section(3, 3000))?;
        let mut number = numbering();
        let level = &mut std::sync::Arc::make_mut(&mut number.levels)[0];
        level.tab = None;
        properties(
            &mut model,
            id,
            ParagraphFlow {
                numbering: Some(number),
                ..ParagraphFlow::default()
            },
        )?;
        let output = pages(model)?;
        assert_eq!(
            output[0].lines[1].x,
            MARGIN + (if disabled { 1440 } else { 1000 }) * EMU_PER_TWIP
        );
    }
    Ok(())
}

#[test]
fn automatic_hyphen_points_follow_revision_projection_and_numbering_without_changing_body_text()
-> Result<()> {
    let mut model = word(&[])?;
    model.set_word_settings(WordSettings {
        auto_hyphenation: Some(true),
        hyphenation_zone: Some(0),
        ..WordSettings::default()
    })?;
    let p = paragraph(&mut model, "ABCDEF", section(6, 560))?;
    let mut numbers = numbering();
    let level = &mut std::sync::Arc::make_mut(&mut numbers.levels)[0];
    level.start = 1;
    level.suffix = ListSuffix::Nothing;
    level.alignment = None;
    level.indent = Some(0);
    level.first_line = Some(0);
    level.format = Format::default();
    properties(
        &mut model,
        p,
        ParagraphFlow {
            numbering: Some(numbers),
            ..ParagraphFlow::default()
        },
    )?;
    let doc = Document::new(model)?;
    let snap = doc.track_text(doc.snapshot()?.version(), p, 0..0, "XY", "A", None)?;
    let mut fonts = fonts();
    let mut opts = options();
    opts.review = ReviewView::Original;
    let missing = paginate(&snap, &mut fonts, &opts)?;
    assert!(!missing[0].lines[0].hyphens_missing);
    assert!(missing[0].lines[1].hyphens_missing);
    opts.hyphens.insert(p, Vec::new());
    let known = paginate(&snap, &mut fonts, &opts)?;
    assert!(
        known[0]
            .lines
            .iter()
            .all(|line| !line.hyphens_missing && !line.line.hyphenated)
    );
    opts.hyphens.insert(p, vec![1, 4]);
    let result = paginate(&snap, &mut fonts, &opts)?;
    let lines = &result[0].lines;
    assert_eq!(printed(&result, p), "1ABCDEF");
    assert_eq!(lines[0].source, None);
    assert!(!lines[0].line.hyphenated);
    assert_eq!(lines[1].source, Some(2..4));
    assert_eq!(lines[1].line.bytes, 1..3);
    assert!(lines[1].line.hyphenated);
    assert_eq!(lines[1].line.clusters.last().unwrap().glyphs.len(), 2);
    assert!(!lines[1].hyphens_missing);
    mapping(&result, p, "XYABCDEF");
    Ok(())
}

#[test]
fn automatic_hyphenation_applies_the_word_zone_in_twips_over_the_last_word_boundary() -> Result<()>
{
    for (zone, hyphenated) in [(None, false), (Some(320), true), (Some(330), false)] {
        let mut model = word(&[])?;
        model.set_word_settings(WordSettings {
            auto_hyphenation: Some(true),
            hyphenation_zone: zone,
            ..WordSettings::default()
        })?;
        let id = paragraph(&mut model, "A AAA", section(3, 480))?;
        let mut opts = options();
        opts.hyphens.insert(id, vec![3]);
        let result = paginate(&Document::new(model)?.snapshot()?, &mut fonts(), &opts)?;
        let first = &result[0].lines[0];
        assert_eq!(first.line.hyphenated, hyphenated);
        assert_eq!(first.source, Some(if hyphenated { 0..3 } else { 0..2 }));
        assert_eq!(printed(&result, id), "A AAA");
    }
    Ok(())
}

#[test]
fn explicit_auto_hyphen_switches_leave_manual_soft_hyphens_under_author_control() -> Result<()> {
    for (document, paragraph_flag) in [(false, false), (true, true)] {
        let mut model = word(&[])?;
        model.set_word_settings(WordSettings {
            auto_hyphenation: Some(document),
            hyphenation_zone: Some(0),
            ..WordSettings::default()
        })?;
        let id = paragraph(&mut model, "ABCDEF", section(9, 410))?;
        let manual = model.insert(Object::Paragraph("AB\u{ad}CDEF".into()))?;
        for p in [id, manual] {
            properties(
                &mut model,
                p,
                ParagraphFlow {
                    suppress_auto_hyphens: Some(paragraph_flag),
                    ..ParagraphFlow::default()
                },
            )?;
        }
        let mut opts = options();
        opts.hyphens.insert(id, vec![2]);
        let result = paginate(&Document::new(model)?.snapshot()?, &mut fonts(), &opts)?;
        assert!(result[0].lines.iter().all(|l| !l.hyphens_missing));
        assert!(
            result[0]
                .lines
                .iter()
                .filter(|l| l.object == id)
                .all(|l| !l.line.hyphenated)
        );
        assert!(
            result[0]
                .lines
                .iter()
                .any(|l| l.object == manual && l.line.hyphenated)
        );
        assert_eq!(printed(&result, manual), "AB\u{ad}CDEF");
    }
    Ok(())
}

#[test]
fn contextual_spacing_uses_the_declared_word_feature_set_without_changing_the_snapshot()
-> Result<()> {
    for mode in [Some(11), Some(12), None, Some(14), Some(15)] {
        let mut model = Model::default();
        model.set_word_settings(WordSettings {
            compatibility_mode: mode,
            ..WordSettings::default()
        })?;
        let first = paragraph(&mut model, "A", section(6, 2000))?;
        let second = model.insert(Object::Paragraph("B".into()))?;
        let third = model.insert(Object::Paragraph("C".into()))?;
        let style = model.insert_style(Style::default())?;
        for id in [first, second, third] {
            model.set_style(id, Some(style))?;
            let spacing = if id == second { 240 } else { 200 };
            properties(
                &mut model,
                id,
                ParagraphFlow {
                    before: Some(spacing),
                    after: Some(spacing),
                    contextual_spacing: Some(id != second),
                    ..ParagraphFlow::default()
                },
            )?;
        }
        let snapshot = Document::new(model)?.snapshot()?;
        let result = paginate(&snapshot, &mut fonts(), &options())?;
        let lines = &result[0].lines;
        assert_eq!(lines.len(), 3);
        let gap = if mode == Some(11) { 240 } else { 40 };
        for pair in lines.windows(2) {
            assert_eq!(
                pair[1].baseline - pair[0].baseline,
                ROW + gap * EMU_PER_TWIP
            );
        }
        assert_eq!(snapshot.model().word_settings().compatibility_mode, mode);
    }
    Ok(())
}

#[test]
fn ligatures_need_the_switch_and_a_statement_and_kerning_neither() -> Result<()> {
    let mut fonts = fonts();
    let opts = options();
    let modes = [Some(11), Some(12), None, Some(14), Some(15)];
    for (mode, asked) in modes
        .into_iter()
        .flat_map(|mode| [(mode, false), (mode, true)])
    {
        for switch in [None, Some(false), Some(true)] {
            let mut model = Model::default();
            let mut settings = WordSettings {
                compatibility_mode: mode,
                ..WordSettings::default()
            };
            if let Some(value) = switch {
                settings
                    .compatibility
                    .insert("enableOpenTypeFeatures".into(), value);
            }
            model.set_word_settings(settings)?;
            let id = paragraph(&mut model, "ffi\nAV\nAV\nAV", section(5, 2000))?;
            let ligatures = Ligatures {
                standard: true,
                ..Ligatures::default()
            };
            let format = Format {
                ligatures: asked.then_some(ligatures),
                ..Format::default()
            };
            model.set_text_format(id, 0..3, format)?;
            for (start, threshold) in [(7, 24), (10, 25)] {
                model.set_text_format(
                    id,
                    start..start + 2,
                    Format {
                        kern: Some(threshold),
                        ..Format::default()
                    },
                )?;
            }
            let output = paginate(&Document::new(model)?.snapshot()?, &mut fonts, &opts)?;
            let lines = &output[0].lines;
            assert_eq!(lines.len(), 4);
            // Word 16.0.20625.20254 forms none without w14:ligatures. The switch counts in every mode, and
            // in mode 15 it is on by itself.
            let optional = asked && switch.unwrap_or(mode == Some(15));
            let ligature = lines[0]
                .line
                .clusters
                .iter()
                .filter(|c| c.bytes.end <= 3)
                .count();
            assert_eq!(ligature, if optional { 1 } else { 3 });
            assert_eq!(lines[1].line.advance, lines[3].line.advance);
            // Word 16.0.20625.20254 kerns in every mode, whatever the switch says.
            assert!(lines[2].line.advance < lines[1].line.advance);
        }
    }
    Ok(())
}

#[test]
fn the_last_hyphenated_word_or_line_moves_across_pages_and_columns_as_specified() -> Result<()> {
    for (mode, allow, move_line, expected) in [
        (12, None, None, 3),
        (14, None, None, 0),
        (15, None, None, 0),
        (15, Some(false), Some(true), 0),
        (15, Some(false), Some(false), 2),
        (15, Some(true), Some(true), 3),
        (15, Some(true), Some(false), 3),
    ] {
        for columns in [false, true] {
            let mut paper = section(2, if columns { 1080 } else { 480 });
            if columns {
                paper.columns = vec![
                    Column {
                        width: 480,
                        gap_after: 120,
                    },
                    Column {
                        width: 480,
                        gap_after: 0,
                    },
                ];
            }
            let mut model = Model::default();
            let mut settings = WordSettings {
                compatibility_mode: Some(mode),
                auto_hyphenation: Some(true),
                hyphenation_zone: Some(0),
                ..WordSettings::default()
            };
            for (name, setting) in [
                ("allowHyphenationAtTrackBottom", allow),
                ("useWord2013TrackBottomHyphenation", move_line),
            ] {
                if let Some(value) = setting {
                    settings.compatibility.insert(name.into(), value);
                }
            }
            model.set_word_settings(settings)?;
            paragraph(&mut model, "B", paper)?;
            let text = if columns { "A A\u{ad}AA" } else { "A AAA" };
            let id = model.insert(Object::Paragraph(text.into()))?;
            properties(
                &mut model,
                id,
                ParagraphFlow {
                    widow_control: Some(false),
                    ..ParagraphFlow::default()
                },
            )?;
            let mut opts = options();
            if !columns {
                opts.hyphens.insert(id, vec![3]);
            }
            let output = paginate(&Document::new(model)?.snapshot()?, &mut fonts(), &opts)?;
            assert_eq!(output.len(), if columns { 1 } else { 2 });
            let end = if columns && expected == 3 {
                5
            } else {
                expected
            };
            let last = output[0]
                .lines
                .iter()
                .find(|l| l.object == id && l.x == MARGIN);
            assert_eq!(last.map_or(0, |l| l.line.bytes.end), end);
            assert_eq!(last.is_some_and(|l| l.line.hyphenated), expected == 3);
            let next = output
                .last()
                .unwrap()
                .lines
                .iter()
                .find(|l| !columns || l.x > MARGIN)
                .unwrap();
            assert_eq!(next.source.as_ref().unwrap().start, end);
            assert_eq!(next.baseline, MARGIN + ASCENT);
            assert_eq!(printed(&output, id), text);
            mapping(&output, id, text);
        }
    }
    Ok(())
}

#[test]
fn malformed_hyphen_points_fail_before_any_page_is_exposed() -> Result<()> {
    let mut model = word(&[])?;
    let id = paragraph(&mut model, "Ae\u{301}中 CD", section(2, 2400))?;
    let snap = Document::new(model)?.snapshot()?;
    let mut opts = options();
    for (stops, expected) in [
        (vec![0], 0),
        (vec![2], 2),
        (vec![5], 5),
        (vec![7], 7),
        (vec![1, 1], 1),
        (vec![4, 1], 1),
        (vec![10], 10),
        (vec![usize::MAX], usize::MAX),
    ] {
        opts.hyphens.insert(id, stops);
        let result = paginate(&snap, &mut fonts(), &opts);
        assert!(
            matches!(result, Err(PaginationError::InvalidHyphen {object, byte}) if object == id && byte == expected)
        );
    }
    Ok(())
}

/// The contract of the Office comparison numbers its clauses in Chinese and Latin signs.
#[test]
fn a_list_number_takes_the_font_of_each_script_from_the_paragraph_mark() -> Result<()> {
    let mut model = word(&[])?;
    let id = paragraph(&mut model, "A", section(3, 3000))?;
    let mut number = numbering();
    let level = &mut std::sync::Arc::make_mut(&mut number.levels)[0];
    level.pattern = "\u{6c49}%1".into();
    level.format = Format::default();
    properties(
        &mut model,
        id,
        ParagraphFlow {
            numbering: Some(number),
            ..ParagraphFlow::default()
        },
    )?;
    model.record_mark_fonts(
        id,
        eoc_model::WordFonts {
            ascii: Some("Latin".into()),
            ansi: Some("Latin".into()),
            asian: Some("Chinese".into()),
            ..eoc_model::WordFonts::default()
        },
    )?;
    let mut fonts = Fonts::default();
    for (name, data) in [("Latin", LATN), ("Chinese", HANS)] {
        fonts.add_embedded_as(name, data.into()).unwrap();
    }
    let output = paginate(&Document::new(model)?.snapshot()?, &mut fonts, &options())?;
    let line = &output[0].lines[0];
    let families = line.line.clusters.iter().filter_map(|cluster| {
        let text = line.text.get(cluster.bytes.clone())?;
        let names = &fonts.info(cluster.font).ok()?.names;
        Some((text.to_owned(), names.last()?.clone()))
    });
    let families: Vec<_> = families.take(2).collect();
    let expected = [("\u{6c49}", "Chinese"), ("9", "Latin")];
    assert_eq!(
        families,
        expected.map(|(text, name)| (text.into(), name.into()))
    );
    assert!(line.issues.is_empty(), "{:?}", line.issues);
    Ok(())
}

/// Measured in Word. Only kerning counts, and the setting for character spacing does not.
#[test]
fn word_closes_up_two_marks_in_a_row_in_kerned_text() -> Result<()> {
    let em = 12 * EMU_PER_PT;
    for mode in [12, 14, 15] {
        for (default, kern, first) in [
            (Some("Nowhere Sans"), Some(2), em),
            (Some("EOC-Latn"), Some(2), em),
            (None, Some(2), em),
            (Some("SimSun"), Some(2), em / 2),
            (Some("SimSun"), Some(24), em / 2),
            (Some("SimSun"), Some(25), em),
            (Some("SimSun"), Some(0), em),
            (Some("SimSun"), None, em),
        ] {
            let mut model = word(&[])?;
            let mut settings = model.word_settings().clone();
            settings.compatibility_mode = Some(mode);
            settings.character_spacing_control = Some(CharacterSpacingControl::DoNotCompress);
            settings.default_asian_font = default.map(str::to_owned);
            model.set_word_settings(settings)?;
            let id = paragraph(&mut model, "中）、中", section(4, 4000))?;
            model.record_text_formats(
                id,
                &[TextFormat {
                    bytes: 0..12,
                    format: Format {
                        kern,
                        ..Format::default()
                    },
                }],
            )?;
            let output = pages(model)?;
            let clusters = output[0].lines.iter().flat_map(|line| &line.line.clusters);
            let advances: Vec<_> = clusters.map(|cluster| cluster.advance).collect();
            assert_eq!(
                advances,
                [em, first, em, em],
                "mode {mode}, default {default:?}, kerning {kern:?}"
            );
        }
    }
    Ok(())
}

/// Measured in Word for nine marks. The letter before the mark goes to the next line with it.
#[test]
fn a_mark_hangs_over_the_edge_only_in_stretched_lines_in_mode_15() -> Result<()> {
    for (mode, alignment, letters) in [
        (11, Alignment::Start, 4),
        (12, Alignment::Center, 4),
        (12, Alignment::Justify, 4),
        (14, Alignment::Start, 4),
        (14, Alignment::End, 4),
        (15, Alignment::Start, 2),
        (15, Alignment::Center, 2),
        (15, Alignment::End, 2),
        (15, Alignment::Justify, 4),
        (15, Alignment::Distribute, 4),
    ] {
        let mut model = word(&[])?;
        let mut settings = model.word_settings().clone();
        settings.compatibility_mode = Some(mode);
        model.set_word_settings(settings)?;
        asian_defaults(&mut model)?;
        // Three letters of 12 points fill the line.
        let id = paragraph(&mut model, "中中中。中中", section(4, 720))?;
        model.set_paragraph_format(
            id,
            ParagraphFormat {
                alignment: Some(alignment),
                ..ParagraphFormat::default()
            },
        )?;
        let output = pages(model)?;
        let first = &output[0].lines[0].line;
        assert_eq!(first.graphemes.len(), letters, "{mode} {alignment:?}");
    }
    Ok(())
}

/// Word 16.0.20625: a label makes its line higher above the baseline and never deeper below it. Multiple
/// spacing applies to the text and not to what the label adds. Measured with 21 marks in 7 fonts.
#[test]
fn a_large_list_label_raises_its_line_but_does_not_deepen_it() -> Result<()> {
    for (size, spacing) in [
        (1200, 240),
        (2400, 240),
        (1200, 278),
        (2400, 278),
        (2400, 480),
    ] {
        let mut model = word(&[])?;
        let first = paragraph(&mut model, "A", section(12, 3600))?;
        model.insert(Object::Paragraph("B".into()))?;
        let level = eoc_model::ListLevel {
            marker: eoc_model::Marker::Number(eoc_model::NumberFormat::Decimal),
            pattern: "%1.".into(),
            start: 1,
            restart_after: None,
            suffix: eoc_model::ListSuffix::Tab,
            alignment: None,
            tab: None,
            format: Format {
                font_size_hundredths_pt: std::num::NonZeroU32::new(size),
                ..Format::default()
            },
            indent: Some(720),
            first_line: Some(-720),
        };
        let numbering = eoc_model::Numbering {
            instance: "1".into(),
            levels: [level].into(),
            level: 0,
            restart: None,
        };
        let flow = ParagraphFlow {
            numbering: Some(numbering),
            line: Some(LineSpacing::Auto(spacing)),
            ..ParagraphFlow::default()
        };
        properties(&mut model, first, flow)?;
        let output = pages(model)?;
        let lines: Vec<_> = output[0].lines.iter().collect();
        let (a, b) = (lines[0], lines.last().unwrap());
        let times = i64::from(size / 1200);
        // The metrics of each size are rounded on their own.
        assert!((a.line.ascent - ASCENT * times).abs() <= 1);
        // Below the baseline only the text of 12 points counts, with its spacing.
        let text = ROW * i64::from(spacing) / 240;
        let below = a.line.thickness - a.line.ascent;
        assert!((below - (text - ASCENT)).abs() <= 1, "{size} {spacing}");
        assert!((b.baseline - a.baseline - text).abs() <= 1);
    }
    Ok(())
}

/// Word 16.0.20625 leaves the room for the signs below Chinese letters and above Japanese ones.
#[test]
fn the_language_of_the_document_decides_where_a_line_has_room_for_emphasis() -> Result<()> {
    use eoc_model::Emphasis;
    let quarter = ROW / 4;
    for (language, emphasis, line, above, height) in [
        ("zh-CN", Emphasis::Dot, None, 0, ROW + quarter),
        ("ja-JP", Emphasis::Dot, None, quarter, ROW + quarter),
        ("ja-JP", Emphasis::UnderDot, None, 0, ROW + quarter),
        ("zh-CN", Emphasis::None, None, 0, ROW),
        (
            "zh-CN",
            Emphasis::Dot,
            Some(LineSpacing::Auto(480)),
            0,
            2 * ROW,
        ),
        (
            "ja-JP",
            Emphasis::Dot,
            Some(LineSpacing::Auto(480)),
            quarter,
            2 * ROW,
        ),
    ] {
        let mut model = Model::default();
        model.set_word_settings(WordSettings {
            compatibility_mode: Some(15),
            default_asian_language: Some(language.into()),
            ..WordSettings::default()
        })?;
        let first = paragraph(&mut model, "A", section(9, 3000))?;
        let mut props = model.paragraph_properties(first)?.clone();
        props.flow.line = line;
        model.set_paragraph_properties(first, props)?;
        let format = Format {
            emphasis: Some(emphasis),
            ..Format::default()
        };
        model.set_text_format(first, 0..1, format)?;
        let output = paginate(&Document::new(model)?.snapshot()?, &mut fonts(), &options())?;
        let found = &output[0].lines[0];
        let case = format!("{language} {emphasis:?} {line:?}");
        assert!(
            (found.baseline - MARGIN - ASCENT - above).abs() <= 1,
            "{case}"
        );
        assert!((found.line.thickness - height).abs() <= 1, "{case}");
        assert_eq!(found.rules.len(), usize::from(emphasis != Emphasis::None));
    }
    Ok(())
}
