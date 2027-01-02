use eoc_text::{
    Baseline, Feature, Fonts, Justification, LayoutError, LineBox, LineEnding, LineMetrics,
    Paragraph, StyledRange, TabAlignment, TabLeader, TabStop, TextStyle,
};

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    for data in [
        include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
        include_bytes!("../../../tests/fixtures/fonts/Jpan/font.ttf").as_slice(),
        include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf").as_slice(),
        include_bytes!("../../../tests/fixtures/fonts/Hebr/font.ttf").as_slice(),
    ] {
        fonts.add_embedded(data.into()).unwrap();
    }
    fonts
}

fn style() -> TextStyle {
    TextStyle {
        families: ["EOC-Latn", "EOC-Jpan", "EOC-Hans", "EOC-Hebr"]
            .map(str::to_owned)
            .into(),
        size_emu: 1000,
        ..TextStyle::default()
    }
}

fn single(fonts: &mut Fonts, text: &str, style: &TextStyle, p: &Paragraph) -> LineBox {
    let mut result = fonts.layout(text, style, &[], p).unwrap();
    assert_eq!(result.lines.len(), 1);
    result.lines.pop().unwrap()
}

#[test]
fn each_line_uses_the_selected_faces_ascent_descent_and_positioned_run() {
    let mut fonts = fonts();
    let style = style();
    let p = Paragraph::new(5000, 1500);
    let latin = LineMetrics {
        ascent: 1069,
        descent: 293,
        line_gap: 0,
    };
    assert_eq!(fonts.style_metrics(&style).unwrap(), latin);
    let line = single(&mut fonts, "A", &style, &p);
    assert_eq!(line.metrics, latin);
    assert_eq!(line.ascent, 1138);
    let raised = TextStyle {
        rise_emu: 200,
        ..style.clone()
    };
    let span = StyledRange {
        bytes: 2..3,
        style: raised.clone(),
    };
    let text = "A\nA中\n";
    let result = fonts.layout(text, &style, &[span], &p).unwrap();
    let lines = result.lines;
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0].metrics, latin);
    assert_eq!(
        lines[1].metrics,
        LineMetrics {
            ascent: 1269,
            descent: 293,
            line_gap: 0
        }
    );
    assert_eq!(lines[1].clusters[0].glyphs[0].y_offset, 200);
    assert_eq!(lines[1].ascent, 1500 - 293);
    assert_eq!(lines[2].metrics, latin);
    assert_eq!(lines[0].ending(text), LineEnding::Hard);
    assert_eq!(lines[2].ending(text), LineEnding::Paragraph);
    assert_eq!(fonts.style_metrics(&raised).unwrap().descent, 93);
    let mixed = single(&mut fonts, "A中", &style, &p);
    assert_eq!(
        mixed.metrics,
        LineMetrics {
            ascent: 1160,
            descent: 293,
            line_gap: 0
        }
    );
    assert_eq!(single(&mut fonts, "", &style, &p).metrics, latin);
}

#[test]
fn geometric_width_and_tracking_are_independent_of_the_font_width_axis_and_kerning() {
    let mut fonts = fonts();
    let base = style();
    let p = Paragraph::new(10000, 1400);
    let normal = single(&mut fonts, "A", &base, &p);
    let mut scaled = TextStyle {
        width_percent: 125,
        spacing_emu: 90,
        rise_emu: -50,
        ..base.clone()
    };
    let edited = single(&mut fonts, "A", &scaled, &p);
    let c = &edited.clusters[0];
    assert_eq!(normal.clusters[0].axes, c.axes);
    assert_eq!((c.x_size_emu, c.size_emu), (1250, 1000));
    assert_eq!(c.glyphs[0].x_advance, 799);
    assert_eq!(c.glyphs[0].y_offset, -50);
    assert_eq!(c.advance, 889);
    assert_eq!(edited.metrics.descent, 343);
    scaled.spacing_emu = -90;
    let tighter = single(&mut fonts, "A", &scaled, &p);
    assert_eq!(tighter.clusters[0].glyphs, c.glyphs);
    assert_eq!(tighter.advance, 709);
    assert_eq!(single(&mut fonts, "A", &base, &p), normal);
    assert_eq!(single(&mut fonts, "ffi", &base, &p).clusters.len(), 1);
    assert_eq!(single(&mut fonts, "ffi", &scaled, &p).clusters.len(), 3);
    let mark = single(&mut fonts, "q\u{301}", &scaled, &p);
    assert_eq!(mark.clusters.len(), 1);
    assert_eq!(mark.advance, mark.clusters[0].glyphs[0].x_advance - 90);
    let mut kern = TextStyle {
        features: vec![Feature {
            tag: *b"kern",
            value: 0,
        }],
        ..scaled
    };
    let plain = single(&mut fonts, "AV", &kern, &p);
    kern.features[0].value = 1;
    let paired = single(&mut fonts, "AV", &kern, &p);
    assert!(paired.advance < plain.advance);
    let superscript = TextStyle {
        baseline: Baseline::Super,
        ..base
    };
    let raised = single(&mut fonts, "A", &superscript, &p);
    let moved = TextStyle {
        width_percent: 200,
        rise_emu: 100,
        ..superscript
    };
    let twice = single(&mut fonts, "A", &moved, &p);
    assert_eq!(
        twice.clusters[0].x_size_emu,
        2 * raised.clusters[0].x_size_emu
    );
    assert_eq!(
        twice.clusters[0].glyphs[0].y_offset,
        raised.clusters[0].glyphs[0].y_offset + 100
    );
}

#[test]
fn snap_to_characters_centers_a_western_sequence_across_integral_cells() {
    let mut fonts = fonts();
    let p = Paragraph::new(6000, 1600);
    let grid = TextStyle {
        grid_emu: Some(1200),
        ..style()
    };
    let line = single(&mut fonts, "中AA中", &grid, &p);
    let c = &line.clusters;
    assert_eq!(line.advance, 4800);
    assert_eq!(c[0].glyphs[0].x_offset, 100);
    assert_eq!(c[1].start, 1200);
    let inset = (2400 - c[1].glyphs[0].x_advance - c[2].glyphs[0].x_advance) / 2;
    assert_eq!(c[1].glyphs[0].x_offset, inset);
    assert_eq!(c[2].start, 1200 + inset + c[1].glyphs[0].x_advance);
    assert_eq!(c[3].start, 3600);
    let spans = [StyledRange {
        bytes: 3..5,
        style: style(),
    }];
    let plain = fonts.layout("中AA中", &grid, &spans, &p).unwrap();
    assert_eq!(
        plain.lines[0].advance,
        2400 + single(&mut fonts, "AA", &style(), &p).advance
    );
}

#[test]
fn automatic_spacing_uses_the_east_asian_em_and_does_not_cross_line_boundaries() {
    let mut fonts = fonts();
    let style = style();
    let mut p = Paragraph::new(10000, 1600);
    let text = "中A中2中";
    let normal = single(&mut fonts, text, &style, &p);
    p.auto_space_latin = true;
    let latin = single(&mut fonts, text, &style, &p);
    assert_eq!(latin.advance, normal.advance + 500);
    assert_eq!(latin.clusters[1].start, 1250);
    p.auto_space_digits = true;
    let both = single(&mut fonts, text, &style, &p);
    assert_eq!(both.advance, normal.advance + 1000);
    p.auto_space_latin = false;
    assert_eq!(
        single(&mut fonts, text, &style, &p).advance,
        normal.advance + 500
    );
    p.limit = 1000;
    let wrapped = fonts.layout("中2中", &style, &[], &p).unwrap();
    assert_eq!(wrapped.lines.len(), 3);
    assert_eq!(
        wrapped.lines.iter().map(|l| l.advance).collect::<Vec<_>>(),
        [1000, 572, 1000]
    );
}

#[test]
fn hanging_is_one_punctuation_mark_beyond_the_edge_and_excludes_trailing_spaces() {
    let mut fonts = fonts();
    let style = style();
    let mut p = Paragraph::new(2000, 1600);
    p.compress = false;
    let text = "東京、日";
    let strict = fonts.layout(text, &style, &[], &p).unwrap();
    assert_eq!(&text[strict.lines[0].bytes.clone()], "東");
    p.kinsoku = false;
    let loose = fonts.layout(text, &style, &[], &p).unwrap();
    assert_eq!(&text[loose.lines[0].bytes.clone()], "東京");
    p.kinsoku = true;
    p.hanging = true;
    let hanging = fonts.layout(text, &style, &[], &p).unwrap();
    assert_eq!(hanging.lines.len(), 2);
    assert_eq!(&text[hanging.lines[0].bytes.clone()], "東京、");
    assert_eq!(hanging.lines[0].hanging, 1000);
    assert_eq!(hanging.lines[0].advance, 3000);
    assert_eq!(hanging.lines[1].hanging, 0);
    let end = single(&mut fonts, "東京、  ", &style, &p);
    assert_eq!(end.hanging, 1000);
    assert!(end.advance > 3000);
    let locked = fonts.layout("東京、。日", &style, &[], &p).unwrap();
    assert!(locked.lines.iter().all(|l| l.hanging <= 1000));
}

#[test]
fn start_punctuation_and_kana_reclaim_side_bearings_without_scaling_the_outline() {
    let mut fonts = fonts();
    let style = style();
    let mut p = Paragraph::new(3000, 1600);
    let natural = single(&mut fonts, "「東", &style, &p);
    p.top_line_punct = true;
    let narrow = single(&mut fonts, "「東", &style, &p);
    assert_eq!(natural.advance, 2000);
    assert_eq!(narrow.advance, 1500);
    assert_eq!(narrow.clusters[0].glyphs[0].x_offset, -500);
    assert_eq!(narrow.clusters[0].glyphs[0].x_advance, 1000);
    p.limit = 1900;
    p.compress = false;
    assert_eq!(
        fonts.layout("ああ", &style, &[], &p).unwrap().lines.len(),
        2
    );
    p.compress_kana = true;
    let kana = single(&mut fonts, "ああ", &style, &p);
    assert_eq!(kana.advance, 1900);
    assert!(kana.clusters.iter().all(|c| c.glyphs[0].x_advance == 1000));
}

#[test]
fn tabs_use_the_column_origin_and_align_a_measured_field_up_to_the_next_stop() {
    let mut fonts = fonts();
    let style = style();
    let mut p = Paragraph::new(12000, 1500);
    p.tab_origin = 375;
    p.tab_interval = 2000;
    p.tab_stops.push(TabStop {
        position: 3000,
        ..TabStop::default()
    });
    p.tab_stops.push(TabStop {
        position: 6000,
        ..TabStop::default()
    });
    for alignment in [TabAlignment::Start, TabAlignment::Center, TabAlignment::End] {
        p.tab_stops[0].alignment = alignment;
        let line = single(&mut fonts, "\tAA\t0", &style, &p);
        let c = &line.clusters;
        let width = c[1].advance + c[2].advance;
        let offset = match alignment {
            TabAlignment::Start => 0,
            TabAlignment::Center => width / 2,
            TabAlignment::End => width,
            _ => unreachable!(),
        };
        assert_eq!(c[1].start + offset + p.tab_origin, 3000);
        assert_eq!(c[4].start + p.tab_origin, 6000);
    }
    for (text, decimal, anchor) in [
        ("\t12.3", '.', 3),
        ("\t-4,5", ',', 3),
        ("\t12A", '.', 3),
        ("\t12", '.', 3),
    ] {
        p.tab_stops[0].alignment = TabAlignment::Decimal(decimal);
        let line = single(&mut fonts, text, &style, &p);
        let start = line.clusters.get(anchor).map_or(line.advance, |c| c.start);
        assert_eq!(start + p.tab_origin, 3000);
    }
    p.tab_stops.clear();
    let first = single(&mut fonts, "\tA", &style, &p);
    assert_eq!(first.clusters[1].start, 1625);
    p.tab_origin = -375;
    let hanging = single(&mut fonts, "\tA", &style, &p);
    assert_eq!(hanging.clusters[1].start, 375);
}

#[test]
fn tab_leaders_use_real_glyphs_without_inserting_text_or_moving_the_stop() {
    let mut fonts = fonts();
    let style = style();
    for (leader, symbol) in [
        (TabLeader::Dots, "."),
        (TabLeader::Dashes, "-"),
        (TabLeader::Line, "_"),
        (TabLeader::Heavy, "_"),
        (TabLeader::MiddleDot, "·"),
    ] {
        let mut p = Paragraph::new(6000, 1500);
        let reference = single(&mut fonts, symbol, &style, &p);
        let expected = &reference.clusters[0];
        p.tab_stops.push(TabStop {
            position: 4000,
            alignment: TabAlignment::Start,
            leader,
        });
        let text = "A\tA";
        let line = single(&mut fonts, text, &style, &p);
        assert_eq!(line.clusters.len(), 3);
        let tab = &line.clusters[1];
        assert_eq!(tab.bytes, 1..2);
        assert_eq!(tab.graphemes, 1..2);
        assert_eq!(tab.font, expected.font);
        assert_eq!(tab.start + tab.advance, 4000);
        assert_eq!(line.clusters[2].start, 4000);
        let copies = if leader == TabLeader::Heavy { 2 } else { 1 };
        assert_eq!(
            tab.glyphs.len() as i64,
            copies * (tab.advance / expected.advance)
        );
        assert!(
            tab.glyphs
                .iter()
                .all(|glyph| glyph.id == expected.glyphs[0].id)
        );
        let width = tab.glyphs.iter().map(|g| g.x_advance).sum::<i64>();
        assert!(width <= tab.advance && tab.advance - width < expected.advance);
        assert_eq!(tab.glyphs[0].x_offset, (tab.advance - width) / 2);
        if leader == TabLeader::Heavy {
            assert_eq!(tab.glyphs[0].x_advance, 0);
            assert_eq!(tab.glyphs[0].y_offset - tab.glyphs[1].y_offset, 50);
        }
    }
}

#[test]
fn decimal_leaders_follow_a_real_fallback_face_and_the_selected_number() {
    let mut fonts = fonts();
    let mut style = style();
    style.families.swap(0, 1);
    let mut p = Paragraph::new(6000, 1500);
    p.tab_stops.push(TabStop {
        position: 3000,
        alignment: TabAlignment::Decimal('.'),
        leader: TabLeader::Dots,
    });
    let text = "\t12.3";
    let layout = fonts.layout(text, &style, &[], &p).unwrap();
    let c = &layout.lines[0].clusters;
    assert_eq!(c[0].font, c[3].font);
    assert!(
        c[0].glyphs
            .iter()
            .all(|glyph| glyph.id == c[3].glyphs[0].id)
    );
    assert_eq!(c[3].start, 3000);
    assert!(
        layout
            .issues
            .iter()
            .any(|i| i.bytes == (0..1) && i.used == c[0].font)
    );
}

#[test]
fn word_wrap_respects_nonbreaking_pairs_and_the_ends_of_graphemes() {
    let mut fonts = fonts();
    let style = style();
    let mut p = Paragraph::new(800, 1400);
    let text = "AAAA";
    let narrow = fonts.layout(text, &style, &[], &p).unwrap();
    assert_eq!(narrow.lines.len(), 4);
    assert_eq!(narrow.lines[0].ending(text), LineEnding::Soft);
    assert_eq!(narrow.lines[3].ending(text), LineEnding::Paragraph);
    p.word_wrap = false;
    assert_eq!(single(&mut fonts, text, &style, &p).bytes, 0..4);
    p.word_wrap = true;
    p.kinsoku = false;
    for text in ["A\u{a0}A", "A\u{2011}A", "A\u{2060}A"] {
        assert_eq!(single(&mut fonts, text, &style, &p).bytes, 0..text.len());
    }
    let text = "q\u{301}AA";
    let lines = fonts.layout(text, &style, &[], &p).unwrap().lines;
    assert_eq!(lines[0].bytes, 0..3);
    assert_eq!(lines[0].graphemes, 0..1);
}

#[test]
fn justify_keeps_the_last_and_hard_broken_lines_and_distribute_uses_visual_gaps() {
    let mut fonts = fonts();
    let style = style();
    let mut p = Paragraph::new(2500, 1500);
    p.justify = Justification::Justify;
    let text = "東京初版";
    let lines = fonts.layout(text, &style, &[], &p).unwrap().lines;
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].advance, 2500);
    assert_eq!(lines[0].clusters[0].glyphs[0].x_advance, 1000);
    assert_eq!(lines[0].clusters[1].start, 1500);
    assert_eq!(lines[1].advance, 2000);
    let text = "A A\nA";
    let lines = fonts.layout(text, &style, &[], &p).unwrap().lines;
    assert!(lines[0].advance < p.limit);
    assert_eq!(lines[0].ending(text), LineEnding::Hard);
    p.limit = 2100;
    let text = "A A   A";
    let lines = fonts.layout(text, &style, &[], &p).unwrap().lines;
    let first = &lines[0].clusters;
    assert_eq!(first[2].start + first[2].advance, 2100);
    assert_eq!(first[3].start, 2100);
    assert!(lines[0].advance > 2100);
    p.justify = Justification::Distribute;
    for text in ["AA", "אב", "ffi"] {
        let line = single(&mut fonts, text, &style, &p);
        assert_eq!(line.advance, 2100);
        assert_eq!(line.clusters.len(), text.chars().count());
        let last = line.clusters.last().unwrap();
        assert_eq!(last.start + last.glyphs[0].x_advance, 2100);
    }
}

#[test]
fn malformed_dimensions_and_excessive_leaders_are_rejected_before_allocation() {
    let mut fonts = fonts();
    let mut style = style();
    let mut p = Paragraph::new(i64::MAX, 1500);
    for percent in [0, 601] {
        style.width_percent = percent;
        assert_eq!(fonts.style_metrics(&style), Err(LayoutError::InvalidMetric));
    }
    style.width_percent = 100;
    style.grid_emu = Some(0);
    assert_eq!(
        fonts.layout("A", &style, &[], &p),
        Err(LayoutError::InvalidMetric)
    );
    style.grid_emu = None;
    style.spacing_emu = i64::MAX;
    assert_eq!(
        fonts.layout("A", &style, &[], &p),
        Err(LayoutError::InvalidMetric)
    );
    style.spacing_emu = 0;
    style.rise_emu = i64::MIN;
    assert_eq!(
        fonts.layout("A", &style, &[], &p),
        Err(LayoutError::InvalidMetric)
    );
    style.rise_emu = 0;
    let tab = TabStop {
        position: i64::MAX,
        alignment: TabAlignment::Start,
        leader: TabLeader::Dots,
    };
    p.tab_stops = vec![tab, tab];
    assert_eq!(
        fonts.layout("\t", &style, &[], &p),
        Err(LayoutError::InvalidMetric)
    );
    p.tab_stops.pop();
    assert_eq!(
        fonts.layout("\t", &style, &[], &p),
        Err(LayoutError::ResourceLimit)
    );
    p.tab_stops[0].alignment = TabAlignment::Decimal('\n');
    assert_eq!(
        fonts.layout("\t", &style, &[], &p),
        Err(LayoutError::InvalidStyle)
    );
}

#[test]
fn printer_metrics_precede_breaking_and_keep_shape_cache_entries_in_document_units() {
    use eoc_text::{PrinterFace, PrinterMetrics};
    use std::num::NonZeroU64;
    use std::sync::Arc;

    let mut fonts = fonts();
    let style = style();
    let mut p = Paragraph::new(1280, 1500);
    let original = single(&mut fonts, "AA", &style, &p);
    assert_eq!(original.advance, 1278);
    let a = &original.clusters[0];
    let face = PrinterFace {
        font: a.font,
        axes: a.axes.to_vec(),
        size_emu: a.size_emu,
        x_size_emu: a.x_size_emu,
        line_delta: LineMetrics {
            ascent: 100,
            descent: 20,
            line_gap: 0,
        },
        advance_deltas: [(a.glyphs[0].id, 50)].into(),
    };
    let printer = PrinterMetrics::new(NonZeroU64::new(1).unwrap(), vec![face]).unwrap();
    p.printer = Some(Arc::new(printer));
    let measured = fonts.layout("AA", &style, &[], &p).unwrap();
    assert_eq!(measured.lines.len(), 2);
    for line in &measured.lines {
        assert_eq!(line.advance, 689);
        assert_eq!(line.clusters[0].glyphs[0].x_advance, 689);
        assert_eq!(line.metrics.ascent, 1169);
        assert_eq!(line.metrics.descent, 313);
        assert!(!line.clusters[0].printer_fallback);
    }
    p.limit = 1100;
    let wrapped = fonts.layout("A\u{ad}A", &style, &[], &p).unwrap();
    assert!(wrapped.lines[0].hyphenated);
    assert!(wrapped.lines[0].clusters.last().unwrap().printer_fallback);
    p.limit = 2500;
    p.tab_stops = vec![TabStop {
        position: 1000,
        alignment: TabAlignment::Start,
        leader: TabLeader::Dots,
    }];
    let tabs = single(&mut fonts, "\tAB", &style, &p);
    let c = &tabs.clusters;
    assert!(c[0].printer_fallback && !c[1].printer_fallback && c[2].printer_fallback);
    assert_eq!(c[1].start, 1000);
    assert_eq!(c[2].start, 1689);
    p.printer = None;
    assert_eq!(single(&mut fonts, "AA", &style, &p), original);
}

#[test]
fn a_numbered_line_stretches_only_the_text_after_the_last_start_tab() {
    let mut fonts = fonts();
    let style = style();
    let mut p = Paragraph::new(3000, 1600);
    p.justify = Justification::Justify;
    p.tab_stops = vec![
        TabStop {
            position: 1000,
            ..TabStop::default()
        },
        TabStop {
            position: 5000,
            alignment: TabAlignment::End,
            ..TabStop::default()
        },
    ];
    let text = "1\tA A A";
    let lines = fonts.layout(text, &style, &[], &p).unwrap().lines;
    assert_eq!(lines.len(), 2);
    let c = &lines[0].clusters;
    assert_eq!(c[0].advance, 572);
    assert_eq!(c[1].start + c[1].advance, 1000);
    assert_eq!(c[2].start, 1000);
    assert_eq!(c[4].start + c[4].advance, 3000);
    assert_eq!(c[5].start, 3000);
    assert_eq!(lines[1].advance, 639);
}

#[test]
fn implicit_decimal_follows_the_first_grouped_integer_and_rtl_anchors_from_the_right() {
    let mut fonts = fonts();
    let style = style();
    let mut p = Paragraph::new(12000, 1600);
    p.tab_stops = vec![TabStop {
        position: 5000,
        alignment: TabAlignment::Decimal('.'),
        leader: TabLeader::None,
    }];
    for text in ["\t1,234A2", "\t1\u{a0}234A2"] {
        let line = single(&mut fonts, text, &style, &p);
        let suffix = line
            .clusters
            .iter()
            .find(|c| &text[c.bytes.clone()] == "A")
            .unwrap();
        assert_eq!(suffix.start, 5000);
    }
    p.rtl = Some(true);
    p.tab_origin = 500;
    let text = "\t12.3";
    let line = single(&mut fonts, text, &style, &p);
    let point = line
        .clusters
        .iter()
        .find(|c| &text[c.bytes.clone()] == ".")
        .unwrap();
    assert_eq!(p.tab_origin + line.advance - point.start, 5000);
}

#[test]
fn automatic_hyphenation_checks_the_unused_space_at_the_previous_word_boundary() {
    let mut fonts = fonts();
    let style = style();
    let mut p = Paragraph::new(2000, 1500);
    let text = "A AAA";
    p.hyphens = vec![3];
    p.hyphenation_zone = Some(1360);
    let active = fonts.layout(text, &style, &[], &p).unwrap();
    assert_eq!(active.lines[0].bytes, 0..3);
    assert!(active.lines[0].hyphenated);
    p.hyphenation_zone = Some(1361);
    let blocked = fonts.layout(text, &style, &[], &p).unwrap();
    assert_eq!(blocked.lines[0].bytes, 0..2);
    assert!(!blocked.lines[0].hyphenated);
    p.hyphens.clear();
    let manual = fonts.layout("A A\u{ad}AA", &style, &[], &p).unwrap();
    assert_eq!(manual.lines[0].bytes, 0..5);
    assert!(manual.lines[0].hyphenated);
    p.hyphenation_zone = Some(-1);
    assert_eq!(
        fonts.layout(text, &style, &[], &p),
        Err(LayoutError::InvalidMetric)
    );
}

#[test]
fn an_unused_hyphen_point_preserves_ffi_and_a_taken_point_reshapes_the_ligature() {
    let mut fonts = fonts();
    let style = style();
    let mut p = Paragraph::new(3000, 1500);
    let text = "ffiA";
    p.hyphens = vec![2];
    let whole = single(&mut fonts, text, &style, &p);
    assert_eq!(whole.clusters[0].bytes, 0..3);
    p.limit = 1050;
    let split = fonts.layout(text, &style, &[], &p).unwrap();
    assert!(split.lines[0].hyphenated);
    assert_eq!(split.lines[0].bytes, 0..2);
    assert_eq!(split.lines[0].clusters[1].glyphs.len(), 2);
    assert_eq!(split.lines[1].bytes, 2..4);
    p.hyphenation_zone = Some(1100);
    let unbroken = fonts.layout(text, &style, &[], &p).unwrap();
    assert_eq!(unbroken.lines[0].clusters[0], whole.clusters[0]);
    p.hyphenation_zone = None;
    p.hyphens = vec![1, 2];
    for limit in [1, 344, 665] {
        p.limit = limit;
        let line = single(&mut fonts, "ffi", &style, &p);
        assert!(!line.hyphenated);
        assert_eq!(line.clusters[0].bytes, 0..3);
        assert_eq!(line.clusters[0].glyphs.len(), 1);
    }
}

#[test]
fn the_last_line_on_a_page_can_defer_a_word_and_keep_its_later_hyphen_points() {
    let mut fonts = fonts();
    let style = style();
    for (text, points, first, second) in [
        ("A AAAAA", vec![3, 4], 3, 4),
        ("A A\u{ad}A\u{ad}AAA", vec![], 5, 8),
    ] {
        let mut p = Paragraph::new(2000, 1500);
        p.hyphens = points;
        let ordinary = fonts.layout(text, &style, &[], &p).unwrap();
        assert_eq!(ordinary.lines[0].bytes, 0..first);
        assert!(ordinary.lines[0].hyphenated);
        p.no_hyphen_on_first_line = true;
        let deferred = fonts.layout(text, &style, &[], &p).unwrap();
        assert_eq!(deferred.lines[0].bytes, 0..2);
        assert!(!deferred.lines[0].hyphenated);
        assert_eq!(deferred.lines[1].bytes, 2..second);
        assert!(deferred.lines[1].hyphenated);
        assert_eq!(deferred.lines[2].bytes, second..text.len());
        assert!(!deferred.lines[2].hyphenated);
    }
}

#[test]
fn an_automatic_hyphen_starts_after_the_tracked_advance_of_the_preceding_letter() {
    let mut fonts = fonts();
    for (spacing_emu, limit) in [(100, 1150), (-100, 900)] {
        let style = TextStyle {
            spacing_emu,
            ..style()
        };
        let mut p = Paragraph::new(limit, 1500);
        p.hyphens = vec![1];
        let lines = fonts.layout("AA", &style, &[], &p).unwrap().lines;
        assert_eq!(lines.len(), 2);
        assert!(lines[0].hyphenated);
        let c = &lines[0].clusters[0];
        assert_eq!(c.glyphs.len(), 2);
        let origin = c.glyphs[0].x_advance + c.glyphs[1].x_offset;
        assert_eq!(origin, 639 + spacing_emu);
        assert_eq!(origin + c.glyphs[1].x_advance, c.advance);
    }
}

#[test]
fn notdef_uses_the_resolved_face_coordinates_and_rejects_invalid_or_missing_faces() {
    let mut fonts = fonts();
    let mut style = style();
    style.style.weight = 900;
    let line = single(
        &mut fonts,
        "\u{10ffff}",
        &style,
        &Paragraph::new(5000, 1500),
    );
    let cluster = &line.clusters[0];
    assert_eq!(cluster.glyphs[0].id, 0);
    let font = cluster.font;
    assert!(fonts.has_notdef(font, &cluster.axes).unwrap());
    assert!(fonts.has_notdef(font, &[]).unwrap());
    let mut axis = cluster.axes[0];
    assert_eq!(
        fonts.has_notdef(font, &[axis, axis]),
        Err(LayoutError::InvalidStyle)
    );
    axis.value = f32::NAN;
    assert_eq!(
        fonts.has_notdef(font, &[axis]),
        Err(LayoutError::InvalidStyle)
    );
    assert!(fonts.remove(font));
    assert_eq!(
        fonts.has_notdef(font, &cluster.axes),
        Err(LayoutError::MissingFont)
    );
}

#[test]
fn words_on_slides_keep_their_apostrophe_without_the_line_edge_rule() {
    let mut fonts = fonts();
    let style = style();
    let mut p = Paragraph::new(1, 1400);
    p.word_wrap = false;
    for (slide, kinsoku, lines) in [
        (true, true, 1),
        (true, false, 1),
        (false, true, 1),
        (false, false, 2),
    ] {
        (p.slide, p.kinsoku) = (slide, kinsoku);
        let layout = fonts.layout("A’A", &style, &[], &p).unwrap();
        assert_eq!(layout.lines.len(), lines, "{slide} {kinsoku}");
    }
}

/// Word text keeps the exact advances of its font.
#[test]
fn only_slides_round_advances_to_eighths_of_a_point() {
    let mut fonts = fonts();
    let style = TextStyle {
        size_emu: 11 * 12_700,
        ..style()
    };
    let mut p = Paragraph::new(i64::from(i32::MAX), 1400);
    let exact = single(&mut fonts, "AAAA", &style, &p).advance;
    p.slide = true;
    let rounded = single(&mut fonts, "AAAA", &style, &p).advance;
    assert_ne!(exact, rounded);
    let step = rounded as f64 / 4. / 12_700. * 8.;
    assert!((step - step.round()).abs() < 1e-3, "{step}");
}

/// A copy of the Latin font in which an old kern table with one pair stands in the place of its GPOS table.
fn old_kerning(pair: [u16; 2], value: i16) -> Vec<u8> {
    let mut data = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").to_vec();
    let count = usize::from(u16::from_be_bytes([data[4], data[5]]));
    let record = (0..count)
        .map(|index| 12 + 16 * index)
        .find(|&at| &data[at..at + 4] == b"GPOS")
        .unwrap();
    let start = u32::from_be_bytes(data[record + 8..record + 12].try_into().unwrap()) as usize;
    let mut table = Vec::new();
    // The version, one subtable with its version, length and kind, and one pair with the search fields.
    for field in [0, 1, 0, 20, 1, 1, 6, 0, 0, pair[0], pair[1], value as u16] {
        table.extend(u16::to_be_bytes(field));
    }
    data[record..record + 4].copy_from_slice(b"kern");
    let length = u32::try_from(table.len()).unwrap();
    data[record + 12..record + 16].copy_from_slice(&length.to_be_bytes());
    data[start..start + table.len()].copy_from_slice(&table);
    data
}

/// Word 16.0.20625.20254 kerns Garamond, Arial Narrow, Century and five more fonts with an old kern table only
/// where the text asks for no ligatures. Fonts with a GPOS table like Times New Roman keep their pairs.
#[test]
fn an_old_kern_table_counts_only_without_the_opentype_tables() {
    let p = Paragraph::new(i64::MAX / 4, 1500);
    let wide = |fonts: &mut Fonts, kern: u32, opentype: bool| {
        let style = TextStyle {
            features: vec![Feature {
                tag: *b"kern",
                value: kern,
            }],
            opentype,
            ..style()
        };
        single(fonts, "AV", &style, &p)
    };
    let mut latin = fonts();
    let plain = wide(&mut latin, 0, false);
    let glyphs = [0, 1].map(|at: usize| plain.clusters[at].glyphs[0].id);
    let mut old = Fonts::default();
    old.add_embedded(old_kerning(glyphs, -300).into()).unwrap();
    let apart = wide(&mut old, 0, false).advance;
    assert!(wide(&mut old, 1, false).advance < apart);
    assert_eq!(wide(&mut old, 1, true).advance, apart);
    assert!(wide(&mut latin, 1, true).advance < plain.advance);
}
