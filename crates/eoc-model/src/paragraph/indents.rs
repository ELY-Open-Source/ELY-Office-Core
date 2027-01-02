//! Indents counted in characters, as Chinese and Japanese documents state them.
//! Measured in Word 16.0.20625 with 80 variants in modes 12 and 15.
use std::num::NonZeroU32;

use crate::{
    DocumentGrid, EditTarget, Format, GridKind, Model, ModelError, ObjectId, ParagraphFlow,
};

/// Indents in hundredths of a character. Zero and absent counts leave the distance in twips in force.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CharacterIndents {
    pub start: Option<i32>,
    pub end: Option<i32>,
    /// A hanging indent is negative.
    pub first_line: Option<i32>,
}

impl CharacterIndents {
    pub(crate) fn inherit(&mut self, parent: &Self) {
        self.start = self.start.or(parent.start);
        self.end = self.end.or(parent.end);
        self.first_line = self.first_line.or(parent.first_line);
    }
}

/// Word stores 4096ths of a point, so that `count` hundredths of a character have this many twips.
fn twips(count: i32, unit: i64) -> Result<i32, ModelError> {
    let value = i128::from(count) * i128::from(unit);
    let scale = 500 * 4096;
    i32::try_from((value + value.signum() * scale / 2) / scale)
        .map_err(|_| ModelError::ResourceLimit)
}

impl Model {
    /// Replaces counts of characters by the distances that Word gives them on this grid.
    ///
    /// The first line counts in the size of its first character, the sides in that of normal text.
    pub fn measure_indents(
        &self,
        id: ObjectId,
        grid: Option<&DocumentGrid>,
        flow: &mut ParagraphFlow,
    ) -> Result<(), ModelError> {
        self.measure(grid, flow, || self.first_format(id))
    }

    /// The same for a paragraph of a note whose first character has this format.
    pub fn measure_note_indents(
        &self,
        first: &Format,
        grid: Option<&DocumentGrid>,
        flow: &mut ParagraphFlow,
    ) -> Result<(), ModelError> {
        self.measure(grid, flow, || Ok(first.clone()))
    }

    fn measure(
        &self,
        grid: Option<&DocumentGrid>,
        flow: &mut ParagraphFlow,
        first_format: impl FnOnce() -> Result<Format, ModelError>,
    ) -> Result<(), ModelError> {
        let counts = std::mem::take(&mut flow.character_indents);
        let stated = |count: Option<i32>| count.filter(|&count| count != 0);
        let (start, end) = (stated(counts.start), stated(counts.end));
        let first = stated(counts.first_line);
        if start.is_none() && end.is_none() && first.is_none() {
            return Ok(());
        }
        let extra = grid
            .filter(|grid| {
                matches!(
                    grid.kind,
                    Some(GridKind::LinesAndChars | GridKind::SnapToChars)
                )
            })
            .and_then(|grid| grid.char_space)
            .map_or(0, i64::from);
        let size = |format: &Format| {
            let size = format.font_size_hundredths_pt.map_or(1000, NonZeroU32::get);
            i64::from(size)
        };
        if let Some(count) = first {
            let format = first_format()?;
            let width = i64::from(format.width_percent.unwrap_or(100));
            let spacing = i64::from(format.spacing.unwrap_or(0)) * 5;
            let unit = (size(&format) * width / 100 + spacing) * 4096 + extra * 100;
            flow.first_line = Some(twips(count, unit)?);
            // Without a count of its own the side takes nothing but the hanging part.
            if count < 0 {
                flow.start = Some(0);
            }
        }
        let normal = match self.normal_style() {
            Some(style) => self.resolve_style(style)?,
            None => self.default_text_format(),
        };
        let unit = size(&normal) * 4096 + extra * 100;
        if let Some(count) = start {
            flow.start = Some(twips(count, unit)?);
        }
        if start.is_some() || first.is_some_and(|count| count < 0) {
            // The count leads to the first line, and the hanging part comes on top of it.
            let level = flow.numbering.as_ref();
            let level = level.and_then(|n| n.levels[usize::from(n.level)].first_line);
            let hanging = flow.first_line.or(level).unwrap_or(0).min(0);
            flow.start = flow.start.map(|start| start.saturating_sub(hanging));
        }
        if let Some(count) = end {
            flow.end = Some(twips(count, unit)?);
        }
        Ok(())
    }

    fn first_format(&self, id: ObjectId) -> Result<Format, ModelError> {
        let formats = self.layout_formats(EditTarget::Object(id))?;
        match formats.into_iter().next() {
            Some(run) if run.bytes.start == 0 => Ok(run.format),
            _ => self.block_format(id),
        }
    }
}

impl ParagraphFlow {
    /// A distance changed in twips takes the place of a count, also of an inherited one.
    pub(crate) fn settle_indents(&mut self, old: &Self, inherited: &Self) {
        let sides =
            self.start != old.start && self.character_indents.start == old.character_indents.start;
        let first = self.first_line != old.first_line
            && self.character_indents.first_line == old.character_indents.first_line;
        let end = self.end != old.end && self.character_indents.end == old.character_indents.end;
        let over = |parent: Option<i32>| parent.filter(|&count| count != 0).map(|_| 0);
        if sides {
            self.character_indents.start = over(inherited.character_indents.start);
        }
        let hanging = self
            .character_indents
            .first_line
            .or(inherited.character_indents.first_line);
        if first || sides && hanging.is_some_and(|count| count < 0) {
            self.character_indents.first_line = over(inherited.character_indents.first_line);
        }
        if end {
            self.character_indents.end = over(inherited.character_indents.end);
        }
    }
}
