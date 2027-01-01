use eoc::model::{ObjectId, SlideTransition, Snapshot};
use eoc::show::session::{Audience, AudiencePage, Command, Mode, Show, Start, Status, Targets};
use eoc::show::timeline::{Frame, Part, Pose};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::cancel::Cancel;
use crate::error::{Failure, Result};
use crate::pages::slides;
use crate::places::Places;
use crate::strict;

pub const KIND: &str = "script";
const VERSION: u64 = 1;
const SCREEN: u64 = 1;

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Begin {
    Slide { slide: u32 },
    Custom { custom: String },
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
enum Input {
    Advance,
    NextPage,
    PreviousStep,
    PreviousPage,
    Jump { slide: u32 },
    Object { object: usize },
    Bookmark { object: usize, name: String },
    Black { on: bool },
    Pause,
    Resume,
    ToggleTimer,
    ResetTimer,
    Exit,
}

#[derive(Clone, Debug)]
struct Event {
    at_ms: u64,
    input: Input,
}

/// Timed input for a presentation and the logical moments to look at.
#[derive(Clone, Debug, Default)]
pub struct Script {
    start: Option<Begin>,
    events: Vec<Event>,
    samples: Vec<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    start: Option<Begin>,
    #[serde(default)]
    events: Vec<Value>,
    samples: Vec<u64>,
}

impl Script {
    pub fn at(samples: Vec<u64>) -> Result<Self> {
        Self {
            samples,
            ..Self::default()
        }
        .check(KIND)
    }

    pub fn read(bytes: &[u8]) -> Result<Self> {
        Self::from_members(strict::read(bytes, KIND, VERSION)?, KIND)
    }

    pub fn from_members(map: Map<String, Value>, kind: &'static str) -> Result<Self> {
        let body: Body = strict::typed(map.into(), kind)?;
        let events = body
            .events
            .into_iter()
            .enumerate()
            .map(|(index, value)| {
                let invalid = || {
                    Failure::argument("InvalidEvent")
                        .with("file_kind", kind)
                        .with("event", index)
                };
                let Value::Object(mut map) = value else {
                    return Err(invalid());
                };
                let at_ms = map
                    .remove("at_ms")
                    .and_then(|v| v.as_u64())
                    .ok_or_else(invalid)?;
                let input = serde_json::from_value(map.into()).map_err(|_| invalid())?;
                Ok(Event { at_ms, input })
            })
            .collect::<Result<_>>()?;
        Self {
            start: body.start,
            events,
            samples: body.samples,
        }
        .check(kind)
    }

    fn check(self, kind: &'static str) -> Result<Self> {
        if self.samples.is_empty()
            || !self.samples.is_sorted_by(|a, b| a < b)
            || !self.events.is_sorted_by_key(|event| event.at_ms)
        {
            return Err(Failure::argument("InvalidTime").with("file_kind", kind));
        }
        Ok(self)
    }
}

/// What the audience sees at one logical moment.
pub struct Moment {
    pub at_ms: u64,
    pub state: Value,
    pub frame: Option<Frame>,
    pub entrance: Option<(Frame, SlideTransition, u32)>,
}

fn frame(show: &Show, page: AudiencePage) -> Result<Frame> {
    Ok(Frame {
        version: show.version()?,
        slide: page.slide,
        elapsed_ms: show.elapsed_ms()?,
        size: page.size,
        display: page.display,
        fields: page.fields,
        layers: page.layers,
        steps: page.steps,
    })
}

fn layer(places: &Places<'_>, (id, part): &(ObjectId, Part), pose: &Pose) -> Value {
    let part = match part {
        Part::Object => json!("object"),
        Part::Background => json!("background"),
        Part::Text { start, end } => json!({ "bytes": [start, end] }),
        Part::ChartFrame => json!("chart_frame"),
        Part::Series(index) => json!({ "series": index }),
        Part::Category(index) => json!({ "category": index }),
        Part::Point { series, category } => json!({ "series": series, "category": category }),
    };
    json!({
        "at": places.object(*id),
        "part": part,
        "visible": pose.visible,
        "opacity": pose.opacity,
        "scale": pose.scale,
        "stretch": pose.stretch,
        "turn_degrees": pose.turn,
        "shear": pose.shear,
        "offset_emu": pose.offset_emu,
        "mask": pose.mask.map(|mask| json!({
            "pattern": format!("{:?}", mask.pattern),
            "entering": mask.entering,
            "progress": mask.progress,
        })),
    })
}

struct Player<'a> {
    snapshot: &'a Snapshot,
    places: &'a Places<'a>,
    show: Show,
}

impl Player<'_> {
    fn tick(&mut self, at_ms: u64) -> Result<()> {
        if self.show.status() == Status::Exited {
            return Ok(());
        }
        self.show.command(Command::Tick, at_ms)?;
        Ok(())
    }

    fn object(&self, index: usize) -> Result<ObjectId> {
        let order = self.snapshot.model().order();
        order
            .get(index)
            .copied()
            .ok_or_else(|| Failure::argument("MissingObject").with("objects", order.len()))
    }

    fn apply(&mut self, event: &Event) -> Result<()> {
        self.tick(event.at_ms)?;
        let command = match &event.input {
            Input::Advance => Command::Advance,
            Input::NextPage => Command::NextPage,
            Input::PreviousStep => Command::PreviousStep,
            Input::PreviousPage => Command::PreviousPage,
            Input::Jump { slide } => {
                Command::Jump(slides(self.snapshot, std::slice::from_ref(&(*slide..=*slide)))?[0])
            }
            Input::Object { object } => Command::Object(self.object(*object)?),
            Input::Bookmark { object, name } => Command::Bookmark {
                media: self.object(*object)?,
                name,
            },
            Input::Black { on } => Command::Black(*on),
            Input::Pause => Command::Pause,
            Input::Resume => Command::Resume,
            Input::ToggleTimer => Command::ToggleTimer,
            Input::ResetTimer => Command::ResetTimer,
            Input::Exit => Command::Exit,
        };
        self.show.command(command, event.at_ms)?;
        Ok(())
    }

    fn sample(&mut self, at_ms: u64) -> Result<Moment> {
        self.tick(at_ms)?;
        let status = self.show.status();
        let mut state = json!({ "at_ms": at_ms, "status": format!("{status:?}") });
        let mut moment = Moment {
            at_ms,
            state: Value::Null,
            frame: None,
            entrance: None,
        };
        if status == Status::Exited {
            moment.state = state;
            return Ok(moment);
        }
        match self.show.audience(SCREEN)?.1 {
            Audience::Black => state["view"] = "black".into(),
            Audience::End => state["view"] = "end".into(),
            Audience::Slide(page) => {
                state["view"] = "slide".into();
                state["slide"] = self.places.slide(page.slide).into();
                state["layers"] = page
                    .layers
                    .iter()
                    .map(|(key, pose)| layer(self.places, key, pose))
                    .collect();
                if let Some(timer) = &page.countdown {
                    state["countdown"] =
                        json!({ "remaining_ms": timer.remaining_ms, "running": timer.running });
                }
                if let Some(entering) = page.transition {
                    state["transition"] = json!({
                        "from": self.places.slide(entering.from),
                        "effect": format!("{:?}", entering.effect),
                        "duration_ms": entering.duration_ms,
                        "progress_ms": entering.progress_ms,
                    });
                    let transition = *self.snapshot.model().slide_transition(page.slide)?;
                    moment.entrance = self
                        .show
                        .transition_frames()?
                        .map(|[from, _]| (from, transition, entering.progress_ms));
                }
                moment.frame = Some(frame(&self.show, page)?);
            }
        }
        moment.state = state;
        Ok(moment)
    }
}

/// Replay a script on a logical clock. Events at a sampled time are applied first.
pub fn play(snapshot: &Snapshot, script: &Script, cancel: &Cancel) -> Result<Vec<Moment>> {
    let start = match &script.start {
        None => Start::Beginning,
        Some(Begin::Slide { slide }) => {
            Start::Current(slides(snapshot, std::slice::from_ref(&(*slide..=*slide)))?[0])
        }
        Some(Begin::Custom { custom }) => Start::Custom(custom),
    };
    let targets = Targets {
        audience: SCREEN,
        presenter: None,
    };
    let places = Places::new(snapshot);
    let mut player = Player {
        snapshot,
        places: &places,
        show: Show::new(snapshot, start, Mode::Window, targets, 0)?,
    };
    let mut events = script.events.iter().enumerate().peekable();
    let mut moments = Vec::new();
    for &at_ms in &script.samples {
        while let Some((index, event)) = events.next_if(|(_, event)| event.at_ms <= at_ms) {
            cancel.check()?;
            player
                .apply(event)
                .map_err(|failure| places.locate(failure).with("event", index))?;
        }
        moments.push(
            player
                .sample(at_ms)
                .map_err(|failure| places.locate(failure))?,
        );
    }
    Ok(moments)
}
