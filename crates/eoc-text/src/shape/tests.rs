use super::*;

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

fn add(fonts: &mut Fonts, bytes: &[u8]) -> FontId {
    fonts.add_embedded(bytes.into()).unwrap()[0]
}

fn design_units() -> TextStyle {
    TextStyle {
        size_emu: 1000,
        ..TextStyle::default()
    }
}

fn request<'a>(text: &'a str, font: FontId, style: &'a TextStyle) -> Request<'a> {
    Request {
        text,
        before: "",
        after: "",
        font,
        style,
        script: *b"Latn",
        rtl: false,
        upright: false,
    }
}

#[test]
fn liga_changes_glyphs_and_cluster_boundaries_and_recovers_the_cached_default() {
    let mut fonts = Fonts::default();
    let font = add(&mut fonts, fixture!("Latn"));
    let style = design_units();
    let req = request("ffi", font, &style);
    let joined = fonts.shape(req).unwrap();
    assert_eq!(joined.len(), 1);
    assert_eq!(joined[0].bytes, 0..3);
    assert_eq!(joined[0].glyphs.len(), 1);
    assert_eq!(joined[0].glyphs[0].id, 369);
    assert_eq!(joined[0].advance, 946);
    let mut disabled = style.clone();
    disabled.features.push(Feature {
        tag: *b"liga",
        value: 0,
    });
    let split = fonts.shape(request("ffi", font, &disabled)).unwrap();
    let ids: Vec<_> = split.iter().map(|c| c.glyphs[0].id).collect();
    assert_eq!(ids, [71, 71, 74]);
    assert_eq!(split[1].bytes, 1..2);
    assert!(Arc::ptr_eq(&joined, &fonts.shape(req).unwrap()));
    assert_eq!(fonts.cache_entries(), 2);
}

#[test]
fn combining_marks_keep_their_offsets_and_notdef_is_visible_to_fallback() {
    let mut fonts = Fonts::default();
    let font = add(&mut fonts, fixture!("Latn"));
    let style = design_units();
    let run = fonts.shape(request("q\u{301}日", font, &style)).unwrap();
    assert_eq!(run.len(), 2);
    assert_eq!(run[0].bytes, 0..3);
    assert_eq!(run[0].advance, 615);
    assert_eq!(run[0].glyphs.len(), 2);
    let mark = &run[0].glyphs[1];
    assert_eq!(mark.x_advance, 0);
    // GPOS base anchor 308 minus mark anchor -272 minus the base advance 615.
    assert_eq!(mark.x_offset, -35);
    assert_eq!(run[1].bytes, 3..6);
    assert_eq!(run[1].glyphs[0].id, 0);
}

#[test]
fn arabic_context_selects_joining_forms_and_rtl_results_are_logical() {
    let mut fonts = Fonts::default();
    let font = add(&mut fonts, fixture!("Arab"));
    let style = design_units();
    let req = Request {
        script: *b"Arab",
        rtl: true,
        ..request("س", font, &style)
    };
    for (before, after, id) in [("", "", 26), ("", "س", 29), ("س", "", 27), ("س", "س", 28)] {
        let unit = fonts
            .shape(Request {
                before,
                after,
                ..req
            })
            .unwrap();
        assert_eq!(unit.len(), 1);
        assert_eq!(unit[0].bytes, 0..2);
        assert_eq!(unit[0].glyphs[0].id, id);
    }
    let full = fonts
        .shape(Request {
            text: "سسس", ..req
        })
        .unwrap();
    assert_eq!(full.len(), 3);
    for (index, id) in [29, 28, 27].into_iter().enumerate() {
        assert_eq!(full[index].bytes, index * 2..index * 2 + 2);
        assert_eq!(full[index].glyphs[0].id, id);
        assert!(full[index].advance > 0);
    }
    let surrounded = |before, after| Request {
        before,
        after,
        ..req
    };
    let a = fonts.shape(surrounded("xسسسسس", "سسسسسx")).unwrap();
    let b = fonts.shape(surrounded("yسسسسس", "سسسسسy")).unwrap();
    assert!(Arc::ptr_eq(&a, &b));
}

#[test]
fn devanagari_conjunct_is_one_editable_cluster() {
    let mut fonts = Fonts::default();
    let font = add(&mut fonts, fixture!("Deva"));
    let style = design_units();
    let run = fonts
        .shape(Request {
            script: *b"Deva",
            ..request("क्ष", font, &style)
        })
        .unwrap();
    assert_eq!(run.len(), 1);
    assert_eq!(run[0].bytes, 0..9);
    assert_eq!(run[0].glyphs.len(), 1);
    assert_eq!(run[0].glyphs[0].id, 87);
    assert_eq!(run[0].advance, 717);
}

#[test]
fn upright_uses_vertical_alternates_and_keeps_negative_y_advances() {
    let mut fonts = Fonts::default();
    let font = add(&mut fonts, fixture!("Jpan"));
    let style = design_units();
    let req = Request {
        script: *b"Hani",
        ..request("、", font, &style)
    };
    let horizontal = fonts.shape(req).unwrap();
    let vertical = fonts
        .shape(Request {
            upright: true,
            ..req
        })
        .unwrap();
    assert_eq!(horizontal[0].glyphs[0].id, 20);
    assert_eq!(horizontal[0].glyphs[0].x_advance, 1000);
    assert_eq!(vertical[0].glyphs[0].id, 89);
    assert_eq!(vertical[0].glyphs[0].x_advance, 0);
    assert_eq!(vertical[0].glyphs[0].y_advance, -1000);
    assert!(vertical[0].glyphs[0].y_offset < 0);
    assert_eq!(vertical[0].advance, 1000);
    assert_eq!(fonts.cache_entries(), 2);
}

#[test]
fn effective_axes_drive_both_the_cache_and_the_variable_font_metrics() {
    let mut fonts = Fonts::default();
    let font = add(&mut fonts, fixture!("Latn"));
    let style = design_units();
    let normal = fonts.shape(request("A", font, &style)).unwrap();
    let mut altered = style.clone();
    altered.axes = vec![
        Axis {
            tag: *b"wdth",
            value: 150.0,
        },
        Axis {
            tag: *b"GRAD",
            value: 50.0,
        },
    ];
    let same = fonts.shape(request("A", font, &altered)).unwrap();
    assert!(Arc::ptr_eq(&normal, &same));
    altered.style.weight = 900;
    let bold = fonts.shape(request("A", font, &altered)).unwrap();
    assert_eq!(normal[0].advance, 639);
    assert_eq!(bold[0].advance, 726);
    altered.axes.push(Axis {
        tag: *b"wght",
        value: 400.0,
    });
    let overridden = fonts.shape(request("A", font, &altered)).unwrap();
    assert!(Arc::ptr_eq(&normal, &overridden));
    assert_eq!(fonts.cache_entries(), 2);
}

#[test]
fn cache_keys_separate_inputs_and_removal_evicts_only_one_face() {
    let mut fonts = Fonts::default();
    let latn = add(&mut fonts, fixture!("Latn"));
    let arab = add(&mut fonts, fixture!("Arab"));
    let style = design_units();
    let req = request("A", latn, &style);
    let initial = fonts.shape(req).unwrap();
    let mut larger = style.clone();
    larger.size_emu *= 2;
    let scaled = fonts.shape(request("A", latn, &larger)).unwrap();
    assert_eq!(scaled[0].advance, 2 * initial[0].advance);
    let mut localized = style.clone();
    localized.language = "tr".into();
    let tr = fonts.shape(request("A", latn, &localized)).unwrap();
    localized.language = "TR".into();
    let upper = fonts.shape(request("A", latn, &localized)).unwrap();
    assert!(Arc::ptr_eq(&tr, &upper));
    let mut features = style.clone();
    features.features = vec![
        Feature {
            tag: *b"liga",
            value: 1,
        },
        Feature {
            tag: *b"kern",
            value: 0,
        },
    ];
    let first = fonts.shape(request("A", latn, &features)).unwrap();
    features.features.reverse();
    let second = fonts.shape(request("A", latn, &features)).unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    features.features[0].value = 1;
    fonts.shape(request("A", latn, &features)).unwrap();
    fonts.shape(Request { text: "B", ..req }).unwrap();
    fonts.shape(Request { rtl: true, ..req }).unwrap();
    fonts
        .shape(Request {
            script: *b"Zyyy",
            ..req
        })
        .unwrap();
    let other = Request { font: arab, ..req };
    let kept = fonts.shape(other).unwrap();
    assert_eq!(fonts.cache_entries(), 9);
    assert!(fonts.remove(latn));
    assert_eq!(fonts.cache_entries(), 1);
    assert!(matches!(fonts.shape(req), Err(LayoutError::MissingFont)));
    assert!(Arc::ptr_eq(&kept, &fonts.shape(other).unwrap()));
    assert!(fonts.remove(arab));
    assert_eq!(fonts.cache_entries(), 0);
    assert_eq!(fonts.cache.lock().bytes, 0);
}

#[test]
fn byte_budget_evicts_the_oldest_and_rejects_oversized_shapes_without_a_flush() {
    let mut fonts = Fonts::default();
    let font = add(&mut fonts, fixture!("Latn"));
    let style = design_units();
    let axes = fonts
        .info(font)
        .unwrap()
        .resolve_axes(style.style, &[])
        .unwrap();
    let key = |text| Key::new(request(text, font, &style), &axes).unwrap();
    let a = fonts.shape(request("A", font, &style)).unwrap();
    let b = fonts.shape(request("B", font, &style)).unwrap();
    let ab = fonts.shape(request("AB", font, &style)).unwrap();
    let budget = key("A").cost(&a);
    let mut cache = Cache::default();
    cache.insert(key("A"), a, budget);
    cache.insert(key("B"), b, budget);
    assert!(!cache.entries.contains_key(&key("A")));
    assert!(cache.entries.contains_key(&key("B")));
    cache.insert(key("AB"), ab, budget);
    assert!(cache.entries.contains_key(&key("B")));
    assert_eq!(cache.order.len(), 1);
    assert_eq!(cache.bytes, budget);
}

#[test]
fn signed_metrics_round_symmetrically_and_reject_overflow() {
    assert_eq!(scale_metric(1, 500, 1000), Ok(1));
    assert_eq!(scale_metric(-1, 500, 1000), Ok(-1));
    assert_eq!(scale_metric(-1, 499, 1000), Ok(0));
    assert_eq!(scale_metric(639, 152_400, 1000), Ok(97_384));
    assert_eq!(
        scale_metric(2, i64::MAX, 1),
        Err(LayoutError::InvalidMetric)
    );
}

#[test]
fn faces_are_ranked_once_per_style_until_a_face_or_alias_changes() {
    let mut fonts = Fonts::default();
    let latin = add(&mut fonts, fixture!("Latn"));
    let names = ["EOC-Latn".to_owned(), "Other".to_owned()];
    let first = fonts.ranked(&names, Default::default(), false);
    assert_eq!(*first, [(latin, Some(0))]);
    assert!(Arc::ptr_eq(
        &first,
        &fonts.ranked(&names, Default::default(), false)
    ));
    let bold = crate::FontStyle {
        weight: 700,
        ..Default::default()
    };
    assert!(!Arc::ptr_eq(&first, &fonts.ranked(&names, bold, false)));
    assert!(!Arc::ptr_eq(
        &first,
        &fonts.ranked(&names[..1], Default::default(), false)
    ));

    let hebrew = add(&mut fonts, fixture!("Hebr"));
    assert_eq!(
        *fonts.ranked(&names, Default::default(), false),
        [(latin, Some(0)), (hebrew, None)]
    );
    fonts.alias("Other", "EOC-Hebr").unwrap();
    assert_eq!(
        *fonts.ranked(&names, Default::default(), false),
        [(latin, Some(0)), (hebrew, Some(1))]
    );
    assert!(fonts.remove(latin));
    assert_eq!(
        *fonts.ranked(&names, Default::default(), false),
        [(hebrew, Some(1))]
    );
    for weight in 1..=1000 {
        let style = crate::FontStyle {
            weight,
            ..Default::default()
        };
        assert_eq!(
            fonts.ranked(&names, style, false).to_vec(),
            fonts.rank(&names, style, false)
        );
    }
}

#[test]
fn one_plan_serves_every_text_of_the_same_setup_and_matches_direct_shaping() {
    let mut fonts = Fonts::default();
    let latin = add(&mut fonts, fixture!("Latn"));
    let arabic = add(&mut fonts, fixture!("Arab"));
    let style = design_units();
    let mut plain = style.clone();
    plain.features.push(Feature {
        tag: *b"liga",
        value: 0,
    });
    let cases = [
        (request("ffi", latin, &style), 1),
        (request("office", latin, &style), 1),
        (request("ffi", latin, &plain), 2),
        (
            Request {
                script: *b"Arab",
                rtl: true,
                ..request("سسس", arabic, &style)
            },
            3,
        ),
    ];
    for (req, plans) in cases {
        let shaped = fonts.shape(req).unwrap();
        assert_eq!(fonts.cache.lock().reused.plan_count(), plans);
        let key = Key::new(req, &[]).unwrap();
        let face = key.setup.face(fonts.bytes(req.font).unwrap()).unwrap();
        let output = rustybuzz::shape(&face, &key.setup.features(&face), key.buffer().unwrap());
        let metrics = key.metrics(&face).unwrap();
        let direct = key.clusters(output, face.units_per_em(), metrics).unwrap();
        assert_eq!(shaped, direct);
    }
    let _ = fonts.remove(arabic);
    assert_eq!(fonts.cache.lock().reused.plan_count(), 0);
}
