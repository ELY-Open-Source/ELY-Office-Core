use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::GridTracks;
use roxmltree::Node;

use super::{child, flag, number};
use crate::{Error, Result};

pub(super) fn summary_after(sheet: Node<'_, '_>, rows: bool) -> Result<bool> {
    if let Some(properties) = child(sheet, "sheetPr")?
        && let Some(outline) = child(properties, "outlinePr")?
    {
        return Ok(
            flag(outline, if rows { "summaryBelow" } else { "summaryRight" })?.unwrap_or(true),
        );
    }
    Ok(true)
}

fn summary(range: &Range<u32>, after: bool) -> Option<u32> {
    if after {
        Some(range.end)
    } else {
        range.start.checked_sub(1)
    }
}

#[derive(Default)]
pub(super) struct Outline {
    details: Vec<(Range<u32>, u32)>,
    summaries: Vec<(Range<u32>, u32)>,
}

impl Outline {
    pub(super) fn record(&mut self, node: Node<'_, '_>, range: Range<u32>) -> Result<()> {
        let level = node
            .attribute("outlineLevel")
            .map(number)
            .transpose()?
            .unwrap_or(0);
        if level > 7 {
            return Err(Error::InvalidXml);
        }
        if flag(node, "collapsed")? == Some(true) {
            self.summaries.push((range.clone(), level));
        }
        if level > 0 {
            if let Some((last, l)) = self.details.last_mut()
                && *l == level
                && last.end == range.start
            {
                last.end = range.end;
            } else {
                self.details.push((range, level));
            }
        }
        Ok(())
    }

    pub(super) fn finish(self, tracks: &mut GridTracks, after: bool) -> Result<()> {
        let mut groups = BTreeMap::new();
        for depth in 1..=7 {
            let mut current: Option<Range<u32>> = None;
            let add =
                |range: Range<u32>, groups: &mut BTreeMap<(u32, std::cmp::Reverse<u32>), bool>| {
                    let collapsed = summary(&range, after).is_some_and(|index| {
                        let at = self.summaries.partition_point(|(s, _)| s.end <= index);
                        self.summaries
                            .get(at)
                            .is_some_and(|(s, level)| s.contains(&index) && level + 1 == depth)
                    });
                    *groups
                        .entry((range.start, std::cmp::Reverse(range.end)))
                        .or_default() |= collapsed;
                };
            for (range, level) in &self.details {
                if *level < depth {
                    continue;
                }
                if let Some(prev) = &mut current
                    && prev.end == range.start
                {
                    prev.end = range.end;
                } else if let Some(prev) = current.replace(range.clone()) {
                    add(prev, &mut groups);
                }
            }
            if let Some(prev) = current {
                add(prev, &mut groups);
            }
        }
        for ((first, std::cmp::Reverse(end)), collapsed) in groups {
            tracks.set_group(first..end, Some(collapsed))?;
            if collapsed {
                tracks.set_hidden(first..end, false)?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Default)]
pub(super) struct Track {
    pub size: Option<u64>,
    /// The size follows the content.
    pub fitted: bool,
    pub hidden: bool,
    pub level: u32,
    pub collapsed: bool,
    /// Excel makes room for a line above and below, and believes what the file says.
    pub lines: [bool; 2],
}

impl Track {
    pub(super) fn is_empty(self) -> bool {
        self == Self::default()
    }
}

pub(super) struct Bands {
    spans: BTreeMap<u32, Track>,
    pub(super) depth: u32,
}

impl Bands {
    pub(super) fn new(
        tracks: &GridTracks,
        lines: &[Vec<Range<u32>>; 2],
        after: bool,
        count: u32,
    ) -> Result<Self> {
        // Lines down to the end of the sheet would need an element for each of its rows.
        let lines = lines.each_ref().map(|side| {
            let side = side.iter().filter(|rows| rows.end < count);
            side.cloned().collect::<Vec<_>>()
        });
        let mut levels = BTreeMap::<u32, (i32, i32)>::from([(0, (0, 0)), (count, (0, 0))]);
        let mut markers = BTreeSet::new();
        for (range, size) in tracks.sizes() {
            if size == 0 {
                return Err(Error::Unrepresentable);
            }
            levels.entry(range.start).or_default();
            levels.entry(range.end).or_default();
        }
        for range in tracks.fitted().chain(lines.iter().flatten().cloned()) {
            levels.entry(range.start).or_default();
            levels.entry(range.end).or_default();
        }
        for range in tracks.hidden().chain(tracks.filtered()) {
            levels.entry(range.start).or_default().1 += 1;
            levels.entry(range.end).or_default().1 -= 1;
        }
        for (range, collapsed) in tracks.groups() {
            let delta = i32::from(collapsed);
            let first = levels.entry(range.start).or_default();
            first.0 += 1;
            first.1 += delta;
            let end = levels.entry(range.end).or_default();
            end.0 -= 1;
            end.1 -= delta;
            if collapsed {
                let at = summary(&range, after)
                    .filter(|i| *i < count)
                    .ok_or(Error::Unrepresentable)?;
                markers.insert(at);
                levels.entry(at).or_default();
                levels.entry(at + 1).or_default();
            }
        }
        let mut explicit = tracks.sizes().peekable();
        let mut fitted = tracks.fitted().peekable();
        let mut spans = BTreeMap::new();
        let (mut level, mut hidden, mut depth) = (0i32, 0i32, 0);
        for (at, (d, h)) in levels {
            level += d;
            hidden += h;
            if level > 7 {
                return Err(Error::Unrepresentable);
            }
            depth = depth.max(level as u32);
            while explicit.peek().is_some_and(|(s, _)| s.end <= at) {
                explicit.next();
            }
            let size = explicit
                .peek()
                .and_then(|(s, v)| s.contains(&at).then_some(*v));
            while fitted.peek().is_some_and(|s| s.end <= at) {
                fitted.next();
            }
            spans.insert(
                at,
                Track {
                    size,
                    fitted: fitted.peek().is_some_and(|s| s.contains(&at)),
                    hidden: hidden > 0,
                    level: level as u32,
                    collapsed: markers.contains(&at),
                    lines: lines.each_ref().map(|side| {
                        let index = side.partition_point(|rows| rows.end <= at);
                        side.get(index).is_some_and(|rows| rows.contains(&at))
                    }),
                },
            );
        }
        Ok(Self { spans, depth })
    }

    pub(super) fn get(&self, index: u32) -> Track {
        self.spans
            .range(..=index)
            .next_back()
            .map_or(Track::default(), |(_, t)| *t)
    }

    pub(super) fn boundaries(&self) -> impl Iterator<Item = u32> + '_ {
        self.spans.keys().copied()
    }
}
