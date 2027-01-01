mod align;
mod annotations;
mod counts;
mod objects;
mod tables;
mod text;

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use eoc_model::{
    Affinity, CommentId, EditTarget, ModelError, Object, ObjectId, RevisionId, Shape, Snapshot,
    TextAnchor, Version, tasks,
};

pub use counts::{Statistics, statistics};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DifferenceKind {
    Deletion,
    Insertion,
    Formatting,
    Structure,
    Comment,
    Revision,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DifferenceSite {
    pub version: Version,
    pub target: EditTarget,
    /// UTF-8 selection or insertion stop in the targeted text. None identifies the object or cell.
    pub bytes: Option<Range<usize>>,
    pub comment: Option<CommentId>,
    pub revision: Option<RevisionId>,
    /// From the outer cell, descend by nested table index, row and column at each level.
    pub nested: Vec<(usize, u32, u32)>,
}

impl DifferenceSite {
    fn object(snapshot: &Snapshot, id: ObjectId) -> Self {
        Self {
            version: snapshot.version(),
            target: EditTarget::Object(id),
            bytes: None,
            comment: None,
            revision: None,
            nested: Vec::new(),
        }
    }

    fn at(&self, bytes: Range<usize>) -> Self {
        Self {
            bytes: Some(bytes),
            ..self.clone()
        }
    }

    fn check(&self, snapshot: &Snapshot) -> Result<(), ModelError> {
        let actual = snapshot.version();
        let expected = self.version;
        if actual.document != expected.document {
            return Err(ModelError::WrongDocument);
        }
        if actual.revision != expected.revision {
            return Err(ModelError::StaleRevision {
                expected: expected.revision,
                actual: actual.revision,
            });
        }
        if actual.external != expected.external {
            return Err(ModelError::StaleExternal {
                expected: expected.external,
                actual: actual.external,
            });
        }
        if actual.calculation != expected.calculation {
            return Err(ModelError::StaleCalculation {
                expected: expected.calculation,
                actual: actual.calculation,
            });
        }
        Ok(())
    }

    fn content<'a>(&self, snapshot: &'a Snapshot) -> Result<&'a str, ModelError> {
        let model = snapshot.model();
        if self.nested.is_empty() {
            return self.target.text(model);
        }
        let EditTarget::Cell(cell) = self.target else {
            return Err(ModelError::InvalidLocation);
        };
        let Object::Table(root) = model.object(cell.table)? else {
            return Err(ModelError::InvalidCell(cell));
        };
        let mut table = root;
        let mut at = (cell.row, cell.column);
        for &(index, row, column) in &self.nested {
            let layout = table
                .document_layout()
                .and_then(|l| l.cells.get(&at))
                .ok_or(ModelError::InvalidLocation)?;
            table = &layout
                .nested
                .get(index)
                .ok_or(ModelError::InvalidLocation)?
                .1;
            at = (row, column);
        }
        if !table.is_anchor(at.0, at.1) {
            return Err(ModelError::InvalidLocation);
        }
        Ok(table.cell(at.0, at.1).map_or("", |c| c.text.as_str()))
    }

    pub fn text<'a>(&self, source: &'a Snapshot) -> Result<Option<&'a str>, ModelError> {
        self.check(source)?;
        let Some(bytes) = &self.bytes else {
            return Ok(None);
        };
        self.content(source)?
            .get(bytes.clone())
            .map(Some)
            .ok_or(ModelError::InvalidLocation)
    }

    /// Resolve once on the source snapshot and keep the anchors to follow later edits.
    pub fn anchors(
        &self,
        source: &Snapshot,
    ) -> Result<Option<(TextAnchor, TextAnchor)>, ModelError> {
        self.check(source)?;
        let Some(bytes) = &self.bytes else {
            return Ok(None);
        };
        if !self.nested.is_empty() {
            return Ok(None);
        }
        if bytes.start > bytes.end {
            return Err(ModelError::InvalidLocation);
        }
        let end = source.anchor_utf8(self.target, bytes.end, Affinity::After)?;
        let start = if bytes.is_empty() {
            end.clone()
        } else {
            source.anchor_utf8(self.target, bytes.start, Affinity::Before)?
        };
        Ok(Some((start, end)))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Difference {
    pub kind: DifferenceKind,
    pub before: Option<DifferenceSite>,
    pub after: Option<DifferenceSite>,
}

impl Difference {
    fn both(kind: DifferenceKind, before: DifferenceSite, after: DifferenceSite) -> Self {
        Self {
            kind,
            before: Some(before),
            after: Some(after),
        }
    }

    fn whole(source: &Snapshot, id: ObjectId, added: bool) -> Result<Self, ModelError> {
        let mut site = DifferenceSite::object(source, id);
        if let Object::Paragraph(text)
        | Object::Drawing(eoc_model::Drawing {
            shape: Shape::TextBox(text),
            ..
        }) = source.model().object(id)?
        {
            site.bytes = Some(0..text.len());
        }
        Ok(if added {
            Self {
                kind: DifferenceKind::Insertion,
                before: None,
                after: Some(site),
            }
        } else {
            Self {
                kind: DifferenceKind::Deletion,
                before: Some(site),
                after: None,
            }
        })
    }
}

fn check(snapshot: &Snapshot) -> Result<(), ModelError> {
    let model = snapshot.model();
    model.check_complete()?;
    if !model.slides().is_empty() {
        return Err(ModelError::InvalidLocation);
    }
    Ok(())
}

/// Compare final body text and report review metadata separately. Neither snapshot is modified.
pub fn compare(before: &Snapshot, after: &Snapshot) -> Result<Vec<Difference>, ModelError> {
    check(before)?;
    check(after)?;
    let mut result = Vec::new();
    if before.content_id() == after.content_id() {
        return Ok(result);
    }
    let left = before.model().order();
    let right = after.model().order();
    let pairs = align::objects(before, after)?;
    let mapped: HashMap<_, _> = pairs
        .iter()
        .enumerate()
        .filter_map(|(i, pair)| pair.map(|(j, _)| (left[i], right[j])))
        .collect();
    let paired: HashSet<_> = mapped.values().copied().collect();
    let mut cursor = 0;
    for (&id, pair) in left.iter().zip(pairs) {
        tasks::checkpoint()?;
        let Some((index, moved)) = pair else {
            result.push(Difference::whole(before, id, false)?);
            continue;
        };
        if !moved {
            for &added in &right[cursor..index] {
                if !paired.contains(&added) {
                    result.push(Difference::whole(after, added, true)?);
                }
            }
            cursor = index + 1;
        }
        let old = DifferenceSite::object(before, id);
        let new = DifferenceSite::object(after, right[index]);
        if moved {
            result.push(Difference::both(
                DifferenceKind::Structure,
                old.clone(),
                new.clone(),
            ));
        }
        objects::compare(before, after, &old, &new, &mapped, &mut result)?;
    }
    for &added in &right[cursor..] {
        if !paired.contains(&added) {
            result.push(Difference::whole(after, added, true)?);
        }
    }
    annotations::comments(before, after, &mapped, &mut result)?;
    Ok(result)
}
