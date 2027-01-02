use super::*;

fn style(weight: u16, width: u16, italic: bool) -> FontStyle {
    FontStyle {
        weight,
        width,
        italic,
    }
}

fn face(style: FontStyle, axes: &[AxisRange]) -> FaceInfo {
    FaceInfo {
        names: vec!["Example".into()],
        style,
        axes: axes.to_vec(),
        width: f32::from(style.width),
        oblique: None,
        revision: 0,
        pictures: false,
        panose: [0; 10],
        pages: 0,
        identity: None,
        word: [0, 0, 1],
        raised: [0, 0, 0, 0, 0, 0, 1],
        word_line: [0, 0],
        east_asian: false,
        kerns: false,
        uneven: false,
        mean: [0, 0],
    }
}

/// Word 16.0.20625: units of a whole line, from 30 lines each in 16 sizes and 3 line spacings. They agree within
/// 0.3 units.
#[test]
fn east_asian_lines_grow_by_whole_units() {
    for (font, above, below, line) in [
        ("SimSun, SimHei, KaiTi, FangSong", 220, 36, 332),
        ("Microsoft YaHei", 2167, 536, 3513),
        ("DengXian", 1659, 475, 2774),
        ("Malgun Gothic", 2229, 495, 3542),
        ("Yu Gothic", 2017, 619, 3426),
    ] {
        let found: i32 = east_asian_line(above, below).iter().sum();
        assert_eq!(found, 100 * line, "{font}");
    }
}

#[test]
fn east_asian_lines_are_as_high_as_in_word() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/word/fonts/line_heights.txt"
    );
    let text = std::fs::read_to_string(path).unwrap();
    let mut seen = 0;
    for line in text.lines().filter(|line| !line.starts_with('#')) {
        let (name, values) = line.split_once(" | ").unwrap();
        let values: Vec<f64> = values.split(' ').map(|v| v.parse().unwrap()).collect();
        let [units, above, below, size, ascent, height] = values[..] else {
            panic!("{line}");
        };
        let scale = |v: i32| f64::from(v) / 100. / units * size;
        let [up, down] = east_asian_line(above as i32, below as i32).map(scale);
        // Word rounds to its own grid, by at most a quarter of a point at this size.
        assert!((up - ascent).abs() < 0.25, "{name}: {up} for {ascent}");
        assert!((up + down - height).abs() < 0.25, "{name}: {}", up + down);
        seen += 1;
    }
    assert_eq!(seen, 13);
}

fn range(tag: [u8; 4], min: f32, default: f32, max: f32) -> AxisRange {
    AxisRange {
        tag,
        min,
        default,
        max,
    }
}

fn axis(tag: [u8; 4], value: f32) -> Axis {
    Axis { tag, value }
}

#[test]
fn localized_names_keep_spelling_and_exclude_subfamily_and_broken_records() {
    let record = |name_id, name: &'static [u8]| Name {
        platform_id: PlatformId::Windows,
        encoding_id: 10,
        language_id: 0x0804,
        name_id,
        name,
    };
    let family = record(name_id::FAMILY, b"\x5b\x57\x4f\x53");
    let mac = Name {
        platform_id: PlatformId::Macintosh,
        encoding_id: 0,
        language_id: 0,
        ..record(name_id::FULL_NAME, b"Caf\x8e Bold")
    };
    let broken = [
        record(name_id::FAMILY, b"\x00a\x00"),
        record(name_id::FAMILY, b"\xd8\x00"),
        record(name_id::FAMILY, b"\x00 "),
        record(name_id::SUBFAMILY, b"\x00B"),
    ];
    assert!(matches!(names(broken), Err(LayoutError::InvalidFont)));
    let records = [
        mac,
        family,
        record(name_id::POST_SCRIPT_NAME, b"\x00P\x00S"),
        family,
        record(name_id::TYPOGRAPHIC_FAMILY, b"\xd8\x40\xdc\x00"),
    ];
    let found = names(broken.into_iter().chain(records)).unwrap();
    assert_eq!(found, ["𠀀", "字体", "Café Bold", "PS"]);
}

#[test]
fn name_matching_is_caseless_across_scripts_without_normalizing_spelling() {
    assert_eq!(name_key("  字体 Straẞe Σς  "), name_key("字体 STRASSE σσ"));
    assert_ne!(name_key("ı"), name_key("I"));
    assert_ne!(name_key("Å"), name_key("A\u{30a}"));
    assert_ne!(name_key("A B"), name_key("AB"));
}

#[test]
fn width_precedes_slope_and_slope_precedes_weight() {
    let requested = style(700, 100, true);
    let rank = |w, width, italic| face(style(w, width, italic), &[]).rank(requested);
    assert!(rank(400, 100, false) < rank(700, 99, true));
    assert!(rank(400, 100, true) < rank(700, 100, false));
    assert!(rank(400, 75, false) < rank(700, 101, true));
    assert!(rank(700, 88, true) < rank(700, 75, true));
    let expanded = style(700, 101, true);
    let above = face(style(400, 125, false), &[]);
    let below = face(style(700, 100, true), &[]);
    assert!(above.rank(expanded) < below.rank(expanded));
}

#[test]
fn weight_search_switches_direction_at_the_css_boundaries() {
    for (target, order) in [
        (399, [399, 398, 100, 400, 900]),
        (400, [400, 401, 500, 399, 501]),
        (450, [450, 500, 449, 100, 501]),
        (500, [500, 499, 400, 100, 501]),
        (501, [501, 502, 900, 500, 100]),
    ] {
        let request = style(target, 100, false);
        let ranks = order.map(|w| face(style(w, 100, false), &[]).rank(request));
        assert!(ranks.windows(2).all(|pair| pair[0] < pair[1]));
    }
}

#[test]
fn variable_ranges_match_interior_and_endpoints_before_nearby_static_faces() {
    let variable = face(
        FontStyle::default(),
        &[
            range(ITALIC, 0.0, 0.0, 1.0),
            range(WIDTH, 87.5, 100.0, 125.0),
            range(WEIGHT, 300.0, 400.0, 800.0),
        ],
    );
    for request in [style(650, 88, true), style(300, 125, false)] {
        assert_eq!(variable.rank(request), face(request, &[]).rank(request));
        let near = style(request.weight - 1, request.width, request.italic);
        assert!(variable.rank(request) < face(near, &[]).rank(request));
    }
    let request = style(900, 130, true);
    let closest = face(style(800, 125, true), &[]);
    assert_eq!(variable.rank(request), closest.rank(request));
    let fractional = face(FontStyle::default(), &[range(WIDTH, 88.5, 100.0, 125.0)]);
    let target = style(400, 88, false);
    let narrower = face(style(400, 75, false), &[]);
    assert!(narrower.rank(target) < fractional.rank(target));
}

#[test]
fn italic_takes_priority_over_slant_and_slant_uses_opentype_angles() {
    let upright = FontStyle::default();
    let italic = style(400, 100, true);
    let slant = range(SLANT, -15.0, 0.0, 0.0);
    let both = face(upright, &[range(ITALIC, 0.0, 0.0, 1.0), slant]);
    let oblique = face(upright, &[slant]);
    let slight = face(upright, &[range(SLANT, -9.0, 0.0, 0.0)]);
    assert!(both.rank(italic) < oblique.rank(italic));
    assert!(oblique.rank(italic) < slight.rank(italic));
    assert!(slight.rank(italic) < face(upright, &[]).rank(italic));
    assert_eq!(oblique.rank(upright), face(upright, &[]).rank(upright));
    assert_eq!(
        both.resolve_axes(italic, &[]).unwrap(),
        [axis(ITALIC, 1.0), axis(SLANT, 0.0)]
    );
    assert_eq!(
        oblique.resolve_axes(italic, &[]).unwrap(),
        [axis(SLANT, -11.0)]
    );
    assert_eq!(
        slight.resolve_axes(italic, &[]).unwrap(),
        [axis(SLANT, -9.0)]
    );
}

#[test]
fn resolved_coordinates_are_sorted_clamped_and_limited_to_this_face() {
    let custom = *b"GRAD";
    let variable = face(
        FontStyle::default(),
        &[
            range(custom, -80.0, 5.0, 100.0),
            range(ITALIC, 0.0, 0.0, 1.0),
            range(WIDTH, 62.5, 100.0, 125.0),
            range(WEIGHT, 200.0, 400.0, 900.0),
        ],
    );
    let requested = style(720, 50, true);
    let automatic = [
        axis(custom, 5.0),
        axis(ITALIC, 1.0),
        axis(WIDTH, 62.5),
        axis(WEIGHT, 720.0),
    ];
    assert_eq!(variable.resolve_axes(requested, &[]).unwrap(), automatic);
    let explicit = [
        axis(WEIGHT, 920.0),
        axis(SLANT, -12.0),
        axis(WIDTH, 90.25),
        axis(ITALIC, -0.0),
        axis(custom, -90.0),
    ];
    let resolved = variable.resolve_axes(requested, &explicit).unwrap();
    assert_eq!(
        resolved,
        [
            axis(custom, -80.0),
            axis(ITALIC, 0.0),
            axis(WIDTH, 90.25),
            axis(WEIGHT, 900.0)
        ]
    );
    assert_eq!(resolved[1].value.to_bits(), 0);
    for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert!(matches!(
            variable.resolve_axes(requested, &[axis(WEIGHT, value)]),
            Err(LayoutError::InvalidStyle)
        ));
    }
}

/// In Word a line of Calibri is not higher for a sign in Cambria Math. The numbers are those of
/// Cambria Math, measured with Word 16.0.20625.
#[test]
fn the_flag_for_typographic_metrics_holds_in_old_tables_too() {
    let latin = include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf");
    let count = usize::from(u16::from_be_bytes([latin[4], latin[5]]));
    let table = |tag: &[u8; 4]| {
        let mut records = (0..count).map(|index| 12 + 16 * index);
        let at = records.find(|&at| &latin[at..at + 4] == tag).unwrap();
        u32::from_be_bytes(latin[at + 8..at + 12].try_into().unwrap()) as usize
    };
    let line = |version: i16, flags: i16| {
        let mut data = latin.to_vec();
        let mut put = |at: usize, value: i16| {
            data[at..at + 2].copy_from_slice(&value.to_be_bytes());
        };
        let (os2, hhea) = (table(b"OS/2"), table(b"hhea"));
        put(os2, version);
        put(os2 + 62, flags);
        for (at, value) in [(68, 1595), (70, -455), (72, 353), (74, 6383), (76, 5045)] {
            put(os2 + at, value);
        }
        for (at, value) in [(4, 1595), (6, -455), (8, 353)] {
            put(hhea + at, value);
        }
        word_line(&Face::parse(&data, 0).unwrap())
    };
    for version in [3, 4] {
        assert_eq!(line(version, 0x40), [638_300, 504_500], "{version}");
        assert_eq!(line(version, 0xc0), [194_800, 45_500], "{version}");
    }
}
