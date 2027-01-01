//! Contents lists whose entries are paragraphs of their own, as word processors write them.
use std::collections::BTreeMap;
use std::ops::Range;

use eoc_model::{
    EditTarget, FieldCode, Model, ModelError, Object, ObjectId, ParagraphProperties, ReferenceKind,
    StyleId, StyleKind, TextReference, Transaction, text_change,
};

use super::{
    FieldId, Heading, ReferenceError, ReferenceIndex, contents::page_value, field, pages::Layout,
};

struct Row<'a> {
    paragraph: ObjectId,
    /// Where the entry starts, after any text in front of the field.
    start: usize,
    text: &'a str,
    page: Range<usize>,
    references: Vec<&'a TextReference>,
    link: Option<FieldId>,
    heading: Option<ObjectId>,
}

pub(super) struct Listing<'a> {
    field: FieldId,
    rows: Vec<Row<'a>>,
}

#[derive(Clone, PartialEq, Eq)]
enum Slot {
    Keep(ObjectId),
    New { like: ObjectId },
}

#[derive(Clone, PartialEq, Eq)]
struct RowEdit {
    slot: Slot,
    text: String,
    references: Vec<TextReference>,
    style: Option<StyleId>,
}

/// The complete rows of one list. Rows that already match their paragraph are not written.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct ListEdit {
    pub field: FieldId,
    start: usize,
    rows: Vec<RowEdit>,
    removed: Vec<ObjectId>,
}

pub(super) struct Entry<'a> {
    pub heading: &'a Heading,
    pub text: String,
}

fn whole(text: &str, page: &Range<usize>) -> [Range<usize>; 3] {
    [
        0..text.len(),
        page.clone(),
        0..page.start.saturating_sub(1).min(text.len()),
    ]
}

impl<'a> Listing<'a> {
    /// Returns None for a field that keeps all its entries in one paragraph.
    pub fn collect(
        model: &'a Model,
        index: &ReferenceIndex,
        id: FieldId,
    ) -> Result<Option<Self>, ReferenceError> {
        let (parent, body) = field(model, id)?;
        let Some(FieldCode::TableOfContents { pages, .. }) = body.code() else {
            return Ok(None);
        };
        let text = EditTarget::Object(id.paragraph).text(model)?;
        let paragraphs = model.contents_paragraphs(id.paragraph)?;
        if paragraphs.len() == 1 || parent.bytes.end != text.len() {
            return Ok(None);
        }
        let mut rows = Vec::with_capacity(paragraphs.len());
        for paragraph in paragraphs {
            let (start, first) = if paragraph == id.paragraph {
                (parent.bytes.start, id.index + 1)
            } else {
                (0, 0)
            };
            let text = &EditTarget::Object(paragraph).text(model)?[start..];
            let page = match text.rsplit_once('\t') {
                Some((title, _)) if pages => title.len() + 1..text.len(),
                None if pages => return Err(ReferenceError::InvalidContents(id)),
                _ => text.len()..text.len(),
            };
            let mut row = Row {
                paragraph,
                start,
                text,
                page,
                references: Vec::new(),
                link: None,
                heading: None,
            };
            let references = &model.paragraph_properties(paragraph)?.references;
            for (n, reference) in references.iter().enumerate().skip(first) {
                let child = FieldId {
                    paragraph,
                    index: n,
                };
                let bytes = reference.bytes.start - start..reference.bytes.end - start;
                let field = matches!(reference.kind, ReferenceKind::Field(_));
                let valid = if field {
                    bytes == row.page
                        && matches!(
                            super::field(model, child)?.1.code(),
                            Some(FieldCode::PageReference(_))
                        )
                        && row.link.replace(child).is_none()
                } else {
                    whole(text, &row.page).contains(&bytes)
                };
                if !valid {
                    return Err(ReferenceError::Overlap {
                        field: id,
                        reference: n,
                    });
                }
                if let ReferenceKind::Hyperlink(target) = &reference.kind
                    && let Some(target) = index.internal_link(target)
                {
                    row.heading.get_or_insert(target.paragraph);
                }
                row.references.push(reference);
            }
            if let Some(target) = row.link.and_then(|link| index.destinations.get(&link)) {
                row.heading = Some(target.paragraph);
            }
            rows.push(row);
        }
        Ok(Some(Self { field: id, rows }))
    }

    fn finish(self, model: &Model, rows: Vec<RowEdit>) -> Result<Option<ListEdit>, ReferenceError> {
        let kept: Vec<_> = rows
            .iter()
            .filter_map(|row| match row.slot {
                Slot::Keep(id) => Some(id),
                Slot::New { .. } => None,
            })
            .collect();
        let removed = self
            .rows
            .iter()
            .map(|row| row.paragraph)
            .filter(|id| !kept.contains(id))
            .collect();
        let edit = ListEdit {
            field: self.field,
            start: self.rows[0].start,
            rows,
            removed,
        };
        Ok(edit.changes(model)?.then_some(edit))
    }

    /// Replace only the page at the end of each entry.
    pub fn page_numbers(
        self,
        model: &Model,
        index: &ReferenceIndex,
        pages: &Layout<'_>,
        headings: &[&Heading],
    ) -> Result<Option<ListEdit>, ReferenceError> {
        let id = self.field;
        if headings.len() != self.rows.len() {
            return Err(ReferenceError::InvalidContents(id));
        }
        let mut rows = Vec::with_capacity(self.rows.len());
        for (row, heading) in self.rows.iter().zip(headings) {
            let value = page_value(model, index, pages, id, &heading.target, row.link)?;
            rows.push(row.edit(&row.text[..row.page.start], &value, None));
        }
        self.finish(model, rows)
    }

    /// Entries keep their paragraphs when they still lead to the same heading. The first and the
    /// last paragraph stay in place because they hold the ends of the field.
    pub fn rebuild(
        self,
        model: &Model,
        index: &ReferenceIndex,
        pages: Option<&Layout<'_>>,
        entries: &[Entry<'_>],
    ) -> Result<Option<ListEdit>, ReferenceError> {
        let id = self.field;
        if entries.is_empty() {
            return Err(ReferenceError::InvalidContents(id));
        }
        // An entry without a link can only be recognized by its title.
        let same = |row: &Row<'_>, entry: &Entry<'_>| match row.heading {
            Some(heading) => heading == entry.heading.target.paragraph,
            None => row.link.is_none() && row.title(pages.is_some()) == entry.text,
        };
        let (old, new) = (self.rows.len(), entries.len());
        let mut front = self
            .rows
            .iter()
            .zip(entries)
            .take_while(|(row, entry)| same(row, entry))
            .count();
        let mut back = self
            .rows
            .iter()
            .rev()
            .zip(entries.iter().rev())
            .take(old.min(new) - front)
            .take_while(|(row, entry)| same(row, entry))
            .count();
        if front == 0 && back > 0 && (back == old || back == new) {
            back -= 1;
        }
        if back == 0 && front == old || back == 0 && front == new && front > 1 {
            front -= 1;
        }
        let opens = front == 0;
        let closes = back == 0 && !(opens && new == 1);
        let names = bookmarks(index);
        let mut rows = Vec::with_capacity(new);
        for (n, entry) in entries.iter().enumerate() {
            let source = if n < front {
                Some(&self.rows[n])
            } else if new - n <= back {
                Some(&self.rows[old - (new - n)])
            } else if n == 0 && opens {
                Some(&self.rows[0])
            } else if n + 1 == new && closes {
                Some(&self.rows[old - 1])
            } else {
                None
            };
            let title = &entry.text;
            let level = entry.heading.level;
            if let Some(row) = source.filter(|row| same(row, entry)) {
                let value = self.page(model, index, pages, entry, row.link)?;
                let style = level_style(model, level).filter(|_| {
                    let style = model.object_style(row.paragraph).ok().flatten();
                    (1..=9).any(|n| n != level && style.is_some() && style == level_style(model, n))
                });
                rows.push(row.edit(&self.titled(pages, title), &value, style));
                continue;
            }
            if let Some(link) = source.and_then(|row| row.link)
                && field(model, link)?.1.locked
            {
                return Err(ReferenceError::LockedField(link));
            }
            let like = self.like(
                index,
                level,
                source.map_or(self.rows[0].paragraph, |r| r.paragraph),
            );
            let value = self.page(model, index, pages, entry, None)?;
            let text = self.titled(pages, title) + &value;
            let name = names.get(&entry.heading.target.paragraph).copied();
            rows.push(RowEdit {
                references: self.links(model, name, &text, value.len())?,
                style: match level_style(model, level) {
                    Some(style) => Some(style),
                    None => model.object_style(like)?,
                },
                slot: match source {
                    Some(row) => Slot::Keep(row.paragraph),
                    None => Slot::New { like },
                },
                text,
            });
        }
        for row in &self.rows {
            if let Some(link) = row.link
                && field(model, link)?.1.locked
                && !rows
                    .iter()
                    .any(|edit| edit.slot == Slot::Keep(row.paragraph))
            {
                return Err(ReferenceError::LockedField(link));
            }
        }
        self.finish(model, rows)
    }

    fn page(
        &self,
        model: &Model,
        index: &ReferenceIndex,
        pages: Option<&Layout<'_>>,
        entry: &Entry<'_>,
        link: Option<FieldId>,
    ) -> Result<String, ReferenceError> {
        pages.map_or(Ok(String::new()), |pages| {
            page_value(model, index, pages, self.field, &entry.heading.target, link)
        })
    }

    fn titled(&self, pages: Option<&Layout<'_>>, title: &str) -> String {
        let mut text = title.to_owned();
        if pages.is_some() {
            text.push('\t');
        }
        text
    }

    /// A paragraph of the same level lends a new entry its appearance.
    fn like(&self, index: &ReferenceIndex, level: u32, default: ObjectId) -> ObjectId {
        let same = |row: &&Row<'_>| {
            index
                .outline
                .iter()
                .any(|h| Some(h.target.paragraph) == row.heading && h.level == level)
        };
        self.rows
            .iter()
            .find(same)
            .map_or(default, |row| row.paragraph)
    }

    /// Link a new entry the way the existing ones are linked.
    fn links(
        &self,
        model: &Model,
        name: Option<&str>,
        text: &str,
        page: usize,
    ) -> Result<Vec<TextReference>, ReferenceError> {
        let mut result = Vec::new();
        let Some(name) = name else { return Ok(result) };
        let page = text.len() - page..text.len();
        let sample = self.rows.iter().find_map(|row| {
            let link = row.references.iter().find(|reference| {
                matches!(&reference.kind, ReferenceKind::Hyperlink(target) if target.starts_with('#'))
            })?;
            Some(link.bytes.len() == row.text.len())
        });
        if let Some(entire) = sample {
            let [row, _, title] = whole(text, &page);
            result.push(TextReference {
                bytes: if entire { row } else { title },
                kind: ReferenceKind::Hyperlink(format!("#{name}")),
            });
        }
        if let Some(link) = self.rows.iter().find_map(|row| row.link) {
            let mut body = field(model, link)?.1.clone();
            let Some(FieldCode::PageReference(old)) = body.code() else {
                return Err(ReferenceError::InvalidField(link));
            };
            body.instruction = body.instruction.replacen(old, name, 1);
            body.locked = false;
            body.dirty = false;
            result.push(TextReference {
                bytes: page,
                kind: ReferenceKind::Field(body),
            });
        }
        Ok(result)
    }
}

impl Row<'_> {
    fn title(&self, pages: bool) -> &str {
        &self.text[..self.page.start - usize::from(pages)]
    }

    fn edit(&self, title: &str, value: &str, style: Option<StyleId>) -> RowEdit {
        let text = [title, value].concat();
        let page = title.len()..text.len();
        let old = whole(self.text, &self.page);
        let new = whole(&text, &page);
        let references = self
            .references
            .iter()
            .map(|&reference| {
                let mut reference = reference.clone();
                let bytes = reference.bytes.start - self.start..reference.bytes.end - self.start;
                let field = matches!(reference.kind, ReferenceKind::Field(_));
                let part = if field {
                    1
                } else {
                    old.iter().position(|part| *part == bytes).unwrap_or(0)
                };
                reference.bytes = new[part].clone();
                if let ReferenceKind::Field(body) = &mut reference.kind
                    && !body.locked
                {
                    body.dirty = false;
                }
                reference
            })
            .collect();
        RowEdit {
            slot: Slot::Keep(self.paragraph),
            text,
            references,
            style,
        }
    }
}

fn bookmarks(index: &ReferenceIndex) -> BTreeMap<ObjectId, &str> {
    let mut names = BTreeMap::<ObjectId, &str>::new();
    for (name, target) in &index.bookmarks {
        let best = names.entry(target.paragraph).or_insert(name);
        if name.starts_with("_Toc") && !best.starts_with("_Toc") {
            *best = name;
        }
    }
    names
}

fn level_style(model: &Model, level: u32) -> Option<StyleId> {
    let name = format!("toc {level}");
    model.style_ids().find(|&id| {
        model.named_style(id).ok().flatten().is_some_and(|style| {
            style.kind == StyleKind::Paragraph && style.name.eq_ignore_ascii_case(&name)
        })
    })
}

impl ListEdit {
    pub fn paragraphs(&self) -> impl Iterator<Item = ObjectId> {
        self.rows
            .iter()
            .filter_map(|row| match row.slot {
                Slot::Keep(id) => Some(id),
                Slot::New { .. } => None,
            })
            .chain(self.removed.iter().copied())
    }

    /// The text and references this row's paragraph should end up with.
    fn target(
        &self,
        row: &RowEdit,
        id: ObjectId,
        text: &str,
        references: &[TextReference],
    ) -> (String, Vec<TextReference>) {
        if id != self.field.paragraph {
            return (row.text.clone(), row.references.clone());
        }
        let text = [&text[..self.start], &row.text].concat();
        let mut result = references[..=self.field.index].to_vec();
        for reference in &mut result {
            reference.bytes.end = reference.bytes.end.min(text.len());
        }
        let parent = &mut result[self.field.index];
        parent.bytes = self.start..text.len();
        if let ReferenceKind::Field(body) = &mut parent.kind {
            body.dirty = false;
        }
        result.extend(row.references.iter().cloned().map(|mut reference| {
            reference.bytes = reference.bytes.start + self.start..reference.bytes.end + self.start;
            reference
        }));
        (text, result)
    }

    fn changes(&self, model: &Model) -> Result<bool, ReferenceError> {
        if !self.removed.is_empty() {
            return Ok(true);
        }
        for row in &self.rows {
            let Slot::Keep(id) = row.slot else {
                return Ok(true);
            };
            let text = EditTarget::Object(id).text(model)?;
            let references = &model.paragraph_properties(id)?.references;
            let (new, target) = self.target(row, id, text, references);
            if new != text
                || &target != references
                || row.style.is_some() && row.style != model.object_style(id)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// `made` maps paragraphs of an earlier preview to the ones created in this document.
    pub fn write(
        &self,
        tx: &mut Transaction<'_>,
        made: &BTreeMap<ObjectId, ObjectId>,
        created: &mut Vec<ObjectId>,
    ) -> Result<(), ModelError> {
        let actual = |id: ObjectId| made.get(&id).copied().unwrap_or(id);
        let mut previous = None;
        for row in &self.rows {
            let id = match row.slot {
                Slot::Keep(id) => actual(id),
                Slot::New { like } => {
                    let like = actual(like);
                    let model = tx.model();
                    let format = model.paragraph_format(like)?;
                    let flow = model.paragraph_properties(like)?.flow.clone();
                    let after = previous.ok_or(ModelError::InvalidLocation)?;
                    let id = tx.insert(Object::Paragraph(row.text.clone()))?;
                    let place = tx
                        .model()
                        .order()
                        .iter()
                        .position(|other| *other == after)
                        .ok_or(ModelError::MissingObject(after))?;
                    tx.move_to(id, place + 1)?;
                    tx.set_paragraph_format(id, format)?;
                    tx.set_style(id, row.style)?;
                    tx.set_paragraph_properties(
                        id,
                        ParagraphProperties {
                            flow,
                            references: row.references.clone(),
                            continues_contents: true,
                            ..ParagraphProperties::default()
                        },
                    )?;
                    created.push(id);
                    previous = Some(id);
                    continue;
                }
            };
            previous = Some(id);
            let old = EditTarget::Object(id).text(tx.model())?.to_owned();
            let references = tx.model().paragraph_properties(id)?.references.clone();
            let own = if id == actual(self.field.paragraph) {
                self.field.paragraph
            } else {
                id
            };
            let (text, target) = self.target(row, own, &old, &references);
            if text != old {
                let (range, inserted) = text_change(&old, &text);
                tx.replace_utf8(EditTarget::Object(id), &[(range, inserted)])?;
            }
            let mut properties = tx.model().paragraph_properties(id)?.clone();
            if properties.references != target {
                properties.references = target;
                tx.set_paragraph_properties(id, properties)?;
            }
            if let Some(style) = row.style
                && tx.model().object_style(id)? != Some(style)
            {
                tx.set_style(id, Some(style))?;
            }
        }
        for &id in &self.removed {
            tx.remove(actual(id))?;
        }
        Ok(())
    }
}
