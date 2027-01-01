use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    Alignment, LineSpacing, NoteFormat, NoteParagraph, NoteRule, ParagraphFlow, Script, StyleId,
};
use eoc_text::{Cluster, Glyph, StyledRange, TextStyle};

use super::super::{
    PrintedRect, emu,
    output::fits,
    runs::Measured,
    spacing::{height, line_pitch, set_height},
};
use super::{Content, Entry, Pager, PaginationError, Result};

#[derive(PartialEq)]
struct Part {
    bytes: Range<usize>,
    style: Option<StyleId>,
    alignment: Alignment,
    flow: ParagraphFlow,
    size: i64,
}

#[derive(PartialEq)]
struct Text {
    content: Content,
    parts: Vec<Part>,
}

#[derive(PartialEq)]
struct Line {
    measured: Measured,
    part: usize,
    /// Indents from the left and right edges of the note column.
    sides: (i64, i64),
    before: i64,
    after: i64,
}

#[derive(PartialEq)]
struct Layout {
    text: Arc<Text>,
    width: i64,
    lines: Vec<Line>,
}

#[derive(Clone, PartialEq)]
pub(super) struct Row {
    layout: Arc<Layout>,
    index: usize,
}

impl Row {
    fn line(&self) -> &Line {
        &self.layout.lines[self.index]
    }

    fn part(&self) -> &Part {
        &self.layout.text.parts[self.line().part]
    }

    pub(super) fn height(&self) -> i64 {
        self.line().measured.line.thickness
    }

    pub(super) fn continuation(&self) -> bool {
        self.line().measured.line.bytes.start != 0
    }

    /// Paragraph spacing above this row when it follows the other one.
    pub(super) fn gap(&self, previous: Option<&Self>) -> i64 {
        let line = self.line();
        let Some(previous) = previous else {
            return line.before;
        };
        let (above, below) = (previous.part(), self.part());
        let contextual =
            |part: &Part| part.flow.contextual_spacing == Some(true) && above.style == below.style;
        let after = if contextual(above) {
            0
        } else {
            previous.line().after
        };
        after.max(if contextual(below) { 0 } else { line.before })
    }

    pub(super) fn emit(&self, pager: &mut Pager<'_>, band: Range<i64>, y: i64) -> Result<()> {
        let line = self.line();
        pager.emit(
            pager.pages.len() - 1,
            &self.layout.text.content,
            line.measured.clone(),
            band.start + line.sides.0..band.end - line.sides.1,
            y,
            self.part().alignment,
        )
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct Task {
    entry: Entry,
    layout: Option<Arc<Layout>>,
    next: usize,
}

fn paragraphs(format: &NoteFormat, body: &str) -> Vec<NoteParagraph> {
    if !format.paragraphs.is_empty() {
        return format.paragraphs.clone();
    }
    let at = |start| NoteParagraph {
        start,
        ..NoteParagraph::default()
    };
    std::iter::once(at(0))
        .chain(body.match_indices('\n').map(|(i, _)| at(i + 1)))
        .collect()
}

impl Task {
    pub(super) fn new(entry: Entry) -> Self {
        Self {
            entry,
            layout: None,
            next: 0,
        }
    }

    fn text(&self, pager: &mut Pager<'_>) -> Result<Arc<Text>> {
        let entry = &self.entry;
        let gap = !entry.body.is_empty() && !entry.body.starts_with(char::is_whitespace);
        let shift = entry.label.len() + usize::from(gap);
        let len = shift + entry.body.len();
        pager.charge(len)?;
        let mut value = String::with_capacity(len);
        value.push_str(&entry.label);
        if gap {
            value.push(' ');
        }
        value.push_str(&entry.body);
        let mut content = Content::plain(entry.object, &value);
        content.note = Some(entry.index);
        let (note, _) = super::note(pager.model, entry.object, entry.index)?;
        let model = pager.model;
        let base = &pager.options.default_style;
        let sources = paragraphs(&note.format, &entry.body);
        let mut parts = Vec::with_capacity(sources.len());
        let mut formats = Vec::new();
        let mut styles = Vec::new();
        let mut style = |bytes: Range<usize>, style: TextStyle| {
            if !bytes.is_empty() && style != *base {
                styles.push(StyledRange { bytes, style });
            }
        };
        let mut runs = note.format.runs.iter().peekable();
        for (index, source) in sources.iter().enumerate() {
            let (alignment, mut flow, format) = model.resolved_note(source)?;
            if pager.options.show_full_content
                && let Some(LineSpacing::Exact(size)) = flow.line
            {
                flow.line = Some(LineSpacing::AtLeast(size));
            }
            content.exact |= matches!(flow.line, Some(LineSpacing::Exact(_)));
            let end = sources
                .get(index + 1)
                .map_or(len, |following| following.start + shift);
            let mut at = shift + source.start;
            let plain = eoc_render::text_style(base, &format);
            if index == 0 {
                content.color = format.color_rgb.unwrap_or([0; 3]);
                content.mark_style = Some(plain.clone());
                content.rtl = flow.bidi;
                let mut mark = format.clone();
                mark.script = Some(Script::Superscript);
                style(0..entry.label.len(), eoc_render::text_style(base, &mark));
                at = entry.label.len();
            }
            parts.push(Part {
                bytes: if index == 0 { 0 } else { at }..end,
                style: model.note_style(source),
                alignment: alignment.unwrap_or(Alignment::Start),
                size: plain.size_emu,
                flow,
            });
            while let Some(run) = runs.next_if(|run| run.bytes.start + shift < end) {
                let bytes = run.bytes.start + shift..(run.bytes.end + shift).min(end);
                style(at..bytes.start, plain.clone());
                at = bytes.end;
                let mut value = format.clone();
                value.overlay(&run.format);
                style(bytes.clone(), eoc_render::text_style(base, &value));
                formats.push(eoc_model::TextFormat {
                    bytes,
                    format: value,
                });
            }
            style(at..end, plain);
        }
        content.styles = styles;
        content.formats = formats;
        Ok(Arc::new(Text { content, parts }))
    }

    fn part(
        pager: &mut Pager<'_>,
        text: &Text,
        index: usize,
        width: i64,
        (mut byte, mut grapheme): (usize, usize),
        lines: &mut Vec<Line>,
    ) -> Result<()> {
        let part = &text.parts[index];
        let flow = &part.flow;
        let last = index + 1 == text.parts.len();
        let grid = if flow.snap_to_grid == Some(false) {
            None
        } else {
            line_pitch(&pager.section)
        };
        let hanging = emu(flow.first_line.unwrap_or(0));
        loop {
            let first = byte == part.bytes.start;
            let start = emu(flow.start.unwrap_or(0)) + if first { hanging } else { 0 };
            let end = emu(flow.end.unwrap_or(0));
            let inner = width - start - end;
            if start < 0 || end < 0 || inner <= 0 {
                return Err(PaginationError::Overflow(text.content.object));
            }
            let p = pager.paragraph(&text.content, inner, start, flow, part.alignment, None)?;
            let mut shaped =
                pager.shape_range(&text.content, byte..part.bytes.end, grapheme, &p)?;
            // The newline that ends a paragraph does not open another line in it.
            if !last && shaped.back().is_some_and(|l| l.line.bytes.is_empty()) {
                shaped.pop_back();
            }
            if first && hanging != 0 {
                shaped.truncate(1);
            }
            let sides = if flow.bidi == Some(true) {
                (end, start)
            } else {
                (start, end)
            };
            for mut measured in shaped {
                let line = &mut measured.line;
                let single = super::super::spacing::natural(line.metrics)?;
                let geometry = height(pager.model, line.metrics, flow.line, grid, false)?;
                set_height(line, geometry);
                pager.charge(
                    size_of::<Line>()
                        + line.clusters.len() * (size_of::<Cluster>() + size_of::<Glyph>()),
                )?;
                let opens = line.bytes.start == part.bytes.start;
                let closes = line.bytes.end == part.bytes.end;
                (byte, grapheme) = (line.bytes.end, line.graphemes.end);
                lines.push(Line {
                    measured,
                    part: index,
                    sides,
                    before: if opens {
                        pager.space(flow, true, single, part.size)?
                    } else {
                        0
                    },
                    after: if closes {
                        pager.space(flow, false, single, part.size)?
                    } else {
                        0
                    },
                });
            }
            if byte == part.bytes.end {
                return Ok(());
            }
        }
    }

    fn layout(&mut self, pager: &mut Pager<'_>, width: i64) -> Result<()> {
        let (text, first, mut at) = match &self.layout {
            None => (self.text(pager)?, 0, (0, 0)),
            Some(previous) => {
                let line = &previous.lines[self.next];
                let bytes = &line.measured.line;
                (
                    Arc::clone(&previous.text),
                    line.part,
                    (bytes.bytes.start, bytes.graphemes.start),
                )
            }
        };
        let mut lines = Vec::new();
        for index in first..text.parts.len() {
            Self::part(pager, &text, index, width, at, &mut lines)?;
            let line = &lines
                .last()
                .ok_or(PaginationError::InvalidGeometry)?
                .measured
                .line;
            at = (line.bytes.end, line.graphemes.end);
        }
        self.layout = Some(Arc::new(Layout { text, width, lines }));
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
        let line = &layout.lines[self.next];
        let inner = width - line.sides.0 - line.sides.1;
        if !fits(&layout.text.content.text, &line.measured.line, inner) {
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
    /// Height of the separator paragraphs, or None when the document defines none.
    pub(super) fn rule_height(&mut self, rules: &[NoteRule]) -> Result<Option<i64>> {
        if rules.is_empty() {
            return Ok(None);
        }
        let grid = line_pitch(&self.section);
        let mut total = 0;
        for NoteRule { flow, format } in rules {
            let style = eoc_render::text_style(&self.options.default_style, format);
            let (metrics, _) = self
                .fonts
                .style_metrics_for_printer(&style, self.options.printer.as_deref())?;
            let grid = grid.filter(|_| flow.snap_to_grid != Some(false));
            let single = super::super::spacing::natural(metrics)?;
            total += height(self.model, metrics, flow.line, grid, false)?.0
                + self.space(flow, true, single, style.size_emu)?
                + self.space(flow, false, single, style.size_emu)?;
        }
        Ok(Some(total))
    }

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
        let model = self.model;
        let rules = &model.word_settings().note_rules;
        let mut previous: Option<Row> = None;
        for entry in entries {
            let mut task = Task::new(entry);
            loop {
                let band = self.horizontal();
                let row = task.row(self, band.end - band.start)?;
                let h = row.height();
                let room = self.vertical().end - self.y;
                let continued = row.continuation();
                let rule = if previous.is_some() {
                    Some(0)
                } else if continued {
                    self.rule_height(&rules.endnote_continuation)?
                } else {
                    self.rule_height(&rules.endnote)?
                };
                let gap = row.gap(previous.as_ref());
                if h + gap + rule.unwrap_or(0) > room && self.y > self.vertical().start || h > room
                {
                    if h > emu(self.layout.body_y.end - self.layout.body_y.start) {
                        return Err(task.overflow());
                    }
                    self.next_column()?;
                    previous = None;
                    continue;
                }
                if previous.is_none() {
                    // Without a separator paragraph, only spare leading is used for the rule.
                    let space = match rule {
                        Some(height) => height.min(room - h),
                        None => (room % h).min(emu(10)),
                    };
                    let middle = rule.map_or(0, |_| space / 2);
                    self.note_rule(&band, self.y + middle, continued)?;
                    self.y += space;
                }
                self.y += gap.min(self.vertical().end - self.y - h);
                row.emit(self, band, self.y)?;
                self.y += h;
                previous = Some(row);
                if task.advance() {
                    break;
                }
            }
        }
        Ok(())
    }
}
