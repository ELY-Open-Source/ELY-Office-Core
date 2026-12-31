use std::collections::VecDeque;

use crate::Error;
use crate::codec::{Body, Fields};

/// Unsent events one session may hold before the oldest state is replaced by a snapshot.
pub(super) const EVENT_LIMIT: usize = 64;
pub(super) const MAX_DOCUMENTS: usize = 64;
pub(super) const MAX_MEDIA: usize = 16;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Warning {
    /// A glyph came from another font or is missing.
    FontSubstituted,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Phase {
    /// The command took effect. Nothing has been drawn yet.
    Accepted,
    /// The state for the next picture can be drawn.
    FrameReady,
    /// The host reported that the picture reached the display.
    Presented,
    Ended,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlaybackEvent {
    /// A new number for every entry, also when the same slide is entered again.
    pub page: u64,
    pub slide: Option<u64>,
    /// The media instance and its playback generation.
    pub media: Option<(u64, u64)>,
    pub phase: Phase,
}

/// Ranges are positions in the object order at the event's revision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EventKind {
    Loading { done: u64, total: u64 },
    Committed { from: u64, to: u64 },
    Invalidated { from: u64, to: u64 },
    Selection { from: u64, to: u64 },
    Composition { active: bool },
    Paginated { pages: u64, stable: bool },
    Calculated { round: u64, from: u64, to: u64 },
    ExternalChanged { version: u64 },
    Saved,
    Warning(Warning),
    Playback(PlaybackEvent),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Event {
    pub document: u64,
    pub revision: u64,
    pub kind: EventKind,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ShowStatus {
    Playing,
    Paused,
    End,
    Exited,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MediaPhase {
    Stopped,
    Playing,
    Paused,
    Ended,
    Failed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MediaState {
    pub instance: u64,
    /// Changes with every control command. Reports with an older value are refused.
    pub generation: u64,
    pub object: u64,
    pub phase: MediaPhase,
    pub position_ms: u64,
    pub end_ms: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlaybackState {
    pub status: ShowStatus,
    pub page: u64,
    pub slide: Option<u64>,
    pub elapsed_ms: u64,
    pub media: Vec<MediaState>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DocumentSummary {
    pub document: u64,
    pub revision: u64,
    pub calculation: u64,
    pub external: u64,
    pub objects: u64,
    pub playback: Option<PlaybackState>,
}

/// The whole state of one session. It replaces every event up to `sequence`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SessionSnapshot {
    pub sequence: u64,
    pub documents: Vec<DocumentSummary>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Delivery {
    Event {
        sequence: u64,
        event: Event,
    },
    /// Events were lost. Drop what they would have changed and continue from here.
    Snapshot(SessionSnapshot),
    /// The link to the worker ended. Nothing more arrives until it is restored.
    Disconnected,
}

macro_rules! codes {
    ($type:ident: $($code:literal => $value:ident),+) => {
        impl $type {
            fn code(self) -> u64 {
                match self { $(Self::$value => $code),+ }
            }

            fn from_code(code: u64) -> Result<Self, Error> {
                match code { $($code => Ok(Self::$value),)+ _ => Err(Error::Corrupt) }
            }
        }
    };
}

codes!(Phase: 0 => Accepted, 1 => FrameReady, 2 => Presented, 3 => Ended);
codes!(ShowStatus: 0 => Playing, 1 => Paused, 2 => End, 3 => Exited);
codes!(MediaPhase: 0 => Stopped, 1 => Playing, 2 => Paused, 3 => Ended, 4 => Failed);
codes!(Warning: 0 => FontSubstituted);

impl Event {
    pub(super) fn encode(&self) -> Vec<u8> {
        let start = |code| Body::default().u64(code).u64(self.revision);
        match self.kind {
            EventKind::Loading { done, total } => start(0).u64(done).u64(total),
            EventKind::Committed { from, to } => start(1).u64(from).u64(to),
            EventKind::Invalidated { from, to } => start(2).u64(from).u64(to),
            EventKind::Selection { from, to } => start(3).u64(from).u64(to),
            EventKind::Composition { active } => start(4).u64(u64::from(active)),
            EventKind::Paginated { pages, stable } => start(5).u64(pages).u64(u64::from(stable)),
            EventKind::Calculated { round, from, to } => start(6).u64(round).u64(from).u64(to),
            EventKind::ExternalChanged { version } => start(7).u64(version),
            EventKind::Saved => start(8),
            EventKind::Warning(warning) => start(9).u64(warning.code()),
            EventKind::Playback(event) => start(10)
                .u64(event.page)
                .option(event.slide)
                .option(event.media.map(|(instance, _)| instance))
                .u64(event.media.map_or(0, |(_, generation)| generation))
                .u64(event.phase.code()),
        }
        .finish()
    }

    pub(super) fn decode(document: u64, bytes: &[u8]) -> Result<Self, Error> {
        let mut fields = Fields(bytes);
        let code = fields.u64()?;
        let revision = fields.u64()?;
        let range = |fields: &mut Fields<'_>| {
            let (from, to) = (fields.u64()?, fields.u64()?);
            (from <= to).then_some((from, to)).ok_or(Error::Corrupt)
        };
        let kind = match code {
            0 => {
                let (done, total) = range(&mut fields)?;
                EventKind::Loading { done, total }
            }
            1 => {
                let (from, to) = range(&mut fields)?;
                EventKind::Committed { from, to }
            }
            2 => {
                let (from, to) = range(&mut fields)?;
                EventKind::Invalidated { from, to }
            }
            3 => {
                let (from, to) = range(&mut fields)?;
                EventKind::Selection { from, to }
            }
            4 => EventKind::Composition {
                active: fields.flag()?,
            },
            5 => EventKind::Paginated {
                pages: fields.u64()?,
                stable: fields.flag()?,
            },
            6 => {
                let round = fields.u64()?;
                let (from, to) = range(&mut fields)?;
                EventKind::Calculated { round, from, to }
            }
            7 => EventKind::ExternalChanged {
                version: fields.u64()?,
            },
            8 => EventKind::Saved,
            9 => EventKind::Warning(Warning::from_code(fields.u64()?)?),
            10 => {
                let page = fields.u64()?;
                let slide = fields.option()?;
                let instance = fields.option()?;
                let generation = fields.u64()?;
                EventKind::Playback(PlaybackEvent {
                    page,
                    slide,
                    media: instance.map(|instance| (instance, generation)),
                    phase: Phase::from_code(fields.u64()?)?,
                })
            }
            _ => return Err(Error::Corrupt),
        };
        fields.end()?;
        Ok(Self {
            document,
            revision,
            kind,
        })
    }

    /// Joins two repaint requests of one document. Other events keep their own number.
    fn absorb(&mut self, earlier: &Self) -> bool {
        match (&mut self.kind, earlier.kind) {
            (
                EventKind::Invalidated { from, to },
                EventKind::Invalidated {
                    from: start,
                    to: end,
                },
            ) if self.document == earlier.document => {
                *from = start.min(*from);
                *to = end.max(*to);
                true
            }
            _ => false,
        }
    }
}

/// The unsent events of one session. Numbers are given when an event leaves the queue.
#[derive(Default)]
pub(super) struct Journal {
    last: u64,
    skipped: u64,
    queue: VecDeque<Event>,
}

impl Journal {
    pub(super) fn waits(&self) -> bool {
        !self.queue.is_empty()
    }

    pub(super) fn bytes(&self) -> usize {
        self.queue.len() * size_of::<Event>()
    }

    pub(super) fn publish(&mut self, mut event: Event) {
        self.queue.retain(|earlier| !event.absorb(earlier));
        if self.queue.len() >= EVENT_LIMIT {
            self.skipped += self.queue.len() as u64;
            self.queue.clear();
        }
        self.queue.push_back(event);
    }

    pub(super) fn pop(&mut self) -> Option<(u64, Event)> {
        let event = self.queue.pop_front()?;
        self.last += self.skipped + 1;
        self.skipped = 0;
        Some((self.last, event))
    }

    pub(super) fn rebase(&mut self) -> u64 {
        self.last += self.skipped + self.queue.len() as u64;
        self.skipped = 0;
        self.queue.clear();
        self.last
    }
}

impl PlaybackState {
    pub(super) fn encode(&self, body: Body) -> Body {
        let mut body = body
            .u64(self.status.code())
            .u64(self.page)
            .option(self.slide)
            .u64(self.elapsed_ms)
            .u64(self.media.len() as u64);
        for media in &self.media {
            body = body
                .u64(media.instance)
                .u64(media.generation)
                .u64(media.object)
                .u64(media.phase.code())
                .u64(media.position_ms)
                .u64(media.end_ms);
        }
        body
    }

    pub(super) fn decode(fields: &mut Fields<'_>) -> Result<Self, Error> {
        let status = ShowStatus::from_code(fields.u64()?)?;
        let page = fields.u64()?;
        let slide = fields.option()?;
        let elapsed_ms = fields.u64()?;
        let mut media = Vec::new();
        for _ in 0..fields.count(MAX_MEDIA)? {
            media.push(MediaState {
                instance: fields.u64()?,
                generation: fields.u64()?,
                object: fields.u64()?,
                phase: MediaPhase::from_code(fields.u64()?)?,
                position_ms: fields.u64()?,
                end_ms: fields.u64()?,
            });
        }
        Ok(Self {
            status,
            page,
            slide,
            elapsed_ms,
            media,
        })
    }
}

impl SessionSnapshot {
    pub(super) fn encode(&self) -> Vec<u8> {
        let mut body = Body::default()
            .u64(self.sequence)
            .u64(self.documents.len() as u64);
        for row in &self.documents {
            body = body
                .u64(row.document)
                .u64(row.revision)
                .u64(row.calculation)
                .u64(row.external)
                .u64(row.objects)
                .u64(u64::from(row.playback.is_some()));
            if let Some(playback) = &row.playback {
                body = playback.encode(body);
            }
        }
        body.finish()
    }

    pub(super) fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let mut fields = Fields(bytes);
        let sequence = fields.u64()?;
        let mut documents = Vec::new();
        for _ in 0..fields.count(MAX_DOCUMENTS)? {
            documents.push(DocumentSummary {
                document: fields.u64()?,
                revision: fields.u64()?,
                calculation: fields.u64()?,
                external: fields.u64()?,
                objects: fields.u64()?,
                playback: fields
                    .flag()?
                    .then(|| PlaybackState::decode(&mut fields))
                    .transpose()?,
            });
        }
        fields.end()?;
        Ok(Self {
            sequence,
            documents,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{CONTROL_BYTES, MAX_FRAME_BYTES};

    fn event(revision: u64, kind: EventKind) -> Event {
        Event {
            document: 4,
            revision,
            kind,
        }
    }

    #[test]
    fn every_event_kind_round_trips_and_damage_is_refused() {
        let playback = PlaybackEvent {
            page: 3,
            slide: Some(0),
            media: Some((5, 6)),
            phase: Phase::Presented,
        };
        for kind in [
            EventKind::Loading { done: 1, total: 2 },
            EventKind::Committed { from: 1, to: 3 },
            EventKind::Invalidated { from: 0, to: 9 },
            EventKind::Selection { from: 2, to: 2 },
            EventKind::Composition { active: true },
            EventKind::Paginated {
                pages: 8,
                stable: false,
            },
            EventKind::Calculated {
                round: 2,
                from: 1,
                to: 4,
            },
            EventKind::ExternalChanged { version: 7 },
            EventKind::Saved,
            EventKind::Warning(Warning::FontSubstituted),
            EventKind::Playback(playback),
            EventKind::Playback(PlaybackEvent {
                slide: None,
                media: None,
                phase: Phase::Ended,
                ..playback
            }),
        ] {
            let sent = event(11, kind);
            let mut bytes = sent.encode();
            assert_eq!(Event::decode(4, &bytes).unwrap(), sent);
            assert!(Event::decode(4, &bytes[..bytes.len() - 1]).is_err());
            bytes.push(0);
            assert!(Event::decode(4, &bytes).is_err());
        }
        let reversed = event(1, EventKind::Committed { from: 3, to: 1 }).encode();
        assert!(matches!(Event::decode(4, &reversed), Err(Error::Corrupt)));
    }

    #[test]
    fn repaints_merge_without_a_gap_and_commits_are_kept() {
        let mut journal = Journal::default();
        for revision in 1..=20 {
            journal.publish(event(
                revision,
                EventKind::Committed {
                    from: revision,
                    to: revision + 1,
                },
            ));
            journal.publish(event(
                revision,
                EventKind::Invalidated {
                    from: revision,
                    to: revision + 1,
                },
            ));
        }
        for number in 1..=20 {
            let (sequence, next) = journal.pop().unwrap();
            assert_eq!((sequence, next.revision), (number, number));
            assert!(matches!(next.kind, EventKind::Committed { .. }));
        }
        let (sequence, paint) = journal.pop().unwrap();
        assert_eq!(sequence, 21);
        assert_eq!(paint, event(20, EventKind::Invalidated { from: 1, to: 21 }));
        assert!(journal.pop().is_none());
    }

    #[test]
    fn overflow_is_visible_as_a_gap_and_a_snapshot_closes_it() {
        let mut journal = Journal::default();
        for revision in 0..EVENT_LIMIT as u64 + 2 {
            journal.publish(event(revision, EventKind::Saved));
        }
        assert_eq!(journal.pop().unwrap().0, EVENT_LIMIT as u64 + 1);
        assert_eq!(journal.rebase(), EVENT_LIMIT as u64 + 2);
        journal.publish(event(90, EventKind::Saved));
        assert_eq!(journal.pop().unwrap().0, EVENT_LIMIT as u64 + 3);
    }

    #[test]
    fn the_largest_snapshot_fits_one_message() {
        let media = MediaState {
            instance: 1,
            generation: 2,
            object: 3,
            phase: MediaPhase::Playing,
            position_ms: 4,
            end_ms: 5,
        };
        let snapshot = SessionSnapshot {
            sequence: 9,
            documents: vec![
                DocumentSummary {
                    document: 1,
                    revision: 2,
                    calculation: 3,
                    external: 4,
                    objects: 5,
                    playback: Some(PlaybackState {
                        status: ShowStatus::Paused,
                        page: 6,
                        slide: Some(7),
                        elapsed_ms: 8,
                        media: vec![media; MAX_MEDIA],
                    }),
                };
                MAX_DOCUMENTS
            ],
        };
        let bytes = snapshot.encode();
        assert!(bytes.len() <= MAX_FRAME_BYTES - CONTROL_BYTES);
        assert_eq!(SessionSnapshot::decode(&bytes).unwrap(), snapshot);
    }
}
