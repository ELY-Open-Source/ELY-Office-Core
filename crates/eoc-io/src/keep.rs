use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};
use std::fmt;
use std::marker::PhantomData;

use eoc_model::{Countdown, Model, Scoreboard, SlideSettings, TimerEnding, TimerSound, TimerSpot};
use serde::de::{MapAccess, Visitor, value::MapAccessDeserializer};
use serde::{Deserialize, Deserializer, Serialize};

use crate::{Error, Result};

const MARKER: &[u8] = b"ElyShow\n";
const LIMIT: usize = u16::MAX as usize;
const SPOTS: [(TimerSpot, &str); 4] = [
    (TimerSpot::Top, "top"),
    (TimerSpot::Center, "center"),
    (TimerSpot::Bottom, "bottom"),
    (TimerSpot::Corner, "corner"),
];
const ENDINGS: [(TimerEnding, &str); 4] = [
    (TimerEnding::None, "none"),
    (TimerEnding::Flash, "flash"),
    (TimerEnding::Confetti, "confetti"),
    (TimerEnding::Balloons, "balloons"),
];
const SOUNDS: [(TimerSound, &str); 4] = [
    (TimerSound::None, "none"),
    (TimerSound::Bell, "bell"),
    (TimerSound::Alarm, "alarm"),
    (TimerSound::Fanfare, "fanfare"),
];

fn variant<T: Copy>(options: &[(T, &str)], word: &str) -> Result<T> {
    options
        .iter()
        .find(|(_, name)| *name == word)
        .map(|&(value, _)| value)
        .ok_or(Error::InvalidShowComment)
}

fn label<T: PartialEq>(options: &[(T, &str)], value: T) -> Result<String> {
    options
        .iter()
        .find(|(key, _)| *key == value)
        .map(|&(_, name)| name.to_owned())
        .ok_or(Error::InvalidShowComment)
}

#[derive(Serialize)]
#[serde(transparent)]
struct Object<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct Fields<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for Fields<T> {
            type Value = Object<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("{}")
            }

            fn visit_map<A: MapAccess<'de>>(
                self,
                map: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(Object)
            }
        }

        deserializer.deserialize_map(Fields(PhantomData))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Comment {
    version: u64,
    slides: Vec<Object<Record>>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Record {
    score: Option<Object<Score>>,
    slide: u64,
    timer: Option<Object<Timer>>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Score {
    name: String,
    path: Option<String>,
    sheet: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Timer {
    ahead: Option<bool>,
    at: Option<[f64; 2]>,
    ending: Option<String>,
    id: u64,
    seconds: u64,
    sound: Option<String>,
    spot: String,
}

impl Timer {
    fn countdown(self, ids: &mut BTreeSet<u64>) -> Result<Countdown> {
        if self
            .at
            .is_some_and(|at| at.iter().any(|v| !(0.0..=1.0).contains(v)))
            || !ids.insert(self.id)
        {
            return Err(Error::InvalidShowComment);
        }
        let timer = Countdown {
            id: self.id,
            seconds: self.seconds,
            spot: variant(&SPOTS, &self.spot)?,
            at: self.at.map(|at| at.map(|v| v as f32)),
            ahead: self.ahead.unwrap_or(false),
            ending: variant(&ENDINGS, self.ending.as_deref().unwrap_or("none"))?,
            sound: variant(&SOUNDS, self.sound.as_deref().unwrap_or("none"))?,
        };
        timer.validate().map_err(|_| Error::InvalidShowComment)?;
        Ok(timer)
    }

    fn from_countdown(timer: Countdown) -> Result<Object<Self>> {
        let data = Self {
            id: timer.id,
            seconds: timer.seconds,
            spot: label(&SPOTS, timer.spot)?,
            at: timer.at.map(|at| at.map(f64::from)),
            ahead: Some(timer.ahead),
            ending: Some(label(&ENDINGS, timer.ending)?),
            sound: Some(label(&SOUNDS, timer.sound)?),
        };
        Ok(Object(data))
    }
}

pub(super) fn decode(comment: &[u8], total: usize) -> Result<BTreeMap<usize, SlideSettings>> {
    if comment.len() > LIMIT {
        return Err(Error::ShowCommentLimit);
    }
    let Some(json) = comment.strip_prefix(MARKER) else {
        return if comment.starts_with(b"ElyShow") {
            Err(Error::InvalidShowComment)
        } else {
            Ok(BTreeMap::new())
        };
    };
    let Object(data): Object<Comment> =
        serde_json::from_slice(json).map_err(|_| Error::InvalidShowComment)?;
    if data.version != 1 {
        return Err(Error::InvalidShowComment);
    }
    let mut settings = BTreeMap::new();
    let mut ids = BTreeSet::new();
    for Object(record) in data.slides {
        let slide = usize::try_from(record.slide).map_err(|_| Error::InvalidSlideIndex)?;
        if slide >= total {
            return Err(Error::InvalidSlideIndex);
        }
        let Entry::Vacant(entry) = settings.entry(slide) else {
            return Err(Error::InvalidSlideIndex);
        };
        let score = record.score.map(|Object(score)| Scoreboard {
            name: score.name,
            path: score.path,
            sheet: score.sheet,
        });
        let timer = record
            .timer
            .map(|Object(timer)| timer.countdown(&mut ids))
            .transpose()?;
        entry.insert(SlideSettings { score, timer });
    }
    Ok(settings)
}

fn score_data(score: &Scoreboard) -> Result<Object<Score>> {
    if score.name.len() > LIMIT
        || score.sheet.len() > LIMIT
        || score.path.as_ref().is_some_and(|path| path.len() > LIMIT)
    {
        return Err(Error::ShowCommentLimit);
    }
    Ok(Object(Score {
        name: score.name.clone(),
        path: score.path.clone(),
        sheet: score.sheet.clone(),
    }))
}

pub(super) fn encode(model: &Model) -> Result<Vec<u8>> {
    let mut output = Vec::new();
    for (slide, &id) in model.slides().iter().enumerate() {
        let settings = model.slide_settings(id)?;
        if settings.score.is_none() && settings.timer.is_none() {
            continue;
        }
        let record = Record {
            slide: u64::try_from(slide).map_err(|_| Error::InvalidSlideIndex)?,
            score: settings.score.as_ref().map(score_data).transpose()?,
            timer: settings.timer.map(Timer::from_countdown).transpose()?,
        };
        if output.is_empty() {
            output.extend_from_slice(MARKER);
            output.extend_from_slice(br#"{"slides":["#);
        } else {
            output.push(b',');
        }
        serde_json::to_writer(&mut output, &record).map_err(|_| Error::InvalidShowComment)?;
        if output.len() > LIMIT {
            return Err(Error::ShowCommentLimit);
        }
    }
    if !output.is_empty() {
        output.extend_from_slice(br#"],"version":1}"#);
        if output.len() > LIMIT {
            return Err(Error::ShowCommentLimit);
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests;
