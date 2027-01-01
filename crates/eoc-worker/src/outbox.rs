use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use eoc::model::memory::{Category, Charge, Scope};

use crate::Error;
use crate::codec::Body;
use crate::events::{Event, Journal};
use crate::wire::{CHUNK_BYTES, Frame, Op};

/// Bytes of one stream that may be sent before the reader gives credit back.
pub(super) const STREAM_WINDOW: u64 = 4 * CHUNK_BYTES as u64;
pub(super) const SESSION_STREAMS: usize = 2;
pub(super) const LINK_STREAMS: usize = 64;

/// The session and the request that asked for the bytes.
pub(super) type StreamKey = (u128, u64);

/// A charged block of the worker, or the bytes a caller of the host side keeps.
pub(super) type Bytes = Arc<dyn AsRef<[u8]> + Send + Sync>;

struct Outgoing {
    data: Bytes,
    sent: usize,
    credit: u64,
}

/// The waiting output of one link. Bulk data moves only when nothing smaller waits.
#[derive(Default)]
pub(super) struct Outbox {
    generation: u128,
    notices: VecDeque<Frame>,
    control: VecDeque<Frame>,
    journals: BTreeMap<u128, Journal>,
    bulk: BTreeMap<StreamKey, Outgoing>,
    last_stream: Option<StreamKey>,
    last_journal: Option<u128>,
    frame_bytes: usize,
    // Answers and events already exist and must reach the host, so they are recorded, not refused.
    room: Charge,
}

fn after<K: Copy + Ord, V>(
    map: &BTreeMap<K, V>,
    last: Option<K>,
    ready: impl Fn(&V) -> bool,
) -> Option<K> {
    map.iter()
        .filter(|(_, value)| ready(value))
        .map(|(&key, _)| key)
        .find(|&key| last.is_none_or(|last| key > last))
        .or_else(|| {
            map.iter()
                .find(|(_, value)| ready(value))
                .map(|(&key, _)| key)
        })
}

impl Outbox {
    pub(super) fn new(scope: &Scope) -> Self {
        Self {
            room: scope.record(Category::Queue, 0),
            ..Self::default()
        }
    }

    fn settle(&mut self) {
        let events: usize = self.journals.values().map(Journal::bytes).sum();
        self.room.adjust((self.frame_bytes + events) as u64);
    }

    fn push(&mut self, frame: Frame, first: bool) {
        self.frame_bytes += frame.size();
        if first {
            self.notices.push_back(frame);
        } else {
            self.control.push_back(frame);
        }
        self.settle();
    }

    pub(super) fn set_generation(&mut self, generation: u128) {
        self.generation = generation;
    }

    pub(super) fn reply(&mut self, frame: Frame) {
        self.push(frame, false);
    }

    /// Credit and confirmations merge and go first. Other notices stay behind their request.
    pub(super) fn notice(&mut self, frame: Frame) {
        let merges = |waiting: &&mut Frame| {
            waiting.op == frame.op
                && waiting.session == frame.session
                && (frame.op == Op::Confirm || waiting.request == frame.request)
        };
        match frame.op {
            Op::Confirm => match self.notices.iter_mut().find(merges) {
                Some(waiting) => waiting.request = waiting.request.max(frame.request),
                None => self.push(frame, true),
            },
            Op::Credit => match self.notices.iter_mut().find(merges) {
                Some(waiting) => {
                    let sum = [&*waiting, &frame]
                        .into_iter()
                        .filter_map(|frame| credit(frame).ok())
                        .sum();
                    waiting.payload = Body::default().u64(sum).finish();
                }
                None => self.push(frame, true),
            },
            _ => self.push(frame, false),
        }
    }

    pub(super) fn open_journal(&mut self, session: u128) {
        self.journals.insert(session, Journal::default());
    }

    pub(super) fn publish(&mut self, session: u128, event: Event) {
        if let Some(journal) = self.journals.get_mut(&session) {
            journal.publish(event);
        }
        self.settle();
    }

    /// Drops the unsent events a snapshot replaces and returns the number it stands at.
    pub(super) fn rebase(&mut self, session: u128) -> Result<u64, Error> {
        let number = self
            .journals
            .get_mut(&session)
            .ok_or(Error::InvalidHandle)?
            .rebase();
        self.settle();
        Ok(number)
    }

    pub(super) fn close_session(&mut self, session: u128) {
        self.journals.remove(&session);
        self.bulk.retain(|&(owner, _), _| owner != session);
        self.settle();
    }

    pub(super) fn check_stream(&self, session: u128) -> Result<(), Error> {
        let owned = self.bulk.range((session, 0)..=(session, u64::MAX)).count();
        if owned >= SESSION_STREAMS || self.bulk.len() >= LINK_STREAMS {
            return Err(Error::ResourceLimit);
        }
        Ok(())
    }

    pub(super) fn stream(&mut self, key: StreamKey, data: Bytes, credit: u64) {
        if !(*data).as_ref().is_empty() {
            self.bulk.insert(
                key,
                Outgoing {
                    data,
                    sent: 0,
                    credit,
                },
            );
        }
    }

    /// Credit for a finished or cancelled stream arrives late and has no effect.
    pub(super) fn grant(&mut self, key: StreamKey, bytes: u64) -> Result<(), Error> {
        if let Some(stream) = self.bulk.get_mut(&key) {
            stream.credit = stream
                .credit
                .checked_add(bytes)
                .filter(|&credit| credit <= STREAM_WINDOW)
                .ok_or(Error::Corrupt)?;
        }
        Ok(())
    }

    pub(super) fn cancel_stream(&mut self, key: StreamKey) -> bool {
        self.bulk.remove(&key).is_some()
    }

    fn chunk(&mut self) -> Option<Frame> {
        let key = after(&self.bulk, self.last_stream, |stream| stream.credit > 0)?;
        let stream = self.bulk.get_mut(&key)?;
        let data = (*stream.data).as_ref();
        let size = (data.len() - stream.sent)
            .min(CHUNK_BYTES)
            .min(usize::try_from(stream.credit).unwrap_or(CHUNK_BYTES));
        let end = stream.sent + size;
        let mut frame = Frame::new(Op::Chunk, key.1, self.generation);
        frame.session = key.0;
        frame.payload = Body::default()
            .u64(stream.sent as u64)
            .bytes(&data[stream.sent..end])
            .finish();
        let done = end == data.len();
        stream.sent = end;
        stream.credit -= size as u64;
        self.last_stream = Some(key);
        if done {
            self.bulk.remove(&key);
        }
        Some(frame)
    }

    fn event(&mut self) -> Option<Frame> {
        let session = after(&self.journals, self.last_journal, Journal::waits)?;
        let (number, event) = self.journals.get_mut(&session)?.pop()?;
        self.last_journal = Some(session);
        let mut frame = Frame::new(Op::Event, number, self.generation);
        frame.session = session;
        frame.document = event.document;
        frame.payload = event.encode();
        Some(frame)
    }

    pub(super) fn next(&mut self) -> Option<Frame> {
        if let Some(frame) = self
            .notices
            .pop_front()
            .or_else(|| self.control.pop_front())
        {
            self.frame_bytes -= frame.size();
            self.settle();
            return Some(frame);
        }
        if let Some(frame) = self.event() {
            self.settle();
            return Some(frame);
        }
        self.chunk()
    }

    pub(super) fn idle(&self) -> bool {
        self.notices.is_empty() && self.control.is_empty()
    }

    /// A new link starts empty. Event numbers continue, so the host sees what it missed.
    pub(super) fn reset(&mut self) {
        self.notices.clear();
        self.control.clear();
        self.bulk.clear();
        self.last_stream = None;
        for journal in self.journals.values_mut() {
            journal.rebase();
        }
        self.frame_bytes = 0;
        self.settle();
    }
}

pub(super) fn credit(frame: &Frame) -> Result<u64, Error> {
    let mut fields = crate::codec::Fields(&frame.payload);
    let bytes = fields.u64()?;
    fields.end()?;
    Ok(bytes)
}

pub(super) fn credit_frame(generation: u128, key: StreamKey, bytes: u64) -> Frame {
    let mut frame = Frame::new(Op::Credit, key.1, generation);
    frame.session = key.0;
    frame.payload = Body::default().u64(bytes).finish();
    frame
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::EventKind;

    fn offset(frame: &Frame) -> u64 {
        u64::from_le_bytes(frame.payload[..8].try_into().unwrap())
    }

    #[test]
    fn a_stream_without_credit_stops_while_others_and_control_continue() {
        let mut outbox = Outbox::default();
        let data = Arc::new(vec![1; 10 * CHUNK_BYTES]);
        outbox.stream((1, 1), data.clone(), STREAM_WINDOW);
        outbox.stream((2, 2), data.clone(), STREAM_WINDOW);
        let mut order = Vec::new();
        for _ in 0..8 {
            order.push(outbox.next().unwrap().session);
        }
        assert_eq!(order, [1, 2, 1, 2, 1, 2, 1, 2]);
        assert!(outbox.next().is_none());
        outbox.grant((2, 2), CHUNK_BYTES as u64).unwrap();
        outbox.reply(Frame::new(Op::Apply, 7, 0));
        outbox.notice(Frame::new(Op::Cancel, 7, 0));
        outbox.notice(credit_frame(0, (3, 9), 1));
        for op in [Op::Credit, Op::Apply, Op::Cancel] {
            assert_eq!(outbox.next().unwrap().op, op);
        }
        let chunk = outbox.next().unwrap();
        assert_eq!((chunk.session, offset(&chunk)), (2, STREAM_WINDOW));
        assert!(outbox.next().is_none());
        assert!(outbox.cancel_stream((1, 1)));
        outbox.grant((1, 1), 5).unwrap();
        assert!(outbox.next().is_none());
        assert!(matches!(
            outbox.grant((2, 2), STREAM_WINDOW + 1),
            Err(Error::Corrupt)
        ));
    }

    #[test]
    fn stream_slots_are_limited_per_session_before_the_link() {
        let mut outbox = Outbox::default();
        let data = Arc::new(vec![1; 9]);
        for request in 1..=SESSION_STREAMS as u64 {
            outbox.check_stream(1).unwrap();
            outbox.stream((1, request), data.clone(), 0);
        }
        assert!(matches!(outbox.check_stream(1), Err(Error::ResourceLimit)));
        outbox.check_stream(2).unwrap();
        for session in 2..=(LINK_STREAMS / SESSION_STREAMS) as u128 {
            for request in 1..=SESSION_STREAMS as u64 {
                outbox.stream((session, request), data.clone(), 0);
            }
        }
        assert!(matches!(
            outbox.check_stream(1000),
            Err(Error::ResourceLimit)
        ));
        outbox.close_session(1);
        outbox.check_stream(1000).unwrap();
    }

    #[test]
    fn credit_and_confirmations_merge_so_notices_stay_bounded() {
        let mut outbox = Outbox::default();
        for number in 1..=100 {
            outbox.notice(credit_frame(3, (1, 4), 10));
            let mut confirm = Frame::new(Op::Confirm, number, 3);
            confirm.session = 1;
            outbox.notice(confirm);
        }
        assert_eq!(credit(&outbox.next().unwrap()).unwrap(), 1000);
        assert_eq!(outbox.next().unwrap().request, 100);
        assert!(outbox.next().is_none());
    }

    #[test]
    fn a_lost_link_leaves_a_gap_in_the_event_numbers() {
        let mut outbox = Outbox::default();
        outbox.open_journal(1);
        let event = |revision| Event {
            document: 1,
            revision,
            kind: EventKind::Committed { from: 0, to: 1 },
        };
        outbox.publish(1, event(1));
        assert_eq!(outbox.next().unwrap().request, 1);
        outbox.publish(1, event(2));
        outbox.reset();
        assert!(outbox.next().is_none());
        outbox.publish(1, event(3));
        assert_eq!(outbox.next().unwrap().request, 3);
    }
}
