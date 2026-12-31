use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use eoc_model::memory::{Category, Priority, Reclaim, Scope, Shared, Stage, current};

use crate::shape::Cache;
use crate::{Fonts, LayoutError};

#[derive(Default)]
pub(crate) struct Store(Mutex<Cache>);

impl Store {
    pub fn lock(&self) -> MutexGuard<'_, Cache> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Reclaim for Store {
    fn reclaim(self: Arc<Self>) {
        let cache = std::mem::take(&mut *self.lock());
        drop(cache);
    }
}

pub(crate) type FontData = (Arc<[u8]>, Option<Shared>);

impl Fonts {
    /// Charge this font set to a document. Otherwise the scope of its first use pays.
    pub fn set_scope(&self, scope: &Scope) {
        if self
            .home
            .set(scope.for_document().with_priority(Priority::Ordinary))
            .is_ok()
        {
            // Earlier entries were never charged.
            let store = Arc::clone(&self.cache);
            store.clone().reclaim();
            let target: Arc<dyn Reclaim> = store;
            scope.on_pressure(Stage::RebuildableCaches, Arc::downgrade(&target));
        }
    }

    pub(crate) fn scope(&self) -> Option<&Scope> {
        if self.home.get().is_none() {
            self.set_scope(&current()?);
        }
        self.home.get()
    }
}

/// Font sets that load the same file share one copy of its bytes.
pub(crate) fn hold(
    scope: Option<&Scope>,
    digest: [u8; 32],
    data: Arc<[u8]>,
) -> Result<FontData, LayoutError> {
    let Some(scope) = scope else {
        return Ok((data, None));
    };
    let (data, shared) = scope.intern(Category::Fonts, digest, data)?;
    Ok((data, Some(shared)))
}

pub(crate) fn held(scope: Option<&Scope>, digest: [u8; 32]) -> Option<FontData> {
    let (data, shared) = scope?.interned(digest)?;
    Some((data, Some(shared)))
}
