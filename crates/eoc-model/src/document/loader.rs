use std::collections::HashMap;
use std::mem;
use std::sync::Arc;

use perennial::Vector;

use super::{Content, ContentId, Document, Snapshot, increment, publish};
use crate::{
    DiagnosticKind, Location, Model, ModelError, Object, ObjectId, PivotTable, SheetAnnotations,
    SheetDrawing, SheetGraphic, SlideNavigation,
};

pub struct Loader {
    baseline: Snapshot,
}

/// What an earlier sheet reads from sheets that were loaded after it.
pub struct SettledTable {
    pub table: ObjectId,
    /// None keeps the rules and sparklines that were complete before.
    pub annotations: Option<SheetAnnotations>,
    pub pivots: Vec<PivotTable>,
}

/// Results that need every sheet. They complete all versions of a partly loaded document.
#[derive(Default)]
pub struct Settlement {
    pub tables: Vec<SettledTable>,
    /// Drawings of worksheets whose charts waited for a name.
    pub drawings: Vec<(ObjectId, Vec<SheetDrawing>)>,
    /// Charts on tabs of their own, by the part of the tab.
    pub tabs: Vec<(String, Vec<SheetDrawing>)>,
    pub issues: Vec<(DiagnosticKind, Location)>,
    /// Reports that are only kept and waited for their source.
    pub kept: Vec<crate::KeptPivot>,
}

fn waits(kind: DiagnosticKind) -> bool {
    kind == DiagnosticKind::UnresolvedDependency
}

impl Model {
    /// Removes the marks left for sheets that were still missing and returns their tables.
    pub fn take_unresolved_tables(&mut self) -> Vec<ObjectId> {
        let tables: Vec<_> = self
            .issues
            .iter()
            .filter(|(id, issues)| id.is_some() && issues.iter().any(|issue| waits(issue.kind)))
            .filter_map(|(id, _)| *id)
            .collect();
        for &id in &tables {
            self.clear_unresolved(id);
        }
        tables
    }

    fn clear_unresolved(&mut self, id: ObjectId) {
        let Some(issues) = self.issues.get(&Some(id)) else {
            return;
        };
        let kept: Vector<_> = issues
            .iter()
            .filter(|issue| !waits(issue.kind))
            .cloned()
            .collect();
        if kept.is_empty() {
            self.issues.remove(&Some(id));
        } else {
            self.issues.insert(Some(id), kept);
        }
    }

    fn settle(&mut self, settlement: &Settlement) -> Result<(), ModelError> {
        for item in &settlement.tables {
            let Object::Table(table) = self.object(item.table)? else {
                return Err(ModelError::InvalidLocation);
            };
            let mut table = table.clone();
            if let Some(annotations) = &item.annotations {
                table
                    .set_annotations(annotations.clone())
                    .map_err(|_| ModelError::InvalidLocation)?;
            }
            table
                .set_pivots(item.pivots.clone())
                .map_err(|_| ModelError::InvalidLocation)?;
            self.clear_unresolved(item.table);
            self.replace(item.table, Object::Table(table))?;
        }
        for (part, drawings) in &settlement.tabs {
            self.set_tab_drawings(part, drawings.clone())?;
        }
        for (id, complete) in &settlement.drawings {
            self.settle_drawings(*id, complete)?;
        }
        for (kind, location) in &settlement.issues {
            self.report(*kind, location.clone())?;
        }
        // Those of earlier sheets have followed the edits since.
        let mut kept = self.kept_pivots().to_vec();
        let known = |kept: &[crate::KeptPivot], new: &crate::KeptPivot| {
            kept.iter().any(|old| old.output == new.output)
        };
        for new in &settlement.kept {
            if !known(&kept, new) {
                kept.push(new.clone());
            }
        }
        self.set_kept_pivots(kept);
        Ok(())
    }

    /// Edits made while loading stay, so only a chart that still waits is completed.
    fn settle_drawings(
        &mut self,
        id: ObjectId,
        complete: &[SheetDrawing],
    ) -> Result<(), ModelError> {
        // This version may have removed the worksheet or some of its drawings.
        let Ok(Object::Table(table)) = self.object(id) else {
            return Ok(());
        };
        if table.drawings().len() != complete.len() {
            return Ok(());
        }
        let mut next = table.drawings().to_vec();
        for (own, full) in next.iter_mut().zip(complete) {
            // Until then a newer chart shows the note for older programs.
            let waits = matches!(
                own.graphic,
                SheetGraphic::Unsupported | SheetGraphic::Shapes { .. }
            );
            if own.untracked && own.name == full.name && (waits || own.graphic == full.graphic) {
                own.graphic.clone_from(&full.graphic);
                own.theme.clone_from(&full.theme);
                own.references.clone_from(&full.references);
                own.partial = full.partial;
                own.untracked = full.untracked;
            }
        }
        if next != table.drawings() {
            let mut table = table.clone();
            table
                .set_drawings(next)
                .map_err(|_| ModelError::InvalidLocation)?;
            self.replace(id, Object::Table(table))?;
        }
        Ok(())
    }
}

impl Document {
    pub fn begin_load(initial: Model, read_only: bool) -> Result<(Document, Loader), ModelError> {
        let document = Self::from_model(initial, read_only)?;
        let baseline = document.snapshot()?;
        Ok((document, Loader { baseline }))
    }
}

fn history(contents: &[Content]) -> Result<Vec<Content>, ModelError> {
    let mut copy = Vec::new();
    copy.try_reserve_exact(contents.len())
        .map_err(|_| ModelError::ResourceLimit)?;
    copy.extend_from_slice(contents);
    Ok(copy)
}

fn merged(
    base: &Model,
    chunk: &Model,
    navigation: Option<&SlideNavigation>,
    settlement: &Settlement,
) -> Result<Model, ModelError> {
    let mut model = base.fork();
    if !chunk.deck.is_empty() {
        if base.deck.is_empty() && !base.objects.is_empty() {
            return Err(ModelError::WrongDocument);
        }
        model.deck.append(&chunk.deck)?;
    } else if !base.deck.is_empty() && !chunk.objects.is_empty() {
        return Err(ModelError::WrongDocument);
    }
    model.objects = model.objects.union(chunk.objects.clone());
    model.styles = model.styles.union(chunk.styles.clone());
    model.names = model.names.union(chunk.names.clone());
    model.style_keys = model.style_keys.union(chunk.style_keys.clone());
    if model.document_language.is_none() {
        model.document_language = chunk.document_language.clone();
    }
    model.chart_rules = model.chart_rules.or(chunk.chart_rules);
    model.character_widths |= chunk.character_widths;
    model.plain_bold |= chunk.plain_bold;
    model.plain_of_office |= chunk.plain_of_office;
    if model.slicer_looks.is_none() {
        model.slicer_looks = chunk.slicer_looks.clone();
    }
    if model.timeline_looks.is_none() {
        model.timeline_looks = chunk.timeline_looks.clone();
    }
    if model.sheet_palette.is_none() {
        model.sheet_palette = chunk.sheet_palette.clone();
    }
    if model.table_styles.is_none() {
        model.table_styles = chunk.table_styles.clone();
    }
    if model.document_format.is_none() {
        model.document_format = chunk.document_format.clone();
    }
    if model.word_settings.is_none() {
        model.word_settings = chunk.word_settings.clone();
    }
    if model.theme.is_none() {
        model.theme = chunk.theme.clone();
    }
    if model.style_keys.len() != model.names.len() {
        return Err(ModelError::WrongDocument);
    }
    model.external = model.external.union(chunk.external.clone());
    if model.objects.len() - base.objects.len() != chunk.objects.len()
        || model.styles.len() - base.styles.len() != chunk.styles.len()
        || model.external.len() - base.external.len() != chunk.external.len()
    {
        return Err(ModelError::WrongDocument);
    }
    model.incoming = model.incoming.union(chunk.incoming.clone());
    model.owners = model.owners.union(chunk.owners.clone());
    model.running = model.running.union(chunk.running.clone());
    model.chart_tables = model.chart_tables.union(chunk.chart_tables.clone());
    model.comments.append(&chunk.comments)?;
    model.workbook.append(&chunk.workbook)?;
    model.slicer_gaps = model.slicer_gaps.union(chunk.slicer_gaps.clone());
    model.formula_cache = model.formula_cache.union(chunk.formula_cache.clone());
    model.stale_caches = model.stale_caches.union(chunk.stale_caches.clone());
    model.merge_diagnostics(chunk);
    model.append_unread(chunk);
    for (place, part) in chunk.guarded_parts() {
        model.record_guard(place, part.clone())?;
    }
    if !chunk.order.is_empty() {
        model.edit_order().append(chunk.order.clone());
    }
    model.settle(settlement)?;
    if !model.is_loading() {
        model.validate_revisions()?;
        if let Some(navigation) = navigation {
            model.record_slide_navigation(navigation)?;
        }
    }
    Ok(model)
}

fn refreshed(
    snapshot: &Snapshot,
    external: u64,
    content: Content,
    chunk: &Model,
    settlement: &Settlement,
) -> Result<Snapshot, ModelError> {
    let mut next = snapshot.refreshed(external, content, Some(chunk));
    if !settlement.tables.is_empty() {
        let changes = Arc::get_mut(&mut next.changes).ok_or(ModelError::InternalError)?;
        for item in &settlement.tables {
            if !changes.inserted.contains(&item.table) {
                changes.updated.insert(item.table);
            }
            changes.invalidated.insert(item.table);
        }
    }
    if !settlement.drawings.is_empty() {
        let changes = Arc::get_mut(&mut next.changes).ok_or(ModelError::InternalError)?;
        for (id, _) in &settlement.drawings {
            if !changes.inserted.contains(id) {
                changes.updated.insert(*id);
            }
        }
    }
    if !chunk.deck.is_empty() || !chunk.comments.by_id.is_empty() {
        let changes = Arc::get_mut(&mut next.changes).ok_or(ModelError::InternalError)?;
        changes.slides.extend(chunk.slides().iter().copied());
        changes
            .comments
            .extend(chunk.comments.by_id.keys().copied());
    }
    Ok(next)
}

impl Loader {
    pub fn append(&mut self, document: &Document, chunk: Model) -> Result<Snapshot, ModelError> {
        self.append_batch(document, chunk, None, &Settlement::default())
    }

    /// The source as it stands once `chunk` is added, without any edit made while loading.
    pub fn combined(&self, chunk: &Model) -> Result<Model, ModelError> {
        merged(self.baseline.model(), chunk, None, &Settlement::default())
    }

    /// Adds the last sheets together with the results that had to wait for them.
    pub fn append_settled(
        &mut self,
        document: &Document,
        chunk: Model,
        settlement: &Settlement,
    ) -> Result<Snapshot, ModelError> {
        if chunk.is_loading() {
            return Err(ModelError::InvalidLocation);
        }
        self.append_batch(document, chunk, None, settlement)
    }

    pub fn append_slides(
        &mut self,
        document: &Document,
        chunk: Model,
        navigation: &SlideNavigation,
    ) -> Result<Snapshot, ModelError> {
        if chunk.is_loading() || chunk.deck.is_empty() || self.baseline.model().deck.is_empty() {
            return Err(ModelError::InvalidLocation);
        }
        self.append_batch(document, chunk, Some(navigation), &Settlement::default())
    }

    fn append_batch(
        &mut self,
        document: &Document,
        mut chunk: Model,
        navigation: Option<&SlideNavigation>,
        settlement: &Settlement,
    ) -> Result<Snapshot, ModelError> {
        for &id in chunk.objects.keys() {
            chunk.check_cells(id)?;
        }
        chunk.join_style_keys(self.baseline.model())?;
        let mut growth = self.baseline.content.held.append(&chunk)?;
        loop {
            let (current, mut saved, saved_revision, mut undo, mut redo) = {
                let state = document.state()?;
                if state.current.version.document != self.baseline.version.document {
                    return Err(ModelError::WrongDocument);
                }
                (
                    state.current.clone(),
                    state.saved.clone(),
                    state.saved_revision,
                    history(&state.undo)?,
                    history(&state.redo)?,
                )
            };
            let external = increment(current.version.external)?;
            let mut original = self.baseline.content.clone();
            let mut live = current.content.clone();
            if !chunk.objects.is_empty()
                || !chunk.deck.is_empty()
                || !chunk.styles.is_empty()
                || !chunk.external.is_empty()
                || !chunk.issues.is_empty()
                || current.model().is_loading()
            {
                let mut roots = HashMap::<ContentId, Arc<Model>>::new();
                roots
                    .try_reserve(undo.len() + redo.len() + 3)
                    .map_err(|_| ModelError::ResourceLimit)?;
                for content in [&mut original, &mut live, &mut saved]
                    .into_iter()
                    .chain(&mut undo)
                    .chain(&mut redo)
                {
                    if let Some(model) = roots.get(&content.id) {
                        content.model = Arc::clone(model);
                    } else {
                        content.model =
                            Arc::new(merged(&content.model, &chunk, navigation, settlement)?);
                        roots.insert(content.id, Arc::clone(&content.model));
                    }
                }
            }
            let baseline = refreshed(&self.baseline, external, original, &chunk, settlement)?;
            let next = refreshed(&current, external, live, &chunk, settlement)?;
            let published = crate::tasks::commit(|| {
                let mut state = document.state()?;
                if state.current.version != current.version
                    || state.saved.id != saved.id
                    || state.saved_revision != saved_revision
                {
                    return Ok::<_, ModelError>(false);
                }
                mem::swap(&mut state.undo, &mut undo);
                mem::swap(&mut state.redo, &mut redo);
                mem::swap(&mut state.saved, &mut saved);
                if let Some(growth) = growth.take() {
                    next.content.held.extend(growth);
                }
                state.saved_external = external;
                publish(state, next);
                Ok(true)
            })?;
            if !published {
                continue;
            }
            self.baseline = baseline;
            return Ok(self.baseline.clone());
        }
    }
}
