use std::collections::VecDeque;
use std::sync::Arc;

use crate::Error;
use crate::wire::{Frame, Status};

/// Writes one session may leave unconfirmed. The host stops before it reaches this number.
pub(super) const LEDGER_LIMIT: usize = 64;

struct Entry {
    request: Arc<Frame>,
    reply: Option<Frame>,
}

impl Drop for Entry {
    fn drop(&mut self) {
        if let Some(request) = Arc::get_mut(&mut self.request) {
            request.scrub();
        }
    }
}

/// Accepts the writes of one numbering in order and keeps each result until the host confirms it.
#[derive(Default)]
pub(super) struct Ledger {
    confirmed: u64,
    entries: VecDeque<Entry>,
}

#[derive(Debug)]
pub(super) enum Admission {
    New(Arc<Frame>),
    /// Accepted before and not finished. The one answer is still to come.
    Pending,
    /// Finished before. This is the original answer.
    Settled(Frame),
    Refused(Status),
}

#[derive(Debug)]
pub(super) enum Lookup {
    Missing,
    Pending,
    Settled(Frame),
    Expired,
}

impl Ledger {
    pub(super) fn starting_after(confirmed: u64) -> Self {
        Self {
            confirmed,
            entries: VecDeque::new(),
        }
    }

    pub(super) fn accepted(&self) -> u64 {
        self.confirmed + self.entries.len() as u64
    }

    fn index(&self, number: u64) -> Option<usize> {
        usize::try_from(number.checked_sub(self.confirmed)?.checked_sub(1)?).ok()
    }

    pub(super) fn admit(&mut self, frame: Frame) -> Admission {
        let Some(index) = self.index(frame.request) else {
            return Admission::Refused(Status::CommitUnknown);
        };
        if let Some(entry) = self.entries.get(index) {
            let first = &entry.request;
            if first.op != frame.op
                || first.session != frame.session
                || first.document != frame.document
                || first.payload != frame.payload
            {
                return Admission::Refused(Status::Conflict);
            }
            return entry
                .reply
                .clone()
                .map_or(Admission::Pending, Admission::Settled);
        }
        if index != self.entries.len() {
            return Admission::Refused(Status::Conflict);
        }
        if index >= LEDGER_LIMIT || self.entries.try_reserve(1).is_err() {
            return Admission::Refused(Status::ResourceLimit);
        }
        let request = Arc::new(frame);
        self.entries.push_back(Entry {
            request: Arc::clone(&request),
            reply: None,
        });
        Admission::New(request)
    }

    /// Takes back the write just admitted, which found no room in the queue and will never run.
    pub(super) fn withdraw_last(&mut self) {
        self.entries.pop_back();
    }

    pub(super) fn settle(&mut self, reply: &Frame) -> Result<(), Error> {
        let entry = self
            .index(reply.request)
            .and_then(|index| self.entries.get_mut(index))
            .filter(|entry| entry.reply.is_none())
            .ok_or(Error::InternalError)?;
        entry.reply = Some(reply.clone());
        Ok(())
    }

    pub(super) fn lookup(&self, number: u64) -> Lookup {
        let Some(index) = self.index(number) else {
            return Lookup::Expired;
        };
        match self.entries.get(index) {
            None => Lookup::Missing,
            Some(Entry { reply: None, .. }) => Lookup::Pending,
            Some(Entry {
                reply: Some(reply), ..
            }) => Lookup::Settled(reply.clone()),
        }
    }

    /// Forgets every result up to `number`. Confirming an unfinished write is a protocol error.
    pub(super) fn confirm(&mut self, number: u64) -> Result<(), Error> {
        let Some(index) = self.index(number) else {
            return Ok(());
        };
        if self.entries.len() <= index
            || self
                .entries
                .iter()
                .take(index + 1)
                .any(|entry| entry.reply.is_none())
        {
            return Err(Error::Corrupt);
        }
        self.entries.drain(..=index);
        self.confirmed = number;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::Op;

    fn write(number: u64, body: u8) -> Frame {
        let mut frame = Frame::new(Op::InsertAtom, number, 5);
        frame.session = 3;
        frame.document = 9;
        frame.payload = vec![body; 9];
        frame
    }

    fn answer(number: u64, body: u8) -> Frame {
        let mut reply = write(number, body);
        reply.payload = vec![body + 100; 12];
        reply
    }

    #[test]
    fn a_repeat_returns_the_first_answer_and_never_runs_again() {
        let mut ledger = Ledger::default();
        assert!(matches!(ledger.admit(write(1, 1)), Admission::New(_)));
        assert!(matches!(ledger.admit(write(1, 1)), Admission::Pending));
        ledger.settle(&answer(1, 1)).unwrap();
        assert!(matches!(
            ledger.settle(&answer(1, 2)),
            Err(Error::InternalError)
        ));
        for _ in 0..2 {
            assert!(
                matches!(ledger.admit(write(1, 1)), Admission::Settled(reply) if reply.payload == vec![101; 12])
            );
        }
        assert_eq!(ledger.accepted(), 1);
    }

    #[test]
    fn gaps_and_changed_parameters_are_refused_without_taking_a_number() {
        let mut ledger = Ledger::starting_after(4);
        assert!(matches!(
            ledger.admit(write(6, 1)),
            Admission::Refused(Status::Conflict)
        ));
        assert!(matches!(ledger.admit(write(5, 1)), Admission::New(_)));
        let mut other = write(5, 1);
        other.op = Op::Undo;
        for changed in [write(5, 2), other] {
            assert!(matches!(
                ledger.admit(changed),
                Admission::Refused(Status::Conflict)
            ));
        }
        assert!(matches!(ledger.lookup(5), Lookup::Pending));
        assert!(matches!(ledger.lookup(6), Lookup::Missing));
    }

    #[test]
    fn confirmation_expires_a_prefix_and_an_expired_number_is_unknown() {
        let mut ledger = Ledger::default();
        for number in 1..=3 {
            assert!(matches!(ledger.admit(write(number, 1)), Admission::New(_)));
        }
        ledger.settle(&answer(1, 1)).unwrap();
        ledger.settle(&answer(3, 1)).unwrap();
        assert!(matches!(ledger.confirm(3), Err(Error::Corrupt)));
        assert!(matches!(ledger.confirm(9), Err(Error::Corrupt)));
        ledger.confirm(1).unwrap();
        ledger.confirm(1).unwrap();
        assert!(matches!(ledger.lookup(1), Lookup::Expired));
        assert!(matches!(
            ledger.admit(write(1, 1)),
            Admission::Refused(Status::CommitUnknown)
        ));
        assert!(matches!(ledger.lookup(2), Lookup::Pending));
        assert!(matches!(ledger.lookup(3), Lookup::Settled(_)));
        assert_eq!(ledger.accepted(), 3);
    }

    #[test]
    fn unconfirmed_results_are_bounded_and_confirmation_frees_room() {
        let mut ledger = Ledger::default();
        for number in 1..=LEDGER_LIMIT as u64 {
            assert!(matches!(ledger.admit(write(number, 1)), Admission::New(_)));
            ledger.settle(&answer(number, 1)).unwrap();
        }
        let next = LEDGER_LIMIT as u64 + 1;
        assert!(matches!(
            ledger.admit(write(next, 1)),
            Admission::Refused(Status::ResourceLimit)
        ));
        ledger.confirm(1).unwrap();
        assert!(matches!(ledger.admit(write(next, 1)), Admission::New(_)));
    }
}
