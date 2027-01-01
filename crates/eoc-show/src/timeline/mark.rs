use super::{Error, Result, Timeline};

/// The progress of one step, as in `Group`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Step {
    pub at_ms: Option<u64>,
    pub seek_ms: Option<u64>,
    pub click: Option<(u64, Option<usize>)>,
    pub completed: bool,
}

/// Which steps have started or finished, without the page they belong to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Mark {
    pub time: u64,
    pub steps: Vec<Step>,
    /// How often each media call was made, by the place of its effect.
    pub fired: Vec<u64>,
}

impl Mark {
    fn fits(&self, timeline: &Timeline) -> bool {
        self.steps.len() == timeline.groups.len()
            && self.fired.len() == timeline.items.len()
            && self
                .fired
                .iter()
                .zip(&timeline.cues)
                .all(|(&count, cue)| count == 0 || self.steps[cue.group].at_ms.is_some())
            && self.steps.iter().all(|step| {
                let Some(at) = step.at_ms else {
                    return step.seek_ms.is_none() && step.click.is_none() && !step.completed;
                };
                let within = |ms: u64| (at..=self.time).contains(&ms);
                within(at)
                    && step.seek_ms.is_none_or(within)
                    && step.click.is_none_or(|(ms, next)| {
                        within(ms)
                            && next.is_none_or(|next| {
                                self.steps.get(next).is_some_and(|n| n.at_ms == Some(ms))
                            })
                    })
            })
    }
}

impl Timeline {
    pub(crate) fn mark(&self) -> Mark {
        Mark {
            time: self.time,
            fired: self.fired.clone(),
            steps: self
                .groups
                .iter()
                .map(|group| Step {
                    at_ms: group.at_ms,
                    seek_ms: group.seek_ms,
                    click: group.click,
                    completed: group.completed,
                })
                .collect(),
        }
    }

    /// Sets the visible state directly. No trigger runs again.
    pub(crate) fn recall(&mut self, mark: &Mark) -> Result<()> {
        if !mark.fits(self) {
            return Err(Error::InvalidTime);
        }
        for (group, step) in self.groups.iter_mut().zip(&mark.steps) {
            group.at_ms = step.at_ms;
            group.seek_ms = step.seek_ms;
            group.click = step.click;
            group.completed = step.completed;
        }
        self.time = mark.time;
        self.fired.clone_from(&mark.fired);
        Ok(())
    }
}
