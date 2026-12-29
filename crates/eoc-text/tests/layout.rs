use std::ops::Range;

use eoc_text::{
    Cluster, Feature, FontId, FontIssue, FontIssueKind, Fonts, LayoutError, Paragraph, Ruby,
    StyledRange, TextLayout, TextStyle, boundaries,
};

macro_rules! fixture {
    ($script:literal) => {
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/fonts/",
            $script,
            "/font.ttf"
        ))
    };
}

fn add(fonts: &mut Fonts, data: &[u8]) -> FontId {
    fonts.add_embedded(data.into()).unwrap()[0]
}

// At 1000 EMU per em the fixtures' design units are directly measurable.
fn style(family: &str) -> TextStyle {
    TextStyle {
        families: vec![family.into()],
        size_emu: 1000,
        ..TextStyle::default()
    }
}

fn ruby(bytes: Range<usize>, text: &str) -> Ruby {
    Ruby {
        bytes,
        text: text.into(),
        style: TextStyle {
            size_emu: 500,
            ..style("EOC-Jpan")
        },
    }
}

fn ids(clusters: &[Cluster]) -> Vec<u16> {
    clusters
        .iter()
        .flat_map(|c| &c.glyphs)
        .map(|g| g.id)
        .collect()
}

fn parts<'a>(text: &'a str, layout: &TextLayout) -> Vec<&'a str> {
    layout
        .lines
        .iter()
        .map(|l| &text[l.bytes.clone()])
        .collect()
}

fn check_mapping(text: &str, layout: &TextLayout) {
    let stops: Vec<_> = boundaries(text).map(|b| b.utf8).collect();
    let mut next = 0;
    for line in &layout.lines {
        let mut pen = 0;
        for c in &line.clusters {
            assert_eq!(c.start, pen);
            assert!(c.advance >= 0);
            pen += c.advance;
        }
        assert_eq!(line.advance, pen);
        let first = next;
        let mut logical: Vec<_> = line.clusters.iter().collect();
        logical.sort_unstable_by_key(|c| c.bytes.start);
        for c in logical {
            assert!(!c.graphemes.is_empty());
            assert_eq!(c.graphemes.start, next);
            assert_eq!(c.bytes, stops[next]..stops[c.graphemes.end]);
            next = c.graphemes.end;
        }
        assert_eq!(line.graphemes, first..next);
        assert_eq!(line.bytes, stops[first]..stops[next]);
    }
    assert_eq!(next, stops.len() - 1);
}

#[test]
fn adjacent_east_asian_styles_select_their_own_faces_and_restore_the_base() {
    let mut fonts = Fonts::default();
    let latin = add(&mut fonts, fixture!("Latn"));
    let hans = add(&mut fonts, fixture!("Hans"));
    let hant = add(&mut fonts, fixture!("Hant"));
    let jpan = add(&mut fonts, fixture!("Jpan"));
    let kore = add(&mut fonts, fixture!("Kore"));
    let text = "A简体簡體東京한글A";
    let ranges = [
        (1..7, "EOC-形势"),
        (7..13, "EOC-Hant"),
        (13..19, "EOC-Jpan"),
        (19..25, "EOC-Kore"),
    ]
    .map(|(bytes, family)| StyledRange {
        bytes,
        style: style(family),
    });
    let layout = fonts
        .layout(
            text,
            &style("EOC-Latn"),
            &ranges,
            &Paragraph::new(12000, 1200),
        )
        .unwrap();
    check_mapping(text, &layout);
    assert!(layout.issues.is_empty());
    let clusters = &layout.lines[0].clusters;
    let faces: Vec<_> = clusters.iter().map(|c| c.font).collect();
    assert_eq!(
        faces,
        [latin, hans, hans, hant, hant, jpan, jpan, kore, kore, latin]
    );
    assert_eq!(ids(clusters), [34, 76, 49, 82, 87, 76, 56, 95, 90, 34]);
}

#[test]
fn identical_style_fragments_preserve_ligatures_but_a_size_change_splits_them() {
    let mut fonts = Fonts::default();
    add(&mut fonts, fixture!("Latn"));
    let base = style("EOC-Latn");
    let mut p = Paragraph::new(1, 1200);
    p.hyphens = vec![1, 2];
    let joined = fonts.layout("ffi", &base, &[], &p).unwrap();
    assert_eq!(joined.lines.len(), 1);
    let line = &joined.lines[0];
    assert!(!line.hyphenated);
    assert_eq!(ids(&line.clusters), [369]);
    assert_eq!(line.clusters[0].graphemes, 0..3);
    assert_eq!(line.clusters[0].bytes, 0..3);
    assert_eq!(line.advance, 946);
    let mut ranges = [StyledRange {
        bytes: 1..2,
        style: base.clone(),
    }];
    assert_eq!(fonts.layout("ffi", &base, &ranges, &p).unwrap(), joined);
    ranges[0].style.size_emu = 2000;
    let split = fonts
        .layout("ffi", &base, &ranges, &Paragraph::new(3000, 2400))
        .unwrap();
    check_mapping("ffi", &split);
    let clusters = &split.lines[0].clusters;
    assert_eq!(ids(clusters), [71, 71, 74]);
    assert_eq!(
        clusters.iter().map(|c| c.advance).collect::<Vec<_>>(),
        [344, 688, 258]
    );
}

#[test]
fn a_mark_on_the_second_space_selects_one_face_for_the_whole_word_boundary_segment() {
    let mut fonts = Fonts::default();
    let primary = add(&mut fonts, fixture!("Jpan"));
    let fallback = add(&mut fonts, fixture!("Latn"));
    assert!(fonts.covers(primary, ' ').unwrap());
    assert!(!fonts.covers(primary, '\u{301}').unwrap());
    let text = "  \u{301}";
    let base = style("EOC-Jpan");
    let p = Paragraph::new(2000, 1200);
    let layout = fonts.layout(text, &base, &[], &p).unwrap();
    check_mapping(text, &layout);
    let clusters = &layout.lines[0].clusters;
    assert_eq!(clusters.len(), 2);
    assert_eq!(clusters[0].bytes, 0..1);
    assert_eq!(clusters[1].bytes, 1..4);
    assert!(clusters.iter().all(|c| c.font == fallback));
    assert_eq!(clusters[1].glyphs.len(), 2);
    assert_eq!(clusters[1].glyphs[1].x_advance, 0);
    assert_eq!(
        layout.issues,
        [FontIssue {
            bytes: 0..4,
            kind: FontIssueKind::MissingGlyph,
            requested: Some("EOC-Jpan".into()),
            used: fallback,
        }]
    );
    let ranges = [0..1, 1..4].map(|bytes| StyledRange {
        bytes,
        style: base.clone(),
    });
    for fragments in [&ranges[..1], &ranges[1..], &ranges[..]] {
        assert_eq!(fonts.layout(text, &base, fragments, &p).unwrap(), layout);
    }
}

#[test]
fn arabic_joining_survives_fallback_and_style_boundaries_beyond_five_scalars() {
    let mut fonts = Fonts::default();
    add(&mut fonts, fixture!("Latn"));
    let arabic = add(&mut fonts, fixture!("Arab"));
    let text = "س".repeat(17);
    let base = style("EOC-Latn");
    let p = Paragraph::new(50000, 2400);
    let whole = fonts.layout(&text, &base, &[], &p).unwrap();
    let ranges = [StyledRange {
        bytes: 16..18,
        style: TextStyle {
            size_emu: 2000,
            ..base.clone()
        },
    }];
    let split = fonts.layout(&text, &base, &ranges, &p).unwrap();
    let mut expected = [28; 17];
    expected[0] = 27;
    expected[16] = 29;
    for layout in [&whole, &split] {
        check_mapping(&text, layout);
        let clusters = &layout.lines[0].clusters;
        assert_eq!(ids(clusters), expected);
        assert_eq!(clusters.len(), 17);
        for (i, c) in clusters.iter().enumerate() {
            assert!(c.rtl);
            assert_eq!(c.font, arabic);
            assert_eq!(c.bytes, 32 - 2 * i..34 - 2 * i);
        }
        assert_eq!(
            layout.issues,
            [FontIssue {
                bytes: 0..34,
                kind: FontIssueKind::MissingGlyph,
                requested: Some("EOC-Latn".into()),
                used: arabic,
            }]
        );
    }
    assert_eq!(
        split.lines[0].clusters[8].advance,
        2 * whole.lines[0].clusters[8].advance
    );
}

#[test]
fn devanagari_conjunct_and_reordered_vowel_stay_editable_as_whole_graphemes() {
    let mut fonts = Fonts::default();
    let latin = add(&mut fonts, fixture!("Latn"));
    let deva = add(&mut fonts, fixture!("Deva"));
    let text = "q\u{301}क्षक्षिA";
    let layout = fonts
        .layout(text, &style("EOC-Latn"), &[], &Paragraph::new(1, 1200))
        .unwrap();
    check_mapping(text, &layout);
    assert_eq!(parts(text, &layout), ["q\u{301}", "क्ष", "क्षि", "A"]);
    let mark = &layout.lines[0].clusters[0];
    assert_eq!(mark.font, latin);
    assert_eq!(mark.glyphs[1].x_offset, -35);
    assert_eq!(ids(&layout.lines[1].clusters), [87]);
    let vowel = &layout.lines[2].clusters[0];
    assert_eq!(vowel.glyphs.len(), 2);
    assert_ne!(vowel.glyphs[0].id, 0);
    assert_eq!(vowel.glyphs[1].id, 87);
    assert_eq!(layout.lines[3].clusters[0].font, latin);
    assert_eq!(
        layout.issues,
        [FontIssue {
            bytes: 3..24,
            kind: FontIssueKind::MissingGlyph,
            requested: Some("EOC-Latn".into()),
            used: deva,
        }]
    );
}

#[test]
fn pure_and_mixed_bidi_keep_numeric_order_and_logical_offsets() {
    let mut fonts = Fonts::default();
    add(&mut fonts, fixture!("Latn"));
    add(&mut fonts, fixture!("Hebr"));
    let base = style("EOC-Hebr");
    let p = Paragraph::new(10000, 1200);
    let pure = fonts.layout("אבג", &base, &[], &p).unwrap();
    check_mapping("אבג", &pure);
    assert_eq!(ids(&pure.lines[0].clusters), [21, 5, 1]);
    assert!(pure.lines[0].clusters.iter().all(|c| c.rtl));
    let text = "Aאב12B";
    let mixed = fonts.layout(text, &base, &[], &p).unwrap();
    check_mapping(text, &mixed);
    let clusters = &mixed.lines[0].clusters;
    assert_eq!(ids(clusters), [34, 18, 19, 5, 1, 35]);
    let order: Vec<_> = clusters
        .iter()
        .map(|c| (c.graphemes.start, c.rtl))
        .collect();
    assert_eq!(
        order,
        [
            (0, false),
            (3, false),
            (4, false),
            (2, true),
            (1, true),
            (5, false)
        ]
    );
}

#[test]
fn mixed_lines_keep_every_grapheme_including_missing_glyphs_and_empty_paragraphs() {
    let mut fonts = Fonts::default();
    add(&mut fonts, fixture!("Latn"));
    add(&mut fonts, fixture!("Deva"));
    add(&mut fonts, fixture!("Arab"));
    add(&mut fonts, fixture!("Jpan"));
    let text = "ffi👩🏽\u{200d}💻क्ष\tسَسَسَ\r\n東京A\n";
    let start = "ffi".len();
    let end = text.find('क').unwrap();
    for vertical in [false, true] {
        for limit in [0, 480, 1250, 3200, 20000] {
            let mut p = Paragraph::new(limit, 1200);
            p.vertical = vertical;
            p.tab_interval = 1500;
            let layout = fonts.layout(text, &style("EOC-Latn"), &[], &p).unwrap();
            check_mapping(text, &layout);
            let missing = layout
                .lines
                .iter()
                .flat_map(|l| &l.clusters)
                .find(|c| c.bytes == (start..end))
                .unwrap();
            assert_eq!(missing.graphemes, 3..4);
            assert!(missing.glyphs.iter().any(|g| g.id == 0));
            assert!(
                layout
                    .issues
                    .iter()
                    .any(|i| i.bytes == (start..end) && i.kind == FontIssueKind::MissingGlyph)
            );
            assert!(layout.lines.last().unwrap().clusters.is_empty());
        }
    }
}

#[test]
fn vertical_brackets_use_transformed_glyphs_or_rotate_when_vert_is_disabled() {
    let mut fonts = Fonts::default();
    add(&mut fonts, fixture!("Latn"));
    add(&mut fonts, fixture!("Jpan"));
    let text = "「東」A";
    let mut base = style("EOC-Jpan");
    let ranges = [StyledRange {
        bytes: 9..10,
        style: style("EOC-Latn"),
    }];
    let mut p = Paragraph::new(4000, 1200);
    let horizontal = fonts.layout(text, &base, &ranges, &p).unwrap();
    assert_eq!(ids(&horizontal.lines[0].clusters), [24, 76, 25, 34]);
    p.vertical = true;
    let vertical = fonts.layout(text, &base, &ranges, &p).unwrap();
    check_mapping(text, &vertical);
    assert!(vertical.vertical);
    let clusters = &vertical.lines[0].clusters;
    assert_eq!(ids(clusters), [97, 76, 98, 34]);
    for c in &clusters[..3] {
        assert!(!c.sideways);
        assert_eq!(c.glyphs[0].x_advance, 0);
        assert_eq!(c.glyphs[0].y_advance, -1000);
    }
    assert!(clusters[3].sideways);
    assert_eq!(clusters[3].start, 3000);
    assert_eq!(clusters[3].glyphs, horizontal.lines[0].clusters[3].glyphs);
    base.features.push(Feature {
        tag: *b"vert",
        value: 0,
    });
    let rotated = fonts.layout(text, &base, &ranges, &p).unwrap();
    let clusters = &rotated.lines[0].clusters;
    assert_eq!(ids(clusters), [24, 76, 25, 34]);
    assert_eq!(
        clusters.iter().map(|c| c.sideways).collect::<Vec<_>>(),
        [true, false, true, true]
    );
}

#[test]
fn ruby_groups_wrap_atomically_and_center_short_readings_from_the_group_origin() {
    let mut fonts = Fonts::default();
    add(&mut fonts, fixture!("Jpan"));
    let text = "日東京本";
    let base = style("EOC-Jpan");
    for vertical in [false, true] {
        let mut p = Paragraph::new(3000, 1200);
        p.vertical = vertical;
        p.ruby = vec![ruby(3..9, "あい")];
        let layout = fonts.layout(text, &base, &[], &p).unwrap();
        check_mapping(text, &layout);
        assert_eq!(parts(text, &layout), ["日東京", "本"]);
        assert_eq!(layout.lines[0].offset, 500);
        assert_eq!(layout.lines[1].offset, 1700);
        assert!(layout.lines[1].ruby.is_empty());
        let label = &layout.lines[0].ruby[0];
        assert_eq!(label.base, 3..9);
        assert_eq!((label.offset, label.thickness), (0, 500));
        assert_eq!(label.clusters.len(), 2);
        assert_eq!(label.clusters[0].start, 1500);
        assert_eq!(label.clusters[1].start, 2000);
        assert_eq!(label.clusters[0].bytes, 0..3);
        assert_eq!(label.clusters[1].bytes, 3..6);
        assert_eq!(
            label.clusters[0].glyphs[0].y_advance,
            if vertical { -500 } else { 0 }
        );
        p.limit = 2000;
        let wrapped = fonts.layout(text, &base, &[], &p).unwrap();
        check_mapping(text, &wrapped);
        assert_eq!(parts(text, &wrapped), ["日", "東京", "本"]);
        assert!(wrapped.lines[0].ruby.is_empty());
        assert_eq!(wrapped.lines[1].ruby[0].clusters[0].start, 500);
        assert_eq!(wrapped.lines[1].ruby[0].offset, 1200);
        assert_eq!(wrapped.lines[2].offset, 2900);
    }
}

#[test]
fn wide_ruby_centers_the_base_glyph_along_the_writing_axis() {
    let mut fonts = Fonts::default();
    add(&mut fonts, fixture!("Jpan"));
    let base = style("EOC-Jpan");
    let text = "日東本";
    for vertical in [false, true] {
        let mut p = Paragraph::new(3500, 1200);
        p.vertical = vertical;
        let plain = fonts.layout(text, &base, &[], &p).unwrap();
        p.ruby = vec![ruby(3..6, "あいう")];
        let layout = fonts.layout(text, &base, &[], &p).unwrap();
        check_mapping(text, &layout);
        let line = &layout.lines[0];
        assert_eq!(line.advance, 3500);
        assert_eq!(line.clusters[1].advance, 1500);
        assert_eq!(line.clusters[2].start, 2500);
        assert_eq!(line.ruby[0].clusters[0].start, 1000);
        assert_eq!(line.ruby[0].clusters[2].start, 2000);
        let mut expected = plain.lines[0].clusters[1].glyphs[0].clone();
        if vertical {
            expected.y_offset -= 250;
        } else {
            expected.x_offset += 250;
        }
        assert_eq!(line.clusters[1].glyphs, [expected]);
    }
}

#[test]
fn rtl_ruby_insets_the_visually_first_glyph_and_preserves_inner_spacing() {
    let mut fonts = Fonts::default();
    add(&mut fonts, fixture!("Hebr"));
    add(&mut fonts, fixture!("Jpan"));
    let base = style("EOC-Hebr");
    let mut p = Paragraph::new(2000, 1200);
    let plain = fonts.layout("אב", &base, &[], &p).unwrap();
    let normal = &plain.lines[0];
    let inset = (2000 - normal.advance) / 2;
    assert!(inset > 0);
    p.ruby = vec![ruby(0..4, "あいうえ")];
    let layout = fonts.layout("אב", &base, &[], &p).unwrap();
    check_mapping("אב", &layout);
    let line = &layout.lines[0];
    assert_eq!(line.advance, 2000);
    assert_eq!(ids(&line.clusters), [5, 1]);
    assert_eq!(line.ruby[0].clusters[0].start, 0);
    for (placed, original) in line.clusters.iter().zip(&normal.clusters) {
        assert_eq!(
            placed.start + placed.glyphs[0].x_offset,
            original.start + original.glyphs[0].x_offset + inset
        );
    }
}

#[test]
fn annotated_punctuation_reserves_its_measured_width_even_at_a_tiny_margin() {
    let mut fonts = Fonts::default();
    add(&mut fonts, fixture!("Jpan"));
    let mut p = Paragraph::new(500, 1200);
    p.ruby = vec![ruby(0..3, "あ")];
    let layout = fonts.layout("、", &style("EOC-Jpan"), &[], &p).unwrap();
    assert_eq!(layout.lines[0].advance, 1000);
    assert_eq!(layout.lines[0].ruby[0].clusters[0].start, 250);
}

#[test]
fn soft_hyphen_uses_the_substituted_font_of_the_surrounding_word() {
    let mut fonts = Fonts::default();
    add(&mut fonts, fixture!("Jpan"));
    add(&mut fonts, fixture!("Latn"));
    let mut base = style("EOC-Jpan");
    base.families.push("EOC-Latn".into());
    let text = "ab\u{ad}mm";
    let result = fonts
        .layout(text, &base, &[], &Paragraph::new(1498, 1200))
        .unwrap();
    assert_eq!(parts(text, &result), ["ab\u{ad}", "m", "m"]);
    let first = &result.lines[0];
    assert!(first.hyphenated);
    assert_eq!(first.advance, 1498);
    assert_eq!(ids(&first.clusters), [66, 67, 606]);
    assert_eq!(first.clusters[1].font, first.clusters[2].font);
}

#[test]
fn discretionary_hyphens_draw_the_fonts_hyphen_only_at_a_taken_break() {
    let mut fonts = Fonts::default();
    add(&mut fonts, fixture!("Latn"));
    let base = style("EOC-Latn");
    for (text, prefix, supplied) in [("ab\u{ad}mm", "ab\u{ad}", false), ("abmm", "ab", true)] {
        let mut p = Paragraph::new(5000, 1200);
        if supplied {
            p.hyphens = vec![2];
        }
        let unbroken = fonts.layout(text, &base, &[], &p).unwrap();
        check_mapping(text, &unbroken);
        let full = &unbroken.lines[0];
        assert!(!full.hyphenated);
        assert_eq!(ids(&full.clusters), [66, 67, 78, 78]);
        if !supplied {
            assert_eq!(full.clusters[2].advance, 0);
            assert!(full.clusters[2].glyphs.is_empty());
        }
        // The Latin fixture uses gid 606 for U+2010, distinct from gid 14 for ASCII '-'.
        p.limit = 561 + 615 + 322;
        let broken = fonts.layout(text, &base, &[], &p).unwrap();
        check_mapping(text, &broken);
        assert_eq!(parts(text, &broken), [prefix, "m", "m"]);
        let first = &broken.lines[0];
        assert!(first.hyphenated);
        assert_eq!(first.advance, 1498);
        assert_eq!(ids(&first.clusters), [66, 67, 606]);
        let last = first.clusters.last().unwrap();
        assert_eq!(last.glyphs.last().unwrap().x_advance, 322);
        assert_eq!(last.bytes, if supplied { 1..2 } else { 2..4 });
        assert_eq!(last.advance, if supplied { 937 } else { 322 });
        assert!(
            broken.lines[1..]
                .iter()
                .all(|l| !l.hyphenated && ids(&l.clusters) == [78])
        );
        p.limit -= 1;
        let tighter = fonts.layout(text, &base, &[], &p).unwrap();
        assert_eq!(tighter.lines[0].bytes, 0..1);
        assert!(!tighter.lines[0].hyphenated);
    }
}

#[test]
fn hyphen_after_a_ruby_group_has_its_own_width_outside_the_annotation() {
    let mut fonts = Fonts::default();
    add(&mut fonts, fixture!("Latn"));
    add(&mut fonts, fixture!("Jpan"));
    let mut p = Paragraph::new(1498, 1200);
    p.hyphens = vec![2];
    p.ruby = vec![ruby(0..2, "あ")];
    let layout = fonts.layout("abmm", &style("EOC-Latn"), &[], &p).unwrap();
    check_mapping("abmm", &layout);
    let line = &layout.lines[0];
    assert!(line.hyphenated);
    assert_eq!(line.advance, 1498);
    assert_eq!(ids(&line.clusters), [66, 67, 606]);
    assert_eq!(line.clusters[0].advance, 561);
    assert_eq!(line.clusters[1].advance, 615 + 322);
    assert_eq!(line.ruby[0].clusters[0].start, (561 + 615 - 500) / 2);
}

#[test]
fn tabs_skip_the_current_stop_continue_on_the_grid_and_restart_after_crlf() {
    let mut fonts = Fonts::default();
    add(&mut fonts, fixture!("Latn"));
    let text = "A\t\t\tA\r\n\tA\n";
    let mut p = Paragraph::new(3000, 1200);
    p.tabs = vec![639, 950, 1720];
    p.tab_interval = 1000;
    let layout = fonts.layout(text, &style("EOC-Latn"), &[], &p).unwrap();
    check_mapping(text, &layout);
    assert!(layout.issues.is_empty());
    assert_eq!(parts(text, &layout), ["A\t\t\tA\r\n", "\tA\n", ""]);
    let first = &layout.lines[0].clusters;
    let second = &layout.lines[1].clusters;
    assert_eq!(
        first.iter().map(|c| c.start).collect::<Vec<_>>(),
        [0, 639, 950, 1720, 2000, 2639]
    );
    assert_eq!(
        second.iter().map(|c| c.start).collect::<Vec<_>>(),
        [0, 639, 1278]
    );
    assert_eq!(ids(first), [34, 34]);
    assert_eq!(ids(second), [34]);
    assert_eq!(first[5].bytes, 5..7);
    assert_eq!(first[5].graphemes, 5..6);
    assert_eq!(first[5].advance, 0);
    assert_eq!(layout.lines[2].offset, 2400);
    assert!(layout.lines[2].clusters.is_empty());
}

#[test]
fn cjk_compression_changes_spacing_without_rescaling_glyphs_or_breaking_kinsoku() {
    let mut fonts = Fonts::default();
    add(&mut fonts, fixture!("Jpan"));
    let base = style("EOC-Jpan");
    for vertical in [false, true] {
        let mut p = Paragraph::new(2700, 1200);
        p.vertical = vertical;
        let text = "東、京";
        let squeezed = fonts.layout(text, &base, &[], &p).unwrap();
        check_mapping(text, &squeezed);
        assert_eq!(parts(text, &squeezed), [text]);
        let line = &squeezed.lines[0];
        assert_eq!(line.advance, 2700);
        assert_eq!(line.clusters[1].advance, 700);
        assert_eq!(line.clusters[2].start, 1700);
        p.compress = false;
        let normal = fonts.layout(text, &base, &[], &p).unwrap();
        assert_eq!(parts(text, &normal), ["東、", "京"]);
        let comma = &normal.lines[0].clusters[1];
        assert_eq!(comma.advance, 1000);
        assert_eq!(line.clusters[1].glyphs, comma.glyphs);
        p.limit = 2000;
        let text = "東「京」日";
        let locked = fonts.layout(text, &base, &[], &p).unwrap();
        check_mapping(text, &locked);
        assert_eq!(parts(text, &locked), ["東", "「京」", "日"]);
        assert_eq!(locked.lines[1].advance, 3000);
    }
}

#[test]
fn style_ruby_and_hyphen_positions_must_respect_full_graphemes_and_input_order() {
    let mut fonts = Fonts::default();
    add(&mut fonts, fixture!("Latn"));
    add(&mut fonts, fixture!("Jpan"));
    let base = style("EOC-Latn");
    let text = "q\u{301}東ab";
    let p = Paragraph::new(5000, 1200);
    for bytes in [0..0, 0..1, 2..3, 3..4, 4..6, 6..9, 0..usize::MAX] {
        let ranges = [StyledRange {
            bytes: bytes.clone(),
            style: base.clone(),
        }];
        assert_eq!(
            fonts.layout(text, &base, &ranges, &p),
            Err(LayoutError::InvalidRange)
        );
        let mut annotated = p.clone();
        annotated.ruby = vec![ruby(bytes, "あ")];
        assert_eq!(
            fonts.layout(text, &base, &[], &annotated),
            Err(LayoutError::InvalidRange)
        );
    }
    for pair in [[3..7, 6..8], [6..8, 0..3], [0..3, 0..3]] {
        let ranges = pair.clone().map(|bytes| StyledRange {
            bytes,
            style: base.clone(),
        });
        assert_eq!(
            fonts.layout(text, &base, &ranges, &p),
            Err(LayoutError::InvalidRange)
        );
        let mut annotated = p.clone();
        annotated.ruby = pair.map(|bytes| ruby(bytes, "あ")).into();
        assert_eq!(
            fonts.layout(text, &base, &[], &annotated),
            Err(LayoutError::InvalidRange)
        );
    }
    for hyphens in [
        vec![0],
        vec![1],
        vec![4],
        vec![8],
        vec![9],
        vec![6, 6],
        vec![7, 6],
    ] {
        let mut options = p.clone();
        options.hyphens = hyphens;
        assert_eq!(
            fonts.layout(text, &base, &[], &options),
            Err(LayoutError::InvalidRange)
        );
    }
    for (source, label) in [
        ("ab", ""),
        ("ab", "あ\nい"),
        ("a\tb", "あ"),
        ("a\u{ad}b", "あ"),
    ] {
        let mut options = p.clone();
        options.ruby = vec![ruby(0..source.len(), label)];
        assert_eq!(
            fonts.layout(source, &base, &[], &options),
            Err(LayoutError::InvalidRange)
        );
    }
}
