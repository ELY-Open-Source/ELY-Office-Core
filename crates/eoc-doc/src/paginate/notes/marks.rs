use std::ops::Range;

use eoc_model::{NoteNumbering, NoteRestart, NoteSettings, ObjectId, Script, TextFormat};
use eoc_text::{StyledRange, TextStyle};
use unicode_segmentation::UnicodeSegmentation;

use super::super::runs::{Content, Piece};
use super::{Anchor, Pager, PaginationError, Result, note};

#[derive(Clone, Copy, Default, PartialEq)]
struct Counter {
    last: Option<u32>,
    owner: Option<ObjectId>,
    page: usize,
}

impl Counter {
    fn next(&mut self, pager: &Pager<'_>, settings: NoteNumbering) -> Result<String> {
        let reset = match settings.restart.unwrap_or_default() {
            NoteRestart::Continuous => false,
            NoteRestart::EachSection => self.owner != pager.owner,
            NoteRestart::EachPage => self.page != pager.pages.len(),
        };
        let next = match self.last {
            Some(n) if !reset => n.checked_add(1).ok_or(PaginationError::ResourceLimit)?,
            _ => settings.start.unwrap_or(1),
        };
        self.page = pager.pages.len();
        self.owner = pager.owner;
        self.last = Some(next);
        Ok(crate::lists::number(
            settings.format.unwrap_or_default(),
            next,
        )?)
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Counters {
    foot: Counter,
    end: Counter,
}

impl Counters {
    pub(super) fn label(
        &mut self,
        pager: &Pager<'_>,
        settings: NoteSettings,
        object: ObjectId,
        index: usize,
    ) -> Result<String> {
        let (note, foot) = note(pager.model, object, index)?;
        if let Some(custom) = &note.citation {
            return Ok(custom.clone());
        }
        if foot {
            self.foot.next(pager, settings.footnotes)
        } else {
            self.end.next(pager, settings.endnotes)
        }
    }
}

fn shift(at: usize, marks: &[Anchor]) -> usize {
    let i = marks.partition_point(|mark| mark.at <= at);
    marks[..i]
        .last()
        .map_or(at, |last| last.display.end + (at - last.at))
}

// Each original run is split at the generated citations. Keep its original source offset.
fn split(bytes: Range<usize>, marks: &[Anchor], mut add: impl FnMut(Range<usize>, usize)) {
    let mut at = bytes.start;
    let mut display = shift(at, marks);
    let first = marks.partition_point(|mark| mark.at <= at);
    for mark in marks[first..].iter().take_while(|mark| mark.at < bytes.end) {
        if mark.at > at {
            add(display..mark.display.start, at - bytes.start);
        }
        at = mark.at;
        display = mark.display.end;
    }
    if at < bytes.end {
        add(display..display + (bytes.end - at), at - bytes.start);
    }
}

pub(in crate::paginate) fn insert(
    content: &mut Content,
    marks: &[Anchor],
    citation_style: Option<&TextStyle>,
) {
    for piece in std::mem::take(&mut content.pieces) {
        split(piece.display, marks, |display, offset| {
            content.pieces.push(Piece {
                display,
                source: piece.source.map(|start| start + offset),
                mark: piece.mark,
                revision: piece.revision,
            });
        });
    }
    let formats = std::mem::take(&mut content.formats);
    for run in &formats {
        split(run.bytes.clone(), marks, |bytes, _| {
            content.formats.push(TextFormat {
                bytes,
                format: run.format.clone(),
            });
        });
    }
    for run in std::mem::take(&mut content.styles) {
        split(run.bytes, marks, |bytes, _| {
            content.styles.push(StyledRange {
                bytes,
                style: run.style.clone(),
            });
        });
    }
    for mark in marks {
        content.pieces.push(Piece {
            display: mark.display.clone(),
            source: None,
            mark: None,
            revision: None,
        });
        let Some(base) = citation_style else { continue };
        let at = mark.at.saturating_sub(1);
        let i = formats.partition_point(|run| run.bytes.end <= at);
        let mut format = formats
            .get(i)
            .filter(|run| run.bytes.contains(&at))
            .map(|run| run.format.clone())
            .unwrap_or_default();
        if let Some(family) = &mark.family {
            format.font_family = Some(family.clone());
        }
        format.script = Some(Script::Superscript);
        content.styles.push(StyledRange {
            bytes: mark.display.clone(),
            style: eoc_render::text_style(base, &format),
        });
        content.formats.push(TextFormat {
            bytes: mark.display.clone(),
            format,
        });
    }
    for (_, item) in &mut content.inline {
        item.byte = shift(item.byte, marks);
    }
    content.pieces.sort_unstable_by_key(|p| p.display.start);
    content.formats.sort_unstable_by_key(|f| f.bytes.start);
    content.styles.sort_unstable_by_key(|s| s.bytes.start);
    for (at, kind) in std::mem::take(&mut content.breaks) {
        content.breaks.insert(shift(at, marks), kind);
    }
}

impl Pager<'_> {
    pub(in crate::paginate) fn prepare_notes(&mut self, content: &mut Content) -> Result<()> {
        self.cite(content).map(drop)
    }

    /// A table gives its notes their numbers in reading order, before its rows reach any page.
    pub(in crate::paginate) fn prepare_cell_notes(&mut self, content: &mut Content) -> Result<()> {
        self.notes.counters = self.cite(content)?;
        Ok(())
    }

    /// The page of a row is unknown while its notes get their numbers.
    pub(in crate::paginate) fn notes_restart_on_pages(&self) -> bool {
        let settings = self.note_settings();
        let restart = [settings.footnotes.restart, settings.endnotes.restart];
        restart.contains(&Some(NoteRestart::EachPage))
    }

    fn cite(&mut self, content: &mut Content) -> Result<Counters> {
        if content.pieces.is_empty() || !content.note_marks.is_empty() {
            return Ok(self.notes.counters);
        }
        let references = &self.model.paragraph_properties(content.object)?.references;
        let mut counters = self.notes.counters;
        let settings = self.note_settings();
        let mut pieces = content
            .pieces
            .iter()
            .filter_map(|p| p.source.map(|s| (s, &p.display)))
            .peekable();
        let mut boundaries = content
            .text
            .grapheme_indices(true)
            .map(|(offset, _)| offset)
            .chain(std::iter::once(content.text.len()))
            .peekable();
        let mut value = String::new();
        let mut previous = 0;
        for (index, reference) in references.iter().enumerate() {
            if !matches!(
                reference.kind,
                eoc_model::ReferenceKind::Footnote(_) | eoc_model::ReferenceKind::Endnote(_)
            ) {
                continue;
            }
            let byte = reference.bytes.start;
            while pieces
                .next_if(|(start, display)| start + display.len() < byte)
                .is_some()
            {}
            let Some(&(source, display)) = pieces.peek() else {
                break;
            };
            if byte < source {
                continue;
            }
            let at = display.start + (byte - source);
            while boundaries.next_if(|&n| n < at).is_some() {}
            if boundaries.peek() != Some(&at) {
                return Err(PaginationError::Unsupported(content.object));
            }
            let label = counters.label(self, settings, content.object, index)?;
            self.charge(
                label.len()
                    + size_of::<Anchor>()
                    + size_of::<TextFormat>()
                    + size_of::<Piece>()
                    + size_of::<StyledRange>(),
            )?;
            value.push_str(&content.text[previous..at]);
            let start = value.len();
            value.push_str(&label);
            let family = match label.chars().next() {
                Some(sign) => self.model.inserted_family(content.object, byte, sign)?,
                None => None,
            };
            content.note_marks.push(Anchor {
                index,
                at,
                display: start..value.len(),
                family,
            });
            previous = at;
        }
        if !content.note_marks.is_empty() {
            value.push_str(&content.text[previous..]);
            let marks = std::mem::take(&mut content.note_marks);
            insert(content, &marks, Some(&self.options.default_style));
            content.note_marks = marks;
            content.text = value.into();
            content.note_page = self.pages.len();
        }
        Ok(counters)
    }

    pub(in crate::paginate) fn refresh_notes(
        &mut self,
        content: &mut Content,
        byte: usize,
    ) -> Result<bool> {
        if content.note_marks.is_empty() || content.note_page == self.pages.len() {
            return Ok(false);
        }
        content.note_page = self.pages.len();
        let settings = self.note_settings();
        if settings.footnotes.restart != Some(NoteRestart::EachPage)
            && settings.endnotes.restart != Some(NoteRestart::EachPage)
        {
            return Ok(false);
        }
        let mut counters = self.notes.counters;
        let mut deltas = Vec::new();
        let mut previous = 0;
        let mut value = String::new();
        let first = content
            .note_marks
            .partition_point(|m| m.display.start < byte);
        for mark in &mut content.note_marks[first..] {
            let label = counters.label(self, settings, content.object, mark.index)?;
            if deltas.is_empty() && label == content.text[mark.display.clone()] {
                continue;
            }
            value.push_str(&content.text[previous..mark.display.start]);
            let start = value.len();
            value.push_str(&label);
            previous = mark.display.end;
            mark.display = start..value.len();
            deltas.push((previous, value.len()));
        }
        if deltas.is_empty() {
            return Ok(false);
        }
        value.push_str(&content.text[previous..]);
        self.charge(value.len())?;
        let map = |at: usize| {
            let i = deltas.partition_point(|&(before, _)| before <= at);
            deltas[..i]
                .last()
                .map_or(at, |&(before, after)| after + (at - before))
        };
        for range in content
            .pieces
            .iter_mut()
            .map(|p| &mut p.display)
            .chain(content.formats.iter_mut().map(|f| &mut f.bytes))
            .chain(content.styles.iter_mut().map(|s| &mut s.bytes))
        {
            *range = map(range.start)..map(range.end);
        }
        for (_, item) in &mut content.inline {
            item.byte = map(item.byte);
        }
        for (at, kind) in std::mem::take(&mut content.breaks) {
            content.breaks.insert(map(at), kind);
        }
        content.text = value.into();
        content.hyphens.clear();
        Ok(true)
    }
}
