use std::collections::BTreeMap;
use std::ops::Range;

use eoc_model::{EditTarget, FieldCode, Model, ReferenceKind, TextReference};

use super::{
    FieldId, ReferenceError, ReferenceIndex, ReferenceTarget, edit::Contents, field, pages::Layout,
};

struct Entry {
    row: Range<usize>,
    page: Range<usize>,
    link: Option<FieldId>,
    references: Vec<(usize, TextReference)>,
}

#[derive(Default)]
pub(super) struct Rows {
    entries: BTreeMap<usize, Entry>,
}

impl Rows {
    pub fn collect(
        model: &Model,
        index: &ReferenceIndex,
        id: FieldId,
    ) -> Result<Self, ReferenceError> {
        let (parent, _) = field(model, id)?;
        let references = &model.paragraph_properties(id.paragraph)?.references;
        let nested = index
            .parents
            .range(id..)
            .take_while(|(child, _)| child.paragraph == id.paragraph)
            .any(|(_, ancestor)| *ancestor == id);
        if !nested {
            return Ok(Self::default());
        }
        let text = EditTarget::Object(id.paragraph).text(model)?;
        let mut rows = Self::default();
        let mut offset = parent.bytes.start;
        let mut remaining = references.iter().enumerate().skip(id.index + 1).peekable();
        for (line, row) in text[parent.bytes.clone()]
            .split_terminator('\n')
            .enumerate()
        {
            let content = row.strip_suffix('\r').unwrap_or(row);
            let Some((_, old)) = content.rsplit_once('\t') else {
                return Err(ReferenceError::InvalidContents(id));
            };
            let end = offset + content.len();
            let mut entry = Entry {
                row: offset..end,
                page: end - old.len()..end,
                link: None,
                references: Vec::new(),
            };
            while let Some((n, reference)) = remaining.next_if(|(_, r)| r.bytes.start < end) {
                let child = FieldId {
                    paragraph: id.paragraph,
                    index: n,
                };
                if matches!(reference.kind, ReferenceKind::Field(_)) {
                    if index.parents.get(&child) != Some(&id)
                        || reference.bytes != entry.page
                        || !matches!(
                            field(model, child)?.1.code(),
                            Some(FieldCode::PageReference(_))
                        )
                        || entry.link.replace(child).is_some()
                    {
                        return Err(ReferenceError::Overlap {
                            field: id,
                            reference: n,
                        });
                    }
                } else if reference.bytes == parent.bytes {
                    continue;
                } else if reference.bytes != entry.row
                    && reference.bytes != entry.page
                    && reference.bytes != (offset..entry.page.start - 1)
                {
                    return Err(ReferenceError::Overlap {
                        field: id,
                        reference: n,
                    });
                }
                entry.references.push((n, reference.clone()));
            }
            if !entry.references.is_empty() {
                rows.entries.insert(line, entry);
            }
            offset += row.len() + 1;
        }
        Ok(rows)
    }

    pub fn link(&self, row: usize) -> Option<FieldId> {
        self.entries.get(&row).and_then(|entry| entry.link)
    }

    pub fn for_rebuild(
        self,
        model: &Model,
        index: &ReferenceIndex,
        parent: FieldId,
        headings: &[&super::Heading],
        contents: &mut Contents,
    ) -> Result<Self, ReferenceError> {
        let mut output = Self::default();
        let positions: BTreeMap<_, _> = headings
            .iter()
            .enumerate()
            .map(|(i, h)| (h.target.paragraph, i))
            .collect();
        for (line, row) in self.entries {
            contents
                .removed
                .extend(row.references.iter().map(|(n, _)| *n));
            let mut target = (line < headings.len()).then_some(line);
            if let Some(link) = row.link {
                let locked = field(model, link)?.1.locked;
                if let Some(destination) = index.destinations.get(&link) {
                    target = positions.get(&destination.paragraph).copied();
                } else if !locked {
                    return Err(missing(model, link));
                }
                if target.is_none() && locked {
                    return Err(ReferenceError::LockedField(link));
                }
            }
            if let Some(target) = target
                && output.entries.insert(target, row).is_some()
            {
                return Err(ReferenceError::InvalidContents(parent));
            }
        }
        Ok(output)
    }

    pub fn remap(&self, line: usize, row: Range<usize>, page: Range<usize>, output: &mut Contents) {
        let Some(entry) = self.entries.get(&line) else {
            return;
        };
        for (_, original) in &entry.references {
            let mut reference = original.clone();
            reference.bytes = if reference.bytes == entry.page {
                page.clone()
            } else if reference.bytes == entry.row {
                row.clone()
            } else {
                row.start..page.start - 1
            };
            if let ReferenceKind::Field(body) = &mut reference.kind
                && !body.locked
            {
                body.dirty = false;
            }
            output.added.push(reference);
        }
    }
}

fn missing(model: &Model, id: FieldId) -> ReferenceError {
    match field(model, id) {
        Ok((_, body)) => match body.code() {
            Some(FieldCode::PageReference(name)) => ReferenceError::MissingBookmark {
                field: id,
                name: name.to_owned(),
            },
            _ => ReferenceError::InvalidField(id),
        },
        Err(error) => error,
    }
}

pub(super) fn page_value(
    model: &Model,
    index: &ReferenceIndex,
    pages: &Layout<'_>,
    parent: FieldId,
    target: &ReferenceTarget,
    link: Option<FieldId>,
) -> Result<String, ReferenceError> {
    let Some(id) = link else {
        return index.page_label(pages, parent, target.paragraph, 0, None);
    };
    let (reference, body) = field(model, id)?;
    if body.locked {
        return Ok(
            EditTarget::Object(id.paragraph).text(model)?[reference.bytes.clone()].to_owned(),
        );
    }
    let Some(destination) = index.destinations.get(&id) else {
        return Err(missing(model, id));
    };
    index.page_label(
        pages,
        id,
        destination.paragraph,
        destination.bytes.start,
        body.number_format(),
    )
}
