mod align;
mod annotations;
mod blocks;
mod counts;
mod objects;
mod tables;
mod text;

use std::ops::Range;

use eoc_model::{
    Affinity, CommentId, EditTarget, ModelError, Object, ObjectId, RevisionId, Snapshot,
    TextAnchor, Version,
};

use blocks::{List, Pairs};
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
}

fn check(snapshot: &Snapshot) -> Result<(), ModelError> {
    let model = snapshot.model();
    model.check_complete()?;
    if !model.slides().is_empty() {
        return Err(ModelError::InvalidLocation);
    }
    Ok(())
}

/// Compare final text of the body and its cells and report review metadata separately. Neither
/// snapshot is modified.
pub fn compare(before: &Snapshot, after: &Snapshot) -> Result<Vec<Difference>, ModelError> {
    check(before)?;
    check(after)?;
    let mut result = Vec::new();
    if before.content_id() == after.content_id() {
        return Ok(result);
    }
    let left = List::objects(before, before.model().order());
    let right = List::objects(after, after.model().order());
    let aligned = align::blocks(&left, &right)?;
    let pairs = Pairs::new(&left, &right, &aligned)?;
    blocks::compare(&left, &right, &aligned, &pairs, &mut result)?;
    annotations::comments(before, after, &pairs.mapped, &mut result)?;
    Ok(result)
}
