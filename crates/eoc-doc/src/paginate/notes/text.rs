use std::collections::VecDeque;
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{Alignment, ParagraphFlow, Script};
use eoc_text::{Cluster, Glyph, StyledRange};

use super::super::{
    PrintedRect, emu,
    output::fits,
    runs::Measured,
    spacing::{height, set_height},
};
use super::{Content, Entry, Pager, PaginationError, Result};

#[derive(PartialEq)]
struct Layout {
    content: Arc<Content>,
    width: i64,
    lines: VecDeque<Measured>,
}

#[derive(Clone, PartialEq)]
pub(super) struct Row {
    layout: Arc<Layout>,
    index: usize,
}

impl Row {
    pub(super) fn height(&self) -> i64 {
        self.layout.lines[self.index].line.thickness
    }

    pub(super) fn continuation(&self) -> bool {
        self.layout.lines[self.index].line.bytes.start != 0
    }

    pub(super) fn emit(&self, pager: &mut Pager<'_>, band: Range<i64>, y: i64) -> Result<()> {
        pager.emit(
            pager.pages.len() - 1,
            &self.layout.content,
            self.layout.lines[self.index].clone(),
            band,
            y,
            Alignment::Start,
        )
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct Task {
    entry: Entry,
    layout: Option<Arc<Layout>>,
    next: usize,
}

impl Task {
    pub(super) fn new(entry: Entry) -> Self {
        Self {
            entry,
            layout: None,
            next: 0,
        }
    }

    fn content(&self, pager: &mut Pager<'_>) -> Result<Arc<Content>> {
        let entry = &self.entry;
        let gap = !entry.body.is_empty() && !entry.body.starts_with(char::is_whitespace);
        let len = entry.label.len() + usize::from(gap) + entry.body.len();
        pager.charge(len)?;
        let mut value = String::with_capacity(len);
        value.push_str(&entry.label);
        if gap {
            value.push(' ');
        }
        value.push_str(&entry.body);
        let mut content = Content::plain(entry.object, &value);
        content.note = Some(entry.index);
        let base = &pager.options.default_style;
        let mut format = pager.model.word_settings().default_format.clone();
        let style = eoc_render::text_style(base, &format);
        content.color = format.color_rgb.unwrap_or([0; 3]);
        content.mark_style = Some(style.clone());
        format.script = Some(Script::Superscript);
        content.styles.push(StyledRange {
            bytes: 0..entry.label.len(),
            style: eoc_render::text_style(base, &format),
        });
        if len > entry.label.len() && style != *base {
            content.styles.push(StyledRange {
                bytes: entry.label.len()..len,
                style,
            });
        }
        Ok(Arc::new(content))
    }

    fn layout(&mut self, pager: &mut Pager<'_>, width: i64) -> Result<()> {
        let (content, byte, grapheme) = match &self.layout {
            None => (self.content(pager)?, 0, 0),
            Some(previous) => {
                let line = &previous.lines[self.next].line;
                (
                    Arc::clone(&previous.content),
                    line.bytes.start,
                    line.graphemes.start,
                )
            }
        };
        let p = pager.paragraph(
            &content,
            width,
            0,
            &ParagraphFlow::default(),
            Alignment::Start,
            None,
        )?;
        let mut lines = pager.shape(&content, byte, grapheme, &p)?;
        for measured in &mut lines {
            let line = &mut measured.line;
            let geometry = height(pager.model, line.metrics, None, None, false)?;
            set_height(line, geometry);
            pager.charge(
                size_of::<Measured>()
                    + line.clusters.len() * (size_of::<Cluster>() + size_of::<Glyph>()),
            )?;
        }
        if lines.is_empty() {
            return Err(PaginationError::InvalidGeometry);
        }
        self.layout = Some(Arc::new(Layout {
            content,
            width,
            lines,
        }));
        self.next = 0;
        Ok(())
    }

    pub(super) fn row(&mut self, pager: &mut Pager<'_>, width: i64) -> Result<Row> {
        if self.layout.as_ref().is_none_or(|l| l.width != width) {
            self.layout(pager, width)?;
        }
        let layout = self
            .layout
            .as_ref()
            .ok_or(PaginationError::InvalidGeometry)?;
        let line = &layout.lines[self.next].line;
        if !fits(&layout.content.text, line, width) {
            return Err(PaginationError::Overflow(self.entry.object));
        }
        Ok(Row {
            layout: Arc::clone(layout),
            index: self.next,
        })
    }

    pub(super) fn advance(&mut self) -> bool {
        self.next += 1;
        self.layout
            .as_ref()
            .is_some_and(|layout| self.next == layout.lines.len())
    }

    pub(super) fn overflow(&self) -> PaginationError {
        PaginationError::Overflow(self.entry.object)
    }
}

impl Pager<'_> {
    // ISO §17.11 uses a partial rule for a new note and the full text width for a continuation.
    pub(super) fn note_rule(
        &mut self,
        band: &Range<i64>,
        y: i64,
        continuation: bool,
    ) -> Result<()> {
        let width = band.end - band.start;
        self.rect(
            self.pages.len() - 1,
            PrintedRect {
                x: band.start,
                y,
                width: if continuation {
                    width
                } else {
                    (width / 3).max(1)
                },
                height: emu(1),
                color: [0; 3],
            },
        )
    }

    pub(super) fn place_endnotes(&mut self, entries: Vec<Entry>) -> Result<()> {
        self.flush_gap();
        let mut rule = true;
        for entry in entries {
            let mut task = Task::new(entry);
            loop {
                let band = self.horizontal();
                let row = task.row(self, band.end - band.start)?;
                let h = row.height();
                let room = self.vertical().end - self.y;
                if h > room {
                    if h > emu(self.layout.body_y.end - self.layout.body_y.start) {
                        return Err(task.overflow());
                    }
                    self.next_column()?;
                    rule = true;
                    continue;
                }
                if rule {
                    self.note_rule(&band, self.y, row.continuation())?;
                    // Only use spare leading, so a full track can still hold all its text rows.
                    self.y += (room % h).min(emu(10));
                    rule = false;
                }
                row.emit(self, band, self.y)?;
                self.y += h;
                if task.advance() {
                    break;
                }
            }
        }
        Ok(())
    }
}
