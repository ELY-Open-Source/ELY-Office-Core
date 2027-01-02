//! ISO/IEC 29500-1 §17.11. Counters advance only once a reference line has been placed.
mod area;
pub(super) mod marks;
mod text;

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    EndnotePosition, FootnotePosition, Model, Note, NoteSettings, ObjectId, ReferenceKind,
};
use eoc_text::LineBox;

use super::{Pager, PaginationError, Result, runs::Content};
use area::Area;
use text::Task;

#[derive(PartialEq)]
pub(super) struct Anchor {
    pub index: usize,
    pub at: usize,
    pub display: Range<usize>,
    /// The font of a note number, which its own script decides and not the text before it.
    pub family: Option<String>,
}

#[derive(Clone, PartialEq)]
struct Entry {
    object: ObjectId,
    index: usize,
    label: Arc<str>,
    body: Arc<str>,
}

/// A reference in a table line that has been drawn.
pub(super) struct CellNote {
    pub object: ObjectId,
    pub index: usize,
    pub label: Arc<str>,
    /// Lower edge of the line on its page.
    pub bottom: i64,
}

/// Notes of one line by the place where they are printed.
#[derive(Default)]
struct Sorted {
    page: VecDeque<Task>,
    section: Vec<Entry>,
    document: Vec<Entry>,
}

#[derive(Clone, Default, PartialEq)]
pub(super) struct Notes {
    counters: marks::Counters,
    suppress_endnotes: Option<bool>,
    section: Vec<Entry>,
    document: Vec<Entry>,
    area: Option<Area>,
    pending: VecDeque<Task>,
    has_footnotes: bool,
    previous_bottom: i64,
    continuing: bool,
}

impl Notes {
    pub(super) fn reserved(&self) -> i64 {
        self.area.as_ref().map_or(0, |area| area.reserved)
    }

    pub(super) fn holds_text(&self) -> bool {
        self.area.as_ref().is_some_and(Area::holds_text)
    }

    pub(super) fn has_footnotes(&self) -> bool {
        self.has_footnotes
    }
}

fn note(model: &Model, object: ObjectId, index: usize) -> Result<(&Note, bool)> {
    let reference = model
        .paragraph_properties(object)?
        .references
        .get(index)
        .ok_or(PaginationError::InvalidGeometry)?;
    match &reference.kind {
        ReferenceKind::Footnote(note) => Ok((note, true)),
        ReferenceKind::Endnote(note) => Ok((note, false)),
        _ => Err(PaginationError::InvalidGeometry),
    }
}

impl Pager<'_> {
    fn note_settings(&self) -> NoteSettings {
        let document = self.model.word_settings().notes;
        if self.model.has_word_settings() {
            self.section.notes.in_word(document)
        } else {
            self.section.notes.inherit(document)
        }
    }

    /// Whether a line refers to a note that stands on its page.
    pub(super) fn cites_footnote(&self, content: &Content, line: &LineBox) -> bool {
        let position = self.note_settings().footnote_position;
        let here = matches!(
            position.unwrap_or_default(),
            FootnotePosition::PageBottom | FootnotePosition::BeneathText
        );
        let mut marks = content.note_marks.iter();
        here && marks.any(|mark| {
            line.bytes.contains(&mark.display.start)
                && note(self.model, content.object, mark.index).is_ok_and(|(_, foot)| foot)
        })
    }

    pub(super) fn reserve_notes(
        &mut self,
        content: &Content,
        line: &LineBox,
        bottom: i64,
    ) -> Result<bool> {
        let first = content
            .note_marks
            .partition_point(|mark| mark.display.start < line.bytes.start);
        let Some(mark) = content.note_marks.get(first) else {
            return Ok(true);
        };
        if mark.display.start >= line.bytes.end {
            return Ok(true);
        }
        let settings = self.note_settings();
        let mut counters = self.notes.counters;
        let mut sorted = Sorted::default();
        for mark in content.note_marks[first..]
            .iter()
            .take_while(|m| m.display.start < line.bytes.end)
        {
            let object = content.object;
            let index = mark.index;
            let label = counters.label(self, settings, object, index)?;
            if label != content.text[mark.display.clone()] {
                return Err(PaginationError::InvalidGeometry);
            }
            self.sort_note(&mut sorted, settings, object, index, label.into())?;
        }
        if !self.keep_notes(sorted, bottom)? {
            return Ok(false);
        }
        self.notes.counters = counters;
        Ok(true)
    }

    fn sort_note(
        &self,
        sorted: &mut Sorted,
        settings: NoteSettings,
        object: ObjectId,
        index: usize,
        label: Arc<str>,
    ) -> Result<()> {
        let (value, foot) = note(self.model, object, index)?;
        let entry = Entry {
            body: Arc::from(value.body.as_str()),
            object,
            index,
            label,
        };
        if foot {
            match settings.footnote_position.unwrap_or_default() {
                FootnotePosition::SectionEnd => sorted.section.push(entry),
                FootnotePosition::DocumentEnd => sorted.document.push(entry),
                FootnotePosition::PageBottom | FootnotePosition::BeneathText => {
                    sorted.page.push_back(Task::new(entry));
                }
            }
        } else if self.notes.suppress_endnotes != Some(true) {
            match settings.endnote_position.unwrap_or_default() {
                EndnotePosition::SectionEnd => sorted.section.push(entry),
                EndnotePosition::DocumentEnd => sorted.document.push(entry),
            }
        }
        Ok(())
    }

    fn keep_notes(&mut self, sorted: Sorted, bottom: i64) -> Result<bool> {
        if !sorted.page.is_empty()
            && (!self.notes.pending.is_empty()
                || !self.place_footnotes(sorted.page, bottom, false)?)
        {
            return Ok(false);
        }
        self.notes.section.extend(sorted.section);
        self.notes.document.extend(sorted.document);
        Ok(true)
    }

    /// Reserves the notes line by line, as if the text ended there. Returns the first one without
    /// room. Together they are placed below the whole text and may all go on to the next page.
    pub(super) fn reserve_cell_notes(
        &mut self,
        notes: &[CellNote],
        bottom: i64,
        together: bool,
    ) -> Result<Option<usize>> {
        let settings = self.note_settings();
        let same =
            |a: &CellNote, b: &CellNote| together || a.object == b.object && a.bottom == b.bottom;
        let mut first = 0;
        for line in notes.chunk_by(same) {
            let mut sorted = Sorted::default();
            for note in line {
                let label = Arc::clone(&note.label);
                self.sort_note(&mut sorted, settings, note.object, note.index, label)?;
            }
            let placed = |notes: &Notes| notes.area.as_ref().map_or(0, Area::placed);
            let (before, expected) = (placed(&self.notes), !sorted.page.is_empty());
            let end = if together { bottom } else { line[0].bottom };
            // A line goes to the next page rather than only its note.
            if !self.keep_notes(sorted, end)?
                || expected && !together && placed(&self.notes) == before
            {
                return Ok(Some(first));
            }
            first += line.len();
        }
        Ok(None)
    }

    pub(super) fn continue_notes(&mut self) -> Result<()> {
        // noEndnote applies document-wide only when specified on the first section.
        if self.notes.suppress_endnotes.is_none() {
            self.notes.suppress_endnotes = Some(self.note_settings().suppress_endnotes);
        }
        if self.notes.continuing
            || self.notes.pending.is_empty()
            || self.notes.area.as_ref().is_some_and(|area| area.shared)
        {
            return Ok(());
        }
        self.notes.continuing = true;
        while !self.notes.pending.is_empty() {
            if self.notes.area.is_some() {
                self.next_note_track()?;
            }
            let pending = std::mem::take(&mut self.notes.pending);
            self.place_footnotes(pending, self.y, true)?;
        }
        self.notes.continuing = false;
        Ok(())
    }

    fn next_note_track(&mut self) -> Result<()> {
        if self.notes.area.as_ref().is_some_and(|area| area.shared) {
            self.new_page()
        } else {
            self.next_column()
        }
    }

    pub(super) fn end_notes(&mut self, document: bool) -> Result<()> {
        if !self.notes.pending.is_empty() {
            self.next_note_track()?;
        }
        let mut entries = std::mem::take(&mut self.notes.section);
        if document {
            entries.append(&mut self.notes.document);
        }
        if !entries.is_empty() {
            self.place_endnotes(entries)?;
        }
        Ok(())
    }
}
