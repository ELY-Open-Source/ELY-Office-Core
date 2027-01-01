use super::*;
use crate::{Conformance, DocumentApp, FileFormat, Input, Package};
use eoc_model::ModelError;

pub(super) const CLASSES: [Conformance; 2] = [Conformance::Strict, Conformance::Transitional];
const PATH: &str = "ppt/slides/slide1.xml";

pub(super) fn sample(class: Conformance, body: &str) -> Result<Parts> {
    let mut parts = crate::opc::blank(DocumentApp::Show, class)?;
    let source = parts
        .text(PATH)?
        .replace("</p:sld>", &format!("{body}</p:sld>"));
    parts.set(PATH, source)?;
    Ok(parts)
}

pub(super) fn values(model: &Model) -> Result<Vec<SlideTransition>> {
    model
        .slides()
        .iter()
        .map(|&id| Ok(*model.slide_transition(id)?))
        .collect()
}

#[test]
fn presets_speed_precise_durations_and_both_advance_flags_follow_reordered_and_copied_slides()
-> Result<()> {
    for class in CLASSES {
        let (package, doc) = Package::create(FileFormat::Pptx(class))?;
        let start = doc.snapshot()?;
        let first = start.model().slides()[0];
        let changed = doc.edit(start.version(), |tx| {
            for (i, effect) in TransitionEffect::PRESETS.into_iter().enumerate() {
                let id = if i == 0 { first } else { tx.insert_slide(i)? };
                tx.set_slide_transition(
                    id,
                    SlideTransition {
                        effect,
                        duration_ms: Some(i as u32 * 97),
                        speed: Some(TransitionSpeed::Medium),
                        advance_click: if i == 0 { None } else { Some(i % 2 == 0) },
                        advance_after_ms: (i != 1).then_some(i as u32 * 10),
                    },
                )?;
            }
            let last = *tx.model().slides().last().unwrap();
            let copy = tx.duplicate_slide(last)?;
            tx.move_slide(copy, 0)
        })?;
        let bytes = package.encode(&changed)?;
        let out = Parts::read(&bytes)?;
        let book = Opc::open(&out)?;
        let ordered = paths(&book)?;
        let markers = [
            "dissolve",
            "transition",
            "fade",
            "fade",
            "push",
            "push",
            "cover",
            "pull",
            "wipe",
            "split",
            "dissolve",
        ];
        for (path, marker) in ordered.iter().zip(markers) {
            assert!(out.text(path)?.contains(&format!("<p:{marker} ")));
        }
        let black = out.text(&ordered[3])?;
        assert!(black.contains(r#"p14:dur="194""#));
        assert_eq!(black.matches(r#"thruBlk="1""#).count(), 2);
        assert!(out.text(&ordered[1])?.contains(r#"advTm="0""#));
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
            duration_ms: Some(0),
            speed: Some(TransitionSpeed::Slow),
            advance_click: Some(true),
            advance_after_ms: Some(0),
        };
        let changed = doc.edit(original.version(), |tx| tx.set_all_slide_transitions(all))?;
        let saved = package.encode(&changed)?;
        let (_, loaded) = Package::open(&saved)?;
        assert_eq!(values(loaded.snapshot()?.model())?, vec![all; 11]);
        let undo = doc.undo(changed.version())?;
        assert_eq!(undo.content_id(), original.content_id());
        let restored = Parts::read(&package.encode(&undo)?)?;
        for path in ordered {
            assert_eq!(restored.text(&path)?, out.text(&path)?);
        }
    }
    Ok(())
}

#[test]
fn slideshow_edit_keeps_timing_sound_extensions_and_name_collisions() -> Result<()> {
    let timing = r#"<p:timing><p:tnLst><p:par><p:cTn id="1" dur="indefinite" nodeType="tmRoot"/></p:par></p:tnLst></p:timing>"#;
    let audio = r#"<p:sndAc><p:endSnd/></p:sndAc><p:extLst><p:ext uri="urn:1"><u:q u:k="7"/></p:ext></p:extLst>"#;
    for class in CLASSES {
        let raw = format!(
            r#"<p:transition xmlns:u="urn:1" xmlns:p14="urn:2" u:n="7" spd="fast" advClick="false" advTm="0"><p:push dir="l" u:f="1"/>{audio}</p:transition>{timing}"#
        );
        let mut parts = sample(class, &raw)?;
        let types = "[Content_Types].xml";
        let changed = parts.text(types)?.replace(
            ".presentationml.presentation.main+xml",
            ".presentationml.slideshow.main+xml",
        );
        assert!(changed.contains(".slideshow.main+xml"));
        parts.set(types, changed)?;
        let (show, view) = Package::open(&parts.encode()?)?;
        assert_eq!(show.input(), Input::Slideshow(class));
        assert!(view.is_read_only());
        let original = SlideTransition {
            effect: TransitionEffect::PushLeft,
            duration_ms: None,
            speed: Some(TransitionSpeed::Fast),
            advance_click: Some(false),
            advance_after_ms: Some(0),
        };
        assert_eq!(values(view.snapshot()?.model())?, [original]);
        let (package, doc) = show.edit_slideshow()?;
        assert_eq!(package.input(), Input::Document(FileFormat::Pptx(class)));
        let start = doc.snapshot()?;
        let next = SlideTransition {
            effect: TransitionEffect::PushUp,
            duration_ms: Some(781),
            advance_click: Some(true),
            ..original
        };
        let edited = doc.edit(start.version(), |tx| {
            tx.set_slide_transition(start.model().slides()[0], next)
        })?;
        let saved = package.encode(&edited)?;
        let output = Parts::read(&saved)?;
        let xml = output.text(PATH)?;
        for text in [
            audio,
            timing,
            r#"xmlns:p14="urn:2""#,
            r#"u:n="7""#,
            r#"u:f="1""#,
        ] {
            assert!(xml.contains(text));
        }
        let (_, opened) = Package::open(&saved)?;
        assert_eq!(values(opened.snapshot()?.model())?, [next]);
        assert_eq!(values(view.snapshot()?.model())?, [original]);
        assert_eq!(show.part(PATH)?, parts.bytes(PATH)?);
    }
    Ok(())
}

#[test]
fn unknown_alternative_retains_fallback_and_has_slide_local_diagnostics() -> Result<()> {
    for class in CLASSES {
        let raw = format!(
            r#"<mc:AlternateContent xmlns:mc="{MC}" xmlns:q="{P14}"><mc:Choice Requires="q"><p:transition spd="slow" q:dur="1.5s"><q:ripple dir="ld"/></p:transition></mc:Choice><mc:Fallback><p:transition spd="slow"><p:fade/></p:transition></mc:Fallback></mc:AlternateContent>"#
        );
        let parts = sample(class, &raw)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let page = start.model().slides()[0];
        let original = *start.model().slide_transition(page)?;
        assert_eq!(original.effect, TransitionEffect::Unknown);
        assert_eq!(original.duration_ms, Some(1500));
        assert!(start.model().diagnostics().any(|diag|diag.source_slide==Some(page)
            && diag.kind==DiagnosticKind::UnknownLayoutOption
            && matches!(&diag.location,Location::Source{part,bytes,..} if part.as_ref()==PATH && &parts.text(PATH).unwrap()[bytes.clone()]==raw.as_str())));
        let next = doc.edit(start.version(), |tx| tx.set_slide_hidden(page, true))?;
        assert!(
            Parts::read(&package.encode(&next)?)?
                .text(PATH)?
                .contains(&raw)
        );
        assert_eq!(
            doc.edit(next.version(), |tx| tx
                .set_all_slide_transitions(SlideTransition::default()))
                .err(),
            Some(ModelError::InvalidTransition)
        );
        assert_eq!(doc.snapshot()?.version(), next.version());
        let updated = SlideTransition {
            advance_after_ms: Some(421),
            ..original
        };
        let changed = doc.edit(next.version(), |tx| tx.set_slide_transition(page, updated))?;
        let saved = package.encode(&changed)?;
        let out = Parts::read(&saved)?;
        let xml = out.text(PATH)?;
        assert_eq!(xml.matches(r#"advTm="421""#).count(), 2);
        assert!(xml.contains(r#"<q:ripple dir="ld"/>"#) && xml.contains("<p:fade/>"));
        let (_, loaded) = Package::open(&saved)?;
        assert_eq!(values(loaded.snapshot()?.model())?, [updated]);
    }
    Ok(())
}

#[test]
fn the_time_offset_grammar_never_rounds_a_partial_millisecond() {
    for (text, want) in [
        ("0", 0),
        ("4294967295ms", u32::MAX),
        ("1.200s", 1200),
        ("0.05min", 3000),
        ("0.125h", 450000),
        ("3000µs", 3),
        ("2000000ns", 2),
    ] {
        assert_eq!(time_ms(text, "ms"), Some(want));
    }
    for text in [
        "",
        "1.",
        "1.1ms",
        "-1",
        "100µs",
        "1.s",
        "4294967296",
        "1e3",
        "1.0.1s",
    ] {
        assert_eq!(time_ms(text, "ms"), None);
    }
}

/// Every element that PowerPoint 16.0.20625 writes for its older transitions.
#[test]
fn transitions_of_powerpoint_are_read_by_their_defaults_and_written_again() -> Result<()> {
    use AnimationDirection::*;
    use PageMove::*;
    use TransitionEffect::{CutThroughBlack, Dissolve, FadeSmoothly, FadeThroughBlack, Move};
    let shape = TransitionEffect::Reveal;
    let split = |vertical, out| shape(RevealPattern::Barn { vertical, out });
    let known = [
        ("<p:cut/>", TransitionEffect::None),
        (r#"<p:cut thruBlk="1"/>"#, CutThroughBlack),
        ("<p:fade/>", FadeSmoothly),
        (r#"<p:fade thruBlk="1"/>"#, FadeThroughBlack),
        ("<p:dissolve/>", Dissolve),
        ("<p:push/>", TransitionEffect::PushLeft),
        (r#"<p:push dir="u"/>"#, TransitionEffect::PushUp),
        (r#"<p:push dir="r"/>"#, Move(Push, Right)),
        (r#"<p:push dir="d"/>"#, Move(Push, Down)),
        ("<p:cover/>", TransitionEffect::CoverLeft),
        (r#"<p:cover dir="u"/>"#, Move(Cover, Up)),
        (r#"<p:cover dir="rd"/>"#, Move(Cover, DownRight)),
        ("<p:pull/>", TransitionEffect::UncoverLeft),
        (r#"<p:pull dir="ld"/>"#, Move(Uncover, DownLeft)),
        ("<p:wipe/>", shape(RevealPattern::Wipe(Right))),
        (r#"<p:wipe dir="u"/>"#, shape(RevealPattern::Wipe(Down))),
        (r#"<p:wipe dir="r"/>"#, TransitionEffect::WipeRight),
        (r#"<p:wipe dir="d"/>"#, shape(RevealPattern::Wipe(Up))),
        ("<p:split/>", split(false, true)),
        (r#"<p:split dir="in"/>"#, split(false, false)),
        (
            r#"<p:split orient="vert"/>"#,
            TransitionEffect::SplitVerticalOut,
        ),
        (r#"<p:split orient="vert" dir="in"/>"#, split(true, false)),
        ("<p:strips/>", shape(RevealPattern::Strips(UpLeft))),
        (
            r#"<p:strips dir="ru"/>"#,
            shape(RevealPattern::Strips(UpRight)),
        ),
        (
            "<p:randomBar/>",
            shape(RevealPattern::RandomBars { vertical: false }),
        ),
        (
            r#"<p:randomBar dir="vert"/>"#,
            shape(RevealPattern::RandomBars { vertical: true }),
        ),
        ("<p:zoom/>", shape(RevealPattern::Box { out: true })),
        (
            r#"<p:zoom dir="in"/>"#,
            shape(RevealPattern::Box { out: false }),
        ),
        ("<p:circle/>", shape(RevealPattern::Circle { out: true })),
        ("<p:diamond/>", shape(RevealPattern::Diamond { out: true })),
        ("<p:plus/>", shape(RevealPattern::Plus { out: true })),
        ("<p:wedge/>", shape(RevealPattern::Wedge)),
        ("<p:wheel/>", shape(RevealPattern::Wheel { spokes: 4 })),
        (
            r#"<p:wheel spokes="8"/>"#,
            shape(RevealPattern::Wheel { spokes: 8 }),
        ),
    ];
    let unknown = [
        "<p:random/>",
        "<p:blinds/>",
        r#"<p:checker dir="vert"/>"#,
        "<p:comb/>",
        "<p:newsflash/>",
        r#"<p:wheel spokes="5"/>"#,
        r#"<p:push dir="lu"/>"#,
        r#"<p:strips dir="l"/>"#,
    ];
    let class = Conformance::Transitional;
    let unknown = unknown.map(|xml| (xml, TransitionEffect::Unknown));
    for (xml, effect) in known.into_iter().chain(unknown) {
        let raw = format!(
            r#"<mc:AlternateContent xmlns:mc="{MC}"><mc:Choice xmlns:p14="{P14}" Requires="p14"><p:transition spd="slow" p14:dur="2000">{xml}</p:transition></mc:Choice><mc:Fallback><p:transition spd="slow">{xml}</p:transition></mc:Fallback></mc:AlternateContent>"#
        );
        let parts = sample(class, &raw)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let page = start.model().slides()[0];
        let read = *start.model().slide_transition(page)?;
        assert_eq!(
            (read.effect, read.duration_ms),
            (effect, Some(2000)),
            "{xml}"
        );
        let path = paths(&Opc::open(&parts)?)?.remove(0);
        let kept = Parts::read(&package.encode(&start)?)?;
        assert!(kept.text(&path)?.contains(&raw), "{xml}");
        if effect == TransitionEffect::Unknown {
            continue;
        }
        // From another effect back to this one, so that EOC writes the element itself.
        let plain = SlideTransition {
            effect: TransitionEffect::None,
            ..read
        };
        let other = doc.edit(start.version(), |tx| tx.set_slide_transition(page, plain))?;
        let (package, doc) = Package::open(&package.encode(&other)?)?;
        let start = doc.snapshot()?;
        let page = start.model().slides()[0];
        let again = doc.edit(start.version(), |tx| tx.set_slide_transition(page, read))?;
        let (_, saved) = Package::open(&package.encode(&again)?)?;
        assert_eq!(values(saved.snapshot()?.model())?[0], read, "{xml}");
    }
    Ok(())
}
