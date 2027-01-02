use eoc_model::AnimationDirection::{Down, Right};
use eoc_model::{
    DiagnosticKind, Location, PageMove, RevealPattern, ShowAction, ShowKind, ShowPages,
    SlideTransition, TransitionEffect, TransitionSpeed,
};

use super::*;
use crate::{Conformance, ConversionSubject, Error, FileFormat, OdfVersion, Package};

fn click(action: u8, jump: u8, link_type: u8, flags: u8, link: u32, name: Option<&str>) -> Vec<u8> {
    let mut data = numbers(&[0, link]);
    data.extend([action, 0, jump, flags, link_type, 0, 0, 0]);
    let mut fields = vec![rec(0xff3, 0, &data)];
    fields.extend(name.map(|name| rec(0xfba, 0x20, &wide(name))));
    container(0xff2, &fields)
}

fn button(id: u32, action: Vec<u8>) -> Vec<u8> {
    container(
        0xf004,
        &[
            atom(id, 1, 0xa00),
            anchor(0, 0, 576, 432),
            container(0xf011, &[action]),
        ],
    )
}

fn hyperlink(id: u32, location: &str) -> Vec<u8> {
    container(
        0xfd7,
        &[
            rec(0xfd3, 0, &numbers(&[id])),
            rec(0xfba, 0x30, &wide(location)),
        ],
    )
}

fn options(flags: u16, restart: u32, range: [u16; 2], name: &str) -> Vec<u8> {
    let mut data = [0; 80];
    dword(&mut data, 4, restart);
    word(&mut data, 8, range[0]);
    word(&mut data, 10, range[1]);
    let name = wide(name);
    data[12..12 + name.len()].copy_from_slice(&name);
    word(&mut data, 76, flags);
    rec(0x401, 1, &data)
}

struct Turn {
    effect: [u8; 2],
    flags: u16,
    speed: u8,
    wait: u32,
}

fn turned(mut slide: Vec<u8>, turn: Turn) -> Vec<u8> {
    let mark = [0, 0, 0xf9, 3, 16, 0, 0, 0];
    let at = slide.windows(8).position(|w| w == mark).unwrap() + 8;
    dword(&mut slide, at, turn.wait);
    slide[at + 8] = turn.effect[1];
    slide[at + 9] = turn.effect[0];
    word(&mut slide, at + 10, turn.flags);
    slide[at + 12] = turn.speed;
    slide
}

/// The show lists slide 257 first, stored under key 4, and then slide 256 under key 3.
fn file(first: Vec<u8>, second: Vec<u8>, extra: &[Vec<u8>]) -> Result<Vec<u8>> {
    let base = document(true);
    let mut children = base[8..base.len() - 8].to_vec();
    children.extend(extra.concat());
    children.extend(rec(0x3ea, 0, &[]));
    let mut bytes = Vec::new();
    let mut entries = vec![0x0040_0001];
    for item in [
        rec(0x3e8, 15, &children),
        page(1, true, &[], false),
        second,
        first,
    ] {
        entries.push(bytes.len() as u32);
        bytes.extend(item);
    }
    let last = edit(&mut bytes, 0, &entries);
    let mut sample = Sample::new();
    dword(&mut sample.current, 16, last as u32);
    sample.document = bytes;
    sample.pack()
}

fn plain(number: u32) -> Vec<u8> {
    page(number, false, &[], false)
}

const NATIVE: [([u8; 2], TransitionEffect); 15] = [
    ([23, 0], TransitionEffect::FadeSmoothly),
    ([6, 0], TransitionEffect::FadeThroughBlack),
    ([20, 0], TransitionEffect::PushLeft),
    ([20, 1], TransitionEffect::PushUp),
    ([4, 0], TransitionEffect::CoverLeft),
    ([7, 0], TransitionEffect::UncoverLeft),
    ([10, 2], TransitionEffect::WipeRight),
    ([13, 2], TransitionEffect::SplitVerticalOut),
    ([5, 0], TransitionEffect::Dissolve),
    ([7, 3], TransitionEffect::Move(PageMove::Uncover, Down)),
    ([20, 2], TransitionEffect::Move(PageMove::Push, Right)),
    (
        [10, 0],
        TransitionEffect::Reveal(RevealPattern::Wipe(Right)),
    ),
    (
        [13, 1],
        TransitionEffect::Reveal(RevealPattern::Barn {
            vertical: false,
            out: false,
        }),
    ),
    (
        [26, 4],
        TransitionEffect::Reveal(RevealPattern::Wheel { spokes: 4 }),
    ),
    (
        [27, 0],
        TransitionEffect::Reveal(RevealPattern::Circle { out: true }),
    ),
];

#[test]
fn native_effects_with_speed_and_both_advance_rules_reach_pptx_and_odp() -> Result<()> {
    for (effect, expected) in NATIVE {
        let turn = Turn {
            effect,
            flags: 0x400,
            speed: 2,
            wait: 0,
        };
        let other = Turn {
            effect: [0, 0],
            flags: 4,
            speed: 0,
            wait: 900,
        };
        let bytes = file(turned(plain(3), turn), turned(plain(2), other), &[])?;
        let (package, doc) = Package::open(&bytes)?;
        let state = doc.snapshot()?;
        let pages = state.model().slides();
        let fast = SlideTransition {
            effect: expected,
            duration_ms: Some(250),
            speed: Some(TransitionSpeed::Fast),
            advance_click: Some(false),
            advance_after_ms: Some(0),
        };
        assert_eq!(state.model().slide_transition(pages[0])?, &fast);
        assert!(state.model().slide_hidden(pages[1])?);
        let rule = SlideTransition {
            advance_click: Some(false),
            ..Default::default()
        };
        assert_eq!(state.model().slide_transition(pages[1])?, &rule);
        for target in [
            FileFormat::Pptx(Conformance::Transitional),
            FileFormat::Odp(OdfVersion::V1_4),
        ] {
            assert_eq!(package.show_conflicts(&state, target)?, []);
            let bytes = package
                .plan_conversion(&state, target)?
                .encode_confirmed()?;
            let (_, doc) = Package::open(&bytes)?;
            let saved = doc.snapshot()?;
            let page = saved.model().slides()[0];
            assert_eq!(saved.model().slide_transition(page)?, &fast);
        }
    }
    Ok(())
}

#[test]
fn an_unmapped_effect_and_its_sound_are_listed_where_they_were_and_dropped_on_conversion()
-> Result<()> {
    let flash = Turn {
        effect: [22, 0],
        flags: 0x411,
        speed: 1,
        wait: 1234,
    };
    let bytes = file(turned(plain(3), flash), plain(2), &[])?;
    let (package, doc) = Package::open(&bytes)?;
    let state = doc.snapshot()?;
    let page = state.model().slides()[0];
    let current = *state.model().slide_transition(page)?;
    assert_eq!(current.effect, TransitionEffect::Unknown);
    let target = FileFormat::Pptx(Conformance::Transitional);
    let plan = package.plan_conversion(&state, target)?;
    let listed = |wanted: &str| {
        plan.differences().iter().any(|d| {
            d.effect == ConversionEffect::Discard
                && matches!(&d.subject, ConversionSubject::Markup { name, .. } if name == wanted)
        })
    };
    assert!(listed("0x03F9") && listed("soundIdRef"));
    assert_eq!(plan.encode().err(), Some(Error::ConfirmationRequired));
    let (_, saved) = Package::open(&plan.encode_confirmed()?)?;
    let saved = saved.snapshot()?;
    let kept = saved.model().slide_transition(saved.model().slides()[0])?;
    assert_eq!(kept.effect, TransitionEffect::None);
    assert_eq!(kept.advance_after_ms, Some(1234));
    let late = Turn {
        effect: [0, 0],
        flags: 0x401,
        speed: 0,
        wait: 86_399_001,
    };
    let bytes = file(turned(plain(3), late), plain(2), &[])?;
    assert_eq!(Package::open(&bytes).err(), Some(Error::InvalidPackage));
    Ok(())
}

#[test]
fn clicks_bind_across_batches_and_unusable_targets_keep_their_location() -> Result<()> {
    let actions = [
        click(3, 1, 0, 0, 0, None),
        click(3, 5, 0, 0, 0, None),
        click(3, 6, 0, 0, 0, None),
        click(4, 0, 7, 0, 9, None),
        click(7, 0, 6, 4, 0, Some("ABC")),
        click(7, 0, 6, 0, 0, Some("gone")),
        click(4, 0, 7, 0, 10, None),
        click(1, 0, 255, 0, 0, Some("macro")),
    ];
    let buttons: Vec<_> = (3073..)
        .zip(actions)
        .map(|(id, action)| button(id, action))
        .collect();
    let extra = [
        container(
            0x409,
            &[
                rec(0x40a, 0, &numbers(&[11])),
                hyperlink(9, "256,2,Slide 2"),
                hyperlink(10, "999,3,Slide 3"),
            ],
        ),
        options(0x20 | 0x08 | 0x40 | 0x02, 4000, [0, 0], "ABC"),
    ];
    let bytes = file(page(3, false, &buttons, false), plain(2), &extra)?;
    let (whole, full) = Package::open(&bytes)?;
    let (mut package, doc) = Package::open_first_bytes(&bytes, 1)?;
    while let Some(batch) = package.prepare_load(1)? {
        package.publish_load(&doc, batch)?;
    }
    for state in [full.snapshot()?, doc.snapshot()?] {
        let model = state.model();
        let ids = model.order();
        for (&id, action) in
            ids.iter()
                .zip([ShowAction::Next, ShowAction::LastViewed, ShowAction::End])
        {
            assert_eq!(model.show_action(id)?, Some(&action));
        }
        assert_eq!(model.slide_link(ids[3])?, Some(model.slides()[1]));
        assert_eq!(
            model.show_action(ids[4])?,
            Some(&ShowAction::Custom {
                name: "ABC".into(),
                returns: true
            })
        );
        let lost: Vec<_> = model
            .diagnostics()
            .filter(|d| d.kind == DiagnosticKind::InvalidAction)
            .map(|d| d.location.clone())
            .collect();
        assert_eq!(lost.len(), 2);
        for (location, id) in lost.iter().zip([ids[5], ids[6]]) {
            assert!(matches!(location, Location::Source { part, object, .. }
                    if &**part == DOCUMENT && *object == Some(id)));
        }
        assert_eq!(model.show_action(ids[7])?, None);
        let setup = model.show_setup();
        assert_eq!(setup.kind, ShowKind::Kiosk { restart_ms: 4000 });
        assert_eq!(setup.pages, ShowPages::Custom("ABC".into()));
        assert!(!setup.timings && !setup.animations && !setup.narration && !setup.repeat);
    }
    let state = full.snapshot()?;
    let pptx = FileFormat::Pptx(Conformance::Transitional);
    let out = whole.plan_conversion(&state, pptx)?.encode_confirmed()?;
    let (_, saved) = Package::open(&out)?;
    let saved = saved.snapshot()?;
    assert_eq!(saved.model().show_setup(), state.model().show_setup());
    let link = saved.model().slide_link(saved.model().order()[3])?;
    assert_eq!(link, Some(saved.model().slides()[1]));
    let odp = FileFormat::Odp(OdfVersion::V1_4);
    let conflicts = whole.show_conflicts(&state, odp)?;
    assert_eq!(conflicts.len(), 4);
    // Each of them is named, and confirming takes it out.
    let plan = whole.plan_conversion(&state, odp)?;
    assert_eq!(plan.encode().err(), Some(Error::ConfirmationRequired));
    let named: Vec<_> = plan
        .differences()
        .iter()
        .filter_map(|change| match &change.subject {
            ConversionSubject::Show(conflict) => Some(conflict.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(named, conflicts);
    let (converted, doc) = Package::open(&plan.encode_confirmed()?)?;
    let after = doc.snapshot()?;
    assert_eq!(converted.show_conflicts(&after, odp)?, []);
    let setup = after.model().show_setup();
    assert!(!matches!(setup.kind, ShowKind::Kiosk { .. }));
    assert!(setup.repeat && setup.animations && setup.narration && !setup.timings);
    assert_eq!(setup.pages, ShowPages::Custom("ABC".into()));
    let link = after.model().slide_link(after.model().order()[3])?;
    assert_eq!(link, Some(after.model().slides()[1]));
    Ok(())
}

#[test]
fn a_slide_range_is_kept_and_an_impossible_one_plays_everything_and_is_reported() -> Result<()> {
    for (range, valid) in [([2, 2], true), ([1, 3], false)] {
        let extra = [options(0x04 | 0x80 | 0x10 | 0x100 | 1, 0, range, "")];
        let (_, doc) = Package::open(&file(plain(3), plain(2), &extra)?)?;
        let state = doc.snapshot()?;
        let setup = state.model().show_setup();
        assert_eq!(setup.kind, ShowKind::Window { scrollbar: false });
        assert!(setup.repeat && setup.timings && setup.animations && setup.narration);
        let expected = ShowPages::Range {
            first: 2,
            last: Some(2),
        };
        assert_eq!(setup.pages == expected, valid);
        let reports = state
            .model()
            .diagnostics()
            .filter(|d| d.kind == DiagnosticKind::InvalidAction)
            .count();
        assert_eq!(reports, usize::from(!valid));
    }
    Ok(())
}
