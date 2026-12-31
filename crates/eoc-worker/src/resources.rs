use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::sync::Arc;

use crate::Error;
use crate::codec::{Body, Fields};

pub const MAX_RESOURCE_BYTES: usize = 64 * 1024 * 1024;
pub(super) const SESSION_RESOURCE_BYTES: usize = 2 * MAX_RESOURCE_BYTES;
pub(super) const SESSION_RESOURCES: usize = 64;

/// Names bytes the worker already holds for one session. A new content needs a new generation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResourceRef {
    pub id: u64,
    pub generation: u64,
    pub range: Range<u64>,
}

impl ResourceRef {
    pub(super) fn encode(&self, body: Body) -> Body {
        body.u64(self.id)
            .u64(self.generation)
            .u64(self.range.start)
            .u64(self.range.end)
    }

    pub(super) fn decode(fields: &mut Fields<'_>) -> Result<Self, Error> {
        Ok(Self {
            id: fields.u64()?,
            generation: fields.u64()?,
            range: fields.u64()?..fields.u64()?,
        })
    }
}

struct Resource {
    generation: u64,
    data: Arc<[u8]>,
}

/// Finished, immutable uploads. Every lookup names the owning session.
#[derive(Default)]
pub(super) struct Resources(HashMap<u128, BTreeMap<u64, Resource>>);

impl Resources {
    /// Reports whether the exact resource is already held, or refuses the offer.
    pub(super) fn offer(
        &self,
        session: u128,
        id: u64,
        generation: u64,
        size: usize,
    ) -> Result<bool, Error> {
        if size == 0 || generation == 0 {
            return Err(Error::Corrupt);
        }
        if size > MAX_RESOURCE_BYTES {
            return Err(Error::ResourceLimit);
        }
        let Some(owned) = self.0.get(&session) else {
            return Ok(false);
        };
        let held = owned.get(&id);
        if let Some(held) = held {
            if generation < held.generation {
                return Err(Error::StaleRevision);
            }
            if generation == held.generation {
                return if held.data.len() == size {
                    Ok(true)
                } else {
                    Err(Error::Conflict)
                };
            }
        }
        let used: usize = owned
            .iter()
            .filter(|&(&other, _)| other != id)
            .map(|(_, resource)| resource.data.len())
            .sum();
        if used + size > SESSION_RESOURCE_BYTES
            || (held.is_none() && owned.len() >= SESSION_RESOURCES)
        {
            return Err(Error::ResourceLimit);
        }
        Ok(false)
    }

    /// Stores a complete upload. The checks run again because another upload may have finished.
    pub(super) fn store(
        &mut self,
        session: u128,
        id: u64,
        generation: u64,
        data: Vec<u8>,
    ) -> Result<(), Error> {
        if !self.offer(session, id, generation, data.len())? {
            self.0.entry(session).or_default().insert(
                id,
                Resource {
                    generation,
                    data: data.into(),
                },
            );
        }
        Ok(())
    }

    pub(super) fn get(&self, session: u128, wanted: &ResourceRef) -> Result<Arc<[u8]>, Error> {
        let held = self
            .0
            .get(&session)
            .and_then(|owned| owned.get(&wanted.id))
            .ok_or(Error::InvalidHandle)?;
        if held.generation != wanted.generation {
            return Err(Error::StaleRevision);
        }
        let start = usize::try_from(wanted.range.start).map_err(|_| Error::Corrupt)?;
        let end = usize::try_from(wanted.range.end).map_err(|_| Error::Corrupt)?;
        let part = held
            .data
            .get(start..end)
            .filter(|part| !part.is_empty())
            .ok_or(Error::Corrupt)?;
        Ok(if part.len() == held.data.len() {
            Arc::clone(&held.data)
        } else {
            part.into()
        })
    }

    pub(super) fn withdraw(&mut self, session: u128, id: u64, generation: u64) {
        if let Some(owned) = self.0.get_mut(&session)
            && owned
                .get(&id)
                .is_some_and(|resource| resource.generation == generation)
        {
            owned.remove(&id);
        }
    }

    pub(super) fn close_session(&mut self, session: u128) {
        self.0.remove(&session);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted(id: u64, generation: u64, range: Range<u64>) -> ResourceRef {
        ResourceRef {
            id,
            generation,
            range,
        }
    }

    #[test]
    fn a_reference_checks_owner_generation_and_range() {
        let mut held = Resources::default();
        held.store(1, 7, 2, vec![1, 2, 3, 4]).unwrap();
        assert_eq!(&*held.get(1, &wanted(7, 2, 0..4)).unwrap(), [1, 2, 3, 4]);
        assert_eq!(&*held.get(1, &wanted(7, 2, 1..3)).unwrap(), [2, 3]);
        assert!(matches!(
            held.get(2, &wanted(7, 2, 0..4)),
            Err(Error::InvalidHandle)
        ));
        assert!(matches!(
            held.get(1, &wanted(7, 1, 0..4)),
            Err(Error::StaleRevision)
        ));
        for range in [0..5, 2..2, u64::MAX - 1..u64::MAX] {
            assert!(matches!(
                held.get(1, &wanted(7, 2, range)),
                Err(Error::Corrupt)
            ));
        }
        #[expect(clippy::reversed_empty_ranges)]
        let reversed = 3..1;
        assert!(matches!(
            held.get(1, &wanted(7, 2, reversed)),
            Err(Error::Corrupt)
        ));
    }

    #[test]
    fn the_same_resource_is_held_once_and_a_new_generation_replaces_it() {
        let mut held = Resources::default();
        assert!(!held.offer(1, 7, 1, 3).unwrap());
        held.store(1, 7, 1, vec![1, 2, 3]).unwrap();
        assert!(held.offer(1, 7, 1, 3).unwrap());
        assert!(!held.offer(2, 7, 1, 3).unwrap());
        assert!(matches!(held.offer(1, 7, 1, 4), Err(Error::Conflict)));
        let old = held.get(1, &wanted(7, 1, 0..3)).unwrap();
        held.store(1, 7, 2, vec![9; 3]).unwrap();
        assert_eq!(&*old, [1, 2, 3]);
        assert!(matches!(held.offer(1, 7, 1, 3), Err(Error::StaleRevision)));
        held.withdraw(1, 7, 1);
        assert!(held.offer(1, 7, 2, 3).unwrap());
        held.withdraw(1, 7, 2);
        assert!(!held.offer(1, 7, 2, 3).unwrap());
    }

    #[test]
    fn session_totals_and_single_sizes_are_limited_before_bytes_arrive() {
        let mut held = Resources::default();
        assert!(matches!(held.offer(1, 1, 1, 0), Err(Error::Corrupt)));
        assert!(matches!(
            held.offer(1, 1, 1, MAX_RESOURCE_BYTES + 1),
            Err(Error::ResourceLimit)
        ));
        for id in 0..SESSION_RESOURCES as u64 {
            held.store(1, id, 1, vec![0; 1]).unwrap();
        }
        assert!(matches!(held.offer(1, 99, 1, 1), Err(Error::ResourceLimit)));
        assert!(!held.offer(1, 0, 2, 5).unwrap());
        assert!(!held.offer(2, 99, 1, 1).unwrap());
    }
}
