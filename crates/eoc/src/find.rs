use std::ops::Range;

use crate::model::{
    BatchEdit, CellAddress, Model, ModelError, Object, Shape, Snapshot, Version, tasks,
};
use crate::text::search::SearchHit;
use crate::{Direction, EditTarget, Position, Search, SearchError, Session, TextRange};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FindScope {
    Document,
    Target(EditTarget),
    Range {
        target: EditTarget,
        positions: Range<Position>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindError {
    Model(ModelError),
    Search(SearchError),
}

impl From<ModelError> for FindError {
    fn from(error: ModelError) -> Self {
        match error {
            ModelError::Cancelled => Self::Search(SearchError::Cancelled),
            _ => Self::Model(error),
        }
    }
}

impl From<SearchError> for FindError {
    fn from(error: SearchError) -> Self {
        Self::Search(error)
    }
}

/// Stop with the caller or with the task, and let other work use the slot in between.
fn stopping(mut cancelled: impl FnMut() -> bool) -> impl FnMut() -> bool {
    move || cancelled() || tasks::checkpoint().is_err()
}

fn scan(
    model: &Model,
    search: &Search,
    scope: FindScope,
    replacement: Option<&str>,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<Vec<(EditTarget, SearchHit)>, FindError> {
    let mut matches = Vec::new();
    let reverse = search.direction() == Direction::Backward;
    let mut collect = |target: EditTarget, positions| -> Result<(), FindError> {
        let hits = search.scan(target.text(model)?, positions, replacement, &mut *cancelled)?;
        matches
            .try_reserve(hits.len())
            .map_err(|_| ModelError::ResourceLimit)?;
        let first = matches.len();
        matches.extend(hits.into_iter().map(|hit| (target, hit)));
        if reverse {
            matches[first..].reverse();
        }
        Ok(())
    };
    match scope {
        FindScope::Document => {
            for &id in model.order() {
                match model.object(id)? {
                    Object::Paragraph(_) => collect(EditTarget::Object(id), None)?,
                    Object::Drawing(d) if matches!(d.shape, Shape::TextBox(_)) => {
                        collect(EditTarget::Object(id), None)?;
                    }
                    Object::Table(table) => {
                        for ((row, column), _) in table.cells() {
                            collect(
                                EditTarget::Cell(CellAddress {
                                    table: id,
                                    row,
                                    column,
                                }),
                                None,
                            )?;
                        }
                    }
                    _ => {}
                }
            }
        }
        FindScope::Target(target) => collect(target, None)?,
        FindScope::Range { target, positions } => collect(target, Some(positions))?,
    }
    if cancelled() {
        return Err(SearchError::Cancelled.into());
    }
    if reverse {
        matches.reverse();
    }
    Ok(matches)
}

impl Session<'_> {
    /// Search paragraphs, text boxes and stored cell anchors in document order.
    pub fn find_text(
        &self,
        expected: Version,
        search: &Search,
        scope: FindScope,
        cancelled: impl FnMut() -> bool,
    ) -> Result<Vec<TextRange>, FindError> {
        tasks::require_background()?;
        let mut cancelled = stopping(cancelled);
        let snapshot = self.checked_snapshot(expected)?;
        let hits = scan(snapshot.model(), search, scope, None, &mut cancelled)?;
        let ranges = hits
            .into_iter()
            .map(|(target, hit)| TextRange {
                target,
                anchor: hit.start,
                focus: hit.end,
            })
            .collect();
        self.checked_snapshot(expected)?;
        Ok(ranges)
    }

    pub fn replace_all(
        &self,
        expected: Version,
        search: &Search,
        scope: FindScope,
        replacement: &str,
        cancelled: impl FnMut() -> bool,
    ) -> Result<(Snapshot, usize), FindError> {
        tasks::require_background()?;
        let mut cancelled = stopping(cancelled);
        let doc = self.document(expected.document)?;
        let snapshot = doc.checked_snapshot(expected)?;
        let matches = scan(
            snapshot.model(),
            search,
            scope,
            Some(replacement),
            &mut cancelled,
        )?;
        if matches.is_empty() {
            return Ok((doc.checked_snapshot(expected)?, 0));
        }
        let mut batch = Vec::new();
        batch
            .try_reserve_exact(matches.len())
            .map_err(|_| ModelError::ResourceLimit)?;
        for (target, hit) in &matches {
            batch.push(BatchEdit::Text {
                target: *target,
                bytes: hit.start.utf8..hit.end.utf8,
                value: hit
                    .replacement
                    .as_deref()
                    .ok_or(ModelError::InternalError)?,
            });
        }
        let next = doc.edit_batch_until(expected, &batch, cancelled)?;
        Ok((next, matches.len()))
    }
}
