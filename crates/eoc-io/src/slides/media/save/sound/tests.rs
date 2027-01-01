use super::*;
use crate::{FileFormat, OdfVersion, Package};
use eoc_model::{
    AnimationEffect, Drawing, Shape, SlideAnimation, SlideTransition, TransitionEffect,
};

const FORMATS: [FileFormat; 6] = [
    FileFormat::Pptx(Conformance::Strict),
    FileFormat::Pptx(Conformance::Transitional),
    FileFormat::Odp(OdfVersion::V1_2),
    FileFormat::Odp(OdfVersion::V1_3),
    FileFormat::Odp(OdfVersion::V1_4),
    FileFormat::Odp(OdfVersion::V1_4Extended),
];
const WAV: &[u8] = b"RIFF\x26\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x02\0\0\0\0\0";

fn sound(name: &str, looped: bool) -> TransitionSound {
    TransitionSound::Play {
        name: name.into(),
        source: MediaSource::Embedded {
            mime: "audio/wav".into(),
            bytes: WAV.into(),
        },
        looped,
    }
}

fn sounds(model: &Model) -> Result<Vec<Option<TransitionSound>>> {
    model
        .slides()
        .iter()
        .map(|&id| Ok(model.slide_sound(id)?.cloned()))
        .collect()
}

fn deck(format: FileFormat) -> Result<(Package, eoc_model::Snapshot)> {
    let (package, doc) = Package::create(format)?;
    let start = doc.snapshot()?;
    let first = start.model().slides()[0];
    let next = doc.edit(start.version(), |tx| {
        let target = tx.insert_on_slide(
            first,
            Drawing {
                left_emu: 360_000,
                top_emu: 360_000,
                width_emu: 1_440_000,
                height_emu: 720_000,
                shape: Shape::Rectangle,
            },
        )?;
        tx.set_slide_animations(
            first,
            vec![SlideAnimation::new(target, AnimationEffect::FadeIn)],
        )?;
        tx.set_slide_transition(
            first,
            SlideTransition {
                effect: TransitionEffect::PushUp,
                duration_ms: Some(750),
                ..Default::default()
            },
        )?;
        tx.set_slide_sound(first, Some(sound("EOC.wav", true)))?;
        for (index, value) in [
            Some(sound("EOC.wav", false)),
            Some(TransitionSound::Stop),
            None,
        ]
        .into_iter()
        .enumerate()
        {
            let page = tx.insert_slide(index + 1)?;
            tx.set_slide_sound(page, value)?;
        }
        Ok(())
    })?;
    Ok((package, next))
}

fn wavs(parts: &Parts) -> usize {
    parts.names().filter(|name| name.ends_with(".wav")).count()
}

#[test]
fn transition_sounds_round_trip_share_their_file_and_leave_effects_alone() -> Result<()> {
    for format in FORMATS {
        let (package, state) = deck(format)?;
        let bytes = package.encode(&state)?;
        assert_eq!(wavs(&Parts::read(&bytes)?), 1, "{format:?}");
        let (package, doc) = Package::open(&bytes)?;
        let opened = doc.snapshot()?;
        assert_eq!(
            sounds(opened.model())?,
            sounds(state.model())?,
            "{format:?}"
        );
        let ids = opened.model().slides().to_vec();
        assert_eq!(opened.model().slide_animations(ids[0])?.len(), 1);
        assert_eq!(
            opened.model().slide_transition(ids[0])?.effect,
            TransitionEffect::PushUp
        );
        let same = Parts::read(&package.encode(&opened)?)?;
        assert_eq!(same.names().count(), Parts::read(&bytes)?.names().count());
        let changed = doc.edit(opened.version(), |tx| {
            tx.set_slide_sound(ids[0], None)?;
            tx.set_slide_sound(ids[1], Some(TransitionSound::Stop))?;
            tx.set_slide_sound(ids[2], Some(sound("ABC.wav", true)))?;
            tx.duplicate_slide(ids[2]).map(|_| ())
        })?;
        let saved = package.encode(&changed)?;
        let again = Package::open(&saved)?.1.snapshot()?;
        assert_eq!(
            sounds(again.model())?,
            sounds(changed.model())?,
            "{format:?}"
        );
        assert_eq!(
            again.model().slide_transition(again.model().slides()[0])?,
            opened.model().slide_transition(ids[0])?
        );
        assert_eq!(
            again
                .model()
                .slide_animations(again.model().slides()[0])?
                .len(),
            1
        );
        let undone = doc.undo(changed.version())?;
        assert_eq!(sounds(undone.model())?, sounds(state.model())?);
    }
    Ok(())
}

#[test]
fn conversion_keeps_loops_stops_and_names_in_both_directions() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let (package, state) = deck(FileFormat::Pptx(class))?;
        let (package, doc) = Package::open(&package.encode(&state)?)?;
        let start = doc.snapshot()?;
        for version in [OdfVersion::V1_2, OdfVersion::V1_4Extended] {
            let raw = package
                .plan_conversion(&start, FileFormat::Odp(version))?
                .encode_confirmed()?;
            let (middle, doc) = Package::open(&raw)?;
            let odp = doc.snapshot()?;
            assert_eq!(sounds(odp.model())?, sounds(state.model())?);
            let back = middle
                .plan_conversion(&odp, FileFormat::Pptx(class))?
                .encode_confirmed()?;
            let last = Package::open(&back)?.1.snapshot()?;
            assert_eq!(sounds(last.model())?, sounds(state.model())?);
        }
    }
    Ok(())
}

#[test]
fn a_lost_sound_file_is_reported_on_its_slide_and_can_be_replaced() -> Result<()> {
    for format in FORMATS {
        let (package, state) = deck(format)?;
        let mut parts = Parts::read(&package.encode(&state)?)?;
        let path = parts
            .names()
            .find(|name| name.ends_with(".wav"))
            .ok_or(Error::InvalidPackage)?
            .to_owned();
        parts.remove(&path)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let model = start.model();
        let ids = model.slides().to_vec();
        for (index, &id) in ids.iter().enumerate() {
            let reported = model
                .diagnostics()
                .any(|d| d.kind == DiagnosticKind::BrokenLink && d.source_slide == Some(id));
            assert_eq!(reported, index < 2, "{format:?} {index}");
        }
        assert!(matches!(
            model.slide_sound(ids[0])?,
            Some(TransitionSound::Play {
                source: MediaSource::Missing(_),
                looped: true,
                ..
            })
        ));
        let fixed = doc.edit(start.version(), |tx| {
            tx.set_slide_sound(ids[0], Some(sound("ABC.wav", true)))?;
            tx.set_slide_sound(ids[1], None)
        })?;
        let again = Package::open(&package.encode(&fixed)?)?.1.snapshot()?;
        assert_eq!(sounds(again.model())?, sounds(fixed.model())?, "{format:?}");
    }
    Ok(())
}

#[test]
fn odf_style_sounds_are_read_and_only_the_edited_page_leaves_the_shared_style() -> Result<()> {
    use crate::odf::{CONTENT, INDEX};
    let format = FileFormat::Odp(OdfVersion::V1_4);
    let (package, doc) = Package::create(format)?;
    let start = doc.snapshot()?;
    let two = doc.edit(start.version(), |tx| {
        tx.set_slide_transition(
            start.model().slides()[0],
            SlideTransition {
                effect: TransitionEffect::Dissolve,
                ..Default::default()
            },
        )?;
        tx.duplicate_slide(start.model().slides()[0]).map(|_| ())
    })?;
    let mut parts = Parts::read(&package.encode(&two)?)?;
    let text = parts.text(CONTENT)?.to_owned();
    let doc = parse(&text)?;
    let mut edits = Edits::default();
    let mut found = 0;
    for node in doc.descendants().filter(|n| {
        n.tag_name().name() == "drawing-page-properties"
            && n.attributes().any(|a| a.name() == "type")
    }) {
        found += 1;
        edits.append(
            node,
            r#"<pr:sound xmlns:pr="urn:oasis:names:tc:opendocument:xmlns:presentation:1.0" xmlns:xl="http://www.w3.org/1999/xlink" xl:type="simple" xl:href="Media/EOC.wav"/>"#.into(),
        )?;
    }
    assert!(found > 0);
    parts.set(CONTENT, edits.apply(&text)?)?;
    let index = parse(parts.text(INDEX)?)?;
    let mut edits = Edits::default();
    edits.append(
        index.root_element(),
        r#"<manifest:file-entry manifest:full-path="Media/EOC.wav" manifest:media-type="audio/wav"/>"#.into(),
    )?;
    let index = edits.apply(index.input_text())?;
    parts.set(INDEX, index)?;
    parts.add_bytes("Media/EOC.wav", WAV.to_vec())?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let opened = doc.snapshot()?;
    let expected = Some(sound("EOC.wav", false));
    assert_eq!(
        sounds(opened.model())?,
        [expected.clone(), expected.clone()]
    );
    let changed = doc.edit(opened.version(), |tx| {
        tx.set_slide_sound(opened.model().slides()[0], None)
    })?;
    let again = Package::open(&package.encode(&changed)?)?.1.snapshot()?;
    assert_eq!(sounds(again.model())?, [None, expected]);
    for &page in again.model().slides() {
        assert_eq!(
            again.model().slide_transition(page)?.effect,
            TransitionEffect::Dissolve
        );
    }
    Ok(())
}

#[test]
fn a_stop_effect_on_the_clip_itself_is_an_effect_and_not_its_usual_control() -> Result<()> {
    let format = FileFormat::Pptx(Conformance::Transitional);
    let mut parts = Parts::read(&super::super::super::tests::fixture(format)?)?;
    const PATH: &str = "ppt/slides/slide1.xml";
    let text = parts.text(PATH)?.to_owned();
    let doc = parse(&text)?;
    let call = doc
        .descendants()
        .find(|n| n.tag_name().name() == "cmd" && n.attribute("cmd") == Some("togglePause"))
        .ok_or(Error::InvalidPackage)?;
    let value = call.attribute_node("cmd").ok_or(Error::InvalidPackage)?;
    let mut edits = Edits::default();
    edits.replace(value.range_value(), "stop".into());
    parts.set(PATH, edits.apply(&text)?)?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let state = doc.snapshot()?;
    let model = state.model();
    let clip = model.order()[0];
    let stop = model
        .slide_animations(model.slides()[0])?
        .iter()
        .find(|item| item.target == clip)
        .ok_or(Error::InvalidPackage)?;
    assert_eq!(stop.effect.media_call(), Some(eoc_model::MediaCall::Stop));
    assert_eq!(stop.start, eoc_model::AnimationStart::Object(clip));
    assert!(
        !model
            .diagnostics()
            .any(|d| d.kind == DiagnosticKind::UnsupportedObject)
    );
    let saved = Parts::read(&package.encode(&state)?)?;
    assert!(saved.text(PATH)?.contains(r#"cmd="stop""#));
    Ok(())
}
