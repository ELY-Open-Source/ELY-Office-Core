use eoc::model::FormatLoss;
use zeroize::Zeroize;

use crate::failure::Place;
use crate::wire::{Frame, take};
use crate::{Error, Exceeded, Quota};

const QUOTA: u64 = 3;
const STEP: u64 = 4;
const LOSS: u64 = 5;

/// Builds a frame body from fixed-width little-endian fields.
#[derive(Default)]
pub(super) struct Body {
    bytes: Vec<u8>,
    /// Growing leaves no copy behind.
    clears: bool,
}

impl Body {
    /// For a request that may hold a key. The caller clears the finished bytes.
    pub(super) fn cleared() -> Self {
        Self {
            bytes: Vec::new(),
            clears: true,
        }
    }

    pub(super) fn u64(mut self, value: u64) -> Self {
        self.push(value);
        self
    }

    pub(super) fn option(self, value: Option<u64>) -> Self {
        self.u64(u64::from(value.is_some())).u64(value.unwrap_or(0))
    }

    pub(super) fn bytes(mut self, value: &[u8]) -> Self {
        self.push_bytes(value);
        self
    }

    pub(super) fn push(&mut self, value: u64) {
        self.push_bytes(&value.to_le_bytes());
    }

    pub(super) fn push_bytes(&mut self, value: &[u8]) {
        let size = self.bytes.len() + value.len();
        if self.clears && size > self.bytes.capacity() {
            let mut next = Vec::with_capacity(size.max(2 * self.bytes.capacity()));
            next.extend_from_slice(&self.bytes);
            std::mem::replace(&mut self.bytes, next).zeroize();
        }
        self.bytes.extend_from_slice(value);
    }

    pub(super) fn finish(self) -> Vec<u8> {
        self.bytes
    }
}

pub(super) struct Fields<'a>(pub &'a [u8]);

impl<'a> Fields<'a> {
    pub(super) fn u64(&mut self) -> Result<u64, Error> {
        take(&mut self.0)
            .map(u64::from_le_bytes)
            .map_err(|_| Error::Corrupt)
    }

    pub(super) fn option(&mut self) -> Result<Option<u64>, Error> {
        match (self.u64()?, self.u64()?) {
            (0, 0) => Ok(None),
            (1, value) => Ok(Some(value)),
            _ => Err(Error::Corrupt),
        }
    }

    pub(super) fn count(&mut self, limit: usize) -> Result<usize, Error> {
        usize::try_from(self.u64()?)
            .ok()
            .filter(|&count| count <= limit)
            .ok_or(Error::Corrupt)
    }

    pub(super) fn flag(&mut self) -> Result<bool, Error> {
        match self.u64()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Error::Corrupt),
        }
    }

    pub(super) fn end(self) -> Result<(), Error> {
        self.0.is_empty().then_some(()).ok_or(Error::Corrupt)
    }
}

fn encode_place(body: Body, place: Place) -> Body {
    let (kind, value) = match place {
        Place::Object(index) => (0, index),
        Place::Slide(index) => (1, index),
        Place::Cell { row, column } => (2, u64::from(row) << 32 | u64::from(column)),
    };
    body.u64(kind).u64(value)
}

/// What a refusal says beyond its status, as far as it is known.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Cause {
    pub place: Option<Place>,
    pub quota: Option<Exceeded>,
    pub step: Option<u64>,
    pub loss: Option<FormatLoss>,
}

pub(super) fn encode_cause(cause: Cause) -> Vec<u8> {
    let Cause {
        place,
        quota,
        step,
        loss,
    } = cause;
    let mut body = Body::default();
    if let Some(number) = loss.and_then(|loss| FormatLoss::all().position(|other| other == loss)) {
        body = body.u64(LOSS).u64(number as u64);
    }
    if let Some(step) = step {
        body = body.u64(STEP).u64(step);
    }
    if let Some(place) = place {
        body = encode_place(body, place);
    }
    if let Some(error) = quota {
        body = body
            .u64(QUOTA)
            .u64(error.quota as u64)
            .u64(error.limit)
            .u64(error.requested);
    }
    body.finish()
}

pub(super) fn decode_cause(frame: &Frame) -> Result<Cause, Error> {
    let mut fields = Fields(&frame.payload);
    let mut cause = Cause::default();
    while !fields.0.is_empty() {
        let (kind, value) = (fields.u64()?, fields.u64()?);
        if kind == QUOTA {
            let quota = usize::try_from(value)
                .ok()
                .and_then(|index| Quota::ALL.get(index))
                .ok_or(Error::Corrupt)?;
            let exceeded = Exceeded {
                quota: *quota,
                limit: fields.u64()?,
                requested: fields.u64()?,
            };
            if cause.quota.replace(exceeded).is_some() {
                return Err(Error::Corrupt);
            }
            continue;
        }
        if kind == STEP {
            if cause.step.replace(value).is_some() {
                return Err(Error::Corrupt);
            }
            continue;
        }
        if kind == LOSS {
            let loss = usize::try_from(value)
                .ok()
                .and_then(|index| FormatLoss::all().nth(index))
                .ok_or(Error::Corrupt)?;
            if cause.loss.replace(loss).is_some() {
                return Err(Error::Corrupt);
            }
            continue;
        }
        let place = match kind {
            0 => Place::Object(value),
            1 => Place::Slide(value),
            2 => Place::Cell {
                row: (value >> 32) as u32,
                column: value as u32,
            },
            _ => return Err(Error::Corrupt),
        };
        if cause.place.replace(place).is_some() {
            return Err(Error::Corrupt);
        }
    }
    Ok(cause)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::Op;

    #[test]
    fn a_refusal_keeps_its_place_and_quota_and_rejects_damage() {
        let place = Some(Place::Cell { row: 7, column: 9 });
        for quota in Quota::ALL.map(Some).into_iter().chain([None]) {
            let quota = quota.map(|quota| Exceeded {
                quota,
                limit: 4,
                requested: 5,
            });
            for (place, step) in [(place, None), (None, Some(7)), (place, Some(0))] {
                let loss = step.and_then(|step| FormatLoss::all().nth(step as usize * 9));
                let cause = Cause {
                    place,
                    quota,
                    step,
                    loss,
                };
                let mut frame = Frame::new(Op::OpenFile, 1, 1);
                frame.payload = encode_cause(cause);
                assert_eq!(decode_cause(&frame).unwrap(), cause);
                if !frame.payload.is_empty() {
                    let whole = frame.payload.clone();
                    frame.payload.pop();
                    assert!(decode_cause(&frame).is_err());
                    frame.payload = [whole.clone(), whole].concat();
                    assert!(decode_cause(&frame).is_err());
                }
            }
        }
        let mut frame = Frame::new(Op::OpenFile, 1, 1);
        frame.payload = Body::default().u64(QUOTA).u64(8).u64(0).u64(0).finish();
        assert!(decode_cause(&frame).is_err());
    }
}
