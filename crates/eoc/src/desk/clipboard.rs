//! The clip that the documents of one session share, and the cut that waits for the host.

use crate::model::{Clip, ModelError};
use crate::{Copied, Session};

use super::{Cause, Result};

/// Structured content of the last copy. The system clipboard holds what the host took from it.
#[derive(Default)]
pub struct Clipboard {
    last: u64,
    held: Option<Held>,
}

struct Held {
    number: u64,
    copied: Copied,
    cut: bool,
}

/// What the host can offer to other applications.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CopyReport {
    /// Names the clip in later commands and queries, until the next copy.
    pub clip: u64,
    pub pictures: usize,
}

impl Clipboard {
    pub(super) fn hold(
        &mut self,
        session: &Session<'_>,
        copied: Copied,
        cut: bool,
    ) -> Result<CopyReport> {
        let number = self.last.checked_add(1).ok_or(ModelError::ResourceLimit)?;
        let pictures = session.clip_pictures(copied.clip())?.len();
        self.last = number;
        self.held = Some(Held {
            number,
            copied,
            cut,
        });
        Ok(CopyReport {
            clip: number,
            pictures,
        })
    }

    fn held(&self, number: u64) -> Result<&Held> {
        let held = self.held.as_ref().filter(|held| held.number == number);
        Ok(held.ok_or(Cause::MissingClip)?)
    }

    pub(super) fn clip(&self, number: u64) -> Result<&Clip> {
        Ok(self.held(number)?.copied.clip())
    }

    /// The content of an open cut.
    pub(super) fn cut(&self, number: u64) -> Result<&Copied> {
        let held = self.held(number)?;
        Ok(held.cut.then_some(&held.copied).ok_or(Cause::MissingClip)?)
    }

    /// Ends a cut, whose clip can still be pasted.
    pub(super) fn settle(&mut self, number: u64) -> Result<()> {
        self.cut(number)?;
        if let Some(held) = &mut self.held {
            held.cut = false;
        }
        Ok(())
    }
}
