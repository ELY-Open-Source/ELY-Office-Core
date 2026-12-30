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
}

#[derive(Clone, PartialEq)]
struct Entry {
    object: ObjectId,
    index: usize,
    label: Arc<str>,
    body: Arc<str>,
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
        self.section.notes.inherit(self.model.word_settings().notes)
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
        let mut footnotes = VecDeque::new();
        let mut section = Vec::new();
        let mut document = Vec::new();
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
            let (value, foot) = note(self.model, object, index)?;
            let entry = Entry {
                body: Arc::from(value.body.as_str()),
                object,
                index,
                label: label.into(),
            };
            if foot {
                match settings.footnote_position.unwrap_or_default() {
                    FootnotePosition::SectionEnd => section.push(entry),
                    FootnotePosition::DocumentEnd => document.push(entry),
                    FootnotePosition::PageBottom | FootnotePosition::BeneathText => {
                        footnotes.push_back(Task::new(entry));
                    }
                }
            } else if self.notes.suppress_endnotes != Some(true) {
                match settings.endnote_position.unwrap_or_default() {
                    EndnotePosition::SectionEnd => section.push(entry),
                    EndnotePosition::DocumentEnd => document.push(entry),
                }
            }
        }
        if !footnotes.is_empty()
            && (!self.notes.pending.is_empty()
                || !self.place_footnotes(footnotes, bottom, false)?)
        {
            return Ok(false);
        }
        self.notes.counters = counters;
        self.notes.section.extend(section);
        self.notes.document.extend(document);
        Ok(true)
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
