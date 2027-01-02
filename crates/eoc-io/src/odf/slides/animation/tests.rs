use super::*;
use crate::odf::DRAW;
use crate::slides::animation::tests::{presets, roundtrip, sample};
use crate::{FileFormat, OdfVersion, Package};
use eoc_model::AnimationBranch as Branch;

const VERSIONS: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];

#[test]
fn native_smil_presets_motion_text_and_interactive_sequences_follow_page_edits() -> Result<()> {
    for version in VERSIONS {
        let parts = sample(FileFormat::Odp(version), presets)?;
        let xml = parts.text(CONTENT)?;
        for item in [
            "<anim:animateMotion",
            "<anim:iterate",
            r#"anim:iterate-interval="PT0.118S""#,
            r#"smil:repeatCount="3.25""#,
            r#"presentation:node-type="interactive-sequence""#,
            r#"smil:accelerate="0.125""#,
        ] {
            assert!(xml.contains(item));
        }
        roundtrip(parts)?;
    }
    Ok(())
}

#[test]
fn explicit_level_targets_reject_unsafe_serialization_and_keep_original_animations() -> Result<()> {
    for version in VERSIONS {
        let parts = sample(FileFormat::Odp(version), |id, _| {
            vec![EffectNode::new(id, Effect::FadeIn)]
        })?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let old = doc.snapshot()?;
        let page = old.model().slides()[0];
        let edited = doc.edit(old.version(), |tx| {
            let mut value = tx.model().slide_animations(page)?[0].clone();
            value.build = Build::ListLevel(0);
            tx.replace_animation(page, 0, value)
        })?;
        assert!(matches!(pkg.encode(&edited), Err(Error::Unrepresentable)));
        let saved = Parts::read(&pkg.encode(&old)?)?;
        assert_eq!(saved.text(CONTENT)?, parts.text(CONTENT)?);
    }
    Ok(())
}

#[test]
fn changing_paragraph_text_preserves_the_trigger_id_and_other_attributes_stay_protected()
-> Result<()> {
    use eoc_model::EditTarget;
    for version in VERSIONS {
        let mut parts = sample(FileFormat::Odp(version), |text, _| {
            let mut event = EffectNode::new(text, Effect::Appear);
            event.build = Build::Paragraph(1);
            vec![event]
        })?;
        let source = parts.text(CONTENT)?;
        let xml = parse(source)?;
        let p = xml
            .descendants()
            .find(|n| n.has_tag_name((odf::TEXT, "p")) && n.text() == Some("形式"))
            .unwrap();
        let anchor = key(p)?.unwrap();
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let state = doc.snapshot()?;
        let id = state.model().order()[0];
        let edited = doc.edit(state.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(4..10, "形势")])
        })?;
        let bytes = pkg.encode(&edited)?;
        let saved = Parts::read(&bytes)?;
        let out = parse(saved.text(CONTENT)?)?;
        let target = out
            .descendants()
            .find(|n| n.attribute((XML, "id")) == Some(anchor))
            .unwrap();
        assert!(target.has_tag_name((odf::TEXT, "p")));
        assert_eq!(target.text(), Some("形势"));
        assert!(
            out.descendants()
                .any(|n| n.attribute((SMIL, "targetElement")) == Some(anchor))
        );
        let (_, reopened) = Package::open(&bytes)?;
        let result = reopened.snapshot()?;
        let m = result.model();
        assert_eq!(m.effective_box(m.order()[0])?.text(), "EOC\n形势");
        let [item] = m.slide_animations(m.slides()[0])? else {
            panic!()
        };
        assert_eq!(
            (item.target, item.build),
            (m.order()[0], Build::Paragraph(1))
        );
        let mut foreign = source.to_owned();
        foreign.insert_str(
            p.range().start + "<text:p".len(),
            r#" xmlns:u="urn:1" u:id="2""#,
        );
        parts.set(CONTENT, foreign.clone())?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let snapshot = doc.snapshot()?;
        let key = snapshot.model().order()[0];
        assert!(
            doc.edit(snapshot.version(), |tx| tx
                .replace_utf8(EditTarget::Object(key), &[(4..10, "形势")]))
                .is_err()
        );
        assert_eq!(
            Parts::read(&pkg.encode(&snapshot)?)?.text(CONTENT)?,
            foreign
        );
    }
    Ok(())
}

#[test]
fn paragraphs_are_found_by_either_name_and_written_with_the_one_that_powerpoint_reads() -> Result<()>
{
    for version in VERSIONS {
        let mut parts = sample(FileFormat::Odp(version), |text, _| {
            let mut event = EffectNode::new(text, Effect::Appear);
            event.build = Build::Paragraph(1);
            vec![event]
        })?;
        let source = parts.text(CONTENT)?.to_owned();
        let xml = parse(&source)?;
        let p = xml
            .descendants()
            .find(|n| n.has_tag_name((odf::TEXT, "p")) && n.text() == Some("形式"))
            .ok_or(Error::InvalidXml)?;
        let [new, older] = [XML, odf::TEXT].map(|ns| p.attribute_node((ns, "id")));
        let (new, older) = new.zip(older).ok_or(Error::InvalidXml)?;
        assert_eq!(new.value(), older.value());
        for left_out in [new.range(), older.range()] {
            let mut single = source.clone();
            single.replace_range(left_out, "");
            parts.set(CONTENT, single)?;
            let (_, doc) = Package::open(&parts.encode()?)?;
            let state = doc.snapshot()?;
            let model = state.model();
            let [item] = model.slide_animations(model.slides()[0])? else {
                return Err(Error::InvalidPackage);
            };
            assert_eq!(item.build, Build::Paragraph(1));
        }
    }
    Ok(())
}

#[test]
fn unknown_preset_and_page_transition_remain_separate_when_an_effect_changes() -> Result<()> {
    for version in VERSIONS {
        let mut parts = sample(FileFormat::Odp(version), |text, _| {
            vec![EffectNode::new(text, Effect::FadeIn)]
        })?;
        let source = parts.text(CONTENT)?;
        let doc = parse(source)?;
        let frame = doc
            .descendants()
            .find(|n| n.has_tag_name((DRAW, "frame")))
            .unwrap();
        let id = key(frame)?.unwrap();
        let unknown = format!(
            r#"<anim:par presentation:node-type="on-click" presentation:preset-class="entrance" presentation:preset-id="EOC1" smil:begin="0s"><anim:animateColor smil:targetElement="{id}" smil:dur="0.75s" smil:attributeName="fillColor"/></anim:par>"#
        );
        let other = format!(r#"<anim:par smil:begin="next">{unknown}</anim:par>"#);
        let page_filter = format!(
            r#"<anim:transitionFilter xmlns:anim="{ANIM}" xmlns:smil="{SMIL}" smil:dur="0.4s" smil:type="fade"/>"#
        );
        let original = source
            .replace("</anim:seq>", &format!("{other}</anim:seq>"))
            .replace("</draw:page>", &format!("{page_filter}</draw:page>"));
        parts.set(CONTENT, original.clone())?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let state = doc.snapshot()?;
        let model = state.model();
        let page = model.slides()[0];
        assert_eq!(
            model.slide_animations(page)?,
            [EffectNode::new(model.order()[0], Effect::FadeIn)]
        );
        assert!(model.diagnostics().any(|d|d.kind==eoc_model::DiagnosticKind::UnsupportedObject && d.source_slide==Some(page)
            && matches!(&d.location,eoc_model::Location::Source{part,bytes,object:None} if part.as_ref()==CONTENT && original[bytes.clone()]==unknown)
            && d.effect.as_deref()==Some("EOC1")));
        let mut expected =
            EffectNode::new(model.order()[0], Effect::Path("M 0 0 l 0.2 0.4 E".into()));
        expected.delay_ms = 250;
        let next = doc.edit(state.version(), |tx| {
            tx.replace_animation(page, 0, expected.clone())
        })?;
        let bytes = pkg.encode(&next)?;
        let out = Parts::read(&bytes)?;
        let xml = out.text(CONTENT)?;
        assert!(xml.contains(&unknown) && xml.contains(&page_filter));
        assert!(xml.contains(r#"svg:path="M 0 0 l 0.2 0.4""#));
        let (_, saved) = Package::open(&bytes)?;
        let current = saved.snapshot()?;
        let model = current.model();
        expected.effect = Effect::Path("M 0 0 l 0.2 0.4".into());
        expected.target = model.order()[0];
        assert_eq!(model.slide_animations(model.slides()[0])?, [expected]);
    }
    Ok(())
}

#[test]
fn media_markers_keep_their_names_when_copied_and_unknown_names_remain_opaque() -> Result<()> {
    use crate::slides::media::tests::{poster_drawing, video};
    use eoc_model::{Drawing, Shape};
    for version in VERSIONS {
        let (pkg, doc) = Package::create(FileFormat::Odp(version))?;
        let state = doc.snapshot()?;
        let page = state.model().slides()[0];
        let mut media = video();
        media.bookmarks[0].name = "A&B.2+3".into();
        let drawing = poster_drawing()?;
        let start = doc.edit(state.version(), |tx| {
            let clip = tx.insert_slide_media(page, drawing, media.clone())?;
            let shape = tx.insert_on_slide(
                page,
                Drawing {
                    left_emu: 1_820_000,
                    top_emu: 180_000,
                    width_emu: 720_000,
                    height_emu: 360_000,
                    shape: Shape::Rectangle,
                },
            )?;
            let mut first = EffectNode::new(shape, Effect::Appear);
            first.start = Start::Bookmark {
                media: clip,
                name: media.bookmarks[0].name.clone(),
            };
            first.delay_ms = 130;
            let mut second = EffectNode::new(shape, Effect::FadeOut);
            second.start = Start::AfterPrevious;
            tx.set_slide_animations(page, vec![first, second])
        })?;
        let bytes = pkg.encode(&start)?;
        let mut original = Parts::read(&bytes)?;
        let xml = original.text(CONTENT)?;
        assert!(xml.contains(".marker(A&amp;B.2+3)"));
        let (pkg, doc) = Package::open(&bytes)?;
        let state = doc.snapshot()?;
        let page = state.model().slides()[0];
        let copy = doc.edit(state.version(), |tx| tx.duplicate_slide(page).map(|_| ()))?;
        let saved = pkg.encode(&copy)?;
        let parts = Parts::read(&saved)?;
        let source = parts.text(CONTENT)?;
        let content = parse(source)?;
        let mut keys = BTreeSet::new();
        for page in content
            .descendants()
            .filter(|n| n.has_tag_name((DRAW, "page")))
        {
            let clip = page
                .descendants()
                .find(|n| n.has_tag_name((DRAW, "frame")))
                .unwrap();
            let id = key(clip)?.unwrap();
            assert!(keys.insert(id));
            assert!(source[page.range()].contains(&format!("{id}.marker(A&amp;B.2+3)")));
        }
        assert_eq!(keys.len(), 2);
        let (saved_pkg, doc) = Package::open(&saved)?;
        let reopened = doc.snapshot()?;
        let m = reopened.model();
        let pages = m.page_objects()?;
        for &page in m.slides() {
            let &[clip, target] = pages[&page].as_slice() else {
                panic!()
            };
            assert_eq!(m.slide_media(clip)?, Some(&media));
            let [a, b] = m.slide_animations(page)? else {
                panic!()
            };
            assert_eq!(
                a.start,
                Start::Bookmark {
                    media: clip,
                    name: media.bookmarks[0].name.clone()
                }
            );
            assert_eq!(a.delay_ms, 130);
            assert_eq!((a.target, b.target), (target, target));
            assert_eq!(b.start, Start::AfterPrevious);
        }
        let second = m.slides()[1];
        let clip = pages[&second][0];
        let mut renamed = media.clone();
        renamed.bookmarks[0].name = "1.25".into();
        let mut trigger = m.slide_animations(second)?[0].clone();
        trigger.start = Start::Bookmark {
            media: clip,
            name: "1.25".into(),
        };
        let changed = doc.edit(reopened.version(), |tx| {
            tx.set_slide_media(clip, Some(renamed))?;
            tx.replace_animation(second, 0, trigger)
        })?;
        let bytes = saved_pkg.encode(&changed)?;
        let out = Parts::read(&bytes)?;
        let sheet = out.text(CONTENT)?;
        assert_eq!(sheet.matches(".marker(A&amp;B.2+3)").count(), 1);
        assert_eq!(sheet.matches(".marker(1.25)").count(), 1);
        let (_, doc) = Package::open(&bytes)?;
        let current = doc.snapshot()?;
        let page = current.model().slides()[1];
        let [item, _] = current.model().slide_animations(page)? else {
            panic!()
        };
        assert_eq!(
            item.start,
            Start::Bookmark {
                media: current.model().page_objects()?[&page][0],
                name: "1.25".into()
            }
        );
        let unbound = xml.replace(".marker(A&amp;B.2+3)", ".marker(0)");
        original.set(CONTENT, unbound.clone())?;
        let (pkg, doc) = Package::open(&original.encode()?)?;
        let current = doc.snapshot()?;
        let m = current.model();
        let page = m.slides()[0];
        assert!(m.slide_animations(page)?.is_empty());
        assert!(
            m.diagnostics()
                .any(|d| d.kind == eoc_model::DiagnosticKind::UnsupportedObject
                    && d.source_slide == Some(page))
        );
        assert_eq!(Parts::read(&pkg.encode(&current)?)?.text(CONTENT)?, unbound);
    }
    Ok(())
}

#[test]
fn native_blocks_entry_and_next_click_conditions_follow_the_stored_begins() -> Result<()> {
    for version in VERSIONS {
        let mut parts = sample(FileFormat::Odp(version), |text, shape| {
            vec![
                EffectNode::new(text, Effect::FadeIn),
                EffectNode::new(shape, Effect::FadeIn),
            ]
        })?;
        let source = parts.text(CONTENT)?;
        let doc = parse(source)?;
        let page = doc
            .descendants()
            .find(|n| n.has_tag_name((DRAW, "page")))
            .unwrap();
        let ids = page
            .children()
            .filter_map(|n| n.attribute((XML, "id")))
            .collect::<Vec<_>>();
        let &[text, shape] = ids.as_slice() else {
            panic!()
        };
        let old = page
            .children()
            .find(|n| n.has_tag_name((ANIM, "par")))
            .unwrap();
        let fade = |id: &str, role: &str, begin: &str, extra: &str| {
            format!(
                r#"<anim:par smil:begin="{begin}" smil:fill="hold" presentation:node-type="{role}" presentation:preset-class="entrance" presentation:preset-id="ooo-entrance-fade-in"{extra}><anim:set smil:begin="0s" smil:dur="0.001s" smil:fill="hold" smil:targetElement="{id}" smil:attributeName="visibility" smil:to="visible"/><anim:transitionFilter smil:dur="0.5s" smil:targetElement="{id}" smil:type="fade" smil:subtype="crossfade"/></anim:par>"#
            )
        };
        let tree = format!(
            r#"<anim:par xmlns:anim="{ANIM}" xmlns:smil="{SMIL}" xmlns:presentation="{PRESENTATION}" smil:begin="page.begin" smil:dur="indefinite" smil:restart="never" presentation:node-type="timing-root"><anim:seq xml:id="main" smil:dur="indefinite" presentation:node-type="main-sequence"><anim:par smil:begin="indefinite;main.begin"><anim:par smil:begin="0s">{}{}</anim:par><anim:par smil:begin="1.7s">{}</anim:par></anim:par><anim:par smil:begin="next"><anim:par smil:begin="0s">{}</anim:par></anim:par></anim:seq></anim:par>"#,
            fade(text, "with-previous", "1s", ""),
            fade(shape, "with-previous", "0.2s", ""),
            fade(text, "after-previous", "0s", ""),
            fade(
                shape,
                "on-click",
                "0s",
                r#" smil:repeatCount="indefinite" smil:end="next""#
            ),
        );
        let native = format!(
            "{}{tree}{}",
            &source[..old.range().start],
            &source[old.range().end..]
        );
        parts.set(CONTENT, native.clone())?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let state = doc.snapshot()?;
        let model = state.model();
        let &[text, shape] = model.order() else {
            panic!()
        };
        let node = |target, start, delay_ms| EffectNode {
            start,
            delay_ms,
            ..EffectNode::new(target, Effect::FadeIn)
        };
        let mut expected = vec![
            node(text, Start::WithPrevious, 1000),
            node(shape, Start::WithBlock, 200),
            node(text, Start::AfterPrevious, 1000),
            node(shape, Start::Click, 0),
        ];
        expected[3].repeat = None;
        expected[3].stop_on_click = true;
        let page = model.slides()[0];
        assert_eq!(model.slide_animations(page)?, expected);
        assert_eq!(Parts::read(&pkg.encode(&state)?)?.text(CONTENT)?, native);
        expected[1].duration_ms = 900;
        let edited = doc.edit(state.version(), |tx| {
            tx.replace_animation(page, 1, expected[1].clone())
        })?;
        let (_, doc) = Package::open(&pkg.encode(&edited)?)?;
        let saved = doc.snapshot()?;
        let model = saved.model();
        let ids = [text, shape]
            .into_iter()
            .zip(model.order().iter().copied())
            .collect();
        for item in &mut expected {
            *item = item.rebound(&ids)?;
        }
        assert_eq!(model.slide_animations(model.slides()[0])?, expected);
    }
    Ok(())
}

#[test]
fn restart_and_later_steps_follow_the_file() -> Result<()> {
    use Restart::*;
    let format = FileFormat::Odp(OdfVersion::V1_4);
    let steps = |text, shape| {
        let on = |effect, branch| EffectNode {
            start: Start::Object(shape),
            branch,
            ..EffectNode::new(text, effect)
        };
        vec![
            on(Effect::FadeIn, Branch::Standard),
            on(Effect::Blink, Branch::Continued),
        ]
    };
    let mut parts = sample(format, steps)?;
    let source = parts.text(CONTENT)?.to_owned();
    const RULE: &str = r#" smil:restart="whenNotActive""#;
    assert_eq!(source.matches(RULE).count(), 1);
    assert_eq!(source.matches(r#""interactive-sequence""#).count(), 1);
    let custom = |restart, start: &Start| start.branch(restart, start.usual_next());
    for (stated, restart) in [
        (RULE, WhenNotActive),
        ("", Always),
        (r#" smil:restart="never""#, Never),
        (r#" smil:restartDefault="never""#, Never),
        (
            r#" smil:restart="default" smil:restartDefault="whenNotActive""#,
            WhenNotActive,
        ),
    ] {
        let native = source.replace(RULE, stated);
        parts.set(CONTENT, native.clone())?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let state = doc.snapshot()?;
        let model = state.model();
        let (page, order) = (model.slides()[0], model.order());
        let mut expected = steps(order[0], order[1]);
        expected[0].branch = custom(restart, &expected[0].start);
        assert_eq!(model.slide_animations(page)?, expected, "{stated}");
        assert_eq!(Parts::read(&pkg.encode(&state)?)?.text(CONTENT)?, native);
        expected[1].duration_ms = 900;
        let edited = doc.edit(state.version(), |tx| {
            tx.replace_animation(page, 1, expected[1].clone())
        })?;
        let (_, doc) = Package::open(&pkg.encode(&edited)?)?;
        let saved = doc.snapshot()?;
        let items = saved.model().slide_animations(saved.model().slides()[0])?;
        assert_eq!(items[0].branch, expected[0].branch);
        assert_eq!(
            (items[1].branch, items[1].duration_ms),
            (Branch::Continued, 900)
        );
    }
    // ODF cannot say that a running step plays on, so the file is not written differently.
    let refused = sample(format, |text, shape| {
        let mut items = steps(text, shape);
        items[0].branch = Branch::Custom {
            restart: WhenNotActive,
            next: eoc_model::AnimationNext::Keep,
        };
        items
    });
    assert!(refused.is_err());
    Ok(())
}
