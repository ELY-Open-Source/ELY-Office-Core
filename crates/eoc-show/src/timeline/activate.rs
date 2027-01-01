use eoc_model::{AnimationStart, ObjectId, ShowAction, SlideId};

use super::{Result, Timeline, Trigger};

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
    /// Triggers start here, also those of a clip, whose control comes on top of them.
    /// The caller plays the media or follows the link or action.
    /// None leaves the input to a plain advance.
    pub fn activate(&mut self, id: ObjectId, at_ms: u64) -> Result<Option<(ObjectId, Action)>> {
        let model = self.source.model();
        let frame = self.sample(at_ms)?;
        let mut chain = vec![id];
        while let Some(owner) = model.group_parent(chain[chain.len() - 1])? {
            chain.push(owner);
        }
        for &id in &chain {
            if !model.slide_object_visible(id)? || !frame.shows(id) {
                return Ok(None);
            }
        }
        let mut media = None;
        for &id in &chain {
            if media.is_none() && model.slide_media(id)?.is_some() {
                media = Some(id);
            }
        }
        for &id in chain.iter().filter(|_| media.is_none()) {
            if let Some(slide) = model.slide_link(id)? {
                return Ok(Some((id, Action::Link(slide))));
            }
            if let Some(action) = model.show_action(id)? {
                return Ok(Some((id, Action::Perform(action.clone()))));
            }
        }
        let items = &self.items;
        let source = chain.into_iter().find(|&id| {
            self.groups
                .iter()
                .any(|group| items[group.first].start == AnimationStart::Object(id))
        });
        // A sequence that controls the clip itself replaces its usual control.
        let media = media.filter(|&clip| !source.is_some_and(|id| self.governs(id, clip)));
        if let Some(id) = source {
            self.trigger(Trigger::Object(id), at_ms)?;
        }
        Ok(media
            .map(|id| (id, Action::Media))
            .or(source.map(|id| (id, Action::Trigger))))
    }
}
