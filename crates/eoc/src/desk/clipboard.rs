//! The clip that the documents of one session share, and the cut that waits for the host.

use std::ops::Range;

use eoc_io::clipboard::{Imported, write_html, write_rtf};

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
    /// Places where a fragment of another program said more than the clip can hold.
    pub left_out: usize,
}

/// A clip as HTML. CF_HTML puts its header before the text and counts from its own start.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClipHtml {
    pub text: String,
    /// The bytes of the text that hold the content itself.
    pub fragment: Range<usize>,
    /// Places that HTML cannot express.
    pub left_out: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClipRtf {
    pub data: Vec<u8>,
    /// Places that RTF cannot express.
    pub left_out: usize,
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
            lost_rules: 0,
        };
        self.keep(session, clip, notes, cut.then_some(copied))
    }

    /// Takes the content that another process copied.
    pub(super) fn receive(&mut self, session: &Session<'_>, data: &[u8]) -> Result<CopyReport> {
        let Unpacked { clip, notes } = Session::unpack_clip(data)?;
        self.keep(session, clip, notes, None)
    }

    /// Takes what another program copied. Nothing is held if it shows nothing.
    pub(super) fn import(
        &mut self,
        session: &Session<'_>,
        found: Option<Imported>,
    ) -> Result<Option<CopyReport>> {
        let Some(Imported { clip, differences }) = found else {
            return Ok(None);
        };
        let report = self.keep(session, clip, ClipNotes::default(), None)?;
        Ok(Some(CopyReport {
            left_out: differences.len(),
            ..report
        }))
    }

    pub(super) fn html(&self, number: u64) -> Result<ClipHtml> {
        let html = write_html(self.clip(number)?)?;
        Ok(ClipHtml {
            text: html.text,
            fragment: html.fragment,
            left_out: html.differences.len(),
        })
    }

    pub(super) fn rtf(&self, number: u64) -> Result<ClipRtf> {
        let rtf = write_rtf(self.clip(number)?)?;
        Ok(ClipRtf {
            data: rtf.bytes,
            left_out: rtf.differences.len(),
        })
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
            left_out: 0,
        })
    }

    pub(super) fn package(&self, session: &Session<'_>, number: u64) -> Result<Vec<u8>> {
        let held = self.held(number)?;
        Ok(session.pack_clip(&held.clip, held.notes)?)
    }

    pub(super) fn notes(&self, number: u64) -> Result<ClipNotes> {
        Ok(self.held(number)?.notes)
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
