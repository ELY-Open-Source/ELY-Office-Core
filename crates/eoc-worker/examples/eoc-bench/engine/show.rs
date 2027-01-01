use super::*;
use eoc::export::show::{Options, Output};
use eoc::model::{Drawing, Shape, SlideId, SlideSize};
use eoc::show::media::{Command as MediaCommand, Player, State as MediaState};
use eoc::show::session::{Audience, Command, Mode, Show, Start, Targets};

const SCREEN: u64 = 1;
const WIDTH: u64 = 1920;

#[derive(Default)]
pub(super) struct Live {
    show: Option<Show>,
    player: Option<Player>,
    /// The fixed logical clock of the trajectory.
    now: u64,
}

fn slide(snapshot: &Snapshot, index: usize) -> Result<SlideId> {
    match snapshot.model().slides().get(index) {
        Some(&id) => Ok(id),
        None => refuse("target:slide"),
    }
}

fn paint(session: &Session<'_>, open: &mut Open, page: SlideId) -> Outcome {
    let snapshot = open.snapshot(session)?;
    let Some(size) = snapshot.model().slide_size() else {
        return refuse("slide_size");
    };
    let dpi = (WIDTH * 914_400 + size.width_emu / 2) / size.width_emu;
    let options = Options {
        hidden: true,
        ..Options::default()
    };
    let mut output = Output::new(&snapshot, &[page], &mut open.fonts, &options).map_err(code)?;
    let image = output
        .image(0, dpi as u32, [255; 4], &mut || false)
        .map_err(code)?;
    Ok(Reply {
        artifact: Some(Artifact::Pixels),
        facts: facts([
            ("width", json!(image.width)),
            ("height", json!(image.height)),
        ]),
        payload: image.rgba,
        ..Reply::default()
    })
}

fn paint_target(session: &Session<'_>, open: &mut Open, job: &Job) -> Outcome {
    let page = slide(&open.snapshot(session)?, job.index("slide"))?;
    paint(session, open, page)
}

/// A new presentation has nothing to type into yet.
fn add_text_box(session: &Session<'_>, open: &mut Open, job: &Job) -> Result<()> {
    let text = job.text("text")?;
    let snapshot = open.snapshot(session)?;
    let page = slide(&snapshot, 0)?;
    let missing = snapshot.model().slide_size().is_none();
    session
        .document(open.id)
        .map_err(code)?
        .edit(snapshot.version(), |tx| {
            if missing {
                tx.set_slide_size(SlideSize {
                    width_emu: 12_192_000,
                    height_emu: 6_858_000,
                })?;
            }
            let drawing = Drawing {
                left_emu: 1_000_000,
                top_emu: 1_000_000,
                width_emu: 8_000_000,
                height_emu: 2_000_000,
                shape: Shape::TextBox(text.into()),
            };
            tx.insert_on_slide(page, drawing).map(drop)
        })
        .map_err(code)?;
    Ok(())
}

fn type_text(session: &Session<'_>, open: &mut Open, job: &Job) -> Result<()> {
    if open.caret.is_none() {
        let snapshot = open.snapshot(session)?;
        let target = EditTarget::Object(target_object(&snapshot, job.index("object"))?);
        let byte = job.index("byte");
        session
            .select_text(
                &mut open.view,
                snapshot.version(),
                target,
                eoc::Position::Utf8(byte),
                eoc::SelectMode::Replace,
            )
            .map_err(code)?;
        open.caret = Some((target, byte));
    }
    doc::type_at_caret(session, open, job)
}

fn start(session: &Session<'_>, open: &mut Open, job: &Job) -> Result<()> {
    let snapshot = open.snapshot(session)?;
    let from = match job.number("start_slide") {
        Some(index) => Start::Current(slide(&snapshot, index as usize)?),
        None => Start::Beginning,
    };
    let targets = Targets {
        audience: SCREEN,
        presenter: None,
    };
    let show = Show::new(&snapshot, from, Mode::Fullscreen, targets, 0).map_err(code)?;
    open.show.show = Some(show);
    open.show.now = 0;
    Ok(())
}

fn command(open: &mut Open, command: Command<'_>, now: u64) -> Result<bool> {
    let Some(show) = &mut open.show.show else {
        return refuse("unprepared");
    };
    open.show.now = now;
    show.command(command, now).map_err(code)
}

/// The complete state of the audience frame. Pixels of posed layers need the host's compositor.
fn frame(session: &Session<'_>, open: &Open) -> Outcome {
    let Some(show) = &open.show.show else {
        return refuse("unprepared");
    };
    let (_, audience) = show.audience(SCREEN).map_err(code)?;
    let Audience::Slide(page) = audience else {
        return wrong("no_slide");
    };
    let snapshot = open.snapshot(session)?;
    let index = snapshot
        .model()
        .slides()
        .iter()
        .position(|&s| s == page.slide);
    let mut payload = Vec::new();
    for pose in page.layers.values() {
        payload.push(u8::from(pose.visible));
        let [x, y] = pose.offset_emu;
        let [wide, high] = pose.stretch;
        let uncovered = pose.mask.map_or(1., |mask| mask.progress);
        for value in [
            pose.opacity,
            pose.scale,
            x,
            y,
            wide,
            high,
            pose.turn,
            pose.shear,
            uncovered,
        ] {
            payload.extend(value.to_le_bytes());
        }
    }
    let visible = page.layers.values().filter(|p| p.visible).count();
    Ok(Reply {
        artifact: Some(Artifact::Instructions),
        facts: facts([
            ("slide", json!(index)),
            ("layers", json!(page.layers.len())),
            ("visible_layers", json!(visible)),
            ("in_transition", json!(page.transition.is_some())),
        ]),
        payload,
        ..Reply::default()
    })
}

fn open_player(session: &Session<'_>, open: &mut Open, job: &Job) -> Result<()> {
    let snapshot = open.snapshot(session)?;
    let page = slide(&snapshot, job.index("slide"))?;
    let object = target_object(&snapshot, job.need("object")? as usize)?;
    let duration = job.need("duration_ms")?;
    let player = Player::open(&snapshot, page, object, duration, None).map_err(code)?;
    open.show.player = Some(player);
    Ok(())
}

pub(super) fn setup(session: &Session<'_>, open: &mut Open, job: &Job) -> Result<()> {
    use Operation::*;
    match job.operation {
        TurnPage | JumpPage | TransitionTurn | Animate => start(session, open, job)?,
        PlayMedia | SeekMedia => {
            open_player(session, open, job)?;
            if let (SeekMedia, Some(player)) = (job.operation, &mut open.show.player) {
                player.command(MediaCommand::Play, 0).map_err(code)?;
            }
        }
        Save | SaveAs | Reopen | Undo | Redo => type_text(session, open, job)?,
        _ => {}
    }
    if job.operation == Redo {
        doc::step(session, open, true)?;
    }
    Ok(())
}

pub(super) fn run(session: &Session<'_>, open: &mut Open, job: &Job) -> Outcome {
    use Operation::*;
    match job.operation {
        New => {
            add_text_box(session, open, job)?;
            paint_target(session, open, job)
        }
        Open | Reopen => {
            let shown = paint_target(session, open, job)?;
            type_text(session, open, job)?;
            let edited = paint_target(session, open, job)?;
            if edited.payload == shown.payload {
                return wrong("unchanged_view");
            }
            Ok(edited)
        }
        FullyAvailable => {
            let snapshot = open.snapshot(session)?;
            let count = snapshot.model().slides().len();
            let mut result = paint(session, open, slide(&snapshot, count.wrapping_sub(1))?)?;
            let found = matches(session, open, job)?;
            result.facts.insert("matches".into(), json!(found));
            result.facts.insert("slides".into(), json!(count));
            Ok(result)
        }
        Type => {
            type_text(session, open, job)?;
            paint_target(session, open, job)
        }
        Drag => {
            let snapshot = open.snapshot(session)?;
            let id = target_object(&snapshot, job.index("object"))?;
            let Object::Drawing(drawing) = snapshot.model().object(id).map_err(code)? else {
                return refuse("target:object");
            };
            let mut moved = drawing.clone();
            moved.left_emu += job.need("move_emu")? as i64;
            session
                .document(open.id)
                .and_then(|d| {
                    d.edit(snapshot.version(), |tx| {
                        tx.replace(id, Object::Drawing(moved))
                    })
                })
                .map_err(code)?;
            paint_target(session, open, job)
        }
        Undo | Redo => {
            doc::step(session, open, job.operation == Undo)?;
            paint_target(session, open, job)
        }
        StartShow => {
            start(session, open, job)?;
            let state = frame(session, open)?;
            if state.facts["layers"] != state.facts["visible_layers"] {
                return refuse("posed_first_slide");
            }
            let page = open.show.show.as_ref().map(Show::current);
            let Some(Ok(Some(page))) = page else {
                return wrong("no_slide");
            };
            let mut result = paint(session, open, page)?;
            result.facts.extend(state.facts);
            Ok(result)
        }
        TurnPage => {
            let now = open.show.now;
            command(open, Command::NextPage, now)?;
            frame(session, open)
        }
        JumpPage => {
            let page = slide(&open.snapshot(session)?, job.need("slide")? as usize)?;
            let now = open.show.now;
            command(open, Command::Jump(page), now)?;
            frame(session, open)
        }
        TransitionTurn => {
            let now = open.show.now;
            command(open, Command::NextPage, now)?;
            // The first frame past zero is the first that can differ from the old page.
            command(open, Command::Tick, now + 1)?;
            let result = frame(session, open)?;
            if result.facts["in_transition"] != json!(true) {
                return wrong("no_transition");
            }
            Ok(result)
        }
        Animate => {
            let now = open.show.now;
            command(open, Command::Advance, now)?;
            command(open, Command::Tick, now + job.need("sample_ms")?)?;
            frame(session, open)
        }
        PlayMedia | SeekMedia => {
            let Some(player) = &mut open.show.player else {
                return refuse("unprepared");
            };
            let action = if job.operation == PlayMedia {
                MediaCommand::Play
            } else {
                MediaCommand::Seek(job.need("position_ms")?)
            };
            let status = player.command(action, 0).map_err(code)?;
            let request = player.request();
            Ok(Reply {
                artifact: Some(Artifact::Instructions),
                facts: facts([
                    ("playing", json!(status.state == MediaState::Playing)),
                    ("position_ms", json!(request.position_ms())),
                    ("media_bytes", json!(player.data().len())),
                ]),
                payload: request.position_ms().to_le_bytes().to_vec(),
                ..Reply::default()
            })
        }
        ExportPdf => {
            let snapshot = open.snapshot(session)?;
            let content = Content::Slides {
                slides: snapshot.model().slides().to_vec(),
                options: Options::default(),
            };
            portable(&snapshot, &open.fonts, content, job)
        }
        ExportImage => {
            let snapshot = open.snapshot(session)?;
            let slides = [slide(&snapshot, job.index("slide"))?];
            let mut output = Output::new(&snapshot, &slides, &mut open.fonts, &Options::default())
                .map_err(code)?;
            let pages = output.pages().len();
            let bytes = output.png(0, 144, [255; 4], &mut || false).map_err(code)?;
            commit(&bytes, &job.output)?;
            Ok(Reply {
                artifact: Some(Artifact::File),
                facts: facts([("pages", json!(pages))]),
                ..Reply::default()
            })
        }
        _ => refuse("operation"),
    }
}
