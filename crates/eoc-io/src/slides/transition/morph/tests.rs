use eoc_model::{FormatLoss, MorphMode, SlideTransition, TransitionEffect, TransitionSpeed};

use super::super::tests::{CLASSES, sample, values};
use super::{MC, P14, P159};
use crate::{
    ConversionDifference, ConversionEffect, ConversionSubject, Error, FileFormat, Input,
    OdfVersion, Package, Parts, Result, SlideDependency, SlideDependencyKind,
};

const PATH: &str = "ppt/slides/slide1.xml";
const MODES: [(MorphMode, &str); 3] = [
    (MorphMode::Object, "byObject"),
    (MorphMode::Word, "byWord"),
    (MorphMode::Character, "byChar"),
];

fn morph(mode: MorphMode, duration_ms: Option<u32>) -> SlideTransition {
    SlideTransition {
        effect: TransitionEffect::Morph(mode),
        duration_ms,
        speed: Some(TransitionSpeed::Slow),
        advance_click: Some(false),
        advance_after_ms: Some(0),
    }
}

/// The markup that PowerPoint writes, with a sound and an unknown extension in both branches.
fn native(option: &str) -> String {
    let rest = r#"<p:sndAc><p:endSnd/></p:sndAc><p:extLst><p:ext uri="urn:1"/></p:extLst>"#;
    format!(
        r#"<mc:AlternateContent xmlns:mc="{MC}" xmlns:p14="{P14}"><mc:Choice xmlns:p159="{P159}" Requires="p159"><p:transition spd="slow" p14:dur="2000"><p159:morph option="{option}"/>{rest}</p:transition></mc:Choice><mc:Fallback><p:transition spd="slow"><p:fade/>{rest}</p:transition></mc:Fallback></mc:AlternateContent>"#
    )
}

#[test]
fn authored_modes_keep_a_guarded_choice_a_fade_fallback_and_undo() -> Result<()> {
    for class in CLASSES {
        for duration in [None, Some(1234)] {
            let (package, doc) = Package::create(FileFormat::Pptx(class))?;
            let start = doc.snapshot()?;
            let page = start.model().slides()[0];
            let mut last = start.clone();
            for (mode, option) in MODES {
                last = doc.edit(last.version(), |tx| {
                    tx.set_slide_transition(page, morph(mode, duration))
                })?;
                let bytes = package.encode(&last)?;
                let parts = Parts::read(&bytes)?;
                let xml = parts.text(PATH)?;
                assert_eq!(xml.matches("<mc:Choice ").count(), 1);
                assert!(xml.contains(r#"Requires="p159""#));
                assert!(xml.contains(&format!(r#"option="{option}""#)));
                let (choice, fallback) = xml.split_once("<mc:Fallback>").unwrap();
                assert!(!choice.contains("<p:fade") && fallback.contains("<p:fade"));
                assert_eq!(choice.contains(r#"p14:dur="1234""#), duration.is_some());
                let (_, reopened) = Package::open(&bytes)?;
                assert_eq!(
                    values(reopened.snapshot()?.model())?,
                    [morph(mode, duration)]
                );
            }
            for _ in MODES {
                last = doc.undo(last.version())?;
            }
            assert_eq!(last.content_id(), start.content_id());
            assert!(
                !Parts::read(&package.encode(&last)?)?
                    .text(PATH)?
                    .contains("morph")
            );
        }
    }
    Ok(())
}

#[test]
fn native_markup_survives_timing_mode_and_effect_changes_in_a_slideshow_copy() -> Result<()> {
    for class in CLASSES {
        let mut parts = sample(class, &native("byWord"))?;
        let types = "[Content_Types].xml";
        let show = parts.text(types)?.replace(
            ".presentationml.presentation.main+xml",
            ".presentationml.slideshow.main+xml",
        );
        parts.set(types, show)?;
        let (show, view) = Package::open(&parts.encode()?)?;
        assert_eq!(show.input(), Input::Slideshow(class));
        let original = SlideTransition {
            effect: TransitionEffect::Morph(MorphMode::Word),
            duration_ms: Some(2000),
            speed: Some(TransitionSpeed::Slow),
            advance_click: None,
            advance_after_ms: None,
        };
        assert_eq!(values(view.snapshot()?.model())?, [original]);
        let (package, doc) = show.edit_slideshow()?;
        let start = doc.snapshot()?;
        let page = start.model().slides()[0];
        let hidden = doc.edit(start.version(), |tx| tx.set_slide_hidden(page, true))?;
        let saved = Parts::read(&package.encode(&hidden)?)?;
        assert!(saved.text(PATH)?.contains(&native("byWord")));

        let mut last = hidden;
        for next in [
            SlideTransition {
                duration_ms: Some(750),
                advance_after_ms: Some(9),
                ..original
            },
            SlideTransition {
                effect: TransitionEffect::Morph(MorphMode::Character),
                ..original
            },
            SlideTransition {
                effect: TransitionEffect::PushUp,
                ..original
            },
            SlideTransition {
                effect: TransitionEffect::None,
                ..original
            },
        ] {
            last = doc.edit(last.version(), |tx| tx.set_slide_transition(page, next))?;
            let bytes = package.encode(&last)?;
            let out = Parts::read(&bytes)?;
            let xml = out.text(PATH)?;
            assert_eq!(xml.matches("<p:sndAc>").count(), 2);
            assert_eq!(xml.matches(r#"uri="urn:1""#).count(), 2);
            let kept = matches!(next.effect, TransitionEffect::Morph(_));
            assert_eq!(xml.contains("<p159:morph"), kept);
            assert_eq!(xml.contains(r#"Requires="p159""#), kept);
            let (_, reopened) = Package::open(&bytes)?;
            assert_eq!(values(reopened.snapshot()?.model())?, [next]);
        }
    }
    Ok(())
}

#[test]
fn an_existing_direct_or_alternative_transition_becomes_a_morph_without_losing_its_sound()
-> Result<()> {
    let sound = "<p:sndAc><p:endSnd/></p:sndAc>";
    let direct = format!(r#"<p:transition spd="fast"><p:push dir="u"/>{sound}</p:transition>"#);
    let choice = format!(
        r#"<mc:AlternateContent xmlns:mc="{MC}" xmlns:p14="{P14}"><mc:Choice Requires="p14"><p:transition spd="fast" p14:dur="300"><p:wipe dir="r"/>{sound}</p:transition></mc:Choice><mc:Fallback><p:transition spd="fast"><p:wipe dir="r"/>{sound}</p:transition></mc:Fallback></mc:AlternateContent>"#
    );
    for class in CLASSES {
        for body in [&direct, &choice] {
            let (package, doc) = Package::open(&sample(class, body)?.encode()?)?;
            let start = doc.snapshot()?;
            let page = start.model().slides()[0];
            let next = SlideTransition {
                effect: TransitionEffect::Morph(MorphMode::Object),
                ..*start.model().slide_transition(page)?
            };
            let edited = doc.edit(start.version(), |tx| tx.set_slide_transition(page, next))?;
            let bytes = package.encode(&edited)?;
            let parts = Parts::read(&bytes)?;
            let xml = parts.text(PATH)?;
            assert_eq!(xml.matches(sound).count(), 2);
            assert!(!xml.contains("<p:push") && !xml.contains("<p:wipe"));
            let (_, reopened) = Package::open(&bytes)?;
            assert_eq!(values(reopened.snapshot()?.model())?, [next]);
        }
    }
    Ok(())
}

#[test]
fn malformed_or_unguarded_morphs_stay_unknown_and_unchanged() -> Result<()> {
    let bare = format!(
        r#"<p:transition><p159:morph xmlns:p159="{P159}" option="byObject"/></p:transition>"#
    );
    let missing = native("byObject").replace(r#" option="byObject""#, "");
    for class in CLASSES {
        for body in [&bare, &missing, &native("byLine")] {
            let (package, doc) = Package::open(&sample(class, body)?.encode()?)?;
            let start = doc.snapshot()?;
            let page = start.model().slides()[0];
            assert_eq!(
                start.model().slide_transition(page)?.effect,
                TransitionEffect::Unknown
            );
            let hidden = doc.edit(start.version(), |tx| tx.set_slide_hidden(page, true))?;
            let saved = Parts::read(&package.encode(&hidden)?)?;
            assert!(saved.text(PATH)?.contains(body.as_str()));
        }
    }
    Ok(())
}

#[test]
fn odp_output_names_the_slide_whose_morph_it_refuses() -> Result<()> {
    let odp = FileFormat::Odp(OdfVersion::V1_4);
    for class in CLASSES {
        let (package, doc) = Package::create(FileFormat::Pptx(class))?;
        let start = doc.snapshot()?;
        let timed = SlideTransition {
            advance_after_ms: Some(1500),
            ..morph(MorphMode::Character, Some(700))
        };
        // OpenDocument keeps one click rule for all slides.
        let plain = SlideTransition {
            advance_click: Some(false),
            ..Default::default()
        };
        let first = start.model().slides()[0];
        let edited = doc.edit(start.version(), |tx| {
            let second = tx.insert_slide(1)?;
            let third = tx.insert_slide(2)?;
            let last = tx.insert_slide(3)?;
            tx.set_slide_transition(first, plain)?;
            tx.set_slide_transition(third, plain)?;
            tx.set_slide_transition(second, morph(MorphMode::Object, None))?;
            tx.set_slide_transition(last, timed)
        })?;
        let pages = edited.model().slides().to_vec();
        let plan = package.plan_conversion(&edited, odp)?;
        let named: Vec<_> = plan
            .differences()
            .iter()
            .filter(|d| matches!(d.subject, ConversionSubject::Transition(_)))
            .cloned()
            .collect();
        let expected = [pages[1], pages[3]].map(|slide| ConversionDifference {
            subject: ConversionSubject::Transition(slide),
            effect: ConversionEffect::Flatten,
        });
        assert_eq!(named, expected);
        assert!(plan.requires_confirmation());
        assert_eq!(plan.encode().err(), Some(Error::ConfirmationRequired));
        let (_, saved) = Package::open(&plan.encode_confirmed()?)?;
        let saved = saved.snapshot()?;
        let transition = |index: usize| {
            let model = saved.model();
            model.slide_transition(model.slides()[index]).copied()
        };
        assert_eq!(
            transition(1)?,
            SlideTransition {
                effect: TransitionEffect::FadeSmoothly,
                ..morph(MorphMode::Object, None)
            }
        );
        assert_eq!((transition(0)?, transition(2)?), (plain, plain));
        assert_eq!(
            transition(3)?,
            SlideTransition {
                effect: TransitionEffect::FadeSmoothly,
                ..timed
            }
        );
        assert_eq!(package.show_conflicts(&edited, odp)?, []);
        let range = package.plan_slide_range(&edited, &pages[2..], odp, Default::default())?;
        assert_eq!(
            range.dependencies(),
            [SlideDependency {
                slide: pages[3],
                object: None,
                kind: SlideDependencyKind::MorphTransition,
            }]
        );
        assert_eq!(range.encode().err(), Some(Error::Unrepresentable));
        assert_eq!(doc.snapshot()?.version(), edited.version());
        assert_eq!(edited.model().slide_transition(pages[3])?, &timed);
    }
    // In a presentation of OpenDocument the edit itself is refused, by name.
    let (package, doc) = Package::create(odp)?;
    let start = doc.snapshot()?;
    let page = start.model().slides()[0];
    let morphed = |tx: &mut eoc_model::Transaction<'_>| {
        tx.set_slide_transition(page, morph(MorphMode::Word, None))
    };
    let refused = doc.edit(start.version(), morphed);
    assert_eq!(refused.err(), Some(FormatLoss::Transition.into()));
    assert_eq!(doc.snapshot()?.version(), start.version());
    // The writer names the slide as well, should a document get that far.
    let pictured = start.project(morphed)?;
    assert_eq!(
        crate::odf::slides::transition::check(pictured.model()).err(),
        Some(Error::UnsupportedTransition(page))
    );
    package.encode(&start)?;
    Ok(())
}
