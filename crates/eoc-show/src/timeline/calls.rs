//! When the media calls of a page are due. Each one is handed out once, however often one looks.
use eoc_model::{AnimationEnd, MediaCall, ObjectId};

use super::{Result, Timeline};

/// One call that became due on the page's own clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Due {
    pub object: ObjectId,
    pub call: MediaCall,
    /// The clip returns to its first picture when it ends.
    pub rewind: bool,
    pub at_ms: u64,
}

#[derive(Clone, Copy, PartialEq)]
enum Standing {
    Stopped,
    Playing,
    Paused,
}

impl Timeline {
    /// How often a call was due by now, and when it was due last.
    fn passed(&self, index: usize, now_ms: u64) -> (u64, u64) {
        let (cue, item) = (&self.cues[index], &self.items[index]);
        let group = &self.groups[cue.group];
        let Some(started) = group.at_ms.filter(|_| !group.completed) else {
            return (0, 0);
        };
        let cut = group.cut(cue, item);
        let until = cut.map_or(now_ms, |cut| cut.min(now_ms));
        let begin = cue.offset.map(|offset| started.saturating_add(offset));
        if let Some(begin) = begin
            && let Some(running) = until.checked_sub(begin)
        {
            let times = item.repeat.map_or(u64::MAX, |n| n.ceil() as u64);
            let period = u64::from(item.duration_ms);
            let count = running
                .checked_div(period)
                .map_or(times, |laps| times.min(laps.saturating_add(1)));
            return (count, begin + period * (count - 1));
        }
        // The next click moves a waiting step to its end, so its calls are made then.
        match cut {
            Some(cut) if cut <= now_ms => (1, cut),
            _ => (0, 0),
        }
    }

    fn collect(&mut self, now_ms: u64) {
        let mut due = Vec::new();
        for index in 0..self.items.len() {
            let Some(call) = self.items[index].effect.media_call() else {
                continue;
            };
            let (count, at_ms) = self.passed(index, now_ms);
            // Of several repetitions since the last look only the latest still matters.
            if count > self.fired[index] {
                self.fired[index] = count;
                due.push((
                    at_ms,
                    index,
                    Due {
                        object: self.items[index].target,
                        call,
                        rewind: self.items[index].exit == AnimationEnd::Reset,
                        at_ms,
                    },
                ));
            }
        }
        due.sort_unstable_by_key(|&(at, index, _)| (at, index));
        self.calls.extend(due.into_iter().map(|(_, _, call)| call));
    }

    /// Hands over the calls that became due since the last look, in the order they are made.
    pub(crate) fn take_calls(&mut self, now_ms: u64) -> Vec<Due> {
        self.collect(now_ms);
        std::mem::take(&mut self.calls)
    }

    /// Starts a step afresh, or takes it back. Calls it made until now are kept.
    pub(super) fn begin(&mut self, group: usize, at_ms: Option<u64>) {
        self.collect(at_ms.unwrap_or(self.time));
        self.groups[group].start(at_ms);
        for (cue, fired) in self.cues.iter().zip(&mut self.fired) {
            if cue.group == group {
                *fired = 0;
            }
        }
    }

    /// Takes a step back and leaves its media as the calls before it did.
    pub(super) fn withdraw(&mut self, group: usize) -> Result<()> {
        self.collect(self.time);
        let mut touched: Vec<_> = (0..self.items.len())
            .filter(|&index| self.cues[index].group == group && self.fired[index] > 0)
            .map(|index| self.items[index].target)
            .collect();
        touched.sort_unstable();
        touched.dedup();
        self.begin(group, None);
        for object in touched {
            let call = match self.standing(object) {
                Standing::Stopped => MediaCall::Stop,
                Standing::Playing => MediaCall::Play,
                Standing::Paused => MediaCall::Pause,
            };
            self.calls.push(Due {
                object,
                call,
                rewind: false,
                at_ms: self.time,
            });
        }
        Ok(())
    }

    fn standing(&self, object: ObjectId) -> Standing {
        let mut made: Vec<_> = self
            .items
            .iter()
            .enumerate()
            .filter(|(index, item)| item.target == object && self.fired[*index] > 0)
            .filter_map(|(index, item)| {
                let (_, at) = self.passed(index, self.time);
                Some((at, index, item.effect.media_call()?))
            })
            .collect();
        made.sort_unstable_by_key(|&(at, index, _)| (at, index));
        made.into_iter()
            .fold(Standing::Stopped, |state, (_, _, call)| match call {
                MediaCall::Play | MediaCall::PlayFrom(_) => Standing::Playing,
                MediaCall::Stop => Standing::Stopped,
                MediaCall::Pause if state == Standing::Playing => Standing::Paused,
                MediaCall::Pause => state,
                MediaCall::Toggle if state == Standing::Playing => Standing::Paused,
                MediaCall::Toggle => Standing::Playing,
            })
    }

    /// Whether the sequences that a click on `source` answers control this media themselves.
    pub(super) fn governs(&self, source: ObjectId, media: ObjectId) -> bool {
        self.cues.iter().zip(&*self.items).any(|(cue, item)| {
            let head = self.groups[cue.group].head;
            item.target == media
                && item.effect.media_call().is_some()
                && self.items[self.groups[head].first].start
                    == eoc_model::AnimationStart::Object(source)
        })
    }
}
