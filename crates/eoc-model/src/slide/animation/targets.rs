use std::collections::BTreeSet;
use std::ops::{Range, RangeInclusive};

use super::{
    AnimationBuild, AnimationSplit, AnimationStart, Result, SlideAnimation, index, paragraph_starts,
};
use crate::document::text::boundaries;
use crate::slide::BoxDesign;
use crate::{
    CellAddress, CellRange, CellValue, Chart, Drawing, EditTarget, Model, ModelError, Object,
    ObjectId, Shape, SlideId, Table, Transaction, diagnostics, text_change,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimationFault {
    Target,
    Part,
    Trigger,
    Bookmark,
    Setting,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AnimationFailure {
    pub slide: SlideId,
    pub index: usize,
    pub fault: AnimationFault,
    pub animation: SlideAnimation,
}

type Edit<'a> = (Range<usize>, &'a str);

fn physical(text: &str, soft: &BTreeSet<u32>) -> Vec<Range<usize>> {
    let mut result: Vec<Range<usize>> = Vec::new();
    let mut start = 0;
    for (line, value) in text.split('\n').enumerate() {
        let end = start + value.len();
        match result.last_mut() {
            Some(paragraph) if soft.contains(&(line as u32)) => paragraph.end = end,
            _ => result.push(start..end),
        }
        start = end + 1;
    }
    result
}

fn soft(design: Option<&BoxDesign>) -> BTreeSet<u32> {
    design.map_or_else(BTreeSet::new, |d| d.soft_breaks.clone())
}

struct TextMap<'a> {
    edits: Vec<Edit<'a>>,
    /// False when only the old and new text are known, so moved content cannot be identified.
    exact: bool,
    new: &'a str,
    paragraphs: Vec<Option<u32>>,
}

impl<'a> TextMap<'a> {
    fn new(
        old: (&'a str, &BTreeSet<u32>),
        new: (&'a str, &BTreeSet<u32>),
        edits: &[Edit<'a>],
        exact: bool,
    ) -> Self {
        let edits = edits
            .iter()
            .map(|(range, inserted)| {
                let (part, text) = text_change(&old.0[range.clone()], inserted);
                (range.start + part.start..range.start + part.end, text)
            })
            .filter(|(range, text)| !range.is_empty() || !text.is_empty())
            .collect();
        let mut map = Self {
            edits,
            exact,
            new: new.0,
            paragraphs: Vec::new(),
        };
        let before = physical(old.0, old.1);
        let after = physical(new.0, new.1);
        map.paragraphs = if exact {
            map.follow(&before, &after)
        } else {
            map.compare(&before, &after)
        };
        map
    }

    fn compare(&self, before: &[Range<usize>], after: &[Range<usize>]) -> Vec<Option<u32>> {
        let same = before.len() == after.len();
        let start = self.edits.first().map_or(usize::MAX, |(r, _)| r.start);
        before
            .iter()
            .enumerate()
            .map(|(i, old)| {
                (same || old.end <= start && after.get(i) == Some(old)).then_some(i as u32)
            })
            .collect()
    }

    fn follow(&self, before: &[Range<usize>], after: &[Range<usize>]) -> Vec<Option<u32>> {
        let kept = |at: usize| !self.edits.iter().any(|(range, _)| range.contains(&at));
        let mut claimed = BTreeSet::new();
        before
            .iter()
            .enumerate()
            .map(|(i, old)| {
                let found = if let Some(at) = self.first(old) {
                    let at = self.shift(at);
                    Some(after.partition_point(|p| p.end < at))
                } else if (i == 0 || kept(old.start - 1))
                    && (i + 1 == before.len() || kept(old.end))
                {
                    let start = if i == 0 {
                        0
                    } else {
                        self.shift(old.start - 1) + 1
                    };
                    after.iter().position(|p| p.start == start)
                } else {
                    None
                };
                // Joined text belongs to the paragraph that keeps its beginning.
                found.filter(|at| claimed.insert(*at)).map(|at| at as u32)
            })
            .collect()
    }

    fn first(&self, old: &Range<usize>) -> Option<usize> {
        let at =
            self.edits.iter().fold(
                old.start,
                |at, (range, _)| {
                    if range.contains(&at) { range.end } else { at }
                },
            );
        (at < old.end).then_some(at)
    }

    fn shift(&self, at: usize) -> usize {
        self.edits
            .iter()
            .take_while(|(range, _)| range.end <= at)
            .fold(at, |at, (range, text)| at - range.len() + text.len())
    }

    fn text(&self, old: Range<usize>) -> Option<Range<usize>> {
        if !self.exact {
            let clean = self.edits.first().is_none_or(|(r, _)| old.end <= r.start);
            return clean.then(|| self.snap(old));
        }
        let within = |r: &Range<usize>| !r.is_empty() && r.start >= old.start && r.end <= old.end;
        let Some(first) = self.first(&old) else {
            let (range, text) = self.edits.iter().find(|(range, _)| *range == old)?;
            let start = self
                .edits
                .iter()
                .take_while(|(r, _)| r.end <= range.start)
                .fold(range.start, |at, (r, text)| at - r.len() + text.len());
            return (!text.is_empty()).then(|| self.snap(start..start + text.len()));
        };
        let last = self.edits.iter().rev().fold(old.end, |at, (range, _)| {
            if range.start < at && at <= range.end {
                range.start
            } else {
                at
            }
        });
        let typed = |edges: Range<usize>| {
            self.edits
                .iter()
                .filter(|(r, _)| within(r) && r.start >= edges.start && r.end <= edges.end)
                .map(|(_, text)| text.len())
                .sum::<usize>()
        };
        let start = self.shift(first) - typed(old.start..first);
        let end = self.shift(last - 1) + 1 + typed(last..old.end);
        Some(self.snap(start..end))
    }

    fn snap(&self, range: Range<usize>) -> Range<usize> {
        let mut result = 0..self.new.len();
        for edge in boundaries(self.new) {
            if edge <= range.start {
                result.start = edge;
            }
            if edge >= range.end {
                result.end = edge;
                break;
            }
        }
        result
    }

    fn build(&self, value: AnimationBuild) -> AnimationBuild {
        let block = |range: RangeInclusive<usize>| {
            let mut kept = self
                .paragraphs
                .get(range)
                .into_iter()
                .flatten()
                .filter_map(|p| *p);
            let Some(first) = kept.next() else {
                return AnimationBuild::Missing;
            };
            AnimationBuild::block(first, kept.next_back().unwrap_or(first))
        };
        match value {
            AnimationBuild::Paragraph(at) => block(at as usize..=at as usize),
            AnimationBuild::ParagraphRange { first, last } => block(first as usize..=last as usize),
            AnimationBuild::TextRange { start, end } => self
                .text(start as usize..end as usize)
                .and_then(AnimationBuild::text)
                .unwrap_or(AnimationBuild::Missing),
            _ => value,
        }
    }
}

fn length(range: CellRange) -> u64 {
    u64::from(range.row_count) * u64::from(range.column_count)
}

fn point(range: CellRange, at: u32) -> Option<CellAddress> {
    (u64::from(at) < length(range)).then(|| CellAddress {
        table: range.table,
        row: range.first_row + at / range.column_count,
        column: range.first_column + at % range.column_count,
    })
}

fn position(range: CellRange, cell: CellAddress) -> Option<u32> {
    let row = cell.row.checked_sub(range.first_row)?;
    let column = cell.column.checked_sub(range.first_column)?;
    if cell.table != range.table || row >= range.row_count || column >= range.column_count {
        return None;
    }
    row.checked_mul(range.column_count)?.checked_add(column)
}

struct ChartMap<'a> {
    old: &'a Chart,
    new: &'a Chart,
    series: Vec<Option<usize>>,
}

impl<'a> ChartMap<'a> {
    fn new(old: &'a Chart, new: &'a Chart) -> Self {
        let mut map = Self {
            old,
            new,
            series: vec![None; old.series.len()],
        };
        map.pair(|a, b| a == b);
        map.pair(|a, b| a.values == b.values);
        map.pair(|a, b| {
            (a.name_cell.is_some() || !a.name.is_empty())
                && a.name_cell == b.name_cell
                && a.name == b.name
        });
        if old.series.len() == new.series.len() {
            for at in 0..old.series.len() {
                if map.series[at].is_none() && !map.series.contains(&Some(at)) {
                    map.series[at] = Some(at);
                }
            }
        }
        map
    }

    fn pair(&mut self, same: impl Fn(&crate::Series, &crate::Series) -> bool) {
        let open = |series: &[Option<usize>], at| !series.contains(&Some(at));
        let found = (0..self.old.series.len())
            .map(|at| {
                if self.series[at].is_some() {
                    return None;
                }
                let source = &self.old.series[at];
                let mut matches = (0..self.new.series.len())
                    .filter(|&i| open(&self.series, i) && same(source, &self.new.series[i]));
                let first = matches.next()?;
                let unique = matches.next().is_none()
                    && (0..self.old.series.len())
                        .filter(|&i| {
                            self.series[i].is_none()
                                && same(&self.old.series[i], &self.new.series[first])
                        })
                        .count()
                        == 1;
                unique.then_some(first)
            })
            .collect::<Vec<_>>();
        for (slot, value) in self.series.iter_mut().zip(found) {
            *slot = slot.or(value);
        }
    }

    fn category(&self, at: u32) -> Option<u32> {
        let mut result = None;
        for (old, new) in self.old.series.iter().zip(&self.series) {
            let (Some(was), Some(new)) = (old.values, new) else {
                continue;
            };
            let (Some(cell), Some(values)) = (point(was, at), self.new.series[*new].values) else {
                continue;
            };
            // A chart moved to another table keeps its order if the length is the same.
            let moved = if values.table == was.table {
                position(values, cell)
            } else {
                (length(values) == length(was)).then_some(at)
            };
            let Some(moved) = moved else {
                continue;
            };
            if result.replace(moved).is_some_and(|other| other != moved) {
                return None;
            }
        }
        result
    }

    fn build(&self, value: AnimationBuild) -> AnimationBuild {
        match value {
            AnimationBuild::Series(at) => self
                .series
                .get(at as usize)
                .copied()
                .flatten()
                .map_or(AnimationBuild::Missing, |at| {
                    AnimationBuild::Series(at as u32)
                }),
            AnimationBuild::Category(at) => self
                .category(at)
                .map_or(AnimationBuild::Missing, AnimationBuild::Category),
            _ => value,
        }
    }
}

/// Follows a label to its new place. A label that is gone counts as renamed only if its
/// replacement is new, as an old one there means that the content moved.
fn relabel(old: &[CellValue], new: &[CellValue], at: usize) -> Option<usize> {
    let label = old.get(at)?;
    let current = new.get(at)?;
    if label == current {
        return Some(at);
    }
    if *label != CellValue::Blank {
        let mut found = new.iter().enumerate().filter(|(_, value)| *value == label);
        if let Some((place, _)) = found.next() {
            let unique = found.next().is_none() && old.iter().filter(|v| *v == label).count() == 1;
            return unique.then_some(place);
        }
    }
    (*current != CellValue::Blank && !old.contains(current)).then_some(at)
}

fn labels(table: &Table, range: CellRange) -> Vec<CellValue> {
    (0..range.row_count)
        .flat_map(|row| (0..range.column_count).map(move |column| (row, column)))
        .map(|(row, column)| label(table, range.first_row + row, range.first_column + column))
        .collect()
}

fn label(table: &Table, row: u32, column: u32) -> CellValue {
    if row < table.rows() && column < table.columns() {
        table.value(row, column)
    } else {
        CellValue::Blank
    }
}

fn names(chart: &Chart, id: ObjectId, table: &Table) -> Vec<CellValue> {
    chart
        .series
        .iter()
        .map(|series| match series.name_cell {
            Some(cell) if cell.table == id => label(table, cell.row, cell.column),
            _ => CellValue::Text(series.name.clone()),
        })
        .collect()
}

impl AnimationBuild {
    /// One paragraph has a single representation, whether or not it came from a range.
    pub fn block(first: u32, last: u32) -> Self {
        if first == last {
            Self::Paragraph(first)
        } else {
            Self::ParagraphRange { first, last }
        }
    }

    fn text(range: Range<usize>) -> Option<Self> {
        Some(Self::TextRange {
            start: range.start.try_into().ok()?,
            end: range.end.try_into().ok()?,
        })
    }

    fn moves_with_text(self) -> bool {
        matches!(
            self,
            Self::Paragraph(_) | Self::ParagraphRange { .. } | Self::TextRange { .. }
        )
    }
}

impl SlideAnimation {
    /// Whether the effect starts its units one after another.
    pub fn stepped(&self) -> bool {
        use AnimationBuild::*;
        self.split != AnimationSplit::None || matches!(self.build, Paragraphs | Words | Characters)
    }

    pub(super) fn on_page(model: &Model, id: ObjectId, page: SlideId) -> Result<()> {
        if model.slide_of(id)? != Some(page) {
            return Err(ModelError::InvalidAnimation);
        }
        match model.object(id)? {
            Object::Drawing(_) => Ok(()),
            Object::Chart(_) | Object::Table(_) if model.slide_frame(id)?.is_some() => Ok(()),
            _ => Err(ModelError::InvalidAnimation),
        }
    }

    pub(super) fn part_exists(&self, model: &Model) -> Result<bool> {
        use AnimationBuild::*;
        let object = model.object(self.target)?;
        let text = match object {
            Object::Drawing(Drawing {
                shape: Shape::TextBox(value),
                ..
            }) => Some(value),
            _ => None,
        };
        let count = || -> Result<usize> {
            let design = model.box_design(self.target)?;
            Ok(text.map_or(0, |value| {
                paragraph_starts(design, value.split('\n')).count()
            }))
        };
        Ok(match self.build {
            Missing => false,
            Whole | Background => true,
            ChartFrame => matches!(object, Object::Chart(_)),
            Series(at) => matches!(object, Object::Chart(c) if (at as usize) < c.series.len()),
            Category(at) => {
                matches!(object, Object::Chart(c) if c.series.iter().any(|s| u64::from(at) < s.values.map_or(1, length)))
            }
            Paragraph(at) => (at as usize) < count()?,
            ParagraphRange { first, last } => first < last && (last as usize) < count()?,
            TextRange { start, end } => {
                let field = model
                    .box_design(self.target)?
                    .and_then(|d| d.placeholder)
                    .is_some_and(|key| key.kind.is_slide_field());
                let (start, end) = (start as usize, end as usize);
                !field
                    && start < end
                    && text.is_some_and(|value| {
                        boundaries(value)
                            .filter(|at| *at == start || *at == end)
                            .count()
                            == 2
                    })
            }
            ListLevel(level) => {
                text.is_some()
                    && level < 9
                    && model
                        .effective_box(self.target)?
                        .paragraphs
                        .iter()
                        .any(|p| p.level == level)
            }
            Paragraphs | Words | Characters => text.is_some(),
        })
    }

    fn fault(&self, model: &Model, page: SlideId) -> Result<Option<AnimationFault>> {
        let lost = |id| match Self::on_page(model, id, page) {
            Ok(()) => Ok(false),
            Err(ModelError::InvalidAnimation | ModelError::MissingObject(_)) => Ok(true),
            Err(error) => Err(error),
        };
        if lost(self.target)? {
            return Ok(Some(AnimationFault::Target));
        }
        match &self.start {
            AnimationStart::Object(id) if lost(*id)? => return Ok(Some(AnimationFault::Trigger)),
            AnimationStart::Bookmark { media, name } => {
                if lost(*media)? {
                    return Ok(Some(AnimationFault::Trigger));
                }
                if !model
                    .slide_media(*media)?
                    .is_some_and(|m| m.bookmark_ms(name).is_some())
                {
                    return Ok(Some(AnimationFault::Bookmark));
                }
            }
            _ => {}
        }
        if !self.part_exists(model)? {
            return Ok(Some(AnimationFault::Part));
        }
        match self.validate(model, page) {
            Ok(()) => Ok(None),
            Err(ModelError::InvalidAnimation) => Ok(Some(AnimationFault::Setting)),
            Err(error) => Err(error),
        }
    }
}

impl Model {
    fn retarget(
        &mut self,
        id: ObjectId,
        applies: impl Fn(AnimationBuild) -> bool,
        map: impl Fn(AnimationBuild) -> AnimationBuild,
    ) {
        let Some(page) = self.objects.get(&id).and_then(|entry| entry.slide) else {
            return;
        };
        let Some(items) = self.deck.animations.get(&page) else {
            return;
        };
        let moved = |item: &SlideAnimation| {
            (item.target == id && applies(item.build))
                .then(|| map(item.build))
                .filter(|build| *build != item.build)
        };
        if !items.iter().any(|item| moved(item).is_some()) {
            return;
        }
        let next = items
            .iter()
            .map(|item| SlideAnimation {
                build: moved(item).unwrap_or(item.build),
                ..item.clone()
            })
            .collect();
        self.deck.animations.insert(page, next);
    }

    fn follows_text(&self, id: ObjectId) -> bool {
        self.objects
            .get(&id)
            .and_then(|entry| self.deck.animations.get(&entry.slide?))
            .is_some_and(|items| {
                items
                    .iter()
                    .any(|item| item.target == id && item.build.moves_with_text())
            })
    }

    /// Call before the text and its soft breaks are replaced.
    pub(crate) fn retarget_text(
        &mut self,
        id: ObjectId,
        next: &Object,
        edits: Option<&[Edit<'_>]>,
    ) -> Result<()> {
        if !self.follows_text(id) {
            return Ok(());
        }
        let source = std::sync::Arc::clone(&self.entry(id)?.object);
        let (Some(old), Some(new)) = (diagnostics::text(&source), diagnostics::text(next)) else {
            self.retarget(id, AnimationBuild::moves_with_text, |_| {
                AnimationBuild::Missing
            });
            return Ok(());
        };
        if old == new {
            return Ok(());
        }
        let change = [text_change(old, new)];
        let changes = edits.unwrap_or(&change);
        let mut design = self.entry(id)?.box_design.clone();
        let before = soft(design.as_deref());
        crate::slide::rebase_box(&mut design, changes, old);
        let after = soft(design.as_deref());
        let map = TextMap::new((old, &before), (new, &after), changes, edits.is_some());
        self.retarget(id, AnimationBuild::moves_with_text, |build| {
            map.build(build)
        });
        Ok(())
    }

    /// Call before the new breaks are assigned, while the text stays the same.
    pub(crate) fn retarget_breaks(&mut self, id: ObjectId, next: &BoxDesign) -> Result<()> {
        let before = soft(self.box_design(id)?);
        if before == next.soft_breaks || !self.follows_text(id) {
            return Ok(());
        }
        let source = std::sync::Arc::clone(&self.entry(id)?.object);
        let text = diagnostics::text(&source).ok_or(ModelError::InvalidLocation)?;
        let after = physical(text, &next.soft_breaks);
        let map = TextMap {
            edits: Vec::new(),
            exact: true,
            new: text,
            paragraphs: physical(text, &before)
                .iter()
                .map(|old| {
                    after
                        .binary_search_by_key(&old.start, |p| p.start)
                        .ok()
                        .map(|at| at as u32)
                })
                .collect(),
        };
        self.retarget(id, AnimationBuild::moves_with_text, |build| {
            map.build(build)
        });
        Ok(())
    }

    pub(crate) fn retarget_chart(&mut self, id: ObjectId, next: &Chart) -> Result<()> {
        if self.deck.animations.is_empty() {
            return Ok(());
        }
        let source = std::sync::Arc::clone(&self.entry(id)?.object);
        let Object::Chart(old) = source.as_ref() else {
            return Ok(());
        };
        let map = ChartMap::new(old, next);
        self.retarget(
            id,
            |build| {
                matches!(
                    build,
                    AnimationBuild::Series(_) | AnimationBuild::Category(_)
                )
            },
            |build| map.build(build),
        );
        Ok(())
    }

    /// Call before a chart's source table is replaced. Effects follow the category and series names.
    pub(crate) fn retarget_data(&mut self, id: ObjectId, next: &Table) -> Result<()> {
        let Some(page) = self.entry(id)?.slide else {
            return Ok(());
        };
        let Some(items) = self.deck.animations.get(&page) else {
            return Ok(());
        };
        let targets = items
            .iter()
            .filter(|item| {
                matches!(
                    item.build,
                    AnimationBuild::Series(_) | AnimationBuild::Category(_)
                )
            })
            .map(|item| item.target)
            .collect::<BTreeSet<_>>();
        let source = std::sync::Arc::clone(&self.entry(id)?.object);
        let Object::Table(old) = source.as_ref() else {
            return Ok(());
        };
        for target in targets {
            let entry = std::sync::Arc::clone(&self.entry(target)?.object);
            let Object::Chart(chart) = entry.as_ref() else {
                continue;
            };
            let named = chart
                .series
                .iter()
                .any(|s| s.name_cell.is_some_and(|cell| cell.table == id));
            let series = named.then(|| (names(chart, id, old), names(chart, id, next)));
            let categories = chart
                .series
                .iter()
                .filter_map(|s| s.category_levels().first().copied())
                .find(|range| range.table == id)
                .map(|range| (labels(old, range), labels(next, range)));
            let follow = |known: &Option<(Vec<CellValue>, Vec<CellValue>)>, at: u32| match known {
                Some((old, new)) => relabel(old, new, at as usize).map(|at| at as u32),
                None => Some(at),
            };
            self.retarget(
                target,
                |build| {
                    matches!(
                        build,
                        AnimationBuild::Series(_) | AnimationBuild::Category(_)
                    )
                },
                |build| {
                    let moved = match build {
                        AnimationBuild::Series(at) => {
                            follow(&series, at).map(AnimationBuild::Series)
                        }
                        AnimationBuild::Category(at) => {
                            follow(&categories, at).map(AnimationBuild::Category)
                        }
                        _ => Some(build),
                    };
                    moved.unwrap_or(AnimationBuild::Missing)
                },
            );
        }
        Ok(())
    }

    /// Effects whose target, part or trigger no longer exists, in page and sequence order.
    pub fn animation_failures(&self) -> Result<Vec<AnimationFailure>> {
        let mut result = Vec::new();
        for &slide in self.slides() {
            let mut stranded = false;
            for (index, item) in self.slide_animations(slide)?.iter().enumerate() {
                let follower = matches!(
                    item.start,
                    AnimationStart::WithPrevious | AnimationStart::AfterPrevious
                );
                let mut fault = item.fault(self, slide)?;
                if !follower {
                    stranded = matches!(
                        fault,
                        Some(AnimationFault::Trigger | AnimationFault::Bookmark)
                    );
                } else if stranded {
                    // The rest of the group would otherwise join another trigger.
                    fault = fault.or(Some(AnimationFault::Trigger));
                }
                if let Some(fault) = fault {
                    result.push(AnimationFailure {
                        slide,
                        index,
                        fault,
                        animation: item.clone(),
                    });
                }
            }
        }
        Ok(result)
    }
}

impl Transaction<'_> {
    /// Removes and returns the reported failures. Later effects of a group keep its trigger.
    pub fn remove_failed_animations(&mut self) -> Result<Vec<AnimationFailure>> {
        let failures = self.model().animation_failures()?;
        for failure in &failures {
            let target = failure.animation.target;
            if self.model().object(target).is_ok() {
                self.model().check_edit_target(EditTarget::Object(target))?;
            }
        }
        for group in failures.chunk_by(|a, b| a.slide == b.slide) {
            let slide = group[0].slide;
            let failed = group.iter().map(|f| f.index).collect::<BTreeSet<_>>();
            let items = self.model().slide_animations(slide)?;
            index(group[group.len() - 1].index, items.len())?;
            let mut kept = Vec::with_capacity(items.len() - failed.len());
            let mut head = None;
            for (at, item) in items.iter().enumerate() {
                let follower = matches!(
                    item.start,
                    AnimationStart::WithPrevious | AnimationStart::AfterPrevious
                );
                if !follower {
                    head = None;
                }
                if failed.contains(&at) {
                    if !follower {
                        head = Some(item.start.clone());
                    }
                    continue;
                }
                let mut item = item.clone();
                if let Some(start) = head.take() {
                    item.start = start;
                }
                kept.push(item);
            }
            self.0.set_slide_animations(slide, kept)?;
        }
        Ok(failures)
    }
}
