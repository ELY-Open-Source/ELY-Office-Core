//! The clip that the documents of one session share, and the cut that waits for the host.

use crate::model::{Clip, ModelError};
use crate::{ClipNotes, Copied, Session, Unpacked};

use super::{Cause, Result};

/// Structured content of the last copy. The system clipboard holds what the host took from it.
#[derive(Default)]
pub struct Clipboard {
    last: u64,
    held: Option<Held>,
}

struct Held {
    number: u64,
    clip: Clip,
    notes: ClipNotes,
    /// Where the content came from while its cut is open.
    cut: Option<Copied>,
}

/// What the host can offer to other applications.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CopyReport {
    /// Names the clip in later commands and queries, until the next copy.
    pub clip: u64,
    pub pictures: usize,
    /// The source is encrypted, so the content belongs in no history and no other device.
    pub confidential: bool,
    /// Tracked changes in the copied text that no paste brings along. Removed text is missing, and
    /// inserted or formatted text arrives as if it had been accepted.
    pub lost_changes: u32,
}

impl Clipboard {
    pub(super) fn hold(
        &mut self,
        session: &Session<'_>,
        copied: Copied,
        cut: bool,
    ) -> Result<CopyReport> {
        let (clip, source) = (copied.clip().clone(), copied.version().document);
        // A document without a file has no package and no encryption.
        let notes = ClipNotes {
            confidential: matches!(session.encryption(source), Ok(Some(_))),
            lost_changes: u32::try_from(clip.tracked_changes()?).unwrap_or(u32::MAX),
        };
        self.keep(session, clip, notes, cut.then_some(copied))
    }

    /// Takes the content that another process copied.
    pub(super) fn receive(&mut self, session: &Session<'_>, data: &[u8]) -> Result<CopyReport> {
        let Unpacked { clip, notes } = Session::unpack_clip(data)?;
        self.keep(session, clip, notes, None)
    }

    fn keep(
        &mut self,
        session: &Session<'_>,
        clip: Clip,
        notes: ClipNotes,
        cut: Option<Copied>,
    ) -> Result<CopyReport> {
        let number = self.last.checked_add(1).ok_or(ModelError::ResourceLimit)?;
        let pictures = session.clip_pictures(&clip)?.len();
        self.last = number;
        self.held = Some(Held {
            number,
            clip,
            notes,
            cut,
        });
        Ok(CopyReport {
            clip: number,
            pictures,
            confidential: notes.confidential,
            lost_changes: notes.lost_changes,
        })
    }

    pub(super) fn package(&self, session: &Session<'_>, number: u64) -> Result<Vec<u8>> {
        let held = self.held(number)?;
        Ok(session.pack_clip(&held.clip, held.notes)?)
    }

    pub(super) fn lost_changes(&self, number: u64) -> Result<u32> {
        Ok(self.held(number)?.notes.lost_changes)
    }

    fn held(&self, number: u64) -> Result<&Held> {
        let held = self.held.as_ref().filter(|held| held.number == number);
        Ok(held.ok_or(Cause::MissingClip)?)
    }

    pub(super) fn clip(&self, number: u64) -> Result<&Clip> {
        Ok(&self.held(number)?.clip)
    }

    /// The content of an open cut.
    pub(super) fn cut(&self, number: u64) -> Result<&Copied> {
        Ok(self.held(number)?.cut.as_ref().ok_or(Cause::MissingClip)?)
    }

    /// Ends a cut, whose clip can still be pasted.
    pub(super) fn settle(&mut self, number: u64) -> Result<()> {
        self.cut(number)?;
        if let Some(held) = &mut self.held {
            held.cut = None;
        }
        Ok(())
    }
}
