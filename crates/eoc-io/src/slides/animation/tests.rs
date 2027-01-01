use super::*;
use crate::{FileFormat, Input, Package};
use eoc_model::{Drawing, Shape};

mod calls;
mod custom;
mod native;
mod steps;
mod targets;

const PATH: &str = "ppt/slides/slide1.xml";
const CLASSES: [Conformance; 2] = [Conformance::Strict, Conformance::Transitional];

pub(crate) fn sample(
    format: FileFormat,
    make: impl FnOnce(ObjectId, ObjectId) -> Vec<EffectNode>,
) -> Result<Parts> {
    let (pkg, doc) = Package::create(format)?;
    let initial = doc.snapshot()?;
    let page = initial.model().slides()[0];
    let state = doc.edit(initial.version(), |tx| {
        let drawing = |left_emu, shape| Drawing {
            left_emu,
            top_emu: 180_000,
            width_emu: 720_000,
            height_emu: 360_000,
            shape,
        };
        let text =
            tx.insert_on_slide(page, drawing(180_000, Shape::TextBox("EOC\n形式".into())))?;
        let shape = tx.insert_on_slide(page, drawing(1_260_000, Shape::Rectangle))?;
        tx.set_slide_animations(page, make(text, shape))
    })?;
    Parts::read(
        &pkg.encode(&state)
            .inspect_err(|e| eprintln!("stage=animation_create format={format:?} code={e:?}"))?,
    )
}

pub(crate) fn presets(text: ObjectId, shape: ObjectId) -> Vec<EffectNode> {
    let mut events = Vec::new();
    for (i, effect) in Effect::PRESETS.into_iter().enumerate() {
        let mut a = EffectNode::new(text, effect);
        a.duration_ms = 400 + i as u32;
        a.delay_ms = i as u32 * 17;
        a.direction = match a.effect {
            Effect::FlyIn => Some(Direction::UpRight),
            Effect::FlyOut => Some(Direction::DownLeft),
            Effect::FloatIn => Some(Direction::Down),
            Effect::FloatOut => Some(Direction::Up),
            Effect::WipeIn => Some(Direction::Left),
            Effect::WipeOut => Some(Direction::Right),
            _ => None,
        };
        match i {
            0 => a.start = Start::WithPrevious,
            1 => {
                a.start = Start::AfterPrevious;
                a.build = Build::Words;
                a.interval_ms = 118;
            }
            2 => {
                a.build = Build::Paragraphs;
                a.interval_ms = 320;
            }
            3 => {
                a.build = Build::Characters;
                a.interval_ms = 7;
            }
            4 => a.build = Build::Background,
            5 => a.build = Build::Paragraph(1),
            6 => {
                a.repeat = Some(3.25);
                a.auto_reverse = true;
                a.exit = End::Reset;
            }
            7 => {
                a.repeat = None;
                a.exit = End::Hide;
            }
            _ => {}
        }
        events.push(a);
    }
    let mut path = EffectNode::new(
        text,
        Effect::Path("M 0 0 L 0.25 0.5 C 0.2 0.4 0.1 0.3 0.8 0.1 Z".into()),
    );
    path.start = Start::Object(shape);
    path.accelerate = 0.125;
    path.decelerate = 0.5;
    events.push(path);
    let mut last = EffectNode::new(shape, Effect::Appear);
    last.start = Start::WithPrevious;
    events.push(last);
    events
}

pub(crate) fn roundtrip(parts: Parts) -> Result<()> {
    let (pkg, doc) = Package::open(&parts.encode()?)?;
    let state = doc.snapshot()?;
    let model = state.model();
    let page = model.slides()[0];
    let &[text, shape] = model.order() else {
        panic!()
    };
    assert_eq!(model.slide_animations(page)?, presets(text, shape));
    let edited = doc.edit(state.version(), |tx| {
        let duplicate = tx.duplicate_slide(page)?;
        tx.move_slide(duplicate, 0)?;
        let mut old = tx.model().slide_animations(page)?[2].clone();
        old.direction = Some(Direction::DownRight);
        old.duration_ms = 1250;
        tx.replace_animation(page, 2, old)?;
        tx.move_animation(page, 2, 3)?;
        tx.remove_animation(page, 4)?;
        Ok(())
    })?;
    let bytes = pkg
        .encode(&edited)
        .inspect_err(|e| eprintln!("stage=animation_duplicate code={e:?}"))?;
    let (mut pkg, doc) = Package::open_first_bytes(&bytes, 1)?;
    let first = doc.snapshot()?;
    let &[left, right] = first.model().order() else {
        panic!()
    };
    assert_eq!(
        first.model().slide_animations(first.model().slides()[0])?,
        presets(left, right)
    );
    while let Some(batch) = pkg.prepare_load(1)? {
        pkg.publish_load(&doc, batch)?;
    }
    let all = doc.snapshot()?;
    let model = all.model();
    let &[_, _, left, right] = model.order() else {
        panic!()
    };
    let original = model.slides()[1];
    let mut expected = presets(left, right);
    expected[2].direction = Some(Direction::DownRight);
    expected[2].duration_ms = 1250;
    expected.swap(2, 3);
    expected.remove(4);
    assert_eq!(model.slide_animations(original)?, expected);
    let cleared = doc.edit(all.version(), |tx| {
        tx.set_slide_animations(original, vec![])?;
        tx.remove(right)?;
        Ok(())
    })?;
    let bytes = pkg
        .encode(&cleared)
        .inspect_err(|e| eprintln!("stage=animation_remove code={e:?}"))?;
    let (_, doc) = Package::open(&bytes)?;
    let state = doc.snapshot()?;
    let model = state.model();
    assert!(model.slide_animations(model.slides()[1])?.is_empty());
    assert_eq!(model.slide_animations(model.slides()[0])?.len(), 16);
    assert_eq!(model.order().len(), 3);
    Ok(())
}

#[test]
fn presets_paths_text_targets_and_sequence_edits_roundtrip_on_their_own_pages() -> Result<()> {
    for class in CLASSES {
        let parts = sample(FileFormat::Pptx(class), presets)?;
        let source = parts.text(PATH)?;
        for item in [
            "<p:timing",
            "<p:animMotion",
            "<p:iterate",
            "<p:txEl",
            "<p:bldP",
            r#"nodeType="interactiveSeq""#,
            r#"repeatCount="3250""#,
        ] {
            assert!(source.contains(item));
        }
        assert!(source.contains(&format!(r#"accel="{}""#, measure(class, 12500))));
        roundtrip(parts)?;
    }
    Ok(())
}

/// PowerPoint's Peek In rises from below its resting edge under `wipe(up)`, so only the upper part
/// shows at first. A filter therefore names the edge where the wipe begins.
#[test]
fn a_wipe_is_stored_under_the_edge_where_it_begins() -> Result<()> {
    use Direction::{Down, Left, Right, Up};
    for (moves, code, filter) in [
        (Right, 8, "wipe(left)"),
        (Left, 2, "wipe(right)"),
        (Down, 1, "wipe(up)"),
        (Up, 4, "wipe(down)"),
    ] {
        for effect in [Effect::WipeIn, Effect::WipeOut] {
            let parts = sample(FileFormat::Pptx(Conformance::Transitional), |text, _| {
                let mut item = EffectNode::new(text, effect.clone());
                item.direction = Some(moves);
                vec![item]
            })?;
            let source = parts.text(PATH)?;
            assert!(source.contains(&format!(r#"presetSubtype="{code}""#)));
            assert!(source.contains(&format!(r#"filter="{filter}""#)));
            let state = Package::open(&parts.encode()?)?.1.snapshot()?;
            let page = state.model().slides()[0];
            assert_eq!(
                state.model().slide_animations(page)?[0].direction,
                Some(moves)
            );
        }
    }
    Ok(())
}

#[test]
fn template_targets_use_the_new_package_shape_ids_in_both_directions() -> Result<()> {
    use crate::OdfVersion::*;
    for class in CLASSES {
        let pptx = FileFormat::Pptx(class);
        for version in [V1_2, V1_3, V1_4, V1_4Extended] {
            let odp = FileFormat::Odp(version);
            for (input, output) in [(pptx, odp), (odp, pptx)] {
                let source = sample(input, presets)?;
                let (_, doc) = Package::open(&source.encode()?)?;
                let model = doc.snapshot()?;
                let (_, template) = Package::create(output)?;
                let before = template.snapshot()?;
                let mut target = sample(output, |_, _| vec![])?;
                if output == pptx {
                    write(&mut target, before.model(), model.model())?;
                } else {
                    crate::odf::slides::animation::write(
                        &mut target,
                        before.model(),
                        model.model(),
                    )?;
                }
                let (_, doc) = Package::open(&target.encode()?)?;
                let saved = doc.snapshot()?;
                let page = saved.model().slides()[0];
                let &[text, shape] = saved.model().order() else {
                    panic!()
                };
                assert_eq!(saved.model().slide_animations(page)?, presets(text, shape));
            }
        }
    }
    Ok(())
}

#[test]
fn ppsx_uses_native_slide_ids_and_requires_an_editable_copy() -> Result<()> {
    for class in CLASSES {
        let mut parts = sample(FileFormat::Pptx(class), |target, _| {
            vec![EffectNode::new(target, Effect::FadeIn)]
        })?;
        let types = "[Content_Types].xml";
        parts.set(
            types,
            parts.text(types)?.replace(
                ".presentationml.presentation.main+xml",
                ".presentationml.slideshow.main+xml",
            ),
        )?;
        let (show, view) = Package::open(&parts.encode()?)?;
        assert_eq!(show.input(), Input::Slideshow(class));
        assert!(view.is_read_only());
        let state = view.snapshot()?;
        let model = state.model();
        assert_eq!(
            model.slide_animations(model.slides()[0])?,
            [EffectNode::new(model.order()[0], Effect::FadeIn)]
        );
        let (pkg, doc) = show.edit_slideshow()?;
        let before = doc.snapshot()?;
        let page = before.model().slides()[0];
        let edited = doc.edit(before.version(), |tx| {
            let mut value = tx.model().slide_animations(page)?[0].clone();
            value.duration_ms = 720;
            tx.replace_animation(page, 0, value)
        })?;
        let (saved, reopened) = Package::open(&pkg.encode(&edited)?)?;
        assert_eq!(saved.input(), Input::Document(FileFormat::Pptx(class)));
        let current = reopened.snapshot()?;
        let model = current.model();
        assert_eq!(
            model.slide_animations(model.slides()[0])?[0].duration_ms,
            720
        );
    }
    Ok(())
}

#[test]
fn bookmark_trigger_keeps_native_playback_and_the_non_bookmark_fallback_in_sync() -> Result<()> {
    use crate::slides::media::tests::{poster_drawing, video};
    for class in CLASSES {
        let (pkg, doc) = Package::create(FileFormat::Pptx(class))?;
        let original = doc.snapshot()?;
        let page = original.model().slides()[0];
        let poster = poster_drawing()?;
        let state = doc.edit(original.version(), |tx| {
            let clip = tx.insert_slide_media(page, poster, video())?;
            let text = tx.insert_on_slide(
                page,
                Drawing {
                    left_emu: 1_820_000,
                    top_emu: 180_000,
                    width_emu: 720_000,
                    height_emu: 360_000,
                    shape: Shape::TextBox("EOC".into()),
                },
            )?;
            let mut first = EffectNode::new(text, Effect::FadeIn);
            first.build = Build::ListLevel(0);
            let mut event = EffectNode::new(text, Effect::FadeOut);
            event.start = Start::Bookmark {
                media: clip,
                name: "A&B".into(),
            };
            tx.set_slide_animations(page, vec![first, event])
        })?;
        let bytes = pkg.encode(&state)?;
        let parts = Parts::read(&bytes)?;
        let source = parts.text(PATH)?;
        let xml = parse(source)?;
        let p = class.presentation();
        let main = timing(xml.root_element(), p)?.unwrap();
        let alternate = main.parent_element().unwrap().parent_element().unwrap();
        let backup = required(required(alternate, MC, "Fallback")?, p, "timing")?;
        assert_eq!(fallback(main, p)?, source[backup.range()]);
        assert_eq!(
            main.descendants()
                .filter(|n| n.has_tag_name((P14, "bmkTgt")))
                .count(),
            1
        );
        assert!(
            !backup
                .descendants()
                .any(|n| n.has_tag_name((P14, "bmkTgt")))
        );
        let events = main
            .descendants()
            .filter(|n| n.has_tag_name((p, "cond")))
            .filter(|n| n.descendants().any(|n| n.has_tag_name((P14, "bmkTgt"))))
            .map(|n| n.attribute("evt"))
            .collect::<Vec<_>>();
        assert_eq!(events, [Some("onMediaBookmark")]);
        assert!(
            backup
                .descendants()
                .any(|n| n.has_tag_name((p, "bldP")) && n.attribute("bldLvl") == Some("1"))
        );
        let native = main
            .descendants()
            .filter(|n| n.has_tag_name((p, "cmd")) || n.has_tag_name((p, "cMediaNode")))
            .map(|n| &source[n.range()])
            .collect::<Vec<_>>();
        assert_eq!(native.len(), 2);
        let (pkg, doc) = Package::open(&bytes)?;
        let loaded = doc.snapshot()?;
        let m = loaded.model();
        let &[clip, text] = m.order() else { panic!() };
        let page = m.slides()[0];
        assert_eq!(m.slide_media(clip)?, Some(&video()));
        let mut a = EffectNode::new(text, Effect::FadeIn);
        a.build = Build::ListLevel(0);
        let mut b = EffectNode::new(text, Effect::FadeOut);
        b.start = Start::Bookmark {
            media: clip,
            name: "A&B".into(),
        };
        assert_eq!(m.slide_animations(page)?, [a, b.clone()]);
        b.duration_ms = 750;
        let modified = doc.edit(loaded.version(), |tx| tx.replace_animation(page, 1, b))?;
        let bytes = pkg.encode(&modified)?;
        let parts = Parts::read(&bytes)?;
        let source = parts.text(PATH)?;
        let xml = parse(source)?;
        let main = timing(xml.root_element(), p)?.unwrap();
        assert!(
            native
                .iter()
                .all(|&part| source[main.range()].contains(part))
        );
        let (_, doc) = Package::open(&bytes)?;
        let saved = doc.snapshot()?;
        let m = saved.model();
        assert_eq!(m.slide_media(m.order()[0])?, Some(&video()));
        assert_eq!(m.slide_animations(m.slides()[0])?[1].duration_ms, 750);
    }
    Ok(())
}

#[test]
fn native_nested_click_group_keeps_unknown_effects_and_their_source_positions() -> Result<()> {
    for class in CLASSES {
        let mut parts = sample(FileFormat::Pptx(class), |_, _| vec![])?;
        let source = parts.text(PATH)?;
        let root = parse(source)?;
        let p = class.presentation();
        let shape = root
            .descendants()
            .find(|n| n.has_tag_name((p, "sp")))
            .unwrap();
        let spid = art::property(shape, p)?.unwrap().attribute("id").unwrap();
        let unknown = format!(
            r#"<p:cTn id="9" nodeType="clickEffect" presetClass="entr" presetID="999"><p:childTnLst><p:animEffect transition="in" filter="pixelate"><p:cBhvr><p:cTn id="10" dur="256"/><p:tgtEl><p:spTgt spid="{spid}"/></p:tgtEl></p:cBhvr></p:animEffect></p:childTnLst></p:cTn>"#
        );
        let timing = format!(
            r#"<p:timing xmlns:p="{p}"><p:tnLst><p:par><p:cTn id="1" nodeType="tmRoot" dur="indefinite"><p:childTnLst>
        <p:seq concurrent="1"><p:cTn id="2" nodeType="mainSeq" dur="indefinite"><p:childTnLst>
        <p:par><p:cTn id="3" fill="hold"><p:stCondLst><p:cond delay="indefinite"/></p:stCondLst><p:childTnLst>
        <p:par><p:cTn id="4" fill="hold"><p:stCondLst><p:cond delay="50"/></p:stCondLst><p:childTnLst>
        <p:par><p:cTn id="5" presetID="10" presetClass="entr" presetSubtype="0" fill="hold" grpId="0" nodeType="clickEffect">
        <p:stCondLst><p:cond delay="70"/></p:stCondLst><p:childTnLst>
        <p:set><p:cBhvr><p:cTn id="6" dur="1" fill="hold"/><p:tgtEl><p:spTgt spid="{spid}"/></p:tgtEl>
        <p:attrNameLst><p:attrName>style.visibility</p:attrName></p:attrNameLst></p:cBhvr><p:to><p:strVal val="visible"/></p:to></p:set>
        <p:animEffect transition="in" filter="fade"><p:cBhvr><p:cTn id="7" dur="500" fill="hold"/><p:tgtEl><p:spTgt spid="{spid}"/></p:tgtEl></p:cBhvr></p:animEffect>
        </p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn></p:par>
        <p:par>{unknown}</p:par></p:childTnLst></p:cTn></p:seq></p:childTnLst></p:cTn></p:par></p:tnLst>
        <p:bldLst><p:bldP spid="{spid}" grpId="0" build="allAtOnce"/></p:bldLst></p:timing>"#
        );
        let original = source.replace("</p:sld>", &format!("{timing}</p:sld>"));
        parts.set(PATH, original.clone())?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let current = doc.snapshot()?;
        let model = current.model();
        let page = model.slides()[0];
        let mut expected = EffectNode::new(model.order()[0], Effect::FadeIn);
        expected.delay_ms = 120;
        assert_eq!(model.slide_animations(page)?, [expected.clone()]);
        assert!(model.diagnostics().any(|d|d.kind==eoc_model::DiagnosticKind::UnsupportedObject && d.source_slide==Some(page)
            && matches!(&d.location,eoc_model::Location::Source{part,bytes,object:None} if part.as_ref()==PATH && original[bytes.clone()]==unknown)));
        assert_eq!(Parts::read(&pkg.encode(&current)?)?.text(PATH)?, original);
        expected.effect = Effect::WipeOut;
        expected.direction = Some(Direction::Left);
        let next = doc.edit(current.version(), |tx| {
            tx.replace_animation(page, 0, expected.clone())
        })?;
        let bytes = pkg.encode(&next)?;
        let out = Parts::read(&bytes)?;
        assert!(out.text(PATH)?.contains(&unknown));
        let (_, doc) = Package::open(&bytes)?;
        let result = doc.snapshot()?;
        let model = result.model();
        expected.target = model.order()[0];
        assert_eq!(model.slide_animations(model.slides()[0])?, [expected]);
    }
    Ok(())
}

#[test]
fn path_origin_edit_mode_and_powerpoint_hints_survive_an_edit() -> Result<()> {
    for class in CLASSES {
        let mut path = Effect::Path("M 0 0 L 0.25 0 E".into());
        let mut parts = sample(FileFormat::Pptx(class), |target, _| {
            vec![EffectNode::new(target, path.clone())]
        })?;
        let hints = r#"ptsTypes="AA" rAng="5400000"><p:cBhvr"#;
        let source = parts.text(PATH)?;
        let authored = source
            .replacen(
                r#"origin="layout" pathEditMode="relative"><p:cBhvr"#,
                hints,
                1,
            )
            .replacen(
                "</p:animMotion>",
                &format!(
                    r#"<p:rCtr x="-{}" y="{}"/></p:animMotion>"#,
                    measure(class, 1979),
                    measure(class, 12500)
                ),
                1,
            );
        assert_ne!(authored, source);
        parts.set(PATH, authored)?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let state = doc.snapshot()?;
        let page = state.model().slides()[0];
        let mut item = state.model().slide_animations(page)?[0].clone();
        // An absent origin means the parent, an absent edit mode means relative.
        assert_eq!(
            item.motion,
            MotionGuide {
                origin: MotionOrigin::Parent,
                fixed: false,
                angle: 5_400_000,
                center: Some([-1979, 12500]),
                points: "AA".into(),
                preset: item.motion.preset,
            }
        );
        path = path.reversed_path().map_err(Error::from)?;
        item.effect = path;
        item.motion.fixed = true;
        item.decelerate = 0.25;
        let next = doc.edit(state.version(), |tx| {
            tx.replace_animation(page, 0, item.clone())
        })?;
        let (_, saved) = Package::open(&pkg.encode(&next)?)?;
        let saved = saved.snapshot()?;
        let model = saved.model();
        item.target = model.order()[0];
        assert_eq!(model.slide_animations(model.slides()[0])?, [item.clone()]);
        let mut target = sample(FileFormat::Odp(crate::OdfVersion::V1_4), |_, _| vec![])?;
        let (_, blank) = Package::open(&target.encode()?)?;
        let blank = blank.snapshot()?;
        // ODF has no equivalent placement, so the page is refused instead of moved.
        assert!(matches!(
            crate::odf::slides::animation::write(&mut target, blank.model(), model),
            Err(Error::Unrepresentable)
        ));
    }
    Ok(())
}

#[test]
fn a_bounce_plays_as_a_plain_path_and_is_reported_as_not_reproduced() -> Result<()> {
    for class in CLASSES {
        let mut parts = sample(FileFormat::Pptx(class), |target, _| {
            vec![EffectNode::new(
                target,
                Effect::Path("M 0 0 L 0.25 0 E".into()),
            )]
        })?;
        let source = parts.text(PATH)?.to_owned();
        let doc = parse(&source)?;
        let p = class.presentation();
        let node = timing(doc.root_element(), p)?.unwrap();
        let plain = &source[node.range()];
        let bounce = plain.replacen(
            r#" presetClass="path""#,
            &format!(r#" xmlns:p14="{P14}" p14:presetBounceEnd="40000" presetClass="path""#),
            1,
        );
        assert_ne!(bounce, plain);
        let wrapped = format!(
            r#"<mc:AlternateContent xmlns:mc="{MC}" xmlns:p14="{P14}"><mc:Choice Requires="p14">{bounce}</mc:Choice><mc:Fallback>{plain}</mc:Fallback></mc:AlternateContent>"#
        );
        let original = source.replacen(plain, &wrapped, 1);
        parts.set(PATH, original.clone())?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let state = doc.snapshot()?;
        let model = state.model();
        let page = model.slides()[0];
        assert_eq!(model.slide_animations(page)?.len(), 1);
        let issue = model
            .diagnostics()
            .find(|d| d.kind == eoc_model::DiagnosticKind::UnsupportedObject)
            .unwrap();
        assert_eq!(issue.source_slide, Some(page));
        assert!(
            matches!(&issue.location, eoc_model::Location::Source { part, bytes, .. }
            if part.as_ref() == PATH && original[bytes.clone()].contains("presetBounceEnd"))
        );
        assert_eq!(Parts::read(&pkg.encode(&state)?)?.text(PATH)?, original);
        // Rewriting the effect would drop the bounce.
        let edited = doc.edit(state.version(), |tx| {
            let mut item = tx.model().slide_animations(page)?[0].clone();
            item.duration_ms = 900;
            tx.replace_animation(page, 0, item)
        })?;
        assert!(matches!(pkg.encode(&edited), Err(Error::Unrepresentable)));
    }
    Ok(())
}
