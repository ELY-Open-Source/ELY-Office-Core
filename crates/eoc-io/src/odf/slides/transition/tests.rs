use super::*;
use crate::{FileFormat, OdfVersion, Package};

pub(crate) const VERSIONS: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];

fn values(model: &Model) -> Result<Vec<SlideTransition>> {
    model
        .slides()
        .iter()
        .map(|&id| Ok(*model.slide_transition(id)?))
        .collect()
}

#[test]
fn presets_with_and_without_clocks_roundtrip_in_batches_and_one_undo_restores_every_page()
-> Result<()> {
    for version in VERSIONS {
        let (package, doc) = Package::create(FileFormat::Odp(version))?;
        let start = doc.snapshot()?;
        let first = start.model().slides()[0];
        let changed = doc.edit(start.version(), |tx| {
            for (i, effect) in TransitionEffect::PRESETS.into_iter().enumerate() {
                let id = if i == 0 { first } else { tx.insert_slide(i)? };
                tx.set_slide_transition(
                    id,
                    SlideTransition {
                        effect,
                        duration_ms: (i % 2 == 1).then(|| (i as u32 - 1) * 123),
                        speed: Some(TransitionSpeed::Fast),
                        advance_click: Some(true),
                        advance_after_ms: (i != 1).then_some(i as u32 * 1001),
                    },
                )?;
            }
            Ok(())
        })?;
        let bytes = package.encode(&changed)?;
        let parts = Parts::read(&bytes)?;
        let xml = parts.text(CONTENT)?;
        for fragment in [
            r#"smil:type="pushWipe""#,
            r#"smil:subtype="fromBottom""#,
            r#"smil:dur="0ms""#,
            r#"presentation:duration="PT0.000S""#,
            r#"presentation:transition-on-click="enabled""#,
        ] {
            assert!(xml.contains(fragment), "{fragment}");
        }
        let (mut package, doc) = Package::open_first_bytes(&bytes, 2)?;
        assert_eq!(
            values(doc.snapshot()?.model())?,
            &values(changed.model())?[..2]
        );
        while let Some(batch) = package.prepare_load(3)? {
            package.publish_load(&doc, batch)?;
        }
        let original = doc.snapshot()?;
        assert_eq!(values(original.model())?, values(changed.model())?);
        let all = SlideTransition {
            effect: TransitionEffect::PushUp,
            duration_ms: Some(535),
            speed: Some(TransitionSpeed::Slow),
            advance_click: Some(false),
            advance_after_ms: Some(0),
        };
        let applied = doc.edit(original.version(), |tx| tx.set_all_slide_transitions(all))?;
        let (_, reopened) = Package::open(&package.encode(&applied)?)?;
        assert_eq!(values(reopened.snapshot()?.model())?, vec![all; 10]);
        let undo = doc.undo(applied.version())?;
        assert_eq!(undo.content_id(), original.content_id());
        assert_eq!(Parts::read(&package.encode(&undo)?)?.text(CONTENT)?, xml);
    }
    Ok(())
}

fn pair(version: OdfVersion, style: &str, payload: &str) -> Result<Parts> {
    let mut parts = odf::blank(DocumentApp::Show, version)?;
    let styles = format!(
        r#"<office:automatic-styles xmlns:s="{STYLE}" xmlns:p="{PRESENTATION}" xmlns:m="{SMIL}" xmlns:u="urn:1"><s:style s:name="T1" s:family="drawing-page"><s:drawing-page-properties u:k="7" {style}/></s:style></office:automatic-styles><office:body>"#
    );
    let pages = format!(
        r#"<draw:page draw:name="1" draw:style-name="T1" draw:master-page-name="Default">{payload}</draw:page><draw:page draw:name="2" draw:style-name="T1" draw:master-page-name="Default"/>"#
    );
    let content = parts
        .text(CONTENT)?
        .replace("<office:body>", &styles)
        .replace(super::super::blank(), &pages);
    parts.set(CONTENT, content)?;
    Ok(parts)
}

#[test]
fn shared_page_style_is_cloned_and_object_filters_do_not_turn_into_slide_effects() -> Result<()> {
    let style = r#"p:visibility="hidden" m:type="pushWipe" m:subtype="fromRight" p:transition-speed="medium" p:transition-type="semi-automatic" p:duration="PT1M2.345S""#;
    let payload = format!(
        r#"<a:par xmlns:a="{ANIM}" xmlns:m="{SMIL}" xmlns:p="{PRESENTATION}" p:node-type="timing-root"><a:transitionFilter m:targetElement="shape1" m:type="fade" m:dur="2s"/></a:par>"#
    );
    for version in VERSIONS {
        let parts = pair(version, style, &payload)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let original = SlideTransition {
            effect: TransitionEffect::PushLeft,
            duration_ms: None,
            speed: Some(TransitionSpeed::Medium),
            advance_click: None,
            advance_after_ms: Some(62_345),
        };
        assert_eq!(values(start.model())?, [original; 2]);
        let next = SlideTransition {
            effect: TransitionEffect::CoverLeft,
            advance_after_ms: Some(0),
            speed: Some(TransitionSpeed::Fast),
            ..original
        };
        let edited = doc.edit(start.version(), |tx| {
            tx.set_slide_transition(start.model().slides()[0], next)
        })?;
        let bytes = package.encode(&edited)?;
        let out = Parts::read(&bytes)?;
        let xml = out.text(CONTENT)?;
        assert!(xml.contains(&payload));
        assert!(xml.contains(style));
        for item in [
            r#"u:k="7""#,
            r#"p:visibility="hidden""#,
            r#"p:transition-type="semi-automatic""#,
        ] {
            assert_eq!(xml.matches(item).count(), 2);
        }
        let (_, loaded) = Package::open(&bytes)?;
        assert_eq!(values(loaded.snapshot()?.model())?, [next, original]);
    }
    Ok(())
}

pub(crate) fn unknown(version: OdfVersion) -> Result<(Parts, String)> {
    let payload = format!(
        r#"<a:transitionFilter xmlns:a="{ANIM}" xmlns:m="{SMIL}" m:type="clockWipe" m:subtype="clockwiseThree" m:dur="00:00:01.250"/>"#
    );
    Ok((pair(version, "", &payload)?, payload))
}

#[test]
fn unknown_filter_remains_on_its_original_slide_and_mixed_click_policies_never_change_the_deck()
-> Result<()> {
    for version in VERSIONS {
        let (parts, payload) = unknown(version)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let first = start.model().slides()[0];
        let last = start.model().slides()[1];
        let unknown = SlideTransition {
            effect: TransitionEffect::Unknown,
            duration_ms: Some(1250),
            ..Default::default()
        };
        assert_eq!(
            values(start.model())?,
            [unknown, SlideTransition::default()]
        );
        assert!(start.model().diagnostics().any(|d|d.source_slide==Some(first)
            && d.kind==DiagnosticKind::UnknownLayoutOption
            && matches!(&d.location,Location::Source{part,bytes,..} if part.as_ref()==CONTENT && &parts.text(CONTENT).unwrap()[bytes.clone()]==payload.as_str())));
        let target = SlideTransition {
            effect: TransitionEffect::FadeThroughBlack,
            advance_after_ms: Some(0),
            ..Default::default()
        };
        let changed = doc.edit(start.version(), |tx| tx.set_slide_transition(last, target))?;
        let bytes = package.encode(&changed)?;
        assert!(Parts::read(&bytes)?.text(CONTENT)?.contains(&payload));
        let (_, loaded) = Package::open(&bytes)?;
        assert_eq!(values(loaded.snapshot()?.model())?, [unknown, target]);
        let mixed = doc.edit(changed.version(), |tx| {
            tx.set_slide_transition(
                last,
                SlideTransition {
                    advance_click: Some(false),
                    ..target
                },
            )
        })?;
        assert!(matches!(
            package.encode(&mixed),
            Err(Error::Unrepresentable)
        ));
        assert_eq!(doc.snapshot()?.version(), mixed.version());
        assert_eq!(package.part(CONTENT)?, parts.bytes(CONTENT)?);
        let undo = doc.undo(mixed.version())?;
        assert_eq!(undo.content_id(), changed.content_id());
        assert_eq!(values(undo.model())?, [unknown, target]);
    }
    Ok(())
}

#[test]
fn smil_overrides_legacy_mode_and_replacing_it_does_not_reactivate_dormant_timing() -> Result<()> {
    for (attributes, expected, effect, duration_ms) in [
        (
            r#"m:type="fade" m:subtype="crossfade" p:transition-type="manual" p:duration="PT2.5S""#,
            Some(2500),
            TransitionEffect::Dissolve,
            Some(125),
        ),
        (
            r#"p:transition-style="dissolve" p:transition-type="manual" p:duration="PT2.5S""#,
            None,
            TransitionEffect::PushUp,
            None,
        ),
    ] {
        let parts = pair(OdfVersion::V1_4, attributes, "")?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let first = start.model().slides()[0];
        let original = *start.model().slide_transition(first)?;
        assert_eq!(original.advance_after_ms, expected);
        let next = SlideTransition {
            effect,
            duration_ms,
            ..original
        };
        let changed = doc.edit(start.version(), |tx| tx.set_slide_transition(first, next))?;
        let (_, opened) = Package::open(&package.encode(&changed)?)?;
        assert_eq!(values(opened.snapshot()?.model())?, [next, original]);
    }
    Ok(())
}

#[test]
fn smil_time_and_presentation_duration_do_not_share_units() {
    assert_eq!(clock("00:01:02.250"), Some(62_250));
    assert_eq!(clock("1.25"), Some(1250));
    assert_eq!(clock("0.005min"), Some(300));
    for invalid in ["01:60:00", "00:00:00.5min", "00:+1:01", "00:00:60"] {
        assert_eq!(clock(invalid), None);
    }
    assert_eq!(duration("P1DT1H2M3.456S"), Some(90_123_456));
    assert_eq!(duration("PT0S"), Some(0));
    for invalid in [
        "P",
        "P1Y",
        "PT",
        "-PT1S",
        "P1M",
        "PT+1H",
        "PT0.0001S",
        "P50D",
    ] {
        assert_eq!(duration(invalid), None);
    }
}
