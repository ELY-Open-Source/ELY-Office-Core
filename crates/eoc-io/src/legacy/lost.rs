//! Tells the model what an importer of text documents passes over, so that no output hides it.

use std::ops::Range;

use eoc_model::{
    DiagnosticKind, EMU_PER_PT, Location, Model, ObjectId, UnreadContent, UnreadKind, UnreadPlace,
};

use crate::Result;

/// Text that would be missing from the pages. Without an object its place in the text is unknown.
pub(super) fn text(
    model: &mut Model,
    part: &str,
    bytes: Range<usize>,
    kind: UnreadKind,
    object: Option<ObjectId>,
) -> Result<()> {
    Ok(model.record_unread(UnreadContent {
        kind,
        place: object.map_or(UnreadPlace::After(None), UnreadPlace::Inside),
        part: part.into(),
        bytes,
        size: [0, if object.is_none() { 15 * EMU_PER_PT } else { 0 }],
        flows: false,
    })?)
}

/// Comments, drawings and the form of tables. The text on the pages is complete without them.
pub(super) fn form(model: &mut Model, part: &str, bytes: Range<usize>) -> Result<()> {
    Ok(model.report(
        DiagnosticKind::UnknownLayoutOption,
        Location::Source {
            part: part.into(),
            bytes,
            object: None,
        },
    )?)
}
