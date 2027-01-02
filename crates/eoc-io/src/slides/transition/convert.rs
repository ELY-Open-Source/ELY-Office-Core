use super::tests::{CLASSES, sample, values};
use super::*;
use crate::{
    ConversionSubject, FileFormat, Input, OdfVersion, Package, ShowConflictKind as Loss, odf,
};

use odf::slides::transition::tests::{VERSIONS, unknown};

#[test]
fn native_presets_survive_both_conversions_without_conflating_duration_and_dwell() -> Result<()> {
    for class in CLASSES {
        let pptx = FileFormat::Pptx(class);
        let (template, doc) = Package::create(pptx)?;
        let initial = doc.snapshot()?;
        let start = initial.model().slides()[0];
        let authored = doc.edit(initial.version(), |tx| {
            for (i, effect) in TransitionEffect::PRESETS.into_iter().enumerate() {
                let id = if i == 0 { start } else { tx.insert_slide(i)? };
                tx.set_slide_transition(
                    id,
                    SlideTransition {
                        effect,
                        speed: if i % 2 == 1 {
                            Some(TransitionSpeed::Medium)
                        } else {
                            None
                        },
                        duration_ms: (i != 0 && i != 5).then(|| (i as u32 - 1) * 317),
                        advance_click: Some(false),
                        advance_after_ms: (i != 2).then_some(i as u32 * 257),
                    },
                )?;
            }
            Ok(())
        })?;
        let expected = values(authored.model())?;
        let (source, loaded) = Package::open(&template.encode(&authored)?)?;
        let snapshot = loaded.snapshot()?;
        assert_eq!(values(snapshot.model())?, expected);
        for version in VERSIONS {
            let target = FileFormat::Odp(version);
            let bytes = source
                .plan_conversion(&snapshot, target)?
                .encode_confirmed()?;
            let xml = Parts::read(&bytes)?;
            let content = xml.text(odf::CONTENT)?;
            assert!(content.contains(r#"smil:dur="317ms""#));
            assert!(content.contains(r#"presentation:duration="PT0.257S""#));
            assert!(content.contains(r#"presentation:transition-on-click="disabled""#));
            let (odp, doc) = Package::open(&bytes)?;
            let middle = doc.snapshot()?;
            assert_eq!(odp.input(), Input::Document(target));
            assert_eq!(values(middle.model())?, expected);
            let bytes = odp.plan_conversion(&middle, pptx)?.encode_confirmed()?;
            let parts = Parts::read(&bytes)?;
            let names = paths(&Opc::open(&parts)?)?;
            let xml = parts.text(&names[1])?;
            assert!(xml.contains(r#"p14:dur="0""#));
            assert!(xml.contains(r#"advClick="0""#));
            assert!(xml.contains(r#"advTm="257""#));
            let (reopened, doc) = Package::open(&bytes)?;
            assert_eq!(reopened.input(), Input::Document(pptx));
            assert_eq!(values(doc.snapshot()?.model())?, expected);
        }
        assert_eq!(loaded.snapshot()?.version(), snapshot.version());
    }
    Ok(())
}

/// Confirming takes out what the target cannot hold, and every loss has a name. The source keeps it.
fn named_loss(source: &Parts, target: FileFormat, loss: Loss) -> Result<()> {
    let (package, doc) = Package::open(&source.encode()?)?;
    let initial = doc.snapshot()?;
    let plan = package.plan_conversion(&initial, target)?;
    assert_eq!(plan.encode().err(), Some(Error::ConfirmationRequired));
    let named: Vec<_> = plan
        .differences()
        .iter()
        .filter_map(|change| match &change.subject {
            ConversionSubject::Show(conflict) => Some(conflict.kind),
            _ => None,
        })
        .collect();
    assert_eq!(named, [loss]);
    let (_, converted) = Package::open(&plan.encode_confirmed()?)?;
    let converted = converted.snapshot()?;
    let model = converted.model();
    assert_eq!(model.slides().len(), initial.model().slides().len());
    let first = model.slide_transition(model.slides()[0])?.advance_click;
    for &slide in model.slides() {
        let transition = model.slide_transition(slide)?;
        assert_ne!(transition.effect, TransitionEffect::Unknown);
        assert_eq!(transition.advance_click, first);
    }
    assert_eq!(doc.snapshot()?.version(), initial.version());
    assert_eq!(values(initial.model())?, values(doc.snapshot()?.model())?);
    Ok(())
}

#[test]
fn mixed_click_rules_and_opaque_effects_are_named_before_a_conversion_takes_them_out() -> Result<()>
{
    for class in CLASSES {
        let pptx = FileFormat::Pptx(class);
        let odp = FileFormat::Odp(OdfVersion::V1_4);
        let wheel = sample(
            class,
            r#"<p:transition spd="med"><p:newsflash/></p:transition>"#,
        )?;
        named_loss(&wheel, odp, Loss::UnknownTransition)?;
        let (package, doc) = Package::create(pptx)?;
        let first = doc.snapshot()?;
        let edited = doc.edit(first.version(), |tx| {
            let last = tx.insert_slide(1)?;
            for (id, click) in [(first.model().slides()[0], true), (last, false)] {
                tx.set_slide_transition(
                    id,
                    SlideTransition {
                        advance_click: Some(click),
                        ..Default::default()
                    },
                )?;
            }
            Ok(())
        })?;
        let mixed = Parts::read(&package.encode(&edited)?)?;
        named_loss(&mixed, odp, Loss::MixedAdvanceClick)?;
        let (parts, _) = unknown(OdfVersion::V1_4)?;
        named_loss(&parts, pptx, Loss::UnknownTransition)?;
    }
    Ok(())
}
