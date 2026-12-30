use eoc_model::{Document, FieldCode, Snapshot};
use eoc_text::Fonts;

use super::{
    FieldId, ReferenceError, ReferenceIndex, edit, field,
    pages::Layout,
    reference_index,
    update::{FieldUpdate, evaluate},
};
use crate::{OutputPage, PaginationError, PrintOptions, paginate::paginate_sections};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldCommand<'a> {
    ContentsPages(FieldId),
    RebuildContents(FieldId),
    Update(&'a [FieldId]),
}

impl From<ReferenceError> for PaginationError {
    fn from(error: ReferenceError) -> Self {
        Self::Reference(error)
    }
}

fn selection(
    snapshot: &Snapshot,
    index: &ReferenceIndex,
    command: Option<FieldCommand<'_>>,
) -> Result<(Vec<FieldId>, FieldUpdate), ReferenceError> {
    let model = snapshot.model();
    let mut selected = Vec::new();
    let mut mode = FieldUpdate::Rebuild;
    match command {
        Some(FieldCommand::Update(ids)) => selected.extend_from_slice(ids),
        Some(FieldCommand::ContentsPages(id) | FieldCommand::RebuildContents(id)) => {
            if !matches!(
                field(model, id)?.1.code(),
                Some(FieldCode::TableOfContents { .. })
            ) {
                return Err(ReferenceError::InvalidContents(id));
            }
            if matches!(command, Some(FieldCommand::ContentsPages(_))) {
                mode = FieldUpdate::PageNumbers;
            }
            selected.push(id);
        }
        None => {
            for &id in &index.fields {
                if !matches!(field(model, id)?.1.code(), Some(FieldCode::Merge(_))) {
                    selected.push(id);
                }
            }
        }
    }
    Ok((selected, mode))
}

fn shift_hyphens(
    options: &mut PrintOptions,
    plan: &[edit::ParagraphEdit],
) -> Result<(), PaginationError> {
    for edit in plan {
        let Some(stops) = options.hyphens.get_mut(&edit.paragraph) else {
            continue;
        };
        let mut changes = edit.text.iter().peekable();
        let mut shift = 0;
        let mut count = 0;
        for i in 0..stops.len() {
            let stop = stops[i];
            while let Some((range, replacement)) = changes.next_if(|(range, _)| range.end < stop) {
                shift += replacement.len() as isize - range.len() as isize;
            }
            if changes.peek().is_some_and(|(range, _)| range.start <= stop) {
                continue;
            }
            stops[count] = stop
                .checked_add_signed(shift)
                .ok_or(PaginationError::ResourceLimit)?;
            count += 1;
        }
        stops.truncate(count);
    }
    Ok(())
}

fn resolve(
    snapshot: &Snapshot,
    fonts: &mut Fonts,
    options: &PrintOptions,
    command: Option<FieldCommand<'_>>,
    history: &mut Vec<Vec<edit::ParagraphEdit>>,
) -> Result<(Snapshot, Vec<OutputPage>), PaginationError> {
    let mut current = snapshot.clone();
    let mut options = options.clone();
    let mut index = reference_index(snapshot.model())?;
    let (mut ids, mode) = selection(snapshot, &index, command)?;
    loop {
        let (pages, starts) = paginate_sections(&current, fonts, &options)?;
        let mut layout = Layout::measured(&pages, &starts)?;
        if mode == FieldUpdate::Rebuild {
            layout.project(current.model(), &options, &index, &ids)?;
        }
        let pending = evaluate(current.model(), &index, &ids, &layout, mode)?;
        let plan = edit::plan(&current, pending)?;
        let Some(first) = plan.first() else {
            return Ok((current, pages));
        };
        if history.len() >= 16 || history.contains(&plan) {
            let id = ids
                .into_iter()
                .find(|id| id.paragraph == first.paragraph)
                .ok_or(eoc_model::ModelError::InvalidLocation)?;
            eprintln!(
                "stage=field_layout field={id:?} passes={} code=Unstable",
                history.len()
            );
            return Err(ReferenceError::Unstable(id).into());
        }
        current = current.preview_edit(|tx| edit::write(tx, &plan))?;
        shift_hyphens(&mut options, &plan)?;
        ids.retain_mut(|id| {
            let Ok(i) = plan.binary_search_by_key(&id.paragraph, |edit| edit.paragraph) else {
                return true;
            };
            let Some(&moved) = plan[i].relocated.get(&id.index) else {
                return false;
            };
            id.index = moved;
            true
        });
        index = reference_index(current.model())?;
        history.push(plan);
    }
}

/// Recalculate against real page boundaries and publish only the converged result, in one edit.
pub fn refresh_fields(
    document: &Document,
    snapshot: &Snapshot,
    fonts: &mut Fonts,
    options: &PrintOptions,
    command: FieldCommand<'_>,
) -> Result<Snapshot, PaginationError> {
    let version = snapshot.version();
    document.checked_snapshot(version)?;
    let mut history = Vec::new();
    resolve(snapshot, fonts, options, Some(command), &mut history)?;
    if history.is_empty() {
        return Ok(document.checked_snapshot(version)?);
    }
    Ok(document.edit(version, |tx| {
        for plan in &history {
            edit::write(tx, plan)?;
        }
        Ok(())
    })?)
}

/// Return the exact content matching the printed pages, without changing the source or its history.
pub fn paginate_for_print(
    snapshot: &Snapshot,
    fonts: &mut Fonts,
    options: &PrintOptions,
) -> Result<(Snapshot, Vec<OutputPage>), PaginationError> {
    if !options.update_fields {
        return Ok((snapshot.clone(), crate::paginate(snapshot, fonts, options)?));
    }
    resolve(snapshot, fonts, options, None, &mut Vec::new())
}
