use std::collections::{BTreeMap, VecDeque};
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    Break, EditTarget, Format, ListLevel, ListSuffix, Model, ObjectId, RevisionId, RevisionKind,
    TextFormat,
};
use eoc_text::{
    Cluster, Feature, FontIssue, Glyph, LineBox, Paragraph, StyledRange, TextLayout, TextStyle,
};

use unicode_segmentation::UnicodeSegmentation;

use super::{Pager, PaginationError, PrintOptions, Result, typography::word_features};
use crate::{ListLabel, ReviewView, review_text};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Mark {
    Insert,
    Delete,
    Format,
}

#[derive(PartialEq)]
pub(super) struct Piece {
    pub display: Range<usize>,
    pub source: Option<usize>,
    pub mark: Option<Mark>,
    /// Revision ID and its anchor in final text, including zero-length deletions.
    pub revision: Option<(RevisionId, usize)>,
}

/// An equation with more than one box in the text.
#[derive(PartialEq)]
pub(super) struct Parts {
    /// To draw it in one piece when no line ends in it.
    pub whole: Option<super::flow::Formula>,
    /// Each with its place in its box.
    pub each: Vec<(i64, super::flow::Formula)>,
}

#[derive(PartialEq)]
pub(crate) struct Content {
    pub(super) note: Option<usize>,
    pub(super) object: ObjectId,
    pub(super) text: Arc<str>,
    pub(super) formats: Vec<TextFormat>,
    pub(super) pieces: Vec<Piece>,
    pub(super) breaks: BTreeMap<usize, Break>,
    pub(super) color: [u8; 3],
    pub(super) rtl: Option<bool>,
    pub(super) styles: Vec<StyledRange>,
    pub(super) mark_style: Option<TextStyle>,
    pub(super) marker: Option<(eoc_text::LineMetrics, Option<eoc_text::FontId>)>,
    pub(super) exact: bool,
    pub(super) char_pitch: Option<i64>,
    pub(super) hyphens: Vec<usize>,
    pub(super) hyphens_missing: bool,
    pub(super) inline: Vec<(ObjectId, eoc_text::InlineBox)>,
    pub(super) parts: BTreeMap<ObjectId, Parts>,
    pub(super) note_marks: Vec<super::notes::Anchor>,
    pub(super) note_page: usize,
    pub(super) decoration: Option<super::decoration::Decoration>,
}

fn copy(
    result: &mut Vec<TextFormat>,
    formats: &[TextFormat],
    source: Range<usize>,
    destination: usize,
    inherited: Option<&Format>,
) {
    let mut cursor = destination;
    let gap = |result: &mut Vec<TextFormat>, bytes: Range<usize>| {
        if !bytes.is_empty()
            && let Some(format) = inherited
            && format != &Format::default()
        {
            result.push(TextFormat {
                bytes,
                format: format.clone(),
            });
        }
    };
    let first = formats.partition_point(|run| run.bytes.end <= source.start);
    for run in formats[first..]
        .iter()
        .take_while(|run| run.bytes.start < source.end)
    {
        let a = run.bytes.start.max(source.start) - source.start;
        let b = run.bytes.end.min(source.end) - source.start;
        gap(result, cursor..destination + a);
        let mut format = inherited.cloned().unwrap_or_default();
        format.overlay(&run.format);
        cursor = destination + b;
        result.push(TextFormat {
            bytes: destination + a..cursor,
            format,
        });
    }
    gap(result, cursor..destination + source.len());
}

/// Moves ranges after `cut` has become a text of `len` bytes. The first range that reaches it takes all of that text.
fn splice<'r>(ranges: impl Iterator<Item = &'r mut Range<usize>>, cut: &Range<usize>, len: usize) {
    let end = cut.start + len;
    let mut held = false;
    for range in ranges {
        let reaches = range.end > cut.start || cut.is_empty() && range.end == cut.start;
        let holds = !held && range.start <= cut.start && reaches;
        held |= holds;
        let moved = |at: usize| {
            if at >= cut.end {
                at - cut.end + end
            } else if at <= cut.start {
                at
            } else {
                end
            }
        };
        *range = if holds {
            range.start..moved(range.end.max(cut.end))
        } else if range.end <= cut.start {
            continue;
        } else {
            moved(range.start.max(cut.end))..moved(range.end.max(cut.end))
        };
    }
}

impl Content {
    pub fn plain(object: ObjectId, text: &str) -> Self {
        Self {
            object,
            text: text.into(),
            formats: Vec::new(),
            pieces: Vec::new(),
            breaks: BTreeMap::new(),
            color: [0; 3],
            rtl: None,
            styles: Vec::new(),
            mark_style: None,
            marker: None,
            exact: false,
            char_pitch: None,
            hyphens: Vec::new(),
            hyphens_missing: false,
            inline: Vec::new(),
            parts: BTreeMap::new(),
            note_marks: Vec::new(),
            note_page: 0,
            decoration: None,
            note: None,
        }
    }

    pub fn styled(&mut self, base: &TextStyle, formats: Vec<TextFormat>) {
        self.styles = eoc_render::styled_ranges(base, formats.clone());
        self.formats = formats;
    }

    pub fn paragraph(
        model: &Model,
        id: ObjectId,
        options: &PrintOptions,
        label: Option<&ListLabel>,
        level: Option<&ListLevel>,
    ) -> Result<Self> {
        let base = &options.default_style;
        let view = options.review_view();
        let projected = review_text(model, id, view)?;
        let inherited = &model.block_format(id)?;
        let mut value = String::new();
        if let Some(label) = label {
            value.push_str(&label.text);
            match label.suffix {
                ListSuffix::Tab => value.push('\t'),
                ListSuffix::Space => value.push(' '),
                ListSuffix::Nothing => {}
            }
        }
        let prefix = value.len();
        value.push_str(&projected.text);
        let resolved = if view == ReviewView::Original
            && model
                .revisions(id)?
                .iter()
                .any(|r| matches!(r.kind, RevisionKind::Formatting { .. }))
        {
            let mut direct = Vec::new();
            for span in &projected.spans {
                if !span.bytes.is_empty() && !span.source.is_empty() {
                    copy(
                        &mut direct,
                        &projected.formats,
                        span.bytes.clone(),
                        span.source.start,
                        None,
                    );
                }
            }
            model.layout_formats_with_direct(id, &direct)?
        } else {
            model.layout_formats(EditTarget::Object(id))?
        };
        let mut result = Self::plain(id, &value);
        let mut formats = Vec::new();
        let props = model.paragraph_properties(id)?;
        let revisions = model.revisions(id)?;
        for span in &projected.spans {
            if span.bytes.is_empty() {
                continue;
            }
            let display = prefix + span.bytes.start..prefix + span.bytes.end;
            let source = (span.bytes.len() == span.source.len()).then_some(span.source.start);
            if source.is_none() {
                copy(
                    &mut formats,
                    &projected.formats,
                    span.bytes.clone(),
                    display.start,
                    Some(inherited),
                );
            } else {
                copy(
                    &mut formats,
                    &resolved,
                    span.source.clone(),
                    display.start,
                    None,
                );
            }
            let mark = if view == ReviewView::Markup {
                let change = span
                    .revision
                    .and_then(|id| revisions.iter().find(|r| r.id == id));
                match change.map(|r| r.kind.removed_text().is_some()) {
                    Some(true) => Some(Mark::Delete),
                    Some(false) => Some(Mark::Insert),
                    None => span.format.map(|_| Mark::Format),
                }
            } else {
                None
            };
            let revision = span
                .revision
                .or(span.format)
                .filter(|_| mark.is_some() || source.is_none())
                .map(|id| (id, span.source.start));
            if let Some(start) = source {
                let first = props.breaks.partition_point(|(at, _)| *at < start);
                for &(at, kind) in props.breaks[first..]
                    .iter()
                    .take_while(|(at, _)| *at < span.source.end)
                {
                    result.breaks.insert(display.start + (at - start), kind);
                }
            }
            if let Some(last) = result.pieces.last_mut()
                && last.mark == mark
                && last.revision == revision
                && last.display.end == display.start
                && last.source.map(|s| s + last.display.len()) == source
            {
                last.display.end = display.end;
            } else {
                result.pieces.push(Piece {
                    display,
                    source,
                    mark,
                    revision,
                });
            }
        }
        if projected.spans.is_empty() {
            result.pieces.push(Piece {
                display: prefix..prefix,
                source: Some(0),
                mark: None,
                revision: None,
            });
        }
        result.styled(base, formats);
        let mark = eoc_render::text_style(base, &model.mark_format(id)?);
        if prefix > 0
            && let Some(level) = level
        {
            let mut styles: Vec<StyledRange> = Vec::new();
            for (start, cluster) in value[..prefix].grapheme_indices(true) {
                let c = cluster.chars().next().unwrap_or('\r');
                let own = eoc_render::text_style(base, &model.mark_format_of(id, c)?);
                let style = eoc_render::text_style(&own, &level.format);
                let end = start + cluster.len();
                match styles.last_mut() {
                    Some(last) if last.style == style => last.bytes.end = end,
                    _ => styles.push(StyledRange {
                        bytes: start..end,
                        style,
                    }),
                }
            }
            styles.retain(|run| &run.style != base);
            result.styles.splice(0..0, styles);
            let mut format = level.format.clone();
            format.hidden = format.hidden.or(props.mark.hidden).or(inherited.hidden);
            format.color_rgb = format
                .color_rgb
                .or(props.mark.color_rgb)
                .or(inherited.color_rgb);
            format.snap_to_grid = format
                .snap_to_grid
                .or(props.mark.snap_to_grid)
                .or(inherited.snap_to_grid);
            result.formats.insert(
                0,
                TextFormat {
                    bytes: 0..prefix,
                    format,
                },
            );
        }
        result.mark_style = Some(mark);
        result.filter_hidden(options.show_hidden)?;
        Ok(result)
    }

    /// Where a range of the stored text stands in the shown one.
    pub(super) fn displayed(&self, bytes: &Range<usize>) -> Option<Range<usize>> {
        let at = |byte: usize| {
            self.pieces.iter().find_map(|piece| {
                let source = piece.source?;
                let end = source + piece.display.len();
                (source..=end)
                    .contains(&byte)
                    .then(|| piece.display.start + (byte - source))
            })
        };
        Some(at(bytes.start)?..at(bytes.end)?).filter(|range| range.start <= range.end)
    }

    /// Replaces shown text that is not edited here. Its first format goes on over all of the new text.
    pub(super) fn replace(&mut self, range: Range<usize>, value: &str) {
        let mut text = String::with_capacity(self.text.len() + value.len());
        text.push_str(&self.text[..range.start]);
        text.push_str(value);
        text.push_str(&self.text[range.end..]);
        self.text = text.into();
        splice(
            self.styles.iter_mut().map(|r| &mut r.bytes),
            &range,
            value.len(),
        );
        splice(
            self.formats.iter_mut().map(|r| &mut r.bytes),
            &range,
            value.len(),
        );
        splice(
            self.pieces.iter_mut().map(|p| &mut p.display),
            &range,
            value.len(),
        );
        self.styles.retain(|run| !run.bytes.is_empty());
        self.formats.retain(|run| !run.bytes.is_empty());
        for (_, item) in &mut self.inline {
            if item.byte >= range.end {
                item.byte = item.byte - range.end + range.start + value.len();
            }
        }
    }

    pub(super) fn styles_in(&self, range: &Range<usize>) -> Vec<StyledRange> {
        let from = range.start;
        let first = self.styles.partition_point(|run| run.bytes.end <= from);
        self.styles[first..]
            .iter()
            .take_while(|run| run.bytes.start < range.end)
            .map(|run| StyledRange {
                bytes: run.bytes.start.saturating_sub(from)..run.bytes.end.min(range.end) - from,
                style: run.style.clone(),
            })
            .collect()
    }

    fn joined_sources(&self, layout: &TextLayout, from: usize) -> bool {
        if self
            .pieces
            .last()
            .is_none_or(|piece| piece.display.start <= from)
        {
            return false;
        }
        layout
            .lines
            .iter()
            .flat_map(|line| &line.clusters)
            .any(|cluster| {
                let i = self
                    .pieces
                    .partition_point(|p| p.display.start <= from + cluster.bytes.start);
                self.pieces
                    .get(i)
                    .is_some_and(|next| next.display.start < from + cluster.bytes.end)
            })
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct Measured {
    pub line: LineBox,
    pub issues: Vec<FontIssue>,
    pub marker_fallback: Option<eoc_text::FontId>,
}

pub(super) fn issues_at(
    issues: &[FontIssue],
    bytes: Range<usize>,
    offset: usize,
) -> Vec<FontIssue> {
    let first = issues.partition_point(|item| item.bytes.end <= bytes.start);
    issues[first..]
        .iter()
        .take_while(|item| item.bytes.start < bytes.end)
        .map(|item| {
            let mut clipped = item.clone();
            clipped.bytes =
                bytes.start.max(item.bytes.start) + offset..bytes.end.min(item.bytes.end) + offset;
            clipped
        })
        .collect()
}

impl Pager<'_> {
    /// Shape the rest of a body paragraph, or take the lines an earlier revision left.
    pub(super) fn shape_body(
        &mut self,
        content: &Content,
        from: usize,
        graphemes: usize,
        mut paragraph: Paragraph,
    ) -> Result<VecDeque<Measured>> {
        let Some(mut shapes) = self.shapes.take() else {
            return self.shape(content, from, graphemes, &paragraph);
        };
        let printer = paragraph.printer.take();
        let lines = if let Some(lines) = shapes.find(content, from, graphemes, &paragraph) {
            Ok(lines)
        } else {
            shapes.made += 1;
            paragraph.printer = printer;
            let made = self.shape(content, from, graphemes, &paragraph);
            if let Ok(lines) = &made {
                paragraph.printer = None;
                shapes.keep(content, from, graphemes, paragraph, lines);
            }
            made
        };
        self.shapes = Some(shapes);
        lines
    }

    pub(super) fn shape(
        &mut self,
        content: &Content,
        from: usize,
        graphemes: usize,
        paragraph: &Paragraph,
    ) -> Result<VecDeque<Measured>> {
        self.shape_range(content, from..content.text.len(), graphemes, paragraph)
    }

    pub(super) fn shape_range(
        &mut self,
        content: &Content,
        range: Range<usize>,
        graphemes: usize,
        paragraph: &Paragraph,
    ) -> Result<VecDeque<Measured>> {
        let from = range.start;
        if paragraph.limit < 1 || paragraph.line_height < 1 {
            return Err(PaginationError::InvalidGeometry);
        }
        let text = content
            .text
            .get(range.clone())
            .ok_or(PaginationError::InvalidGeometry)?;
        if text.chars().count() > self.budget / (size_of::<Cluster>() + size_of::<Glyph>()) {
            return Err(PaginationError::ResourceLimit);
        }
        let mut ranges = content.styles_in(&range);
        let mut base = self.options.default_style.clone();
        for style in std::iter::once(&mut base).chain(ranges.iter_mut().map(|r| &mut r.style)) {
            word_features(self.model, style);
        }
        self.script_fonts(text, &base, &mut ranges);
        let mut layout = self.fonts.layout(text, &base, &ranges, paragraph)?;
        if content.joined_sources(&layout, from) {
            // A ligature crossing a revision or source gap cannot carry a single byte mapping.
            for style in std::iter::once(&mut base).chain(ranges.iter_mut().map(|r| &mut r.style)) {
                for tag in [*b"liga", *b"clig", *b"dlig"] {
                    style.features.retain(|feature| feature.tag != tag);
                    style.features.push(Feature { tag, value: 0 });
                }
            }
            layout = self.fonts.layout(text, &base, &ranges, paragraph)?;
            if content.joined_sources(&layout, from) {
                return Err(PaginationError::Unsupported(content.object));
            }
        }
        let mut lines = VecDeque::with_capacity(layout.lines.len());
        let mut fallback = content.marker;
        for mut line in layout.lines {
            let mut issues = issues_at(&layout.issues, line.bytes.clone(), from);
            let mut marker_fallback = None;
            if line.metrics.ascent == 0 && line.metrics.descent == 0
                || line.bytes.end == text.len()
                    && content.mark_style.is_some()
                    && line.ending(text) == eoc_text::LineEnding::Paragraph
            {
                let style = self.mark_fonts(
                    content
                        .mark_style
                        .as_ref()
                        .unwrap_or(&self.options.default_style),
                );
                let (marker, missing) = match fallback {
                    None => {
                        let marker = self.fonts.style_metrics_for_printer(
                            &style,
                            paragraph.printer.as_deref(),
                            paragraph.word_metrics,
                        )?;
                        fallback = Some(marker);
                        marker
                    }
                    Some(marker) => marker,
                };
                marker_fallback = missing;
                if line.bytes.is_empty() {
                    line.metrics = marker;
                    line.text_metrics = marker;
                    if let Some(requested) = style.families.first()
                        && let Some(&(used, family)) =
                            self.fonts.candidates(&style.families, style.style).first()
                        && family != Some(0)
                    {
                        let at = from + line.bytes.start;
                        issues.push(FontIssue {
                            bytes: at..at,
                            kind: eoc_text::FontIssueKind::MissingFont,
                            requested: Some(requested.clone()),
                            used,
                        });
                    }
                } else if !self.model.has_word_settings() {
                    line.metrics.include(marker);
                } else if line.bytes.end <= paragraph.label_bytes {
                    // Behind a label alone the mark gives the line its depth.
                    line.metrics.include(marker);
                    line.text_metrics.include(marker);
                } else if line.text_metrics == eoc_text::LineMetrics::default() {
                    // Word leaves the mark out of a line that has something else in it, but the line spacing
                    // needs a height of text.
                    line.text_metrics = marker;
                }
            }
            line.bytes = line.bytes.start + from..line.bytes.end + from;
            line.graphemes = line.graphemes.start + graphemes..line.graphemes.end + graphemes;
            if from != 0 || graphemes != 0 {
                for cluster in &mut line.clusters {
                    cluster.bytes = cluster.bytes.start + from..cluster.bytes.end + from;
                    cluster.graphemes =
                        cluster.graphemes.start + graphemes..cluster.graphemes.end + graphemes;
                }
            }
            lines.push_back(Measured {
                line,
                issues,
                marker_fallback,
            });
        }
        Ok(lines)
    }
}
