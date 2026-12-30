use std::collections::{BTreeMap, HashMap, btree_map::Entry};
use std::ops::Bound::{Excluded, Unbounded};
use std::sync::Arc;

use super::{CellAddress, CellRange, Engine, EvalError, Hit, Key, Mode, Result, Value};
use crate::eval::MAX_WORK;
use crate::eval::scans::{Cost, Source, payload};

#[derive(Default)]
pub(in crate::eval) struct Indexes {
    areas: HashMap<CellRange, Arc<Index>>,
    patterns: HashMap<(CellRange, Mode, String), Decision>,
}

#[derive(Clone, Copy)]
struct Stop {
    position: u32,
    previous: Option<u32>,
}

struct Occurrences {
    first: u32,
    last: u32,
    below: Stop,
    above: Stop,
}

impl Occurrences {
    fn position(&self, reverse: bool) -> u32 {
        if reverse { self.last } else { self.first }
    }
}

// A range has one orientation except for a single cell, where either orientation gives offset zero.
struct Index {
    source: Arc<Source>,
    keys: BTreeMap<Key, Occurrences>,
    last: [Option<u32>; 3],
    errors: Option<(u32, u32)>,
    gaps: Option<(u32, u32)>,
    prefix: Vec<usize>,
    count: u32,
}

impl Key {
    fn class(&self) -> usize {
        match self {
            Self::Number(_) => 0,
            Self::Text(_) => 1,
            Self::Boolean(_) => 2,
            Self::Blank | Self::Error(_) => unreachable!(),
        }
    }
}

#[derive(Clone)]
struct Decision {
    hit: Hit,
    // Number of logical positions traversed, including a terminating hit or error.
    visited: u32,
    extra_work: usize,
}

impl Decision {
    fn new(hit: Hit, visited: u32) -> Self {
        Self {
            hit,
            visited,
            extra_work: 0,
        }
    }
}

fn include(bounds: &mut Option<(u32, u32)>, first: u32, last: u32) {
    bounds.get_or_insert((first, last)).1 = last;
}

impl Index {
    fn build(source: Arc<Source>, count: u32, limit: usize) -> Option<(Self, usize)> {
        let mut bytes =
            (source.cells.len() + 1).checked_mul(size_of::<usize>())? + size_of::<Self>() + 128;
        if bytes > limit {
            return None;
        }
        let mut prefix = Vec::new();
        prefix.try_reserve_exact(source.cells.len() + 1).ok()?;
        prefix.push(0usize);
        let mut sum = 0usize;
        let mut last = [None; 3];
        let mut errors = None;
        let mut gaps = None;
        let mut next = 0;
        let mut keys = BTreeMap::<Key, Occurrences>::new();
        for &(offset, ref value) in &source.cells {
            let at = u32::try_from(offset).ok()?;
            if at > next {
                include(&mut gaps, next, at - 1);
            }
            next = at + 1;
            let key = Key::of(value);
            sum = sum.checked_add(payload(value))?.checked_add(key.bytes())?;
            prefix.push(sum);
            match key {
                Key::Blank => return None,
                Key::Error(_) => include(&mut errors, at, at),
                _ => {
                    let previous = last[key.class()].replace(at);
                    match keys.entry(key) {
                        Entry::Occupied(mut old) => old.get_mut().last = at,
                        Entry::Vacant(slot) => {
                            bytes = bytes.checked_add(
                                2 * size_of::<(Key, Occurrences)>() + slot.key().bytes(),
                            )?;
                            if bytes > limit {
                                return None;
                            }
                            let stop = Stop {
                                position: at,
                                previous,
                            };
                            slot.insert(Occurrences {
                                first: at,
                                last: at,
                                below: stop,
                                above: stop,
                            });
                        }
                    }
                }
            }
        }
        if next < count {
            include(&mut gaps, next, count - 1);
        }
        // Legacy approximate lookup stops at the first out-of-bound key, even on unsorted inputs.
        let mut lower = [None::<Stop>; 3];
        for (key, item) in &mut keys {
            let first = lower[key.class()].get_or_insert(item.below);
            if item.first < first.position {
                *first = item.below;
            }
            item.below = *first;
        }
        let mut higher = [None::<Stop>; 3];
        for (key, item) in keys.iter_mut().rev() {
            let first = higher[key.class()].get_or_insert(item.above);
            if item.first < first.position {
                *first = item.above;
            }
            item.above = *first;
        }
        Some((
            Self {
                source,
                keys,
                last,
                errors,
                gaps,
                prefix,
                count,
            },
            bytes,
        ))
    }

    fn visited(&self, position: u32, reverse: bool) -> u32 {
        if reverse {
            self.count - position
        } else {
            position + 1
        }
    }

    fn error(&self, reverse: bool) -> Option<Decision> {
        let (first, last) = self.errors?;
        let at = if reverse { last } else { first };
        let slot = self
            .source
            .cells
            .binary_search_by_key(&u64::from(at), |v| v.0)
            .ok()?;
        Some(Decision::new(
            Hit::Error(self.source.cells[slot].1.clone()),
            self.visited(at, reverse),
        ))
    }

    fn adjacent(&self, needle: &Key, greater: bool) -> Option<&Occurrences> {
        let (key, record) = if greater {
            self.keys.range((Excluded(needle), Unbounded)).next()?
        } else {
            self.keys.range((Unbounded, Excluded(needle))).next_back()?
        };
        (key.class() == needle.class()).then_some(record)
    }

    fn select(&self, needle: &Key, mode: Mode, sparse: bool) -> Decision {
        let reverse = mode.direction < 0;
        let approximate = matches!(mode.kind, -1 | 1);
        if mode.legacy && approximate && *needle != Key::Blank {
            let greater = mode.kind < 0;
            let (hit, visited) = match self.adjacent(needle, greater) {
                Some(record) => {
                    let stop = if greater { record.above } else { record.below };
                    (stop.previous, stop.position + 1)
                }
                None => (self.last[needle.class()], self.count),
            };
            return Decision::new(hit.map_or(Hit::Missing, Hit::Position), visited);
        }
        let exact = if *needle == Key::Blank {
            self.gaps.map(|(first, last)| {
                if reverse || mode.legacy && approximate && !sparse {
                    last
                } else {
                    first
                }
            })
        } else {
            self.keys.get(needle).map(|record| record.position(reverse))
        };
        if !mode.legacy
            && let Some(error) = self.error(reverse)
            && exact.is_none_or(|i| error.visited < self.visited(i, reverse))
        {
            return error;
        }
        if let Some(i) = exact {
            let visited = if mode.legacy && approximate && !sparse {
                self.count
            } else {
                self.visited(i, reverse)
            };
            return Decision::new(Hit::Position(i), visited);
        }
        let hit = if approximate && *needle != Key::Blank {
            self.adjacent(needle, mode.kind > 0)
                .map_or(Hit::Missing, |record| {
                    Hit::Position(record.position(reverse))
                })
        } else {
            Hit::Missing
        };
        Decision::new(hit, self.count)
    }

    fn wildcard(&self, pattern: &str, mode: Mode) -> Result<Decision> {
        let reverse = mode.direction < 0;
        let mut result = Decision::new(Hit::Missing, self.count);
        let data = &self.source.cells;
        for i in 0..data.len() {
            let (offset, value) = &data[if reverse { data.len() - 1 - i } else { i }];
            let at = *offset as u32;
            match value {
                Value::Error(_) if !mode.legacy => result.hit = Hit::Error(value.clone()),
                Value::Text(text) => {
                    let input = text.to_uppercase();
                    let work = super::wildcard_work(&input, pattern);
                    result.extra_work = result
                        .extra_work
                        .checked_add(work)
                        .ok_or(EvalError::Limit)?;
                    if result.extra_work > MAX_WORK {
                        return Err(EvalError::Limit);
                    }
                    if !crate::organize::wildcard(&input, pattern) {
                        continue;
                    }
                    result.hit = Hit::Position(at);
                }
                _ => continue,
            }
            result.visited = self.visited(at, reverse);
            break;
        }
        Ok(result)
    }
}

pub(super) struct Cursor {
    area: CellRange,
    index: Arc<Index>,
    sparse: bool,
    loaded: usize,
    bytes: usize,
}

impl Cursor {
    pub(super) fn new(
        engine: &mut Engine<'_>,
        area: CellRange,
        count: u32,
        sparse: bool,
    ) -> Result<Option<Self>> {
        let Some(source) = engine.source_index(area) else {
            return Ok(None);
        };
        let Some(scans) = engine.scans.as_deref_mut() else {
            return Ok(None);
        };
        let index = if let Some(index) = scans.lookups.areas.get(&area) {
            scans.stats.lookup_hits += 1;
            index.clone()
        } else {
            let Some((data, bytes)) = Index::build(source, count, scans.available()) else {
                return Ok(None);
            };
            if !scans.reserve(bytes) {
                return Ok(None);
            }
            let index = Arc::new(data);
            scans.stats.lookup_builds += 1;
            scans.lookups.areas.insert(area, index.clone());
            index
        };
        if sparse {
            engine.charge(index.source.cells.len() * size_of::<CellAddress>())?;
        }
        Ok(Some(Self {
            area,
            index,
            sparse,
            loaded: 0,
            bytes: 0,
        }))
    }

    pub(super) fn lookup(
        &mut self,
        engine: &mut Engine<'_>,
        needle: &Key,
        mode: Mode,
    ) -> Result<Hit> {
        let index = &self.index;
        let decision = if mode.kind == 2
            && let Key::Text(pattern) = needle
            && pattern.contains(['*', '?', '~'])
        {
            let scans = engine.scans.as_deref_mut().ok_or(EvalError::Limit)?;
            let key = (self.area, mode, pattern.clone());
            if let Some(found) = scans.lookups.patterns.get(&key) {
                found.clone()
            } else {
                let decision = index.wildcard(pattern, mode)?;
                let extra = match &decision.hit {
                    Hit::Error(v) => payload(v),
                    _ => 0,
                };
                if scans.reserve(256 + pattern.len() + extra) {
                    scans.lookups.patterns.insert(key, decision.clone());
                }
                decision
            }
        } else {
            index.select(needle, mode, self.sparse)
        };
        // A previous query on this vector already paid for its loaded prefix or suffix.
        let count = u64::from(decision.visited);
        let cells = &index.source.cells;
        let (occupied, bytes) = if mode.direction < 0 {
            let start = cells.partition_point(|item| item.0 < u64::from(index.count) - count);
            (
                cells.len() - start,
                index.prefix[cells.len()] - index.prefix[start],
            )
        } else {
            let end = cells.partition_point(|item| item.0 < count);
            (end, index.prefix[end])
        };
        let traversed = if self.sparse {
            occupied
        } else {
            decision.visited as usize
        };
        let reads = traversed.saturating_sub(self.loaded);
        Cost {
            reads,
            bytes: bytes.saturating_sub(self.bytes) + reads * size_of::<(u32, Key)>(),
            steps: traversed + decision.extra_work,
        }
        .spend(engine)?;
        self.loaded = self.loaded.max(traversed);
        self.bytes = self.bytes.max(bytes);
        Ok(decision.hit)
    }
}
