use std::collections::{BTreeMap, HashSet};
use std::ops::Range;

use crate::doc::{Pagination, PaginationError, TextPosition};
use crate::model::{Affinity, BatchEdit, CellAddress, ModelError, Snapshot, TextAnchor, Version};
use crate::{Boundary, EditTarget, Movement, Position, Session, View, text};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectMode {
    Replace,
    Extend,
    Add,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextRange {
    pub target: EditTarget,
    pub anchor: Boundary,
    pub focus: Boundary,
}

impl TextRange {
    pub fn bytes(self) -> Range<usize> {
        self.anchor.utf8.min(self.focus.utf8)..self.anchor.utf8.max(self.focus.utf8)
    }
}

#[derive(Clone)]
pub(super) struct AnchoredRange {
    anchor: TextAnchor,
    focus: TextAnchor,
}

impl AnchoredRange {
    pub(super) fn caret(anchor: TextAnchor) -> Self {
        Self {
            focus: anchor.clone(),
            anchor,
        }
    }

    fn resolve(&self, snapshot: &Snapshot) -> Result<TextRange, ModelError> {
        let target = self.anchor.target();
        let value = target.text(snapshot.model())?;
        let resolve = |point| {
            text::boundary(value, Position::Utf8(snapshot.resolve_utf8(point)?))
                .ok_or(ModelError::InvalidLocation)
        };
        Ok(TextRange {
            target,
            anchor: resolve(&self.anchor)?,
            focus: resolve(&self.focus)?,
        })
    }
}

pub(super) enum Selection {
    Targets {
        fixed: Vec<EditTarget>,
        range: Vec<EditTarget>,
    },
    Text(Vec<AnchoredRange>),
}

impl Selection {
    pub(super) fn active(&self) -> Option<EditTarget> {
        match self {
            Self::Targets { range, .. } => range.last().copied(),
            Self::Text(ranges) => ranges.last().map(|r| r.focus.target()),
        }
    }

    pub(super) fn resolve(&self, snapshot: &Snapshot) -> Result<Vec<TextRange>, ModelError> {
        match self {
            Self::Targets { .. } => Ok(Vec::new()),
            Self::Text(ranges) => {
                let mut seen = HashSet::new();
                let mut resolved = Vec::with_capacity(ranges.len());
                for r in ranges {
                    let current = r.resolve(snapshot)?;
                    if current.anchor != current.focus
                        || seen.insert((current.target, current.focus.utf8))
                    {
                        resolved.push(current);
                    }
                }
                Ok(resolved)
            }
        }
    }

    fn at_text(
        &self,
        snapshot: &Snapshot,
        target: EditTarget,
        byte: usize,
        mode: SelectMode,
        hit: Option<Affinity>,
    ) -> Result<Self, ModelError> {
        let focus = snapshot.anchor_utf8(target, byte, hit.unwrap_or(Affinity::After))?;
        let mut ranges = match (self, mode) {
            (_, SelectMode::Replace) | (Self::Targets { .. }, SelectMode::Add) => Vec::new(),
            (Self::Text(ranges), _) => ranges.clone(),
            _ => return Err(ModelError::InvalidLocation),
        };
        let new = if mode == SelectMode::Extend {
            let range = ranges.pop().ok_or(ModelError::InvalidLocation)?;
            if range.anchor.target() != target {
                return Err(ModelError::InvalidLocation);
            }
            let anchor = snapshot.resolve_utf8(&range.anchor)?;
            if anchor == byte {
                AnchoredRange::caret(focus)
            } else if hit.is_some() {
                // A wrapped line end and the following line start can share a byte offset.
                AnchoredRange {
                    anchor: range.anchor,
                    focus,
                }
            } else {
                let (left, right) = if anchor < byte {
                    (Affinity::Before, Affinity::After)
                } else {
                    (Affinity::After, Affinity::Before)
                };
                AnchoredRange {
                    anchor: snapshot.anchor_utf8(target, anchor, left)?,
                    focus: snapshot.anchor_utf8(target, byte, right)?,
                }
            }
        } else {
            AnchoredRange::caret(focus)
        };
        let bytes = new.resolve(snapshot)?.bytes();
        for range in &ranges {
            let other = range.resolve(snapshot)?;
            if other.target == target && overlaps(&other.bytes(), &bytes) {
                return Err(ModelError::InvalidLocation);
            }
        }
        ranges.push(new);
        Ok(Self::Text(ranges))
    }
}

impl View {
    pub fn selected_targets(&self) -> Vec<EditTarget> {
        match &self.selection {
            Selection::Targets { fixed, range } => {
                if fixed.is_empty() {
                    return range.clone();
                }
                let active: HashSet<_> = range.iter().copied().collect();
                fixed
                    .iter()
                    .filter(|t| !active.contains(*t))
                    .chain(range)
                    .copied()
                    .collect()
            }
            Selection::Text(ranges) => {
                let mut seen = HashSet::new();
                ranges
                    .iter()
                    .map(|r| r.anchor.target())
                    .filter(|t| seen.insert(*t))
                    .collect()
            }
        }
    }

    pub(super) fn set_selection(&mut self, next: Selection) -> Selection {
        self.typing = crate::model::Typing::default();
        self.composition = None;
        self.frame = None;
        std::mem::replace(&mut self.selection, next)
    }
}

fn overlaps(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start.max(b.start) < a.end.min(b.end)
        || (a.is_empty() || b.is_empty()) && a.start.max(b.start) <= a.end.min(b.end)
}

impl Session<'_> {
    pub fn locate_show_issue(
        &self,
        view: &mut View,
        issue: &crate::show::preflight::Issue,
    ) -> Result<crate::model::SlideId, ModelError> {
        let snapshot = self
            .document(view.document)?
            .checked_snapshot(issue.version())?;
        let slide = issue.slide();
        snapshot.model().slide_settings(slide)?;
        let target = issue.location().object();
        if let Some(id) = target
            && snapshot.model().slide_of(id)? != Some(slide)
        {
            return Err(ModelError::InvalidLocation);
        }
        self.select_targets(
            view,
            issue.version(),
            target.map(EditTarget::Object).as_slice(),
        )?;
        Ok(slide)
    }

    pub fn jump(
        &self,
        view: &mut View,
        expected: Version,
        destination: &crate::doc::ReferenceTarget,
    ) -> Result<(), ModelError> {
        let snapshot = self.document(view.document)?.checked_snapshot(expected)?;
        let id = destination.paragraph;
        let bytes = &destination.bytes;
        if bytes.start > bytes.end
            || !matches!(
                snapshot.model().object(id)?,
                crate::model::Object::Paragraph(_)
            )
        {
            return Err(ModelError::InvalidLocation);
        }
        let target = EditTarget::Object(id);
        let focus = snapshot.anchor_utf8(target, bytes.end, Affinity::After)?;
        let range = if bytes.is_empty() {
            AnchoredRange::caret(focus)
        } else {
            AnchoredRange {
                anchor: snapshot.anchor_utf8(target, bytes.start, Affinity::Before)?,
                focus,
            }
        };
        view.navigation
            .try_reserve(1)
            .map_err(|_| ModelError::ResourceLimit)?;
        let previous = view.set_selection(Selection::Text(vec![range]));
        view.navigation.push(previous);
        Ok(())
    }

    pub fn go_back(&self, view: &mut View, expected: Version) -> Result<bool, ModelError> {
        let snapshot = self.document(view.document)?.checked_snapshot(expected)?;
        let Some(previous) = view.navigation.last() else {
            return Ok(false);
        };
        match previous {
            Selection::Targets { fixed, range } => {
                for target in fixed.iter().chain(range) {
                    target.check(snapshot.model())?;
                }
            }
            Selection::Text(_) => {
                previous.resolve(&snapshot)?;
            }
        }
        let previous = view.navigation.pop().ok_or(ModelError::InvalidLocation)?;
        view.set_selection(previous);
        Ok(true)
    }

    pub fn select_targets(
        &self,
        view: &mut View,
        expected: Version,
        targets: &[EditTarget],
    ) -> Result<(), ModelError> {
        let snapshot = self.document(view.document)?.checked_snapshot(expected)?;
        let mut seen = HashSet::new();
        for &target in targets {
            target.check(snapshot.model())?;
            if !seen.insert(target) {
                return Err(ModelError::InvalidLocation);
            }
        }
        if !matches!(&view.selection, Selection::Targets { fixed,range } if fixed.is_empty() && range == targets)
        {
            view.set_selection(Selection::Targets {
                fixed: Vec::new(),
                range: targets.to_vec(),
            });
        }
        Ok(())
    }

    pub fn select_target(
        &self,
        view: &mut View,
        expected: Version,
        target: EditTarget,
        mode: SelectMode,
    ) -> Result<(), ModelError> {
        let snapshot = self.document(view.document)?.checked_snapshot(expected)?;
        let model = snapshot.model();
        target.check(model)?;
        let mut fixed = Vec::new();
        let range = match mode {
            SelectMode::Replace => vec![target],
            SelectMode::Add => {
                let mut values = view.selected_targets();
                if let Some(index) = values.iter().position(|&t| t == target) {
                    values.remove(index);
                } else {
                    values.push(target);
                }
                let next = values.pop();
                fixed = values;
                next.into_iter().collect()
            }
            SelectMode::Extend => {
                let Selection::Targets {
                    fixed: earlier,
                    range: values,
                } = &view.selection
                else {
                    return Err(ModelError::InvalidLocation);
                };
                fixed.clone_from(earlier);
                let &start = values.first().ok_or(ModelError::InvalidLocation)?;
                start.check(model)?;
                match (start, target) {
                    (EditTarget::Object(a), EditTarget::Object(b)) => {
                        // A run of blocks stays in the body or in one cell.
                        let order = match (model.cell_of(a), model.cell_of(b)) {
                            (None, None) => model.order(),
                            (Some(cell), Some(other)) if cell == other => model.story(cell)?,
                            _ => return Err(ModelError::InvalidLocation),
                        };
                        let index = |id| {
                            order
                                .iter()
                                .position(|&x| x == id)
                                .ok_or(ModelError::MissingObject(id))
                        };
                        let (i, j) = (index(a)?, index(b)?);
                        let mut selected: Vec<_> = order[i.min(j)..=i.max(j)]
                            .iter()
                            .copied()
                            .map(EditTarget::Object)
                            .collect();
                        if i > j {
                            selected.reverse();
                        }
                        selected
                    }
                    (EditTarget::Cell(a), EditTarget::Cell(b)) if a.table == b.table => {
                        let count = (a.row.abs_diff(b.row) as usize + 1)
                            .checked_mul(a.column.abs_diff(b.column) as usize + 1)
                            .filter(|&n| n <= 1_048_576)
                            .ok_or(ModelError::ResourceLimit)?;
                        let mut selected = Vec::new();
                        selected
                            .try_reserve_exact(count)
                            .map_err(|_| ModelError::ResourceLimit)?;
                        let crate::model::Object::Table(table) = model.object(a.table)? else {
                            return Err(ModelError::InvalidCell(a));
                        };
                        for i in 0..=a.row.abs_diff(b.row) {
                            let row = if a.row > b.row { a.row - i } else { a.row + i };
                            for j in 0..=a.column.abs_diff(b.column) {
                                let column = if a.column > b.column {
                                    a.column - j
                                } else {
                                    a.column + j
                                };
                                if table.is_anchor(row, column) {
                                    selected.push(EditTarget::Cell(CellAddress {
                                        table: a.table,
                                        row,
                                        column,
                                    }));
                                }
                            }
                        }
                        selected
                    }
                    _ => return Err(ModelError::InvalidLocation),
                }
            }
        };
        for &prior in &fixed {
            prior.check(model)?;
        }
        self.document(view.document)?.checked_snapshot(expected)?;
        view.set_selection(Selection::Targets { fixed, range });
        Ok(())
    }

    pub fn text_ranges(&self, view: &View) -> Result<Vec<TextRange>, ModelError> {
        view.selection
            .resolve(&self.document(view.document)?.snapshot()?)
    }

    pub fn selected_text(&self, view: &View) -> Result<Vec<String>, ModelError> {
        let snapshot = self.document(view.document)?.snapshot()?;
        view.selection
            .resolve(&snapshot)?
            .into_iter()
            .map(|range| Ok(range.target.text(snapshot.model())?[range.bytes()].to_owned()))
            .collect()
    }

    pub fn select_text(
        &self,
        view: &mut View,
        expected: Version,
        target: EditTarget,
        at: Position,
        mode: SelectMode,
    ) -> Result<(), ModelError> {
        let document = self.document(view.document)?;
        let snapshot = document.checked_snapshot(expected)?;
        let value = target.text(snapshot.model())?;
        let point = text::boundary(value, at).ok_or(ModelError::InvalidLocation)?;
        let selection = view
            .selection
            .at_text(&snapshot, target, point.utf8, mode, None)?;
        document.checked_snapshot(expected)?;
        view.set_selection(selection);
        Ok(())
    }

    /// Hit a confirmed physical page in page-local EMUs. A miss preserves the current selection.
    pub fn point_page(
        &self,
        view: &mut View,
        expected: Version,
        pagination: &Pagination,
        physical: u32,
        point: (i64, i64),
        mode: SelectMode,
    ) -> Result<Option<TextPosition>, PaginationError> {
        let document = self.document(view.document)?;
        let snapshot = document.checked_snapshot(expected)?;
        let Some(hit) = pagination.hit(&snapshot, physical, point.0, point.1)? else {
            return Ok(None);
        };
        let selection =
            view.selection
                .at_text(&snapshot, hit.target, hit.byte, mode, Some(hit.affinity))?;
        if mode != SelectMode::Replace
            && let Selection::Text(ranges) = &view.selection
        {
            for (i, range) in ranges.iter().enumerate() {
                if pagination.locate(&snapshot, &range.anchor)?.is_none()
                    || (mode == SelectMode::Add || i + 1 < ranges.len())
                        && pagination.locate(&snapshot, &range.focus)?.is_none()
                {
                    return Ok(None);
                }
            }
        }
        document.checked_snapshot(expected)?;
        view.set_selection(selection);
        Ok(Some(hit))
    }

    /// Resolve each text range as [anchor, focus] on the current layout. Hidden stops have no position.
    pub fn selection_positions(
        &self,
        view: &View,
        expected: Version,
        pagination: &Pagination,
    ) -> Result<Vec<[Option<TextPosition>; 2]>, PaginationError> {
        let document = self.document(view.document)?;
        let snapshot = document.checked_snapshot(expected)?;
        let Selection::Text(ranges) = &view.selection else {
            return Ok(Vec::new());
        };
        let mut seen = HashSet::new();
        let mut positions = Vec::with_capacity(ranges.len());
        for range in ranges {
            let anchor = pagination.locate(&snapshot, &range.anchor)?;
            let focus = pagination.locate(&snapshot, &range.focus)?;
            if let (Some(a), Some(b)) = (anchor, focus)
                && a.byte == b.byte
                && !seen.insert((a.target, a.byte))
            {
                continue;
            }
            positions.push([anchor, focus]);
        }
        document.checked_snapshot(expected)?;
        Ok(positions)
    }

    pub fn move_caret(
        &self,
        view: &mut View,
        expected: Version,
        movement: Movement,
        extend: bool,
    ) -> Result<(), ModelError> {
        let snapshot = self.document(view.document)?.checked_snapshot(expected)?;
        let Selection::Text(ranges) = &view.selection else {
            return Err(ModelError::InvalidLocation);
        };
        let range = ranges
            .last()
            .ok_or(ModelError::InvalidLocation)?
            .resolve(&snapshot)?;
        let bytes = range.bytes();
        let at = match (extend || bytes.is_empty(), movement) {
            (false, Movement::Previous) => bytes.start,
            (false, Movement::Next) => bytes.end,
            _ => {
                text::navigate(
                    range.target.text(snapshot.model())?,
                    Position::Utf8(range.focus.utf8),
                    movement,
                )
                .ok_or(ModelError::InvalidLocation)?
                .utf8
            }
        };
        let mode = if extend {
            SelectMode::Extend
        } else {
            SelectMode::Replace
        };
        self.select_text(view, expected, range.target, Position::Utf8(at), mode)
    }
}

type Replacements<'a> = BTreeMap<EditTarget, Vec<(Range<usize>, &'a str)>>;

// Adjacent replacements can move their endpoints without changing the text.
fn unchanged_ends(value: &str, group: &[(Range<usize>, &str)]) -> Option<BTreeMap<usize, usize>> {
    let mut rest = value;
    let mut cursor = 0;
    let mut ends = BTreeMap::new();
    for (range, inserted) in group {
        rest = rest
            .strip_prefix(&value[cursor..range.start])?
            .strip_prefix(*inserted)?;
        ends.insert(range.end, value.len() - rest.len());
        cursor = range.end;
    }
    (rest == &value[cursor..]).then_some(ends)
}

impl Session<'_> {
    pub fn type_text(
        &self,
        view: &mut View,
        expected: Version,
        value: &str,
    ) -> Result<Snapshot, ModelError> {
        if value.is_empty() || view.composition.is_some() {
            return Err(ModelError::InvalidLocation);
        }
        let document = self.document(view.document)?;
        let snapshot = document.checked_snapshot(expected)?;
        let ranges = view.selection.resolve(&snapshot)?;
        if let [range] = ranges.as_slice()
            && range.anchor == range.focus
        {
            let target = range.target;
            let at = range.focus.utf8;
            let anchor = snapshot.anchor_utf8(target, at, Affinity::After)?;
            let next = document.type_utf8(expected, target, at, value, &mut view.typing)?;
            view.selection = Selection::Text(vec![AnchoredRange::caret(anchor)]);
            view.frame = None;
            return Ok(next);
        }
        self.replace_ranges(view, expected, &[value])
    }

    pub fn paste_text(
        &self,
        view: &mut View,
        expected: Version,
        values: &[&str],
    ) -> Result<Snapshot, ModelError> {
        if view.composition.is_some() {
            return Err(ModelError::InvalidLocation);
        }
        self.replace_ranges(view, expected, values)
    }

    pub(super) fn replace_ranges(
        &self,
        view: &mut View,
        expected: Version,
        values: &[&str],
    ) -> Result<Snapshot, ModelError> {
        let snapshot = self.document(view.document)?.checked_snapshot(expected)?;
        let ranges = view.selection.resolve(&snapshot)?;
        if ranges.is_empty() || values.len() != 1 && values.len() != ranges.len() {
            return Err(ModelError::InvalidLocation);
        }
        let mut edits = Replacements::new();
        let mut carets = Vec::new();
        for (i, range) in ranges.into_iter().enumerate() {
            let value = values[if values.len() == 1 { 0 } else { i }];
            let bytes = range.bytes();
            let end = snapshot.anchor_utf8(range.target, bytes.end, Affinity::After)?;
            carets.push(AnchoredRange::caret(end));
            edits.entry(range.target).or_default().push((bytes, value));
        }
        self.apply_text(view, snapshot, edits, carets)
    }

    pub fn drop_text(
        &self,
        view: &mut View,
        expected: Version,
        to: EditTarget,
        at: Position,
        action: DropAction,
    ) -> Result<Snapshot, ModelError> {
        let snapshot = self.document(view.document)?.checked_snapshot(expected)?;
        let ranges = view.selection.resolve(&snapshot)?;
        let [source] = ranges.as_slice() else {
            return Err(ModelError::InvalidLocation);
        };
        let bytes = source.bytes();
        let dest = text::boundary(to.text(snapshot.model())?, at)
            .ok_or(ModelError::InvalidLocation)?
            .utf8;
        if view.composition.is_some()
            || bytes.is_empty()
            || to == source.target && (bytes.start..=bytes.end).contains(&dest)
        {
            return Err(ModelError::InvalidLocation);
        }
        let content = &source.target.text(snapshot.model())?[bytes.clone()];
        let mut edits = Replacements::new();
        if action == DropAction::Move {
            edits.entry(source.target).or_default().push((bytes, ""));
        }
        edits.entry(to).or_default().push((dest..dest, content));
        let focus = snapshot.anchor_utf8(to, dest, Affinity::After)?;
        self.apply_text(
            view,
            snapshot.clone(),
            edits,
            vec![AnchoredRange::caret(focus)],
        )
    }

    pub(super) fn apply_text(
        &self,
        view: &mut View,
        snapshot: Snapshot,
        mut edits: Replacements<'_>,
        mut carets: Vec<AnchoredRange>,
    ) -> Result<Snapshot, ModelError> {
        let document = self.document(view.document)?;
        if document.is_read_only() {
            return Err(ModelError::ReadOnly);
        }
        let mut unchanged = BTreeMap::new();
        for (&target, group) in &mut edits {
            let value = target.text(snapshot.model())?;
            snapshot.model().check_edit_target(target)?;
            group.sort_unstable_by_key(|(r, _)| r.start);
            if group
                .windows(2)
                .any(|pair| overlaps(&pair[0].0, &pair[1].0))
            {
                return Err(ModelError::InvalidLocation);
            }
            if group.iter().all(|(r, s)| &value[r.clone()] == *s) {
                group.clear();
            } else if group.len() > 1
                && let Some(ends) = unchanged_ends(value, group)
            {
                unchanged.insert(target, ends);
                group.clear();
            }
        }
        for caret in &mut carets {
            let target = caret.focus.target();
            if let Some(ends) = unchanged.get(&target) {
                let previous = snapshot.resolve_utf8(&caret.focus)?;
                let byte = *ends.get(&previous).ok_or(ModelError::InvalidLocation)?;
                let point = text::snap(target.text(snapshot.model())?, byte, true)
                    .ok_or(ModelError::InvalidLocation)?;
                *caret = AnchoredRange::caret(snapshot.anchor_utf8(
                    target,
                    point.utf8,
                    Affinity::After,
                )?);
            }
        }
        edits.retain(|_, group| !group.is_empty());
        let next = if !edits.is_empty() {
            let mut batch = Vec::new();
            for (target, group) in edits {
                batch
                    .try_reserve(group.len())
                    .map_err(|_| ModelError::ResourceLimit)?;
                batch.extend(group.into_iter().map(|(bytes, value)| BatchEdit::Text {
                    target,
                    bytes,
                    value,
                }));
            }
            document.edit_batch(snapshot.version(), &batch)?
        } else {
            document.checked_snapshot(snapshot.version())?
        };
        view.set_selection(Selection::Text(carets));
        Ok(next)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DropAction {
    Copy,
    Move,
}
