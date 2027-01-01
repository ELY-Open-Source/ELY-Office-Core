use std::collections::BTreeSet;

use super::{Result, SlideLoss, SlideLossKind, effects::Steps, lines};
use crate::{
    AnimationStart, Drawing, EditTarget, Model, ModelError, Object, ObjectId, Shape,
    SlideSelection, Transaction,
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlideSplit {
    /// Former members in layer order, with their identifiers unchanged.
    pub objects: Vec<ObjectId>,
    pub losses: Vec<SlideLoss>,
}

impl Model {
    fn release_groups(&mut self, selected: &SlideSelection) -> Result<Vec<SlideLoss>> {
        let slide = selected.slide();
        let groups: BTreeSet<_> = selected.objects().iter().copied().collect();
        let mut losses = Vec::new();
        let mut lose = |object, kind| {
            losses.push(SlideLoss {
                slide,
                object: Some(object),
                kind,
            });
        };
        for &group in &groups {
            let Object::Drawing(Drawing {
                shape: Shape::Group(members),
                ..
            }) = self.object(group)?
            else {
                return Err(ModelError::InvalidLocation);
            };
            let members = members.clone();
            let (link, action) = {
                let entry = self.entry(group)?;
                (entry.slide_link, entry.show_action.as_deref().cloned())
            };
            if link.is_some() || action.is_some() {
                for member in members {
                    let entry = self.entry(member)?;
                    if entry.slide_link.is_some() || entry.show_action.is_some() {
                        continue;
                    }
                    if link.is_some() {
                        self.set_slide_link(member, link)?;
                    } else {
                        self.set_show_action(member, action.clone())?;
                    }
                }
                self.set_slide_link(group, None)?;
                self.set_show_action(group, None)?;
            }
            let attached: Vec<_> = self.dependents(group)?.collect();
            for line in attached {
                let Object::Drawing(Drawing {
                    shape: Shape::Connector { start, end },
                    ..
                }) = *self.object(line)?
                else {
                    return Err(ModelError::ObjectInUse {
                        target: group,
                        source: line,
                    });
                };
                self.check_edit_target(EditTarget::Object(line))?;
                let mut entry = self.entry(line)?.clone();
                lines::release(self, line, &mut entry)?;
                for target in [start, end] {
                    self.incoming.remove(&(target, line));
                }
                self.objects.insert(line, entry);
                lose(line, SlideLossKind::ConnectorStart(start));
                lose(line, SlideLossKind::ConnectorEnd(end));
            }
        }
        let effects = self.slide_animations(slide)?;
        let mut kept = Vec::with_capacity(effects.len());
        let mut steps = Steps::new(true);
        for effect in effects {
            steps.enter(self, effect)?;
            let trigger = match &effect.start {
                AnimationStart::Object(id) | AnimationStart::Bookmark { media: id, .. } => {
                    groups.contains(id).then_some(*id)
                }
                _ => None,
            };
            if groups.contains(&effect.target) {
                lose(effect.target, SlideLossKind::AnimationTarget(effect.target));
                steps.skip();
                continue;
            }
            if let Some(id) = trigger {
                lose(effect.target, SlideLossKind::AnimationTrigger(id));
                steps.skip();
                continue;
            }
            let mut effect = effect.clone();
            let moved = steps.keep(&mut effect, |head| match head {
                AnimationStart::Object(id) if groups.contains(id) => None,
                head => Some(head.clone()),
            });
            if moved {
                lose(effect.target, SlideLossKind::AnimationSequence);
            }
            kept.push(effect);
        }
        if kept.len() != effects.len() {
            self.set_slide_animations(slide, kept)?;
        }
        Ok(losses)
    }
}

impl Transaction<'_> {
    /// Ungroups objects. Links pass to the members, other references to the groups are reported.
    pub fn split_groups(&mut self, selected: &SlideSelection) -> Result<SlideSplit> {
        let original = self.0.fork();
        let losses = self.0.release_groups(selected).inspect_err(|_| {
            *self.0 = original.fork();
        })?;
        match self.0.dissolve_groups(selected) {
            Ok(objects) => Ok(SlideSplit { objects, losses }),
            Err(error) => {
                *self.0 = original;
                Err(error)
            }
        }
    }
}
