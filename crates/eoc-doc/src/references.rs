mod contents;
mod edit;
mod listing;
mod pages;
mod refresh;
mod update;

use std::collections::BTreeMap;
use std::ops::Range;

use eoc_model::{
    BodyField, FieldCode, Model, ModelError, Object, ObjectId, ReferenceKind, SequenceAction,
    TextReference,
};

pub use pages::FieldPages;
pub use refresh::{FieldCommand, paginate_for_print, refresh_fields};
pub use update::{FieldUpdate, fill_merge_fields, merge_fields, update_fields};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct FieldId {
    pub paragraph: ObjectId,
    /// Position in this snapshot's ParagraphProperties.references, including non-field entries.
    pub index: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReferenceTarget {
    pub paragraph: ObjectId,
    pub bytes: Range<usize>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Heading {
    pub level: u32,
    pub target: ReferenceTarget,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReferenceError {
    Model(ModelError),
    InvalidField(FieldId),
    LockedField(FieldId),
    MissingMergeValue(FieldId),
    InvalidMergeMapping,
    InvalidContents(FieldId),
    InvalidSequence(FieldId),
    Circular(FieldId),
    Unstable(FieldId),
    DuplicateBookmark {
        name: String,
        first: ReferenceTarget,
        duplicate: ReferenceTarget,
    },
    MissingBookmark {
        field: FieldId,
        name: String,
    },
    MissingPage {
        field: FieldId,
        paragraph: ObjectId,
    },
    InvalidPage {
        field: FieldId,
        paragraph: ObjectId,
    },
    Overlap {
        field: FieldId,
        reference: usize,
    },
}

impl From<ModelError> for ReferenceError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ReferenceIndex {
    pub outline: Vec<Heading>,
    pub bookmarks: BTreeMap<String, ReferenceTarget>,
    pub captions: BTreeMap<String, Vec<ReferenceTarget>>,
    pub entries: BTreeMap<String, Vec<ReferenceTarget>>,
    pub hyperlinks: BTreeMap<String, Vec<ReferenceTarget>>,
    pub footnotes: Vec<ReferenceTarget>,
    pub endnotes: Vec<ReferenceTarget>,
    pub fields: Vec<FieldId>,
    pub parents: BTreeMap<FieldId, FieldId>,
    pub destinations: BTreeMap<FieldId, ReferenceTarget>,
    sequences: BTreeMap<FieldId, Option<u32>>,
    sections: Vec<pages::SectionStart>,
    locations: BTreeMap<ObjectId, usize>,
}

impl ReferenceIndex {
    fn locked(&self, model: &Model, mut id: FieldId) -> Result<bool, ReferenceError> {
        loop {
            if field(model, id)?.1.locked {
                return Ok(true);
            }
            let Some(parent) = self.parents.get(&id) else {
                return Ok(false);
            };
            id = *parent;
        }
    }

    pub fn internal_link(&self, link: &str) -> Option<&ReferenceTarget> {
        self.bookmarks.get(link.strip_prefix('#')?)
    }
}

fn field(model: &Model, id: FieldId) -> Result<(&TextReference, &BodyField), ReferenceError> {
    let reference = model
        .paragraph_properties(id.paragraph)?
        .references
        .get(id.index)
        .ok_or(ReferenceError::InvalidField(id))?;
    let ReferenceKind::Field(body) = &reference.kind else {
        return Err(ReferenceError::InvalidField(id));
    };
    Ok((reference, body))
}

#[derive(Default)]
struct Sequences {
    headings: [usize; 9],
    counters: BTreeMap<String, (Option<u32>, usize)>,
}

impl Sequences {
    fn value(&mut self, name: &str, action: SequenceAction, position: usize) -> Option<u32> {
        let key = name.to_lowercase();
        if action == SequenceAction::Current {
            return self.counters.get(&key)?.0;
        }
        let (last, previous) = self.counters.entry(key).or_insert((Some(0), 0));
        *last = match action {
            SequenceAction::Reset(value) => Some(value),
            SequenceAction::RestartAt(level)
                if self.headings[usize::from(level - 1)] > *previous =>
            {
                Some(1)
            }
            _ => last.and_then(|value| value.checked_add(1)),
        };
        *previous = position;
        *last
    }
}

/// Collect destinations in reading order, also in table cells, without evaluating fields or
/// dereferencing external links.
pub fn reference_index(model: &Model) -> Result<ReferenceIndex, ReferenceError> {
    model.check_complete()?;
    let mut result = ReferenceIndex::default();
    let mut counters = Sequences::default();
    let mut targets = Vec::new();
    let mut contents: Option<FieldId> = None;
    for (offset, paragraph) in model.walk_text().enumerate() {
        let Object::Paragraph(text) = model.object(paragraph)? else {
            contents = None;
            continue;
        };
        let props = model.paragraph_properties(paragraph)?;
        let cell = model.cell_of(paragraph);
        // A contents list ends with the cell or body that it started in.
        contents =
            contents.filter(|id| props.continues_contents && model.cell_of(id.paragraph) == cell);
        if cell.is_some() {
            result.record_cell(paragraph);
        } else {
            result.record_section(paragraph, props.section.as_deref());
        }
        let position = offset + 1;
        if let Some(level) = model.resolved_paragraph(paragraph)?.0.heading_level {
            if let Some(last) = counters.headings.get_mut(level.get() as usize - 1) {
                *last = position;
            }
            result.outline.push(Heading {
                level: level.get(),
                target: ReferenceTarget {
                    paragraph,
                    bytes: 0..text.len(),
                },
            });
        }
        let mut parents = Vec::new();
        for (index, reference) in props.references.iter().enumerate() {
            let target = ReferenceTarget {
                paragraph,
                bytes: reference.bytes.clone(),
            };
            match &reference.kind {
                ReferenceKind::Bookmark(name) => {
                    if let Some(first) = result.bookmarks.get(name) {
                        return Err(ReferenceError::DuplicateBookmark {
                            name: name.clone(),
                            first: first.clone(),
                            duplicate: target,
                        });
                    }
                    result.bookmarks.insert(name.clone(), target);
                }
                ReferenceKind::Hyperlink(link) => {
                    result
                        .hyperlinks
                        .entry(link.clone())
                        .or_default()
                        .push(target);
                }
                ReferenceKind::Footnote(_) => result.footnotes.push(target),
                ReferenceKind::Endnote(_) => result.endnotes.push(target),
                ReferenceKind::IndexEntry(name) => {
                    result.entries.entry(name.clone()).or_default().push(target);
                }
                // Only the file says what these are. Nothing refers to them or updates them.
                ReferenceKind::Kept(_) => {}
                ReferenceKind::Field(_) if reference.is_opaque() => {}
                ReferenceKind::Field(body) => {
                    let id = FieldId { paragraph, index };
                    while parents
                        .last()
                        .is_some_and(|&(end, _)| reference.bytes.start >= end)
                    {
                        parents.pop();
                    }
                    let outer = parents.last().map(|&(_, parent)| parent);
                    if let Some(parent) = outer.or(contents) {
                        result.parents.insert(id, parent);
                    }
                    parents.push((reference.bytes.end, id));
                    result.fields.push(id);
                    match body.code().ok_or(ReferenceError::InvalidField(id))? {
                        FieldCode::Reference(name) | FieldCode::PageReference(name) => {
                            targets.push((id, name))
                        }
                        FieldCode::Sequence { name, action } => {
                            let value = counters.value(name, action, position);
                            result.sequences.insert(id, value);
                            if action != SequenceAction::Current {
                                result.captions.entry(name.into()).or_default().push(target);
                            }
                        }
                        FieldCode::TableOfContents { .. }
                            if outer.is_none() && reference.bytes.end == text.len() =>
                        {
                            contents = Some(id);
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    if result.sections.is_empty()
        && let Some((&paragraph, _)) = result.locations.first_key_value()
    {
        result.record_section(paragraph, None);
    }
    for (field, name) in targets {
        if let Some(target) = result.bookmarks.get(name) {
            result.destinations.insert(field, target.clone());
        }
    }
    Ok(result)
}
