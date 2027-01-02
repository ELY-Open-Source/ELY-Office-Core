use super::{Edit, Range, TableError};
use std::cmp::Reverse;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct GridTracks {
    default_size: Option<u64>,
    sizes: Vec<(Range<u32>, u64)>,
    /// Tracks whose size was fitted to their content.
    fitted: Vec<(Range<u32>, ())>,
    hidden: Vec<(Range<u32>, ())>,
    filtered: Vec<(Range<u32>, ())>,
    groups: Vec<Group>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Group {
    range: Range<u32>,
    collapsed: bool,
    max_end: u32,
    hidden_end: u32,
}

impl Group {
    fn new(range: Range<u32>, collapsed: bool) -> Self {
        Self {
            range,
            collapsed,
            max_end: 0,
            hidden_end: 0,
        }
    }

    fn refresh(groups: &mut [Self], at: usize) {
        let (prior, changed) = groups.split_at_mut(at);
        let (mut end, mut hidden) = prior.last().map_or((0, 0), |g| (g.max_end, g.hidden_end));
        for group in changed {
            end = end.max(group.range.end);
            if group.collapsed {
                hidden = hidden.max(group.range.end);
            }
            group.max_end = end;
            group.hidden_end = hidden;
        }
    }
}

fn append<T: Copy + Eq>(spans: &mut Vec<(Range<u32>, T)>, range: Range<u32>, value: T) {
    if let Some((last, previous)) = spans.last_mut()
        && last.end == range.start
        && *previous == value
    {
        last.end = range.end;
    } else {
        spans.push((range, value));
    }
}

fn set<T: Copy + Eq>(
    spans: &mut Vec<(Range<u32>, T)>,
    range: Range<u32>,
    value: Option<T>,
) -> Result<(), TableError> {
    if range.is_empty() {
        return Err(TableError::InvalidLayout);
    }
    let start = spans.partition_point(|(s, _)| s.end < range.start);
    let end = spans.partition_point(|(s, _)| s.start <= range.end);
    let affected = &spans[start..end];
    let mut new = Vec::with_capacity(3);
    if let Some((s, v)) = affected.first()
        && s.start < range.start
    {
        append(&mut new, s.start..range.start, *v);
    }
    if let Some(v) = value {
        append(&mut new, range.clone(), v);
    }
    if let Some((s, v)) = affected.last()
        && s.end > range.end
    {
        append(&mut new, range.end..s.end, *v);
    }
    spans
        .try_reserve(new.len().saturating_sub(affected.len()))
        .map_err(|_| TableError::ResourceLimit)?;
    spans.splice(start..end, new);
    Ok(())
}

fn value<T: Copy>(spans: &[(Range<u32>, T)], index: u32) -> Option<T> {
    let at = spans.partition_point(|(s, _)| s.end <= index);
    spans
        .get(at)
        .filter(|(s, _)| s.contains(&index))
        .map(|(_, v)| *v)
}

pub(super) fn union(mut ranges: Vec<Range<u32>>) -> Vec<(Range<u32>, ())> {
    ranges.sort_unstable_by_key(|r| r.start);
    let mut result: Vec<(Range<u32>, ())> = Vec::new();
    for r in ranges {
        if let Some((last, ())) = result.last_mut()
            && r.start <= last.end
        {
            last.end = last.end.max(r.end);
        } else {
            result.push((r, ()));
        }
    }
    result
}

fn project<T: Copy + Eq>(
    spans: &[(Range<u32>, T)],
    edit: Edit,
) -> Result<Vec<(Range<u32>, T)>, TableError> {
    let mut next = Vec::new();
    next.try_reserve(spans.len())
        .map_err(|_| TableError::ResourceLimit)?;
    for (span, value) in spans {
        if let Some(range) = edit.project(span)? {
            append(&mut next, range, *value);
        }
    }
    Ok(next)
}

fn key(range: &Range<u32>) -> (u32, Reverse<u32>) {
    (range.start, Reverse(range.end))
}

impl GridTracks {
    /// The sheet default, in EMUs. An unspecified default is supplied by the view.
    pub fn default_size(&self) -> Option<u64> {
        self.default_size
    }

    pub fn set_default_size(&mut self, emu: Option<u64>) -> Result<(), TableError> {
        if emu.is_some_and(|n| n == 0 || n > i64::MAX as u64) {
            return Err(TableError::InvalidLayout);
        }
        self.default_size = emu;
        Ok(())
    }

    /// The size that this track states itself.
    pub fn own_size(&self, index: u32) -> Option<u64> {
        value(&self.sizes, index)
    }

    pub fn size(&self, index: u32) -> Option<u64> {
        value(&self.sizes, index).or(self.default_size)
    }

    /// A size stays available while the track is hidden. None restores the default. A track with a new
    /// size does not follow its content.
    pub fn set_size(&mut self, range: Range<u32>, emu: Option<u64>) -> Result<(), TableError> {
        if emu.is_some_and(|n| n == 0 || n > i64::MAX as u64) {
            return Err(TableError::InvalidLayout);
        }
        set(&mut self.fitted, range.clone(), None)?;
        set(&mut self.sizes, range, emu)
    }

    /// Marks sizes that another program fitted to the content.
    pub fn set_fitted(&mut self, range: Range<u32>) -> Result<(), TableError> {
        set(&mut self.fitted, range, Some(()))
    }

    pub fn is_fitted(&self, index: u32) -> bool {
        value(&self.fitted, index).is_some()
    }

    pub fn fitted(&self) -> impl Iterator<Item = Range<u32>> + '_ {
        self.fitted.iter().map(|(range, ())| range.clone())
    }

    /// Drops the fitted sizes in a range with new content, so that the layout fits them again.
    pub fn refit(&mut self, range: Range<u32>) -> Result<(), TableError> {
        let first = self.fitted.partition_point(|(s, _)| s.end <= range.start);
        let spans = self.fitted[first..].iter().map(|(s, ())| s.clone());
        let parts: Vec<_> = spans
            .take_while(|s| s.start < range.end)
            .map(|s| s.start.max(range.start)..s.end.min(range.end))
            .collect();
        for part in parts {
            self.set_size(part, None)?;
        }
        Ok(())
    }

    pub fn sizes(&self) -> impl Iterator<Item = (Range<u32>, u64)> + '_ {
        self.sizes.iter().cloned()
    }

    pub fn set_hidden(&mut self, range: Range<u32>, hidden: bool) -> Result<(), TableError> {
        set(&mut self.hidden, range, hidden.then_some(()))
    }

    /// Explicitly hidden tracks only. Expanding an outline never unhides them.
    pub fn hidden(&self) -> impl Iterator<Item = Range<u32>> + '_ {
        self.hidden.iter().map(|(range, ())| range.clone())
    }

    pub fn filtered(&self) -> impl Iterator<Item = Range<u32>> + '_ {
        self.filtered.iter().map(|(range, ())| range.clone())
    }

    pub fn including_filters(&self) -> Self {
        let mut result = self.clone();
        if !self.filtered.is_empty() {
            result.hidden = union(self.hidden().chain(self.filtered()).collect());
            result.filtered.clear();
        }
        result
    }

    pub fn is_filtered_out(&self, index: u32) -> bool {
        value(&self.filtered, index).is_some()
    }

    pub fn set_filtered(&mut self, ranges: Vec<Range<u32>>) -> Result<(), TableError> {
        if ranges.iter().any(Range::is_empty) {
            return Err(TableError::InvalidLayout);
        }
        self.filtered = union(ranges);
        Ok(())
    }

    pub fn is_hidden(&self, index: u32) -> bool {
        let end = self.groups.partition_point(|g| g.range.start <= index);
        value(&self.hidden, index).is_some()
            || self.is_filtered_out(index)
            || self.groups[..end]
                .last()
                .is_some_and(|g| g.hidden_end > index)
    }

    /// Groups may be disjoint or nested. None removes just this group.
    pub fn set_group(
        &mut self,
        range: Range<u32>,
        collapsed: Option<bool>,
    ) -> Result<(), TableError> {
        if range.is_empty() {
            return Err(TableError::InvalidLayout);
        }
        match self
            .groups
            .binary_search_by_key(&key(&range), |g| key(&g.range))
        {
            Ok(at) => {
                match collapsed {
                    Some(value) if self.groups[at].collapsed == value => return Ok(()),
                    Some(value) => self.groups[at].collapsed = value,
                    None => {
                        self.groups.remove(at);
                    }
                }
                Group::refresh(&mut self.groups, at);
            }
            Err(at) => {
                let Some(value) = collapsed else {
                    return Ok(());
                };
                let first = self.groups[..at].partition_point(|g| g.max_end <= range.start);
                if self.groups[first..]
                    .iter()
                    .take_while(|g| g.range.start < range.end)
                    .any(|g| {
                        let s = &g.range;
                        s.end > range.start
                            && (s.start < range.start && s.end < range.end
                                || s.start > range.start && s.end > range.end)
                    })
                {
                    return Err(TableError::InvalidLayout);
                }
                self.groups
                    .try_reserve(1)
                    .map_err(|_| TableError::ResourceLimit)?;
                self.groups.insert(at, Group::new(range, value));
                Group::refresh(&mut self.groups, at);
            }
        }
        Ok(())
    }

    pub fn groups(&self) -> impl Iterator<Item = (Range<u32>, bool)> + '_ {
        self.groups.iter().map(|g| (g.range.clone(), g.collapsed))
    }

    pub(super) fn fits(&self, length: u32) -> bool {
        self.sizes
            .last()
            .is_none_or(|(range, _)| range.end <= length)
            && [&self.hidden, &self.fitted]
                .iter()
                .filter_map(|spans| spans.last())
                .all(|(range, _)| range.end <= length)
            && self
                .filtered
                .last()
                .is_none_or(|(range, _)| range.end <= length)
            && self.groups.last().is_none_or(|g| g.max_end <= length)
    }

    /// Inserted tracks take the outline of the track before them and its size, unless that only fits the
    /// content there. They are never hidden.
    pub(super) fn follow(&mut self, edit: Edit) -> Result<(), TableError> {
        let inserted = edit.at..edit.at + edit.count;
        let before = edit.at - 1;
        let size = value(&self.sizes, before).filter(|_| {
            value(&self.hidden, before).is_none() && value(&self.fitted, before).is_none()
        });
        set(&mut self.sizes, inserted.clone(), size)?;
        set(&mut self.hidden, inserted.clone(), None)?;
        set(&mut self.fitted, inserted.clone(), None)?;
        for group in &mut self.groups {
            if group.range.end == edit.at && !group.collapsed {
                group.range.end = inserted.end;
            }
        }
        Group::refresh(&mut self.groups, 0);
        Ok(())
    }

    pub(super) fn resized(&self, edit: Edit) -> Result<Self, TableError> {
        let mut groups = Vec::new();
        groups
            .try_reserve(self.groups.len())
            .map_err(|_| TableError::ResourceLimit)?;
        for group in &self.groups {
            if let Some(range) = edit.project(&group.range)? {
                groups.push(Group::new(range, group.collapsed));
            }
        }
        groups.sort_unstable_by_key(|g| key(&g.range));
        groups.dedup_by(|right, left| {
            if right.range != left.range {
                return false;
            }
            left.collapsed |= right.collapsed;
            true
        });
        Group::refresh(&mut groups, 0);
        Ok(Self {
            default_size: self.default_size,
            sizes: project(&self.sizes, edit)?,
            fitted: project(&self.fitted, edit)?,
            hidden: project(&self.hidden, edit)?,
            filtered: project(&self.filtered, edit)?,
            groups,
        })
    }
}
