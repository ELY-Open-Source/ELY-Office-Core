use super::{Case, Failure, Outcome, check, invalid};
use eoc::model::{
    AnimationEffect, Drawing, MediaBookmark, MediaKind, MediaSource, Shape, SlideAnimation,
    SlideMedia, SlideSize, SlideTransition, TransitionEffect,
};
use eoc::show::media::{Command, Failure as MediaFailure, Player};
use eoc::show::timeline::{Part, Timeline, Trigger};
use eoc::{Conformance, FileFormat, OdfVersion, SaveTarget, Session};

const STAGE: &str = "show_motion";
const MP4: &[u8] = include_bytes!("../../../../tests/fixtures/sync.mp4");

fn error(code: impl std::fmt::Debug) -> Failure {
    Failure {
        stage: STAGE,
        code: format!("{code:?}"),
    }
}

fn exercise(format: FileFormat, case: &Case) -> Outcome {
    let text = case.before["text"].as_str().ok_or_else(invalid)?;
    let duration = case.before["duration_ms"].as_u64().ok_or_else(invalid)?;
    let mark = case.input["bookmark"].as_u64().ok_or_else(invalid)?;
    let fade = case.input["fade"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(invalid)?;
    let advance = case.input["advance"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(invalid)?;
    let mut session = Session::default();
    let id = session.create(format)?;
    let doc = session.document(id)?;
    let initial = doc.snapshot()?;
    let page = initial.model().slides()[0];
    let authored = doc.edit(initial.version(), |tx| {
        tx.set_slide_size(SlideSize {
            width_emu: 12_192_000,
            height_emu: 6_858_000,
        })?;
        let frame = |left_emu, shape| Drawing {
            left_emu,
            top_emu: 720_000,
            width_emu: 2_880_000,
            height_emu: 1_620_000,
            shape,
        };
        let title = tx.insert_on_slide(page, frame(360_000, Shape::TextBox(text.into())))?;
        let mut media = SlideMedia::new(
            MediaKind::Video,
            MediaSource::Embedded {
                mime: "video/mp4".into(),
                bytes: MP4.into(),
            },
        );
        media.duration_ms = Some(duration);
        media.volume = 40_000;
        media.bookmarks.push(MediaBookmark {
            name: "1".into(),
            position_ms: mark,
        });
        tx.insert_slide_media(page, frame(3_600_000, Shape::Rectangle), media)?;
        let mut effect = SlideAnimation::new(title, AnimationEffect::FadeIn);
        effect.duration_ms = fade;
        tx.insert_animation(page, 0, effect)?;
        tx.set_slide_transition(
            page,
            SlideTransition {
                effect: TransitionEffect::PushLeft,
                duration_ms: Some(750),
                advance_after_ms: Some(advance),
                ..Default::default()
            },
        )
    })?;
    let bytes = session.encode(&authored, SaveTarget::NewFile)?;
    session.close(id)?;
    let doc = session.open_bytes(&bytes)?;
    let doc = session.document(doc)?;
    let saved = doc.snapshot()?;
    let m = saved.model();
    let page = m.slides()[0];
    let &[title, media] = m.order() else {
        return Err(invalid());
    };
    let switch = m.slide_transition(page)?;
    check(
        switch.effect == TransitionEffect::PushLeft
            && switch
                .duration_ms
                .is_some_and(|d| case.observe["transition"] == d)
            && switch.advance_after_ms == Some(advance),
        STAGE,
        "timing",
    )?;
    let mut preview = Timeline::new(&saved, page).map_err(error)?;
    let mut live = Timeline::new(&saved, page).map_err(error)?;
    for timeline in [&mut preview, &mut live] {
        check(
            timeline.trigger(Trigger::Advance, 0).map_err(error)?,
            STAGE,
            "click",
        )?;
    }
    let samples = case.input["samples"].as_array().ok_or_else(invalid)?;
    let opacity = case.observe["opacity"].as_array().ok_or_else(invalid)?;
    check(
        !samples.is_empty() && opacity.len() == samples.len(),
        STAGE,
        "samples",
    )?;
    for (at, want) in samples.iter().zip(opacity) {
        let at = at.as_u64().ok_or_else(invalid)?;
        let state = preview.sample(at).map_err(error)?;
        let pose = state
            .layers
            .get(&(title, Part::Object))
            .ok_or_else(invalid)?;
        check(
            state == live.sample(at).map_err(error)? && Some(pose.opacity * 100.) == want.as_f64(),
            STAGE,
            "opacity",
        )?;
    }
    let mut player = Player::open(&saved, page, media, duration, None).map_err(error)?;
    check(
        player.data() == MP4 && case.observe["volume"] == player.media().volume,
        STAGE,
        "source",
    )?;
    player.command(Command::Play, 0).map_err(error)?;
    let pending = player.request();
    let reached = player.command(Command::Tick, mark).map_err(error)?;
    check(
        reached.crossings.len() == 1
            && reached.crossings[0].count == 1
            && reached.position_ms == mark,
        STAGE,
        "bookmark",
    )?;
    player.command(Command::Seek(0), mark).map_err(error)?;
    let old = player.fail(&pending, MediaFailure::Corrupt);
    check(
        matches!(old,Err(e) if e.reason==MediaFailure::Stale && e.page==page && e.object==media)
            && case.failure["reject"] == "Stale"
            && case.failure["keep"] == "position"
            && player.status().position_ms == 0
            && doc.snapshot()?.version() == saved.version(),
        STAGE,
        "stale",
    )
}

pub(super) fn run(case: &Case) -> Outcome {
    let formats = [
        FileFormat::Pptx(Conformance::Strict),
        FileFormat::Pptx(Conformance::Transitional),
        FileFormat::Odp(OdfVersion::V1_2),
        FileFormat::Odp(OdfVersion::V1_3),
        FileFormat::Odp(OdfVersion::V1_4),
        FileFormat::Odp(OdfVersion::V1_4Extended),
    ];
    check(case.observe["formats"] == formats.len(), STAGE, "formats")?;
    for format in formats {
        exercise(format, case).inspect_err(|failure| {
            eprintln!("stage={STAGE} format={format:?} error={failure:?}")
        })?;
    }
    Ok(())
}

#[test]
fn motion_and_media_keep_time_after_reloading_the_package() -> Outcome {
    let mut cases = super::catalog(super::ACTIVE, &[]).ok_or_else(invalid)?;
    let case = cases
        .iter_mut()
        .find(|c| c.id == "sdk.show_motion")
        .ok_or_else(invalid)?;
    run(case)?;
    case.observe["opacity"][1] = 99.into();
    check(run(case).is_err(), STAGE, "middle_frame")
}
