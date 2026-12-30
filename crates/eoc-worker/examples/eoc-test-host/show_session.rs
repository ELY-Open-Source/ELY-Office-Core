use super::{Case, Failure, Outcome, check, invalid};
use eoc::model::{Drawing, MediaKind, MediaSource, Shape, SlideMedia, SlideSize};
use eoc::show::media::Failure as MediaFailure;
use eoc::show::preflight::{self, Kind, MediaCheck};
use eoc::show::session::{Audience, Command, Error, Mode, Show, Start, Status, Targets};
use eoc::{Conformance, FileFormat, OdfVersion, Session};

const STAGE: &str = "show_session";

fn error(code: impl std::fmt::Debug) -> Failure {
    Failure {
        stage: STAGE,
        code: format!("{code:?}"),
    }
}

fn exercise(format: FileFormat, case: &Case) -> Outcome {
    let note = case.before["notes"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(invalid)?;
    let interval = case.input["elapsed"].as_u64().ok_or_else(invalid)?;
    let speaker = case.input["presenter"].as_u64().ok_or_else(invalid)?;
    let viewer = case.input["audience"].as_u64().ok_or_else(invalid)?;
    let mut session = Session::default();
    let doc_id = session.create(format)?;
    let doc = session.document(doc_id)?;
    let snap = doc.snapshot()?;
    let first = snap.model().slides()[0];
    let edited = doc.edit(snap.version(), |tx| {
        tx.set_slide_size(SlideSize {
            width_emu: 12_192_000,
            height_emu: 6_858_000,
        })?;
        tx.set_slide_notes(first, note.into())?;
        let drawing = Drawing {
            left_emu: 100_000,
            top_emu: 150_000,
            width_emu: 1_000_000,
            height_emu: 500_000,
            shape: Shape::Rectangle,
        };
        tx.insert_on_slide(first, drawing.clone())?;
        let hidden = tx.insert_slide(1)?;
        tx.set_slide_hidden(hidden, true)?;
        let last = tx.insert_slide(2)?;
        tx.insert_slide_media(
            last,
            drawing,
            SlideMedia::new(MediaKind::Video, MediaSource::Relative("sync.mp4".into())),
        )?;
        Ok(())
    })?;
    let model = edited.model();
    let movie = model.order()[1];
    let last = model.slides()[2];
    let probe = MediaCheck::probe(&edited, movie, Err(MediaFailure::Missing), |_, _| {
        Err(MediaFailure::DecoderUnavailable)
    })?;
    let issues = preflight::inspect(&edited, &Default::default(), &[probe])?;
    let missing = issues
        .iter()
        .filter(|i| {
            i.slide() == last
                && i.kind() == Kind::MissingMedia
                && i.location().object() == Some(movie)
        })
        .count();
    check(
        case.observe["missing"] == missing && missing == 1,
        STAGE,
        "media_target",
    )?;
    let mut show = Show::new(
        &edited,
        Start::Beginning,
        Mode::Fullscreen,
        Targets {
            audience: viewer,
            presenter: Some(speaker),
        },
        0,
    )
    .map_err(error)?;
    show.command(Command::Tick, interval).map_err(error)?;
    let (public, image) = show.audience(viewer).map_err(error)?;
    let (private, presenter) = show.presenter(speaker).map_err(error)?;
    check(
        presenter.notes == note
            && presenter.next.is_some_and(|f| f.slide == last)
            && presenter.current.is_some_and(|f| f.slide == first)
            && case.observe["elapsed"] == presenter.elapsed_ms
            && matches!(image,Audience::Slide(ref frame) if frame.slide==first)
            && !format!("{image:?}").contains(note)
            && matches!(show.presenter(viewer), Err(Error::WrongDisplay)),
        STAGE,
        "ownership",
    )?;
    show.command(Command::Detach, interval).map_err(error)?;
    check(
        show.status() == Status::Paused
            && !show.accepts(&public, viewer)
            && !show.accepts(&private, speaker)
            && show.command(Command::NextPage, interval) == Err(Error::Paused)
            && case.failure["reject"] == "Paused"
            && case.failure["keep"] == "current"
            && show.current().map_err(error)? == Some(first),
        STAGE,
        "disconnect",
    )?;
    show.command(
        Command::Bind(Targets {
            audience: speaker,
            presenter: Some(viewer),
        }),
        interval,
    )
    .map_err(error)?;
    show.command(Command::Resume, interval).map_err(error)?;
    show.command(Command::NextPage, interval).map_err(error)?;
    check(
        show.current().map_err(error)? == Some(last) && !show.accepts(&private, speaker),
        STAGE,
        "rebind",
    )?;
    show.command(Command::Exit, interval).map_err(error)?;
    let output = session
        .plan_slide_range(
            &edited,
            &[first, model.slides()[1]],
            format,
            Default::default(),
        )?
        .encode()?;
    let copy = session.open_bytes(&output)?;
    let current = session.document(copy)?.snapshot()?;
    let selected = current.model();
    check(
        case.observe["pages"] == selected.slides().len()
            && selected.slides().len() == 1
            && selected.slide_notes(selected.slides()[0])?.is_empty()
            && selected.order().len() == 1
            && selected.slide_media(selected.order()[0])?.is_none()
            && session.document(doc_id)?.snapshot()?.version() == edited.version(),
        STAGE,
        "private_range",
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
fn show_outputs_revoke_both_surfaces_and_range_omits_unselected_data() -> Outcome {
    let mut cases = super::catalog(super::ACTIVE, &[]).ok_or_else(invalid)?;
    let case = cases
        .iter_mut()
        .find(|c| c.id == "sdk.show_session")
        .ok_or_else(invalid)?;
    run(case)?;
    case.observe["pages"] = 2.into();
    check(run(case).is_err(), STAGE, "selected_pages")
}
