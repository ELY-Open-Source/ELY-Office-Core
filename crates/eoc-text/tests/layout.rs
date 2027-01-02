use std::ops::Range;

use eoc_text::{
    Axis, Baseline, Cluster, Feature, FontId, FontIssue, FontIssueKind, Fonts, InlineBox,
    LayoutError, Paragraph, Ruby, StyledRange, TextLayout, TextStyle, boundaries,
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

/// Word 16.0.20625, in modes 12, 14 and 15.
#[test]
fn two_marks_in_a_row_close_up_where_both_have_pair_kerning() {
    let mut fonts = Fonts::default();
    add(&mut fonts, fixture!("Hans"));
    let plain = style("EOC-Hans");
    let mut kerned = plain.clone();
    kerned.pair_kerning = true;
    let mut p = Paragraph::new(100_000, 1200);
    p.compress = false;
    p.close_pairs = true;
    let mut advances = |text: &str, base: &TextStyle, ranges: &[StyledRange], p: &Paragraph| {
        let layout = fonts.layout(text, base, ranges, p).unwrap();
        check_mapping(text, &layout);
        let clusters = layout.lines[0].clusters.iter();
        clusters.map(|c| c.advance).collect::<Vec<_>>()
    };
    for (text, expected) in [
        ("中）、中", [1000, 500, 1000, 1000]),
        ("中》（中", [1000, 500, 1000, 1000]),
        ("中《（中", [1000, 500, 1000, 1000]),
        ("中（）中", [1000; 4]),
        ("中）中、", [1000; 4]),
    ] {
        assert_eq!(advances(text, &kerned, &[], &p), expected, "{text}");
        assert_eq!(advances(text, &plain, &[], &p), [1000; 4], "{text}");
    }
    assert_eq!(advances("））、", &kerned, &[], &p), [500, 500, 1000]);
    let second = [StyledRange {
        bytes: 6..12,
        style: plain.clone(),
    }];
    assert_eq!(advances("中）、中", &kerned, &second, &p), [1000; 4]);
    p.close_pairs = false;
    assert_eq!(advances("中）、中", &kerned, &[], &p), [1000; 4]);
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

fn table_offset(bytes: &[u8], tag: &[u8; 4]) -> usize {
    let raw = ttf_parser::RawFace::parse(bytes, 0).unwrap();
    let record = raw
        .table_records
        .into_iter()
        .find(|t| t.tag.to_bytes() == *tag)
        .unwrap();
    record.offset as usize
}

#[test]
fn script_ligatures_cache_the_effective_size_and_baseline_together() {
    let mut fonts = Fonts::default();
    add(&mut fonts, fixture!("Latn"));
    let mut base = style("EOC-Latn");
    let p = Paragraph::new(10_000, 1200);
    assert_eq!(base.baseline, Baseline::Normal);
    for (baseline, width, height, advance, offset) in [
        (Baseline::Normal, 1000, 1000, 946, 0),
        (Baseline::Super, 650, 600, 615, 350),
        (Baseline::Sub, 650, 600, 615, -75),
        (Baseline::Super, 650, 600, 615, 350),
        (Baseline::Normal, 1000, 1000, 946, 0),
    ] {
        base.baseline = baseline;
        let layout = fonts.layout("ffi", &base, &[], &p).unwrap();
        check_mapping("ffi", &layout);
        let line = &layout.lines[0];
        assert_eq!(line.thickness, 1200);
        assert_eq!(line.advance, advance);
        assert_eq!(line.clusters.len(), 1);
        let cluster = &line.clusters[0];
        assert_eq!((cluster.x_size_emu, cluster.size_emu), (width, height));
        assert_eq!(cluster.graphemes, 0..3);
        assert_eq!(cluster.glyphs[0].id, 369);
        assert_eq!(cluster.glyphs[0].x_advance, advance);
        assert_eq!(cluster.glyphs[0].y_offset, offset);
    }
    assert_eq!(fonts.cache_entries(), 3);
    let script = TextStyle {
        baseline: Baseline::Sub,
        ..base.clone()
    };
    let ranges = [0..1, 1..3].map(|bytes| StyledRange {
        bytes,
        style: script.clone(),
    });
    let joined = fonts.layout("ffi", &base, &ranges, &p).unwrap();
    assert_eq!(ids(&joined.lines[0].clusters), [369]);
    assert_eq!(fonts.cache_entries(), 3);
    let ranges = [StyledRange {
        bytes: 1..2,
        style: script,
    }];
    let split = fonts.layout("ffi", &base, &ranges, &p).unwrap();
    let clusters = &split.lines[0].clusters;
    assert_eq!(ids(clusters), [71, 71, 74]);
    assert_eq!(
        clusters.iter().map(|c| c.size_emu).collect::<Vec<_>>(),
        [1000, 600, 1000]
    );
    assert_eq!(clusters[1].glyphs[0].y_offset, -75);
}

#[test]
fn combining_marks_use_the_fallback_faces_offsets_and_scaled_anchors() {
    let mut latin = fixture!("Latn").to_vec();
    let os = table_offset(&latin, b"OS/2");
    latin[os + 22..os + 24].copy_from_slice(&(-19_i16).to_be_bytes());
    latin[os + 24..os + 26].copy_from_slice(&401_i16.to_be_bytes());
    let mut fonts = Fonts::default();
    add(&mut fonts, fixture!("Jpan"));
    let used = add(&mut fonts, &latin);
    let text = "q\u{301}";
    let mut base = style("EOC-Jpan");
    base.families.push("EOC-Latn".into());
    let p = Paragraph::new(10_000, 1200);
    let normal = fonts.layout(text, &base, &[], &p).unwrap();
    let original = &normal.lines[0].clusters[0].glyphs;
    assert_eq!(original.len(), 2);
    assert_eq!(original[1].x_offset, -35);
    base.baseline = Baseline::Super;
    let result = fonts.layout(text, &base, &[], &p).unwrap();
    check_mapping(text, &result);
    assert_eq!(result.issues[0].used, used);
    assert_eq!(result.issues[0].kind, FontIssueKind::MissingGlyph);
    let cluster = &result.lines[0].clusters[0];
    assert_eq!(cluster.font, used);
    assert_eq!(cluster.advance, 400);
    let glyphs = &cluster.glyphs;
    assert_eq!(glyphs.len(), 2);
    assert_eq!((glyphs[0].x_offset, glyphs[0].y_offset), (-19, 401));
    assert_eq!(glyphs[1].x_advance, 0);
    assert_eq!(glyphs[1].x_offset, -19 - 23);
    let mut small = style("EOC-Latn");
    small.size_emu = 600;
    let comparison = fonts.layout(text, &small, &[], &p).unwrap();
    assert_eq!(
        glyphs[1].y_offset,
        401 + comparison.lines[0].clusters[0].glyphs[1].y_offset
    );
}

#[test]
fn script_size_and_shift_are_read_after_resolving_variable_axes() {
    let mut data = fixture!("Latn").to_vec();
    let mvar = table_offset(&data, b"MVAR");
    assert_eq!(&data[mvar + 12..mvar + 16], b"stro");
    assert_eq!(&data[mvar + 20..mvar + 24], b"xhgt");
    // Reuse the fixture's variation rows, which add 10 and 17 at maximum weight.
    data[mvar + 12..mvar + 16].copy_from_slice(b"spyo");
    data[mvar + 20..mvar + 24].copy_from_slice(b"spys");
    let mut fonts = Fonts::default();
    add(&mut fonts, &data);
    let mut base = style("EOC-Latn");
    base.baseline = Baseline::Super;
    let p = Paragraph::new(5000, 1200);
    let default = fonts.layout("A", &base, &[], &p).unwrap();
    let first = &default.lines[0].clusters[0];
    assert_eq!((first.x_size_emu, first.size_emu), (650, 600));
    assert_eq!((first.advance, first.glyphs[0].y_offset), (415, 350));
    base.style.weight = 900;
    let bold = fonts.layout("A", &base, &[], &p).unwrap();
    let second = &bold.lines[0].clusters[0];
    assert_eq!((second.x_size_emu, second.size_emu), (650, 617));
    assert_eq!((second.advance, second.glyphs[0].y_offset), (472, 360));
    base.axes.push(Axis {
        tag: *b"wght",
        value: 400.0,
    });
    assert_eq!(fonts.layout("A", &base, &[], &p).unwrap(), default);
    assert_eq!(fonts.cache_entries(), 2);
}

#[test]
fn script_hyphens_use_the_horizontal_em_for_breaks_and_keep_the_font_shift() {
    let mut fonts = Fonts::default();
    add(&mut fonts, fixture!("Jpan"));
    let latin = add(&mut fonts, fixture!("Latn"));
    let mut base = style("EOC-Jpan");
    base.families.push("EOC-Latn".into());
    base.baseline = Baseline::Sub;
    for (text, end, supplied) in [("ab\u{ad}mm", 4, false), ("abmm", 2, true)] {
        let mut p = Paragraph::new(365 + 400 + 209, 1200);
        if supplied {
            p.hyphens = vec![2];
        }
        let result = fonts.layout(text, &base, &[], &p).unwrap();
        check_mapping(text, &result);
        let first = &result.lines[0];
        assert_eq!(first.bytes, 0..end);
        assert_eq!(first.advance, p.limit);
        assert!(first.hyphenated);
        assert_eq!(ids(&first.clusters), [66, 67, 606]);
        let cluster = first.clusters.last().unwrap();
        assert_eq!(cluster.font, latin);
        assert_eq!((cluster.x_size_emu, cluster.size_emu), (650, 600));
        assert_eq!(cluster.advance, if supplied { 609 } else { 209 });
        let hyphen = cluster.glyphs.last().unwrap();
        assert_eq!((hyphen.x_advance, hyphen.y_offset), (209, -75));
        p.limit -= 1;
        let smaller = fonts.layout(text, &base, &[], &p).unwrap();
        assert!(!smaller.lines[0].hyphenated);
        assert_eq!(smaller.lines[0].bytes, 0..1);
        p.limit = 5000;
        let joined = fonts.layout(text, &base, &[], &p).unwrap();
        assert_eq!(ids(&joined.lines[0].clusters), [66, 67, 78, 78]);
        assert!(
            joined.lines[0]
                .clusters
                .iter()
                .all(|c| (c.x_size_emu, c.size_emu) == (650, 600))
        );
    }
}

#[test]
fn vertical_upright_and_sideways_scripts_shift_towards_the_same_line_side() {
    let mut fonts = Fonts::default();
    let mut japanese = fixture!("Jpan").to_vec();
    let os = table_offset(&japanese, b"OS/2");
    japanese[os + 22..os + 24].copy_from_slice(&17_i16.to_be_bytes());
    add(&mut fonts, &japanese);
    add(&mut fonts, fixture!("Latn"));
    let mut p = Paragraph::new(5000, 1200);
    p.vertical = true;
    let text = "日A";
    let mut base = style("EOC-Jpan");
    base.families.push("EOC-Latn".into());
    let mut small = base.clone();
    small.size_emu = 650;
    let horizontal_em = fonts.layout(text, &small, &[], &p).unwrap();
    let origin_x = horizontal_em.lines[0].clusters[0].glyphs[0].x_offset;
    small.size_emu = 600;
    let vertical_em = fonts.layout(text, &small, &[], &p).unwrap();
    let origin_y = vertical_em.lines[0].clusters[0].glyphs[0].y_offset;
    for (baseline, shift, incline) in [(Baseline::Super, 350, 17), (Baseline::Sub, -75, 0)] {
        base.baseline = baseline;
        let result = fonts.layout(text, &base, &[], &p).unwrap();
        check_mapping(text, &result);
        let line = &result.lines[0];
        assert_eq!(line.advance, 600 + 415);
        let upright = &line.clusters[0];
        assert!(!upright.sideways);
        assert_eq!((upright.x_size_emu, upright.size_emu), (650, 600));
        let glyph = &upright.glyphs[0];
        assert_eq!(glyph.y_advance, -600);
        assert_eq!(glyph.x_offset, origin_x + shift);
        assert_eq!(glyph.y_offset, origin_y - incline);
        let rotated = &line.clusters[1];
        assert!(rotated.sideways);
        assert_eq!(rotated.start, 600);
        assert_eq!(rotated.glyphs[0].x_advance, 415);
        assert_eq!(rotated.glyphs[0].y_offset, shift);
    }
}

#[test]
fn script_metrics_distinguish_absent_invalid_sizes_and_zero_offsets() {
    let p = Paragraph::new(5000, 1200);
    for field in [None, Some((18, 0_i16)), Some((20, 0)), Some((20, -1))] {
        let mut data = fixture!("Latn").to_vec();
        let os = table_offset(&data, b"OS/2");
        if let Some((at, value)) = field {
            data[os + at..os + at + 2].copy_from_slice(&value.to_be_bytes());
        } else {
            let entry = data[12..]
                .as_chunks::<16>()
                .0
                .iter()
                .position(|e| &e[..4] == b"OS/2")
                .unwrap();
            data[12 + 16 * entry..16 + 16 * entry].copy_from_slice(b"OS/3");
        }
        let mut fonts = Fonts::default();
        add(&mut fonts, &data);
        let mut base = style("EOC-Latn");
        let normal = fonts.layout("A", &base, &[], &p).unwrap();
        base.baseline = Baseline::Super;
        assert_eq!(
            fonts.layout("A", &base, &[], &p),
            Err(LayoutError::InvalidMetric)
        );
        assert_eq!(fonts.cache_entries(), 1);
        base.baseline = Baseline::Normal;
        assert_eq!(fonts.layout("A", &base, &[], &p).unwrap(), normal);
    }
    let mut data = fixture!("Latn").to_vec();
    let os = table_offset(&data, b"OS/2");
    data[os + 24..os + 26].fill(0);
    let mut fonts = Fonts::default();
    add(&mut fonts, &data);
    let mut base = style("EOC-Latn");
    base.baseline = Baseline::Super;
    let layout = fonts.layout("A", &base, &[], &p).unwrap();
    let cluster = &layout.lines[0].clusters[0];
    assert_eq!((cluster.size_emu, cluster.glyphs[0].y_offset), (600, 0));
}

#[test]
fn rtl_script_advances_use_the_same_rounded_em_as_the_outline() {
    let mut fonts = Fonts::default();
    add(&mut fonts, fixture!("Hebr"));
    let mut base = style("EOC-Hebr");
    base.size_emu = 1006;
    base.baseline = Baseline::Super;
    let p = Paragraph::new(5000, 1200);
    // This fixture's default wght is 100 (588 units). At the requested 400, HVAR gives 632.
    for (weight, units, advance) in [(100, 588, 385), (400, 632, 413)] {
        base.style.weight = weight;
        let normal = TextStyle {
            size_emu: 1000,
            baseline: Baseline::Normal,
            ..base.clone()
        };
        let reference = fonts.layout("אא", &normal, &[], &p).unwrap();
        assert_eq!(reference.lines[0].advance, units * 2);
        let result = fonts.layout("אא", &base, &[], &p).unwrap();
        check_mapping("אא", &result);
        let line = &result.lines[0];
        assert_eq!(line.clusters[0].bytes, 2..4);
        assert_eq!(line.clusters[1].bytes, 0..2);
        for cluster in &line.clusters {
            assert!(cluster.rtl);
            assert_eq!((cluster.x_size_emu, cluster.size_emu), (654, 604));
            // With wght=100 the rounded em gives 385, whereas a single scaling pass gives 384.
            assert_eq!(cluster.advance, advance);
            assert_eq!(cluster.glyphs[0].y_offset, 352);
        }
        assert_eq!(line.advance, advance * 2);
    }
}

fn object(byte: usize, advance: i64) -> InlineBox {
    InlineBox {
        byte,
        advance,
        gap: 0,
        ascent: 1800,
        descent: 100,
    }
}

#[test]
fn inline_objects_reflow_at_both_edges_without_changing_ordinary_shape_cache_entries() {
    let mut fonts = Fonts::default();
    let face = add(&mut fonts, fixture!("Latn"));
    assert!(!fonts.covers(face, '\u{fffc}').unwrap());
    let style = style("EOC-Latn");
    let text = "A\u{fffc}A";
    let mut p = Paragraph::new(2000, 1400);
    p.word_wrap = false;
    let ordinary = fonts.layout(text, &style, &[], &p).unwrap();
    assert!(
        ordinary
            .issues
            .iter()
            .any(|i| i.kind == FontIssueKind::MissingGlyph && i.bytes == (1..4))
    );
    p.inline_boxes = vec![object(1, 722)];
    let joined = fonts.layout(text, &style, &[], &p).unwrap();
    check_mapping(text, &joined);
    assert!(joined.issues.is_empty());
    assert_eq!(joined.lines.len(), 1);
    let line = &joined.lines[0];
    assert_eq!(line.advance, 2000);
    assert_eq!((line.ascent, line.thickness), (1800, 2093));
    assert_eq!((line.metrics.ascent, line.metrics.descent), (1800, 293));
    let image = &line.clusters[1];
    assert_eq!(image.bytes, 1..4);
    assert_eq!(image.graphemes, 1..2);
    assert_eq!(image.font, face);
    assert_eq!((image.start, image.advance), (639, 722));
    assert!(image.glyphs.is_empty() && !image.printer_fallback);
    p.limit = 1999;
    let two = fonts.layout(text, &style, &[], &p).unwrap();
    check_mapping(text, &two);
    assert_eq!(parts(text, &two), ["A\u{fffc}", "A"]);
    assert_eq!(two.lines[1].offset, 2093);
    assert_eq!(two.lines[1].thickness, 1400);
    p.limit = 1360;
    let three = fonts.layout(text, &style, &[], &p).unwrap();
    check_mapping(text, &three);
    assert_eq!(parts(text, &three), ["A", "\u{fffc}", "A"]);
    assert_eq!(
        (three.lines[1].advance, three.lines[1].thickness),
        (722, 1900)
    );
    assert_eq!(three.lines[2].offset, 3300);
    p.limit = 2000;
    p.inline_boxes[0].advance = 723;
    assert_eq!(
        parts(text, &fonts.layout(text, &style, &[], &p).unwrap()),
        ["A\u{fffc}", "A"]
    );
    p.inline_boxes[0].advance = 722;
    assert_eq!(fonts.layout(text, &style, &[], &p).unwrap(), joined);
    p.inline_boxes.clear();
    assert_eq!(fonts.layout(text, &style, &[], &p).unwrap(), ordinary);
}

#[test]
fn adjacent_boxes_keep_independent_bidi_positions_and_only_registered_bytes_are_silent() {
    let mut fonts = Fonts::default();
    add(&mut fonts, fixture!("Hebr"));
    let base = style("EOC-Hebr");
    let text = "א\u{fffc}\u{fffc}ב";
    let mut p = Paragraph::new(5000, 1500);
    p.inline_boxes = vec![
        object(2, 350),
        InlineBox {
            ascent: 700,
            descent: 600,
            ..object(5, 830)
        },
    ];
    let result = fonts.layout(text, &base, &[], &p).unwrap();
    check_mapping(text, &result);
    assert!(result.issues.is_empty());
    let line = &result.lines[0];
    assert_eq!((line.metrics.ascent, line.metrics.descent), (1800, 600));
    assert_eq!(line.thickness, 2400);
    assert!(line.clusters.iter().all(|c| c.rtl));
    assert_eq!(
        line.clusters
            .iter()
            .map(|c| c.bytes.clone())
            .collect::<Vec<_>>(),
        [8..10, 5..8, 2..5, 0..2]
    );
    assert_eq!(line.clusters[1].advance, 830);
    assert_eq!(line.clusters[2].advance, 350);
    assert!(line.clusters[1..3].iter().all(|c| c.glyphs.is_empty()));
    let text = "\u{fffc}\u{fffc}\u{fffc}";
    p.inline_boxes = vec![object(3, 250)];
    let mixed = fonts.layout(text, &base, &[], &p).unwrap();
    check_mapping(text, &mixed);
    assert_eq!(
        mixed
            .issues
            .iter()
            .map(|i| i.bytes.clone())
            .collect::<Vec<_>>(),
        [0..3, 6..9]
    );
    assert!(
        mixed
            .issues
            .iter()
            .all(|i| i.kind == FontIssueKind::MissingGlyph)
    );
    assert!(mixed.lines[0].clusters[1].glyphs.is_empty());
}

#[test]
fn inline_metrics_bypass_missing_families_printer_deltas_tracking_and_character_grid() {
    use eoc_text::{Justification, LineMetrics, PrinterFace, PrinterMetrics};
    use std::num::NonZeroU64;

    let mut fonts = Fonts::default();
    let face = add(&mut fonts, fixture!("Latn"));
    let mut p = Paragraph::new(3000, 1500);
    let character = fonts.layout("A", &style("EOC-Latn"), &[], &p).unwrap();
    let cluster = &character.lines[0].clusters[0];
    let printer = PrinterFace {
        font: face,
        axes: cluster.axes.to_vec(),
        size_emu: 1000,
        x_size_emu: 1000,
        line_delta: LineMetrics {
            ascent: -5000,
            ..LineMetrics::default()
        },
        advance_deltas: [(cluster.glyphs[0].id, 10)].into(),
    };
    p.printer = Some(
        PrinterMetrics::new(NonZeroU64::MIN, vec![printer])
            .unwrap()
            .into(),
    );
    assert_eq!(
        fonts.layout("A", &style("EOC-Latn"), &[], &p),
        Err(LayoutError::InvalidMetric)
    );
    let base = TextStyle {
        grid_emu: Some(1000),
        spacing_emu: 200,
        rise_emu: 450,
        width_percent: 130,
        ..style("EOCMissingFontFixture")
    };
    let text = "\u{fffc}\u{fffc}";
    p.inline_boxes = vec![object(0, 715), object(3, 463)];
    for vertical in [false, true] {
        p.vertical = vertical;
        let result = fonts.layout(text, &base, &[], &p).unwrap();
        check_mapping(text, &result);
        assert!(result.issues.is_empty());
        let line = &result.lines[0];
        assert_eq!(line.advance, 1178);
        assert_eq!(
            line.metrics,
            LineMetrics {
                ascent: 1800,
                descent: 100,
                line_gap: 0
            }
        );
        assert!(
            line.clusters.iter().all(|c| c.font == face
                && !c.sideways
                && !c.printer_fallback
                && c.glyphs.is_empty())
        );
    }
    p.vertical = false;
    p.printer = None;
    p.justify = Justification::Distribute;
    p.inline_boxes = vec![object(1, 715)];
    p.hyphens = vec![4];
    let text = "A\u{fffc}A";
    let distributed = fonts.layout(text, &style("EOC-Latn"), &[], &p).unwrap();
    check_mapping(text, &distributed);
    let line = &distributed.lines[0];
    assert_eq!(line.advance, 3000);
    assert_eq!(line.clusters[1].advance, 715);
    assert!(line.clusters[1].glyphs.is_empty() && !line.hyphenated);
}

#[test]
fn tab_fields_include_the_object_and_overwide_objects_keep_their_own_line() {
    use eoc_text::{TabAlignment, TabStop};

    let mut fonts = Fonts::default();
    add(&mut fonts, fixture!("Latn"));
    let base = style("EOC-Latn");
    let mut p = Paragraph::new(2400, 1400);
    p.tab_stops.push(TabStop {
        position: 2000,
        alignment: TabAlignment::End,
        ..TabStop::default()
    });
    let text = "\t\u{fffc}A";
    p.inline_boxes = vec![object(1, 715)];
    let tabbed = fonts.layout(text, &base, &[], &p).unwrap();
    check_mapping(text, &tabbed);
    assert!(tabbed.issues.is_empty());
    let line = &tabbed.lines[0];
    assert_eq!(line.advance, 2000);
    assert_eq!(line.clusters[1].start, 646);
    assert_eq!(line.clusters[2].start, 1361);

    let text = "A\u{fffc}A";
    p.limit = 1000;
    p.inline_boxes[0].advance = 2200;
    p.word_wrap = false;
    let result = fonts.layout(text, &base, &[], &p).unwrap();
    check_mapping(text, &result);
    assert_eq!(parts(text, &result), ["A", "\u{fffc}", "A"]);
    let line = &result.lines[1];
    assert_eq!(line.advance, 2200);
    assert_eq!(line.ascent, 1800);
    assert_eq!(line.thickness, 1900);
    assert!(line.clusters[0].glyphs.is_empty());
}

#[test]
fn inline_positions_must_name_distinct_standalone_objects_with_valid_extents() {
    let mut fonts = Fonts::default();
    add(&mut fonts, fixture!("Latn"));
    let base = style("EOC-Latn");
    let mut p = Paragraph::new(2000, 1400);
    let text = "A\u{fffc}\u{fffc}";
    let first = object(1, 722);
    let last = object(4, 722);
    for boxes in [
        vec![object(0, 722)],
        vec![object(2, 722)],
        vec![object(text.len(), 722)],
        vec![object(usize::MAX, 722)],
        vec![first, first],
        vec![last, first],
    ] {
        p.inline_boxes = boxes;
        assert_eq!(
            fonts.layout(text, &base, &[], &p),
            Err(LayoutError::InvalidRange)
        );
    }
    p.inline_boxes = vec![first];
    assert_eq!(
        fonts.layout("A\u{fffc}\u{301}", &base, &[], &p),
        Err(LayoutError::InvalidRange)
    );
    p.ruby = vec![ruby(0..4, "A")];
    assert_eq!(
        fonts.layout(text, &base, &[], &p),
        Err(LayoutError::InvalidRange)
    );
    p.ruby.clear();
    for (advance, ascent, descent) in [
        (0, 1, 1),
        (-1, 1, 1),
        (1, -1, 0),
        (1, 0, -1),
        (1, 0, 0),
        (1, i64::MAX, 1),
    ] {
        p.inline_boxes = vec![InlineBox {
            byte: 1,
            advance,
            gap: 0,
            ascent,
            descent,
        }];
        assert_eq!(
            fonts.layout(text, &base, &[], &p),
            Err(LayoutError::InvalidMetric)
        );
    }
}

/// The ideograph is in the first face only and the full stop in both, whichever ranks first.
#[test]
fn a_mark_on_a_slide_stays_in_the_fallback_face_of_the_ideograph_before_it() {
    let (hans, hant) = (fixture!("Hans").as_slice(), fixture!("Hant").as_slice());
    let (jpan, kore) = (fixture!("Jpan").as_slice(), fixture!("Kore").as_slice());
    let mut outranked = 0;
    for (text, first, second) in [
        ("势。", hans, hant),
        ("势。", hans, kore),
        ("汉。", hant, jpan),
        ("汉。", hant, kore),
    ] {
        let mut fonts = Fonts::default();
        let (font, other) = (add(&mut fonts, first), add(&mut fonts, second));
        assert!(!fonts.covers(other, text.chars().next().unwrap()).unwrap());
        assert!(fonts.covers(other, '。').unwrap());
        let base = style("Absent");
        let first_ranked = fonts.candidates(&base.families, base.style)[0].0;
        outranked += usize::from(first_ranked == other);
        let mut p = Paragraph::new(9000, 1200);
        let mut used = |p: &Paragraph| -> Vec<_> {
            let layout = fonts.layout(text, &base, &[], p).unwrap();
            layout.lines[0].clusters.iter().map(|c| c.font).collect()
        };
        // Word text takes the first font in rank for each character.
        assert_eq!(used(&p), [font, first_ranked]);
        p.slide = true;
        assert_eq!(used(&p), [font; 2], "{text}");
    }
    assert!(outranked > 0);
}

#[test]
fn the_gap_of_an_object_is_left_out_at_the_end_of_a_line() {
    let text = "\u{fffc}\u{fffc}\u{fffc}";
    let mut fonts = Fonts::default();
    add(&mut fonts, fixture!("Latn"));
    let base = style("EOC-Latn");
    let mut lines = |limit: i64| {
        let mut p = Paragraph::new(limit, 100);
        let wide = |byte| InlineBox {
            gap: 100,
            ..object(byte, 800)
        };
        p.inline_boxes = vec![wide(0), wide(3), object(6, 800)];
        let result = fonts.layout(text, &base, &[], &p).unwrap();
        let lines = result.lines.iter();
        lines.map(|line| line.advance).collect::<Vec<_>>()
    };
    assert_eq!(lines(2400), [2400]);
    assert_eq!(lines(1500), [1500, 800]);
    assert_eq!(lines(1499), [700, 700, 800]);
}
