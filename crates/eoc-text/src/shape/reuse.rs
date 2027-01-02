//! Results that depend on the registered faces and the style, never on the text.
use std::collections::HashMap;
use std::sync::Arc;

use eoc_model::memory::{Category, Charge};
use rustybuzz::{Face, ShapePlan};
use skrifa::outline::HintingInstance;

use super::{Key, Metrics, Setup};
use crate::{FontId, FontStyle, Fonts, LayoutError};

/// Faces from best to worst, each with the position of the requested family it matched.
pub(crate) type Candidates = Arc<[(FontId, Option<usize>)]>;

const RANKINGS: usize = 64;
const PLANS: usize = 64;
const METRICS: usize = 256;
const HINTERS: usize = 32;
// A plan owns its lookup and feature tables. Fonts with many lookups stay below this.
const PLAN_BYTES: usize = 16 * 1024;
pub(super) const METRICS_BYTES: usize = 256;
// The storage, functions and values that the font program of a large font fills.
const HINTER_BYTES: usize = 64 * 1024;

const WIDTHS: usize = 16 * 1024;
const WIDTH_BYTES: usize = 32;

/// The prepared font program of a face at one size, or None for a face without a working one.
pub(crate) type Hinter = Option<Arc<HintingInstance>>;

#[derive(Default)]
pub(crate) struct Reused {
    rankings: HashMap<(FontStyle, bool), HashMap<Vec<String>, Candidates>>,
    ranked: usize,
    plans: HashMap<Setup, Arc<ShapePlan>>,
    metrics: HashMap<Key, Metrics>,
    hinters: HashMap<(FontId, u32), Hinter>,
    widths: HashMap<(FontId, u32, u16), u32>,
    charge: Charge,
}

impl Reused {
    pub(super) fn metrics(&self, key: &Key) -> Option<Metrics> {
        self.metrics.get(key).copied()
    }

    pub(super) fn keep_metrics(&mut self, key: Key, metrics: Metrics) {
        self.metrics.insert(key, metrics);
    }

    #[cfg(test)]
    pub(super) fn plan_count(&self) -> usize {
        self.plans.len()
    }

    fn full(&self) -> bool {
        self.ranked >= RANKINGS
            || self.plans.len() >= PLANS
            || self.metrics.len() >= METRICS
            || self.hinters.len() >= HINTERS
            || self.widths.len() >= WIDTHS
    }
}

impl Fonts {
    /// Forget everything derived from the set of registered faces and aliases.
    pub(crate) fn faces_changed(&mut self) {
        self.cache.lock().reused = Reused::default();
    }

    /// Under memory pressure the caller keeps its result and nothing is stored.
    pub(super) fn keep(&self, bytes: usize, store: impl FnOnce(&mut Reused)) {
        let charge = match self.scope() {
            Some(scope) => scope.optional(Category::Fonts, bytes as u64),
            None => Some(Charge::default()),
        };
        let Some(charge) = charge else { return };
        let mut cache = self.cache.lock();
        if cache.reused.full() {
            cache.reused = Reused::default();
        }
        cache.reused.charge.merge(charge);
        store(&mut cache.reused);
    }

    /// The width of a glyph on a printer, in its units and for a type size in them.
    pub(crate) fn known_width(&self, id: FontId, em: u32, glyph: u16) -> Option<u32> {
        let cache = self.cache.lock();
        cache.reused.widths.get(&(id, em, glyph)).copied()
    }

    pub(crate) fn keep_width(&self, id: FontId, em: u32, glyph: u16, width: u32) {
        self.keep(WIDTH_BYTES, |reused| {
            reused.widths.insert((id, em, glyph), width);
        });
    }

    pub(crate) fn known_hinter(&self, id: FontId, em: u32) -> Option<Hinter> {
        self.cache.lock().reused.hinters.get(&(id, em)).cloned()
    }

    pub(crate) fn keep_hinter(&self, id: FontId, em: u32, hinter: Hinter) {
        self.keep(HINTER_BYTES, |reused| {
            reused.hinters.insert((id, em), hinter);
        });
    }

    /// `drawing` as in `TextStyle`.
    pub(crate) fn ranked(
        &self,
        families: &[String],
        style: FontStyle,
        drawing: bool,
    ) -> Candidates {
        if let Some(known) = self
            .cache
            .lock()
            .reused
            .rankings
            .get(&(style, drawing))
            .and_then(|by_family| by_family.get(families))
        {
            return known.clone();
        }
        let ranking: Candidates = self.rank(families, style, drawing).into();
        self.keep(size_of_val(&*ranking), |reused| {
            let known = reused.rankings.entry((style, drawing)).or_default();
            if known.insert(families.to_vec(), ranking.clone()).is_none() {
                reused.ranked += 1;
            }
        });
        ranking
    }

    pub(super) fn plan(
        &self,
        setup: &Setup,
        face: &Face<'_>,
    ) -> Result<Arc<ShapePlan>, LayoutError> {
        if let Some(known) = self.cache.lock().reused.plans.get(setup) {
            return Ok(known.clone());
        }
        let plan = Arc::new(ShapePlan::new(
            face,
            setup.direction,
            Some(setup.script()?),
            Some(&setup.language),
            &setup.features(face),
        ));
        self.keep(PLAN_BYTES, |reused| {
            reused.plans.insert(setup.clone(), plan.clone());
        });
        Ok(plan)
    }
}
