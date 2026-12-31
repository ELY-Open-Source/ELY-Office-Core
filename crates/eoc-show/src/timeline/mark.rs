use super::{Error, Result, Timeline};

/// Which groups have started or finished, without the page they belong to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Mark {
    pub time: u64,
    pub groups: Vec<(Option<u64>, bool)>,
}

impl Timeline {
    pub(crate) fn mark(&self) -> Mark {
        Mark {
            time: self.time,
            groups: self.groups.iter().map(|g| (g.at_ms, g.completed)).collect(),
        }
    }

    /// Sets the visible state directly. No trigger runs again.
    pub(crate) fn recall(&mut self, mark: &Mark) -> Result<()> {
        if mark.groups.len() != self.groups.len()
            || mark
                .groups
                .iter()
                .any(|&(at, completed)| at.map_or(completed, |at| at > mark.time))
        {
            return Err(Error::InvalidTime);
        }
        for (group, &(at_ms, completed)) in self.groups.iter_mut().zip(&mark.groups) {
            group.at_ms = at_ms;
            group.completed = completed;
        }
        self.time = mark.time;
        Ok(())
    }
}
