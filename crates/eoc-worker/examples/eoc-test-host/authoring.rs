//! Path, easing and trigger authoring: the kernel's edits, files, playback positions and PDF.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use eoc::export::show::{Options, Output};
use eoc::model::{
    AnimationEffect, AnimationEnd, AnimationStart, Drawing, EditTarget, Model, Object, ObjectId,
    Segment, SlideAnimation, SlideId, Snapshot, Transaction, VectorPath,
};
use eoc::render::SlideHitMap;
use eoc::show::session::{Audience, Click, Command, Input, Mode, Show, Start, Targets};
use eoc::show::timeline::{Part, Pose, Timeline, Trigger};
use eoc::storage::{Storage, Target, Write};
use eoc::text::Fonts;
use eoc::{SaveTarget, Session, Source};
use serde_json::{Map, Value, json};

use super::commands::{Step, Stop, broken, int, list, matches, missing, text};
use super::{Case, Failure, Outcome, check, invalid};

const DECK: &[u8] = include_bytes!("../../../../tests/fixtures/show.pptx");
const WORDS: &[u8] = include_bytes!("../../../../tests/fixtures/fonts/Deck/font.ttf");
const LATN: &[u8] = include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf");
/// The number that the file gives to the first shape after the root group.
const FIRST: i64 = 2;
const STAGE: &str = "authoring";

fn fail(error: impl std::fmt::Debug) -> Failure {
    Failure {
        stage: STAGE,
        code: format!("{error:?}"),
    }
}

fn settle<T>(step: Step<T>) -> Result<T, Failure> {
    step.map_err(|stop| match stop {
        Stop::Refused(code) => Failure { stage: STAGE, code },
        Stop::Broken(failure) => failure,
    })
}

/// A directory of its own for the files of one case.
pub struct Room(pub PathBuf);

impl Room {
    pub fn new() -> Result<Self, Failure> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("eoc-replay-{}-{number}", std::process::id());
        // The runner starts the host without an environment, so no system folder is known.
        let host = std::env::current_exe()?;
        let path = host.parent().ok_or_else(invalid)?.join(name);
        fs::create_dir_all(path.join("files"))?;
        Ok(Self(path))
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.0.join("files").join(name)
    }

    pub fn created(&self) -> Result<Vec<String>, Failure> {
        let mut names = Vec::new();
        for entry in fs::read_dir(self.0.join("files"))? {
            names.push(entry?.file_name().to_string_lossy().into_owned());
        }
        names.sort();
        Ok(names)
    }

    fn save(&self, session: &Session<'_>, snapshot: &Snapshot, path: &Path) -> Outcome {
        let target = Target::new_file(path).map_err(fail)?;
        let bytes = session
            .encode(snapshot, SaveTarget::NewFile)
            .map_err(fail)?;
        let write = Write::copy(snapshot, bytes, target).map_err(fail)?;
        let storage = Storage::open(&self.0.join("records"))?;
        storage
            .commit(write, &AtomicBool::new(false))
            .map(drop)
            .map_err(fail)
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!("stage=cleanup kind={:?}", error.kind());
        }
    }
}

struct Deck {
    session: Session<'static>,
    snapshot: Snapshot,
    page: SlideId,
    shapes: Vec<ObjectId>,
}

impl Deck {
    fn read(bytes: &[u8]) -> Result<Self, Failure> {
        let mut session = Session::default();
        let id = session.open_bytes(bytes).map_err(fail)?;
        let snapshot = session.document(id)?.snapshot()?;
        Self::of(session, snapshot)
    }

    fn load(path: &Path) -> Result<Self, Failure> {
        // The original stays closed: the case only looks at what the file holds.
        let file = File::open(path)?;
        let mut session = Session::default();
        let id = session
            .open(Source {
                file: &file,
                credential: None,
            })
            .map_err(fail)?;
        drop(session.document(id)?.snapshot()?);
        Self::read(&fs::read(path)?)
    }

    fn of(session: Session<'static>, snapshot: Snapshot) -> Result<Self, Failure> {
        let page = *snapshot.model().slides().first().ok_or_else(invalid)?;
        let shapes = snapshot
            .model()
            .page_objects()?
            .remove(&page)
            .ok_or_else(invalid)?;
        Ok(Self {
            session,
            snapshot,
            page,
            shapes,
        })
    }

    fn object(&self, number: i64) -> Step<ObjectId> {
        usize::try_from(number - FIRST)
            .ok()
            .and_then(|at| self.shapes.get(at))
            .copied()
            // A number that the slide does not have is asked for with an object it never had.
            .map_or_else(stranger, Ok)
    }

    fn number(&self, id: ObjectId) -> Option<i64> {
        let at = self.shapes.iter().position(|other| *other == id)?;
        Some(at as i64 + FIRST)
    }

    fn change(&mut self, apply: impl FnOnce(&mut Transaction<'_>) -> Step) -> Step {
        let doc = self.session.document(self.snapshot.version().document)?;
        let mut stopped = None;
        let result = doc.edit(self.snapshot.version(), |tx| {
            apply(tx).map_err(|stop| {
                stopped = Some(stop);
                eoc::model::ModelError::Cancelled
            })
        });
        match stopped {
            Some(stop) => Err(stop),
            None => {
                self.snapshot = result?;
                Ok(())
            }
        }
    }

    /// Adds the motion, or replaces the one that the same object already has.
    fn author(&mut self, spec: &Value, replace: bool) -> Step {
        let target = self.object(int(&spec["target"])?)?;
        let size = self
            .snapshot
            .model()
            .slide_size()
            .ok_or_else(|| missing("size"))?;
        let delta = [
            int::<i64>(&spec["line_delta_emu"][0])? as f64 / size.width_emu as f64,
            int::<i64>(&spec["line_delta_emu"][1])? as f64 / size.height_emu as f64,
        ];
        let path = AnimationEffect::Path(format!("M 0 0 L {} {} E", delta[0], delta[1]));
        let mut item = SlideAnimation::new(target, path);
        item.start = match text(&spec["start"])? {
            "with_previous" => AnimationStart::WithPrevious,
            "object_click" => AnimationStart::Object(self.object(int(&spec["trigger"])?)?),
            other => return Err(broken(other)),
        };
        item.duration_ms = int(&spec["duration_ms"])?;
        item.exit = match text(&spec["fill"])? {
            "hold" => AnimationEnd::Hold,
            other => return Err(broken(other)),
        };
        let share = |key: &str| spec[key].as_f64().unwrap_or(0.) / 100.;
        item.accelerate = share("accel_pct");
        item.decelerate = share("decel_pct");
        let page = self.page;
        self.change(|tx| {
            let all = tx.model().slide_animations(page)?;
            if replace {
                let at = all
                    .iter()
                    .position(|other| other.target == target)
                    .ok_or_else(|| missing("effect"))?;
                Ok(tx.replace_animation(page, at, item)?)
            } else {
                let end = all.len();
                Ok(tx.insert_animation(page, end, item)?)
            }
        })
    }

    /// What the model holds for the title and the click sequence, in the words of the case.
    fn state(&self, title: ObjectId) -> Step<(Value, Value)> {
        let model = self.snapshot.model();
        let size = model.slide_size().ok_or_else(|| missing("size"))?;
        let (mut effects, mut main) = (Vec::new(), Vec::new());
        for item in model.slide_animations(self.page)? {
            if item.target != title {
                if item.start == AnimationStart::Click {
                    main.push(self.number(item.target));
                }
                continue;
            }
            let AnimationEffect::Path(source) = &item.effect else {
                return Err(broken(&item.effect));
            };
            let path = VectorPath::motion(source, size)?;
            let [Segment::Move([0, 0]), Segment::Line(delta)] = path.segments.as_slice() else {
                return Err(broken(path));
            };
            let mut seen = Map::new();
            seen.insert("target".into(), json!(self.number(item.target)));
            let start = match item.start {
                AnimationStart::WithPrevious => "with_previous",
                AnimationStart::Object(id) => {
                    seen.insert("trigger".into(), json!(self.number(id)));
                    "object_click"
                }
                _ => return Err(broken(&item.start)),
            };
            seen.insert("start".into(), json!(start));
            seen.insert("line_delta_emu".into(), json!(delta));
            seen.insert("duration_ms".into(), json!(item.duration_ms));
            let fill = match item.exit {
                AnimationEnd::Hold => "hold",
                _ => return Err(broken(item.exit)),
            };
            seen.insert("fill".into(), json!(fill));
            for (key, share) in [
                ("accel_pct", item.accelerate),
                ("decel_pct", item.decelerate),
            ] {
                if share != 0. {
                    seen.insert(key.into(), json!(share * 100.));
                }
            }
            effects.push(Value::Object(seen));
        }
        let main = match main.as_slice() {
            [one] => json!(one),
            other => json!(other),
        };
        Ok((json!(effects), main))
    }

    fn frame(&self, id: ObjectId) -> Step<&Drawing> {
        match self.snapshot.model().object(id)? {
            Object::Drawing(drawing) => Ok(drawing),
            other => Err(broken(other)),
        }
    }

    fn rect(&self, id: ObjectId) -> Step<Value> {
        let place = self.frame(id)?;
        Ok(json!([
            place.left_emu,
            place.top_emu,
            place.width_emu,
            place.height_emu
        ]))
    }
}

fn stranger() -> Step<ObjectId> {
    Ok(Model::default().insert(Object::Paragraph("1".into()))?)
}

fn fonts() -> Result<Fonts, Failure> {
    let mut fonts = Fonts::default();
    for face in [WORDS, LATN] {
        fonts.add_embedded(face.into()).map_err(fail)?;
    }
    fonts.alias("Arial", "EOC-Deck").map_err(fail)?;
    Ok(fonts)
}

fn agree(at: &'static str, seen: &Value, want: &Value) -> Outcome {
    if matches(seen, want, 0.) {
        return Ok(());
    }
    Err(Failure {
        stage: at,
        code: format!("{seen}, expected {want}"),
    })
}

fn describe(deck: &Deck, title: ObjectId, want: &Value, prefix: &str) -> Outcome {
    let (effects, main) = settle(deck.state(title))?;
    agree("effects", &effects, &want[format!("{prefix}title_effects")])?;
    agree("clicks", &main, &want[format!("{prefix}main_click_target")])
}

/// The deck of `before`: the sample with the effect that an earlier case wrote.
fn prepare(case: &Case, room: &Room) -> Result<(Deck, ObjectId), Failure> {
    let mut deck = Deck::read(DECK)?;
    for effect in settle(list(&case.before["title_effects"]))? {
        settle(deck.author(effect, false))?;
        let path = room.0.join("prepared.pptx");
        room.save(&deck.session, &deck.snapshot, &path)?;
        deck = Deck::load(&path)?;
    }
    let title = settle(deck.object(settle(int(&case.before["title"]))?))?;
    agree(
        "before",
        &settle(deck.rect(title))?,
        &case.before["title_emu"],
    )?;
    describe(&deck, title, &case.before, "")?;
    Ok((deck, title))
}

fn change(input: &Value) -> Result<(&Value, bool), Failure> {
    match (&input["add_motion"], &input["set_motion"]) {
        (spec, Value::Null) if spec.is_object() => Ok((spec, false)),
        (Value::Null, spec) if spec.is_object() => Ok((spec, true)),
        _ => Err(invalid()),
    }
}

pub fn sdk(case: &Case) -> Outcome {
    let room = Room::new()?;
    let (mut deck, title) = prepare(case, &room)?;
    let start = deck.snapshot.clone();
    let revision = |deck: &Deck| -> Result<i64, Failure> {
        let base = settle(int::<i64>(&case.before["revision"]))?;
        let step = deck.snapshot.version().revision - start.version().revision;
        Ok(base + step as i64)
    };
    let (spec, replace) = change(&case.input)?;
    settle(deck.author(spec, replace))?;
    agree(
        "revision",
        &json!(revision(&deck)?),
        &case.observe["revision"],
    )?;
    describe(&deck, title, &case.observe, "")?;
    let doc = deck.session.document(start.version().document)?;
    let undone = doc.undo(deck.snapshot.version())?;
    check(
        undone.content_id() == start.content_id()
            && !doc.can_undo(undone.version())?
            && case.observe["undo_steps"] == 1,
        STAGE,
        "undo",
    )?;
    deck.snapshot = doc.redo(undone.version())?;
    let name = settle(text(&case.input["save_as"]))?;
    let path = room.file(name);
    room.save(&deck.session, &deck.snapshot, &path)?;
    check(
        case.input["reopen"] == name && room.created()? == [name],
        STAGE,
        "file",
    )?;
    let copy = Deck::load(&path)?;
    let (effects, main) = settle(copy.state(settle(copy.object(FIRST))?))?;
    agree(
        "reopened",
        &effects,
        &case.observe["reopened_title_effects"],
    )?;
    agree("reopened", &main, &case.observe["main_click_target"])?;

    let room = Room::new()?;
    let (mut deck, title) = prepare(case, &room)?;
    let before = deck.snapshot.clone();
    let (spec, replace) = change(&case.failure["input"])?;
    match deck.author(spec, replace) {
        Err(Stop::Refused(code)) => eprintln!("case={} stage=refusal code={code}", case.id),
        Err(Stop::Broken(failure)) => return Err(failure),
        Ok(()) => return Err(Failure::assertion("refusal", "accepted")),
    }
    let want = &case.failure["observe"];
    let doc = deck.session.document(before.version().document)?;
    let current = doc.snapshot()?;
    check(
        current.version() == before.version()
            && !doc.can_undo(current.version())?
            && want["undo_steps"] == 0
            && want["revision"] == case.before["revision"],
        "keep",
        "history",
    )?;
    describe(&deck, title, want, "")?;
    agree("keep", &json!(room.created()?), &want["created"])
}

struct Course<'a> {
    deck: &'a Deck,
    title: ObjectId,
    /// Objects whose visibility the case records.
    watched: Vec<ObjectId>,
}

type Layers = BTreeMap<(ObjectId, Part), Pose>;

impl Course<'_> {
    fn visible(&self, layers: &Layers) -> Value {
        let shown = |id: &&ObjectId| {
            layers
                .get(&(**id, Part::Object))
                .is_none_or(|pose| pose.visible && pose.opacity > 0.)
        };
        let seen = self.watched.iter().filter(shown);
        json!(seen.map(|id| self.deck.number(*id)).collect::<Vec<_>>())
    }

    /// Plays the recorded clicks. `run` moves the clock, with a click first when one is given.
    fn play(
        &self,
        spec: &Value,
        mut run: impl FnMut(u64, Option<&Value>) -> Step<(Layers, usize)>,
    ) -> Step<Value> {
        let place = self.deck.frame(self.title)?;
        let (mut x, mut y) = (Vec::new(), Vec::new());
        let mut out = Map::new();
        for (n, at) in list(&spec["sample_ms"])?.iter().enumerate() {
            let at = at.as_u64().ok_or_else(|| broken("time"))?;
            let (layers, clicks) = run(at, (n == 0).then_some(&spec["click"]))?;
            let offset = layers
                .get(&(self.title, Part::Object))
                .map_or([0.; 2], |pose| pose.offset_emu);
            x.push((place.left_emu as f64 + offset[0]).round() as i64);
            y.push((place.top_emu as f64 + offset[1]).round() as i64);
            if at == 1000 {
                out.insert("main_clicks".into(), json!(clicks));
                out.insert("visible_at_1000_ms".into(), self.visible(&layers));
            }
        }
        out.insert("title_x_emu".into(), json!(x));
        y.dedup();
        out.insert(
            "title_y_emu".into(),
            match y.as_slice() {
                [one] => json!(one),
                other => json!(other),
            },
        );
        if let Some(at) = spec["then"]["at_ms"].as_u64() {
            run(at, Some(&spec["then"]["click"]))?;
            let (layers, clicks) = run(1600, None)?;
            out.insert("main_clicks_at_1600_ms".into(), json!(clicks));
            out.insert("visible_at_1600_ms".into(), self.visible(&layers));
        }
        Ok(Value::Object(out))
    }

    fn preview(&self, spec: &Value) -> Step<Value> {
        let deck = self.deck;
        let mut timeline = Timeline::new(&deck.snapshot, deck.page).map_err(broken)?;
        self.play(spec, |at, click| {
            if let Some(click) = click {
                let trigger = if click == "background" {
                    Trigger::Advance
                } else {
                    Trigger::Object(deck.object(int(click)?)?)
                };
                if !timeline.trigger(trigger, at).map_err(broken)? {
                    return Err(broken("the click did nothing"));
                }
            }
            let frame = timeline.sample(at).map_err(broken)?;
            Ok((frame.layers, timeline.click_groups().map_err(broken)?.0))
        })
    }

    fn show(&self, spec: &Value, fonts: &mut Fonts) -> Step<Value> {
        let deck = self.deck;
        let size = deck
            .snapshot
            .model()
            .slide_size()
            .ok_or_else(|| missing("size"))?;
        let map = SlideHitMap::new(&deck.snapshot, deck.page, fonts).map_err(broken)?;
        let screens = Targets {
            audience: 1,
            presenter: None,
        };
        let start = Start::Current(deck.page);
        let mut show =
            Show::new(&deck.snapshot, start, Mode::Window, screens, 0).map_err(broken)?;
        self.play(spec, |at, click| {
            if let Some(click) = click {
                let point = if click == "background" {
                    [0.02, 0.98]
                } else {
                    let place = deck.frame(deck.object(int(click)?)?)?;
                    let middle = |at: i64, extent: u64, all: u64| {
                        ((at as f64 + extent as f64 / 2.) / all as f64) as f32
                    };
                    // The box has no fill, so only its text can be clicked. It starts at the left.
                    [
                        middle(place.left_emu, place.width_emu / 8, size.width_emu),
                        middle(place.top_emu, place.height_emu, size.height_emu),
                    ]
                };
                show.input(
                    Input::Click(Click {
                        point,
                        map: &map,
                        tolerance_emu: 0.,
                    }),
                    at,
                )
                .map_err(broken)?;
            }
            show.command(Command::Tick, at).map_err(broken)?;
            let Audience::Slide(page) = show.audience(1).map_err(broken)?.1 else {
                return Err(broken("no slide"));
            };
            let state = show.describe().map_err(broken)?;
            let line = state.timeline.ok_or_else(|| missing("timeline"))?;
            Ok((page.layers, line.clicks.started))
        })
    }
}

/// Characters of a PDF in drawing order, through the character map of each font.
fn pdf_text(pdf: &str) -> Option<String> {
    let objects: BTreeMap<&str, &str> = pdf
        .split("\nendobj\n")
        .filter_map(|part| {
            let (head, body) = part.split_once(" 0 obj\n")?;
            Some((head.rsplit('\n').next()?, body))
        })
        .collect();
    let reference = |source: &str, key: &str| -> Option<String> {
        let rest = source.split_once(key)?.1;
        Some(rest.split_ascii_whitespace().next()?.to_owned())
    };
    let mut out = String::new();
    for body in objects.values().filter(|body| body.contains(" Tj")) {
        let mut map = "";
        for line in body.lines() {
            if line.ends_with(" Tf") {
                let name = line.split_ascii_whitespace().next()?;
                let font = objects
                    .values()
                    .find_map(|page| {
                        page.split_once("/Font <<")?
                            .1
                            .split_once(&format!("{name} "))
                    })
                    .and_then(|(_, rest)| rest.split_ascii_whitespace().next())?;
                map = objects.get(reference(objects.get(font)?, "/ToUnicode ")?.as_str())?;
            } else if line.ends_with(" Tj") {
                let glyph = line.split_ascii_whitespace().rev().nth(1)?;
                let row = map.lines().find_map(|row| row.strip_prefix(glyph))?;
                let hex = row.trim().trim_start_matches('<').trim_end_matches('>');
                let units: Option<Vec<u16>> = (0..hex.len())
                    .step_by(4)
                    .map(|at| u16::from_str_radix(hex.get(at..at + 4)?, 16).ok())
                    .collect();
                out.push_str(&String::from_utf16(&units?).ok()?);
            }
        }
    }
    Some(out)
}

pub fn desktop(case: &Case) -> Outcome {
    let room = Room::new()?;
    let (deck, title) = prepare(case, &room)?;
    let version = deck.snapshot.version();
    agree(
        "display",
        &settle(deck.rect(title))?,
        &case.observe["display_title_emu"],
    )?;
    let course = Course {
        deck: &deck,
        title,
        watched: vec![title, settle(deck.object(FIRST + 1))?],
    };
    let preview = settle(course.preview(&case.input["preview"]))?;
    agree("preview", &preview, &case.observe["preview"])?;
    let mut faces = fonts()?;
    let show = settle(course.show(&case.input["slideshow"], &mut faces))?;
    agree("slideshow", &show, &case.observe["slideshow"])?;
    let doc = deck.session.document(version.document)?;
    check(
        doc.snapshot()?.version() == version
            && !doc.can_undo(version)?
            && case.observe["preview_history_delta"] == 0,
        "preview",
        "history",
    )?;

    let name = settle(text(&case.input["save_as"]))?;
    let path = room.file(name);
    room.save(&deck.session, &deck.snapshot, &path)?;
    let copy = Deck::load(&path)?;
    describe(
        &copy,
        settle(copy.object(FIRST))?,
        &case.observe,
        "reopened_",
    )?;

    let slides = settle(list(&case.input["export_pdf"]["slides"]))?;
    check(slides == [case.before["slide"].clone()], STAGE, "slides")?;
    let output = Output::new(
        &deck.snapshot,
        &[deck.page],
        &mut faces,
        &Options::default(),
    )
    .map_err(fail)?;
    let pdf = output.pdf(&mut || false).map_err(fail)?;
    let pdf = String::from_utf8_lossy(&crate::plain::plain(&pdf)).into_owned();
    let want = &case.observe["pdf"];
    let words = pdf_text(&pdf).ok_or_else(|| Failure::assertion("pdf", "text"))?;
    let heading = settle(text(&want["title_text"]))?;
    let own = settle(
        EditTarget::Object(title)
            .text(deck.snapshot.model())
            .map_err(Stop::from),
    )?;
    check(
        own == heading
            && words.contains(heading)
            && want["pages"] == pdf.matches("/Type /Page ").count(),
        "pdf",
        "title",
    )?;

    // Nothing can be created below a plain file.
    let room = Room::new()?;
    let (deck, title) = prepare(case, &room)?;
    let failure = &case.failure;
    check(failure["input"]["writable"] == false, STAGE, "writable")?;
    let blocker = room.0.join("blocker");
    fs::write(&blocker, b"1")?;
    let path = blocker.join(settle(text(&failure["input"]["save_as"]))?);
    let refused = room.save(&deck.session, &deck.snapshot, &path);
    match &refused {
        Err(error) => eprintln!("case={} stage=refusal code={}", case.id, error.code),
        Ok(()) => return Err(Failure::assertion("refusal", "accepted")),
    }
    describe(&deck, title, &failure["observe"], "")?;
    let doc = deck.session.document(deck.snapshot.version().document)?;
    check(
        doc.snapshot()?.version() == deck.snapshot.version()
            && failure["observe"]["revision"] == case.before["revision"],
        "keep",
        "history",
    )?;
    agree(
        "keep",
        &json!(room.created()?),
        &failure["observe"]["created"],
    )
}
