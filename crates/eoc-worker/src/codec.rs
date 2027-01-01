use crate::failure::Place;
use crate::wire::{Frame, take};
use crate::{Error, Exceeded, Quota};

const QUOTA: u64 = 3;
const STEP: u64 = 4;

/// Builds a frame body from fixed-width little-endian fields.
#[derive(Default)]
pub(super) struct Body(Vec<u8>);

impl Body {
    pub(super) fn u64(mut self, value: u64) -> Self {
        self.0.extend_from_slice(&value.to_le_bytes());
        self
    }

    pub(super) fn option(self, value: Option<u64>) -> Self {
        self.u64(u64::from(value.is_some())).u64(value.unwrap_or(0))
    }

    pub(super) fn bytes(mut self, value: &[u8]) -> Self {
        self.0.extend_from_slice(value);
        self
    }

    pub(super) fn push(&mut self, value: u64) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    pub(super) fn push_bytes(&mut self, value: &[u8]) {
        self.0.extend_from_slice(value);
    }

    pub(super) fn finish(self) -> Vec<u8> {
        self.0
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
}

pub(super) fn encode_cause(Cause { place, quota, step }: Cause) -> Vec<u8> {
    let mut body = Body::default();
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
                let cause = Cause { place, quota, step };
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
