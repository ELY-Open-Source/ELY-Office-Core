use std::cmp::Ordering;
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
    count: u32,
    /// Some of the texts are equal only by collation.
    mixed: bool,
    slot: u32,
    below: Stop,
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
    /// Slots of the numbers, texts and booleans, in the order of the range.
    classes: [Vec<u32>; 3],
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
            Self::Blank | Self::Error(..) => unreachable!(),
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
        let mut classes = [const { Vec::new() }; 3];
        bytes = bytes.checked_add(source.cells.len() * size_of::<u32>())?;
        if bytes > limit {
            return None;
        }
        let mut gaps = None;
        let mut next = 0;
        let mut keys = BTreeMap::<Key, Occurrences>::new();
        for (slot, &(offset, ref value)) in source.cells.iter().enumerate() {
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
                Key::Error(..) => {}
                _ => {
                    let previous = last[key.class()].replace(at);
                    classes[key.class()].push(slot as u32);
                    match keys.entry(key) {
                        Entry::Occupied(mut old) => {
                            let old = old.get_mut();
                            old.last = at;
                            old.count += 1;
                            old.mixed |= !old.mixed
                                && !super::alike(&source.cells[old.slot as usize].1, value);
                        }
                        Entry::Vacant(entry) => {
                            bytes = bytes.checked_add(
                                2 * size_of::<(Key, Occurrences)>() + entry.key().bytes(),
                            )?;
                            if bytes > limit {
                                return None;
                            }
                            let stop = Stop {
                                position: at,
                                previous,
                            };
                            entry.insert(Occurrences {
                                first: at,
                                last: at,
                                count: 1,
                                mixed: false,
                                slot: slot as u32,
                                below: stop,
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
        Some((
            Self {
                source,
                keys,
                last,
                classes,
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

    fn halve(&self, needle: &Key) -> Decision {
        let slots = &self.classes[needle.class()];
        let place = |i: usize| self.source.cells[slots[i] as usize].0 as i64;
        let mut best = None;
        let mut steps = 0;
        let (mut lo, mut hi) = (0_i64, i64::from(self.count) - 1);
        while lo <= hi {
            steps += 1;
            let mid = lo.midpoint(hi);
            let i =
                slots.partition_point(|&slot| (self.source.cells[slot as usize].0 as i64) < mid);
            if i == slots.len() || place(i) > hi {
                hi = mid - 1;
                continue;
            }
            match Key::of(&self.source.cells[slots[i] as usize].1).cmp(needle) {
                Ordering::Greater => hi = mid - 1,
                Ordering::Less => {
                    best = Some(place(i) as u32);
                    lo = place(i) + 1;
                }
                Ordering::Equal => {
                    best = Some(self.run(needle, slots, i));
                    break;
                }
            }
        }
        let mut decision = Decision::new(best.map_or(Hit::Missing, Hit::Position), 0);
        decision.extra_work = steps;
        decision
    }

    /// The last of the equal values that follow one another among those of the same type.
    fn run(&self, needle: &Key, slots: &[u32], from: usize) -> u32 {
        let place = |i: usize| self.source.cells[slots[i] as usize].0 as u32;
        let record = &self.keys[needle];
        let first = slots
            .partition_point(|&slot| (self.source.cells[slot as usize].0 as u32) < record.first);
        // Equal values without another one between them need no walk.
        if slots
            .get(first + record.count as usize - 1)
            .is_some_and(|&slot| self.source.cells[slot as usize].0 as u32 == record.last)
        {
            return record.last;
        }
        let mut last = from;
        while last + 1 < slots.len()
            && Key::of(&self.source.cells[slots[last + 1] as usize].1) == *needle
        {
            last += 1;
        }
        place(last)
    }

    /// The first text that is equal beyond collation.
    fn exact(&self, value: &Value, record: &Occurrences) -> Option<u32> {
        if !record.mixed {
            let first = &self.source.cells[record.slot as usize].1;
            return super::alike(first, value).then_some(record.first);
        }
        let needle = Key::of(value);
        self.classes[needle.class()]
            .iter()
            .map(|&slot| &self.source.cells[slot as usize])
            .find(|(_, cell)| Key::of(cell) == needle && super::alike(cell, value))
            .map(|(at, _)| *at as u32)
    }

    fn select(&self, value: &Value, needle: &Key, mode: Mode) -> Decision {
        let reverse = mode.direction < 0;
        if mode.halves() {
            return self.halve(needle);
        }
        if mode.legacy && mode.kind == 1 {
            let equal = self.keys.get(needle).map(|record| record.first);
            let (hit, visited) = match self.keys.range((Unbounded, Excluded(needle))).next_back() {
                Some((key, record)) if key.class() == needle.class() => {
                    (record.below.previous, record.below.position + 1)
                }
                _ => (self.last[needle.class()], self.count),
            };
            // The first equal value ends the search as well.
            if let Some(first) = equal.filter(|&first| first < visited) {
                return Decision::new(Hit::Position(first), first + 1);
            }
            return Decision::new(hit.map_or(Hit::Missing, Hit::Position), visited);
        }
        let gap = self
            .gaps
            .map(|(first, last)| if reverse { last } else { first });
        let exact = if *needle == Key::Blank {
            gap
        } else {
            self.keys.get(needle).and_then(|record| {
                if mode.legacy {
                    self.exact(value, record)
                } else {
                    Some(record.position(reverse))
                }
            })
        };
        if let Some(i) = exact {
            return Decision::new(Hit::Position(i), self.visited(i, reverse));
        }
        // Numbers, texts, booleans and blanks follow one another in a single order.
        let near = match mode.kind {
            -1 => self.keys.range((Unbounded, Excluded(needle))).next_back(),
            1 => self.keys.range((Excluded(needle), Unbounded)).next(),
            _ => None,
        };
        let near = near
            .map(|(_, record)| record.position(reverse))
            .or(gap.filter(|_| mode.kind == 1 && *needle != Key::Blank));
        Decision::new(near.map_or(Hit::Missing, Hit::Position), self.count)
    }

    fn wildcard(&self, pattern: &str, mode: Mode) -> Result<Decision> {
        let reverse = mode.direction < 0;
        let mut result = Decision::new(Hit::Missing, self.count);
        let data = &self.source.cells;
        for i in 0..data.len() {
            let (offset, value) = &data[if reverse { data.len() - 1 - i } else { i }];
            let at = *offset as u32;
            match value {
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
        value: &Value,
        needle: &Key,
        mask: Option<String>,
        mode: Mode,
    ) -> Result<Hit> {
        let index = &self.index;
        let decision = if let Some(pattern) = &mask {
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
            index.select(value, needle, mode)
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
