//! Blocks of the body or of one cell. A plain cell has lines and nested tables instead of objects.
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use eoc_model::{
    Drawing, Model, ModelError, Object, ObjectId, ParagraphFlow, ParagraphFormat, Shape, Snapshot,
    StyleId, Table, tasks,
};

use super::{
    Difference, DifferenceKind, DifferenceSite,
    align::{self, Pair},
    annotations, objects, tables, text,
};

pub(super) enum Block<'a> {
    Object(ObjectId),
    /// A paragraph of a plain cell.
    Line {
        cell: DifferenceSite,
        bytes: Range<usize>,
        text: &'a str,
        style: Option<StyleId>,
    },
    Nested {
        site: DifferenceSite,
        table: &'a Table,
    },
}

impl<'a> Block<'a> {
    pub fn id(&self) -> Option<ObjectId> {
        match self {
            Self::Object(id) => Some(*id),
            _ => None,
        }
    }

    fn table(&self, model: &'a Model) -> Result<Option<&'a Table>, ModelError> {
        Ok(match self {
            Self::Object(id) => match model.object(*id)? {
                Object::Table(table) => Some(table),
                _ => None,
            },
            Self::Nested { table, .. } => Some(*table),
            Self::Line { .. } => None,
        })
    }

    fn site(&self, source: &Snapshot) -> DifferenceSite {
        match self {
            Self::Object(id) => DifferenceSite::object(source, *id),
            Self::Line { cell, .. } => cell.clone(),
            Self::Nested { site, .. } => site.clone(),
        }
    }

    fn whole(&self, source: &Snapshot, added: bool) -> Result<Difference, ModelError> {
        let mut site = self.site(source);
        site.bytes = match self {
            Self::Object(id) => match source.model().object(*id)? {
                Object::Paragraph(text)
                | Object::Drawing(Drawing {
                    shape: Shape::TextBox(text),
                    ..
                }) => Some(0..text.len()),
                _ => None,
            },
            Self::Line { bytes, .. } => Some(bytes.clone()),
            Self::Nested { .. } => None,
        };
        Ok(if added {
            Difference {
                kind: DifferenceKind::Insertion,
                before: None,
                after: Some(site),
            }
        } else {
            Difference {
                kind: DifferenceKind::Deletion,
                before: Some(site),
                after: None,
            }
        })
    }
}

pub(super) struct List<'a> {
    pub source: &'a Snapshot,
    pub blocks: Vec<Block<'a>>,
}

impl<'a> List<'a> {
    pub fn objects(source: &'a Snapshot, ids: &[ObjectId]) -> Self {
        let blocks = ids.iter().map(|&id| Block::Object(id)).collect();
        Self { source, blocks }
    }

    /// Plain content is listed in the order in which `Model::adopt_cells` turns it into blocks.
    pub fn cell(
        source: &'a Snapshot,
        site: &DifferenceSite,
        table: &'a Table,
        (row, column): (u32, u32),
    ) -> Self {
        let story = table.story(row, column);
        if !story.is_empty() {
            return Self::objects(source, story);
        }
        let cell = table.cell(row, column);
        let text = cell.map_or("", |cell| cell.text.as_str());
        let layout = table.document_layout();
        let layout = layout.and_then(|layout| layout.cells.get(&(row, column)));
        let nested = layout.map_or(&[][..], |cell| cell.nested.as_slice());
        let mut nested = nested.iter().enumerate().peekable();
        let line = |bytes: Range<usize>| Block::Line {
            cell: site.clone(),
            text: &text[bytes.clone()],
            bytes,
            style: cell.and_then(|cell| cell.style),
        };
        let child = |index, table| {
            let mut site = site.clone();
            site.nested.push((index, 0, 0));
            Block::Nested { site, table }
        };
        let mut blocks = Vec::new();
        let mut start = 0;
        for (number, value) in text.split('\n').enumerate() {
            while let Some((index, (_, table))) =
                nested.next_if(|(_, item)| item.0 as usize <= number)
            {
                blocks.push(child(index, table));
            }
            blocks.push(line(start..start + value.len()));
            start += value.len() + 1;
        }
        if nested.peek().is_some() {
            blocks.extend(nested.map(|(index, (_, table))| child(index, table)));
            blocks.push(line(text.len()..text.len()));
        }
        Self { source, blocks }
    }

    /// Two states of one document share the identities of their objects.
    pub fn shares(&self, other: &Self) -> bool {
        self.source.version().document == other.source.version().document
    }
}

/// Objects of both sides that belong together, in the body and in cells.
pub(super) struct Pairs {
    /// From before to after.
    pub mapped: HashMap<ObjectId, ObjectId>,
    taken: HashSet<ObjectId>,
}

impl Pairs {
    pub fn new(left: &List<'_>, right: &List<'_>, aligned: &[Pair]) -> Result<Self, ModelError> {
        let (before, after) = (left.source.model(), right.source.model());
        let mut mapped = HashMap::new();
        if left.shares(right) {
            let kept: HashSet<_> = after.walk().collect();
            mapped.extend(
                before
                    .walk()
                    .filter(|id| kept.contains(id))
                    .map(|id| (id, id)),
            );
        } else {
            collect(left, right, aligned, &mut mapped)?;
        }
        // The data of a chart is not among the visible blocks.
        let data: Vec<_> = mapped
            .iter()
            .filter_map(|(&a, &b)| before.chart_data_table(a).zip(after.chart_data_table(b)))
            .collect();
        mapped.extend(data);
        let taken = mapped.values().copied().collect();
        Ok(Self { mapped, taken })
    }
}

fn collect(
    left: &List<'_>,
    right: &List<'_>,
    aligned: &[Pair],
    mapped: &mut HashMap<ObjectId, ObjectId>,
) -> Result<(), ModelError> {
    for (block, pair) in left.blocks.iter().zip(aligned) {
        let other = pair.and_then(|(index, _)| right.blocks[index].id());
        let (Some(a), Some(b)) = (block.id(), other) else {
            continue;
        };
        mapped.insert(a, b);
        let (Object::Table(x), Object::Table(y)) = (
            left.source.model().object(a)?,
            right.source.model().object(b)?,
        ) else {
            continue;
        };
        for ((row, column), story) in x.stories() {
            let old = List::objects(left.source, story);
            let new = List::objects(right.source, y.story(row, column));
            collect(&old, &new, &align::blocks(&old, &new)?, mapped)?;
        }
    }
    Ok(())
}

pub(super) fn cells(
    left: &List<'_>,
    right: &List<'_>,
    pairs: &Pairs,
    result: &mut Vec<Difference>,
) -> Result<(), ModelError> {
    compare(left, right, &align::blocks(left, right)?, pairs, result)
}

pub(super) fn compare(
    left: &List<'_>,
    right: &List<'_>,
    aligned: &[Pair],
    pairs: &Pairs,
    result: &mut Vec<Difference>,
) -> Result<(), ModelError> {
    let (before, after) = (left.source, right.source);
    let here: HashSet<_> = aligned.iter().flatten().map(|&(index, _)| index).collect();
    let added = |range: Range<usize>, result: &mut Vec<Difference>| {
        for index in range {
            let block = &right.blocks[index];
            // A block that came from another cell or the body is reported where it was.
            let moved = block.id().is_some_and(|id| pairs.taken.contains(&id));
            if !moved && !here.contains(&index) {
                result.push(block.whole(after, true)?);
            }
        }
        Ok::<_, ModelError>(())
    };
    let mut cursor = 0;
    for (block, pair) in left.blocks.iter().zip(aligned) {
        tasks::checkpoint()?;
        let Some((index, moved)) = *pair else {
            gone(before, after, block, pairs, result)?;
            continue;
        };
        if !moved {
            added(cursor..index, result)?;
            cursor = index + 1;
        }
        let other = &right.blocks[index];
        let (old, new) = (block.site(before), other.site(after));
        if moved {
            let (old, new) = (old.clone(), new.clone());
            result.push(Difference::both(DifferenceKind::Structure, old, new));
        }
        if let (Block::Object(_), Block::Object(_)) = (block, other) {
            objects::compare(before, after, &old, &new, pairs, result)?;
            continue;
        }
        match (block.table(before.model())?, other.table(after.model())?) {
            (Some(x), Some(y)) => {
                tables::compare(before, after, (&old, x), (&new, y), pairs, result)?;
            }
            _ => lines(before, after, (&old, block), (&new, other), result)?,
        }
    }
    added(cursor..right.blocks.len(), result)
}

/// A block that left its cell or the body can still be elsewhere in the same document.
fn gone(
    before: &Snapshot,
    after: &Snapshot,
    block: &Block<'_>,
    pairs: &Pairs,
    result: &mut Vec<Difference>,
) -> Result<(), ModelError> {
    if let Some(id) = block.id()
        && let Some(&other) = pairs.mapped.get(&id)
    {
        let old = DifferenceSite::object(before, id);
        let new = DifferenceSite::object(after, other);
        result.push(Difference::both(
            DifferenceKind::Structure,
            old.clone(),
            new.clone(),
        ));
        return objects::compare(before, after, &old, &new, pairs, result);
    }
    result.push(block.whole(before, false)?);
    match block.id().map(|id| before.model().object(id)).transpose()? {
        Some(Object::Table(table)) => survivors(before, after, table, pairs, result),
        _ => Ok(()),
    }
}

/// Blocks that were moved out of a removed table.
fn survivors(
    before: &Snapshot,
    after: &Snapshot,
    table: &Table,
    pairs: &Pairs,
    result: &mut Vec<Difference>,
) -> Result<(), ModelError> {
    for &id in table.stories().flat_map(|(_, story)| story) {
        if pairs.mapped.contains_key(&id) {
            gone(before, after, &Block::Object(id), pairs, result)?;
        } else if let Object::Table(inner) = before.model().object(id)? {
            survivors(before, after, inner, pairs, result)?;
        }
    }
    Ok(())
}

/// What a paragraph has beyond the text and the style of a plain line, as format and as structure.
fn extras(model: &Model, id: ObjectId) -> Result<(bool, bool), ModelError> {
    let properties = model.paragraph_properties(id)?;
    let format = model.paragraph_format(id)? != ParagraphFormat::default()
        || properties.flow != ParagraphFlow::default()
        || !properties.characters.is_empty();
    let structure = !properties.breaks.is_empty()
        || !properties.controls.is_empty()
        || !properties.references.is_empty();
    Ok((format, structure))
}

/// A line of a plain cell on one side and a paragraph of its own on the other.
fn lines(
    before: &Snapshot,
    after: &Snapshot,
    (old, left): (&DifferenceSite, &Block<'_>),
    (new, right): (&DifferenceSite, &Block<'_>),
    result: &mut Vec<Difference>,
) -> Result<(), ModelError> {
    let read = |source: &Snapshot, block: &Block<'_>| {
        let model = source.model();
        Ok::<_, ModelError>(match block {
            Block::Line { bytes, style, .. } => (bytes.clone(), *style, (false, false)),
            Block::Object(id) => {
                let length = eoc_model::EditTarget::Object(*id).text(model)?.len();
                (0..length, model.object_style(*id)?, extras(model, *id)?)
            }
            Block::Nested { .. } => return Err(ModelError::InvalidLocation),
        })
    };
    let (x, first, (format, structure)) = read(before, left)?;
    let (y, second, (other_format, other_structure)) = read(after, right)?;
    text::part(before, after, (old, x), (new, y), result)?;
    annotations::revisions(before, after, old, new, result)?;
    let styled = objects::same_style(before.model(), after.model(), first, second)?;
    for (kind, changed) in [
        (DifferenceKind::Structure, structure || other_structure),
        (
            DifferenceKind::Formatting,
            format || other_format || !styled,
        ),
    ] {
        if changed {
            result.push(Difference::both(kind, old.clone(), new.clone()));
        }
    }
    Ok(())
}
