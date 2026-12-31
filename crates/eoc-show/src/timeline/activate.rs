use eoc_model::{AnimationStart, ObjectId, ShowAction, SlideId};

use super::{Part, Result, Timeline, Trigger};

/// What activating an object does, before any plain advance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Media,
    Link(SlideId),
    Perform(ShowAction),
    Trigger,
}

impl Timeline {
    /// Resolves a click on an object: a media control, then a link or action, then its triggers.
    /// Enclosing groups are asked after the object itself.
    ///
    /// Triggers start here. The caller plays the media or follows the link or action.
    /// None leaves the input to a plain advance.
    pub fn activate(&mut self, id: ObjectId, at_ms: u64) -> Result<Option<(ObjectId, Action)>> {
        let model = self.source.model();
        let layers = self.sample(at_ms)?.layers;
        let mut chain = vec![id];
        while let Some(owner) = model.group_parent(chain[chain.len() - 1])? {
            chain.push(owner);
        }
        for &id in &chain {
            let pose = layers.get(&(id, Part::Object));
            if !model.slide_object_visible(id)?
                || pose.is_some_and(|p| !p.visible || p.opacity <= 0. || p.scale <= 0.)
            {
                return Ok(None);
            }
        }
        for &id in &chain {
            if model.slide_media(id)?.is_some() {
                return Ok(Some((id, Action::Media)));
            }
        }
        for &id in &chain {
            if let Some(slide) = model.slide_link(id)? {
                return Ok(Some((id, Action::Link(slide))));
            }
            if let Some(action) = model.show_action(id)? {
                return Ok(Some((id, Action::Perform(action.clone()))));
            }
        }
        let items = model.slide_animations(self.slide)?;
        let source = chain.into_iter().find(|&id| {
            self.groups
                .iter()
                .any(|group| items[group.first].start == AnimationStart::Object(id))
        });
        if let Some(id) = source {
            self.trigger(Trigger::Object(id), at_ms)?;
        }
        Ok(source.map(|id| (id, Action::Trigger)))
    }

    /// Starts an effect at the moment its cause happened, but never before the last event.
    pub(crate) fn trigger_past(
        &mut self,
        event: Trigger<'_>,
        now_ms: u64,
        ago_ms: u64,
    ) -> Result<bool> {
        self.trigger(event, now_ms.saturating_sub(ago_ms).max(self.time))
    }
}
