use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    Document, EditTarget, FieldCode, ListSuffix, Model, ModelError, ObjectId, Snapshot,
};

use super::{
    FieldId, FieldPages, Heading, ReferenceError, ReferenceIndex, ReferenceTarget,
    edit::{self, Replacements},
    field, reference_index,
};
use crate::{ListLabel, list_labels};

const MAX_RESULTS: usize = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FieldUpdate {
    Rebuild,
    /// Update only the final tab-separated page of each existing table-of-contents entry.
    PageNumbers,
}

fn headings(index: &ReferenceIndex, first: u8, last: u8) -> impl Iterator<Item = &Heading> {
    let levels = u32::from(first)..=u32::from(last);
    index
        .outline
        .iter()
        .filter(move |heading| levels.contains(&heading.level))
}

fn page_numbers(
    model: &Model,
    index: &ReferenceIndex,
    pages: &FieldPages<'_>,
    selected: &BTreeSet<FieldId>,
) -> Result<Replacements, ReferenceError> {
    let mut remaining = MAX_RESULTS;
    let mut pending = Replacements::new();
    for &id in selected {
        let (source, body) = field(model, id)?;
        let Some(FieldCode::TableOfContents {
            first,
            last,
            pages: true,
        }) = body.code()
        else {
            continue;
        };
        let text = EditTarget::Object(id.paragraph).text(model)?;
        let mut at = source.bytes.start;
        let rows = text[source.bytes.clone()].split_terminator('\n');
        let mut entries = headings(index, first, last);
        let changes = pending.entry(id).or_default();
        for row in rows {
            let heading = entries.next().ok_or(ReferenceError::InvalidContents(id))?;
            let line = row.strip_suffix('\r').unwrap_or(row);
            let (_, old) = line
                .rsplit_once('\t')
                .ok_or(ReferenceError::InvalidContents(id))?;
            let value = index.page_label(pages, id, heading.target.paragraph)?;
            if value != old {
                let end = at + line.len();
                remaining = remaining
                    .checked_sub(value.len())
                    .ok_or(ModelError::ResourceLimit)?;
                changes.push((end - old.len()..end, value));
            }
            at += row.len() + 1;
        }
        if entries.next().is_some() {
            return Err(ReferenceError::InvalidContents(id));
        }
    }
    Ok(pending)
}

fn append(
    out: &mut String,
    value: &str,
    remaining: &mut usize,
    heading: bool,
) -> Result<(), ModelError> {
    *remaining = remaining
        .checked_sub(value.len())
        .ok_or(ModelError::ResourceLimit)?;
    out.try_reserve(value.len())
        .map_err(|_| ModelError::ResourceLimit)?;
    if heading && value.contains(['\r', '\n']) {
        out.extend(
            value
                .chars()
                .map(|c| if matches!(c, '\r' | '\n') { ' ' } else { c }),
        );
    } else {
        out.push_str(value);
    }
    Ok(())
}

struct Evaluation<'a> {
    model: &'a Model,
    index: &'a ReferenceIndex,
    pages: &'a FieldPages<'a>,
    selected: &'a BTreeSet<FieldId>,
    labels: BTreeMap<ObjectId, ListLabel>,
    active: BTreeSet<FieldId>,
    results: BTreeMap<FieldId, String>,
    remaining: usize,
}

impl Evaluation<'_> {
    fn source(
        &mut self,
        out: &mut String,
        target: &ReferenceTarget,
        heading: bool,
    ) -> Result<(), ReferenceError> {
        let paragraph = target.paragraph;
        let text = EditTarget::Object(paragraph).text(self.model)?;
        let mut cursor = target.bytes.start;
        let first = FieldId {
            paragraph,
            index: 0,
        };
        let last = FieldId {
            paragraph,
            index: usize::MAX,
        };
        let selected = self.selected;
        for &id in selected.range(first..=last) {
            let (reference, _) = field(self.model, id)?;
            let bytes = &reference.bytes;
            if bytes.start > target.bytes.end {
                break;
            }
            if bytes.start < target.bytes.start
                || bytes.end > target.bytes.end
                || (bytes.is_empty()
                    && bytes.start == target.bytes.end
                    && !heading
                    && !target.bytes.is_empty())
            {
                continue;
            }
            append(
                out,
                &text[cursor..bytes.start],
                &mut self.remaining,
                heading,
            )?;
            self.calculate(id)?;
            append(out, &self.results[&id], &mut self.remaining, heading)?;
            cursor = bytes.end;
        }
        append(
            out,
            &text[cursor..target.bytes.end],
            &mut self.remaining,
            heading,
        )?;
        Ok(())
    }

    fn contents(
        &mut self,
        out: &mut String,
        id: FieldId,
        first: u8,
        last: u8,
        pages: bool,
    ) -> Result<(), ReferenceError> {
        let index = self.index;
        for (line, heading) in headings(index, first, last).enumerate() {
            if line != 0 {
                append(out, "\n", &mut self.remaining, false)?;
            }
            let paragraph = heading.target.paragraph;
            if let Some(label) = self.labels.get(&paragraph) {
                let suffix = match label.suffix {
                    ListSuffix::Tab => "\t",
                    ListSuffix::Space => " ",
                    ListSuffix::Nothing => "",
                };
                append(out, &label.text, &mut self.remaining, true)?;
                append(out, suffix, &mut self.remaining, false)?;
            }
            self.source(out, &heading.target, true)?;
            if pages {
                let value = index.page_label(self.pages, id, paragraph)?;
                append(out, "\t", &mut self.remaining, false)?;
                append(out, &value, &mut self.remaining, false)?;
            }
        }
        Ok(())
    }

    fn index_entries(&mut self, out: &mut String, id: FieldId) -> Result<(), ReferenceError> {
        for (line, (key, targets)) in self.index.entries.iter().enumerate() {
            if line != 0 {
                append(out, "\n", &mut self.remaining, false)?;
            }
            append(out, key, &mut self.remaining, false)?;
            let mut unique = BTreeMap::new();
            for target in targets {
                let page = self.pages.physical(id, target.paragraph)?;
                unique.entry(page).or_insert(target.paragraph);
            }
            for (i, &paragraph) in unique.values().enumerate() {
                let value = self.index.page_label(self.pages, id, paragraph)?;
                append(
                    out,
                    if i == 0 { "\t" } else { ", " },
                    &mut self.remaining,
                    false,
                )?;
                append(out, &value, &mut self.remaining, false)?;
            }
        }
        Ok(())
    }

    fn calculate(&mut self, id: FieldId) -> Result<(), ReferenceError> {
        if self.results.contains_key(&id) {
            return Ok(());
        }
        if !self.active.insert(id) {
            return Err(ReferenceError::Circular(id));
        }
        if self.active.len() > 64 {
            return Err(ModelError::ResourceLimit.into());
        }
        let index = self.index;
        let (_, body) = field(self.model, id)?;
        let code = body.code().ok_or(ReferenceError::InvalidField(id))?;
        let mut out = String::new();
        match code {
            FieldCode::Merge(_) => return Err(ReferenceError::InvalidField(id)),
            FieldCode::Page => {
                let value = index.page_label(self.pages, id, id.paragraph)?;
                append(&mut out, &value, &mut self.remaining, false)?;
            }
            FieldCode::NumPages | FieldCode::SectionPages => {
                let value = index.page_count(self.pages, id, code == FieldCode::SectionPages)?;
                append(&mut out, &value, &mut self.remaining, false)?;
            }
            FieldCode::Reference(name) | FieldCode::PageReference(name) => {
                let target =
                    index
                        .destinations
                        .get(&id)
                        .ok_or_else(|| ReferenceError::MissingBookmark {
                            field: id,
                            name: name.into(),
                        })?;
                if matches!(code, FieldCode::PageReference(_)) {
                    let value = index.page_label(self.pages, id, target.paragraph)?;
                    append(&mut out, &value, &mut self.remaining, false)?;
                } else {
                    self.source(&mut out, target, false)?;
                }
            }
            FieldCode::Sequence { .. } => {
                let value = index.sequences[&id].ok_or(ReferenceError::InvalidSequence(id))?;
                append(&mut out, &value.to_string(), &mut self.remaining, false)?;
            }
            FieldCode::TableOfContents { first, last, pages } => {
                self.contents(&mut out, id, first, last, pages)?
            }
            FieldCode::Index => self.index_entries(&mut out, id)?,
        }
        self.results.insert(id, out);
        self.active.remove(&id);
        Ok(())
    }
}

/// Evaluate only unlocked selected fields against one snapshot and publish all results in a single edit.
pub fn update_fields(
    document: &Document,
    snapshot: &Snapshot,
    selected: &[FieldId],
    pages: &FieldPages<'_>,
    mode: FieldUpdate,
) -> Result<Snapshot, ReferenceError> {
    let model = snapshot.model();
    let index = reference_index(model)?;
    let mut chosen = BTreeSet::new();
    let mut needs_labels = false;
    for &id in selected {
        let (_, body) = field(model, id)?;
        if !body.locked {
            needs_labels |= matches!(body.code(), Some(FieldCode::TableOfContents { .. }));
            chosen.insert(id);
        }
    }
    if mode == FieldUpdate::PageNumbers {
        let pending = page_numbers(model, &index, pages, &chosen)?;
        return edit::apply(document, snapshot, pending);
    }
    let labels = if needs_labels {
        list_labels(model)?
            .into_iter()
            .map(|v| (v.paragraph, v))
            .collect()
    } else {
        BTreeMap::new()
    };
    let mut evaluation = Evaluation {
        model,
        index: &index,
        pages,
        selected: &chosen,
        labels,
        active: BTreeSet::new(),
        results: BTreeMap::new(),
        remaining: MAX_RESULTS,
    };
    for &id in &chosen {
        evaluation.calculate(id)?;
    }
    let mut pending = Replacements::new();
    for (id, value) in evaluation.results {
        let (reference, _) = field(model, id)?;
        pending.insert(id, vec![(reference.bytes.clone(), value)]);
    }
    edit::apply(document, snapshot, pending)
}

/// Return each required column once, in document order.
pub fn merge_fields(model: &Model) -> Result<Vec<&str>, ReferenceError> {
    model.check_complete()?;
    let mut names = Vec::new();
    let mut seen = BTreeSet::new();
    for id in reference_index(model)?.fields {
        let (_, body) = field(model, id)?;
        if let Some(FieldCode::Merge(name)) = body.code() {
            if body.locked {
                return Err(ReferenceError::LockedField(id));
            }
            if seen.insert(name) {
                names.push(name);
            }
        }
    }
    Ok(names)
}

/// Replace the whole record atomically, removing only the merge instructions.
pub fn fill_merge_fields(
    document: &Document,
    snapshot: &Snapshot,
    values: &BTreeMap<&str, &str>,
) -> Result<Snapshot, ReferenceError> {
    let model = snapshot.model();
    model.check_complete()?;
    let mut pending = Replacements::new();
    let mut used = BTreeSet::new();
    let mut remaining = MAX_RESULTS;
    for id in reference_index(model)?.fields {
        let (entry, body) = field(model, id)?;
        let Some(FieldCode::Merge(name)) = body.code() else {
            continue;
        };
        if body.locked {
            return Err(ReferenceError::LockedField(id));
        }
        let value = *values
            .get(name)
            .ok_or(ReferenceError::MissingMergeValue(id))?;
        used.insert(name);
        remaining = remaining
            .checked_sub(value.len())
            .ok_or(ModelError::ResourceLimit)?;
        pending.insert(id, vec![(entry.bytes.clone(), value.to_owned())]);
    }
    if pending.is_empty() || used.len() != values.len() {
        return Err(ReferenceError::InvalidMergeMapping);
    }
    edit::apply(document, snapshot, pending)
}
