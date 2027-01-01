use eoc_model::{MediaCall, ObjectId, SlideId};

/// What a page turn or the time tree of a page asks of the media tracks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaCue {
    Turn {
        page: Option<SlideId>,
        reverse: bool,
    },
    Call {
        object: ObjectId,
        call: MediaCall,
        /// The clip returns to its first picture when it ends.
        rewind: bool,
        /// Show time since the call was due.
        ago_ms: u64,
    },
}
