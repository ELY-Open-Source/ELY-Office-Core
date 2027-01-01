use std::collections::HashMap;
use std::mem;
use std::sync::Arc;

use super::{Content, ContentId, Document, Snapshot, increment, publish};
use crate::{Model, ModelError, SlideNavigation};

pub struct Loader {
    baseline: Snapshot,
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
    model.comments.append(&chunk.comments)?;
    model.workbook.append(&chunk.workbook)?;
    model.formula_cache = model.formula_cache.union(chunk.formula_cache.clone());
    model.stale_caches = model.stale_caches.union(chunk.stale_caches.clone());
    model.merge_diagnostics(chunk);
    if !chunk.order.is_empty() {
        model.edit_order().append(chunk.order.clone());
    }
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
) -> Result<Snapshot, ModelError> {
    let mut next = snapshot.refreshed(external, content, Some(chunk));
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
        self.append_batch(document, chunk, None)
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
        self.append_batch(document, chunk, Some(navigation))
    }

    fn append_batch(
        &mut self,
        document: &Document,
        mut chunk: Model,
        navigation: Option<&SlideNavigation>,
    ) -> Result<Snapshot, ModelError> {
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
                        content.model = Arc::new(merged(&content.model, &chunk, navigation)?);
                        roots.insert(content.id, Arc::clone(&content.model));
                    }
                }
            }
            let baseline = refreshed(&self.baseline, external, original, &chunk)?;
            let next = refreshed(&current, external, live, &chunk)?;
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
