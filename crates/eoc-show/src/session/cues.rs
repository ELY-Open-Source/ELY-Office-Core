use eoc_model::{MediaStart, MediaTrack, Model, ObjectId, SlideId};

use super::{Error, Result};

/// What a page turn or a click asks of the media tracks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaCue {
    Turn {
        page: Option<SlideId>,
        reverse: bool,
    },
    Start(ObjectId),
    Stop(ObjectId),
}

/// Media in the click sequence, which follows the animated click groups of its page.
pub(super) struct Cues {
    clicks: Vec<ObjectId>,
    done: usize,
    events: Vec<MediaCue>,
}

pub(super) fn clicks(
    model: &Model,
    page: Option<SlideId>,
    narration: bool,
) -> Result<Vec<ObjectId>> {
    let mut clicks = Vec::new();
    let Some(page) = page else {
        return Ok(clicks);
    };
    for &id in model.order() {
        if model.slide_of(id)? == Some(page)
            && model.slide_media(id)?.is_some_and(|media| {
                media.start == MediaStart::InSequence
                    && (narration || media.track != MediaTrack::Narration)
            })
            && model.slide_object_visible(id)?
        {
            clicks.push(id);
        }
    }
    Ok(clicks)
}

impl Cues {
    pub fn new(model: &Model, page: SlideId, narration: bool) -> Result<Self> {
        Ok(Self {
            clicks: clicks(model, Some(page), narration)?,
            done: 0,
            events: vec![MediaCue::Turn {
                page: Some(page),
                reverse: false,
            }],
        })
    }

    /// Nothing is started again. The tracks get their players back from the checkpoint.
    pub fn restore(
        model: &Model,
        page: Option<SlideId>,
        narration: bool,
        done: usize,
    ) -> Result<Self> {
        let clicks = clicks(model, page, narration)?;
        if done > clicks.len() {
            return Err(Error::InvalidCheckpoint);
        }
        Ok(Self {
            clicks,
            done,
            events: Vec::new(),
        })
    }

    pub fn done(&self) -> usize {
        self.done
    }

    pub fn turn(&mut self, page: Option<SlideId>, clicks: Vec<ObjectId>, reverse: bool) {
        self.done = if reverse { clicks.len() } else { 0 };
        self.clicks = clicks;
        self.events.push(MediaCue::Turn { page, reverse });
    }

    /// Goes back to a page as it was left. Nothing on it starts by itself again.
    pub fn come_back(&mut self, page: SlideId, clicks: Vec<ObjectId>, done: usize) {
        self.turn(Some(page), clicks, true);
        self.done = done;
    }

    pub fn advance(&mut self) -> bool {
        let Some(&id) = self.clicks.get(self.done) else {
            return false;
        };
        self.done += 1;
        self.events.push(MediaCue::Start(id));
        true
    }

    pub fn withdraw(&mut self) -> bool {
        let Some(index) = self.done.checked_sub(1) else {
            return false;
        };
        self.done = index;
        self.events.push(MediaCue::Stop(self.clicks[index]));
        true
    }

    pub fn take(&mut self) -> Vec<MediaCue> {
        std::mem::take(&mut self.events)
    }
}
