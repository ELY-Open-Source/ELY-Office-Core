use std::collections::{BTreeMap, VecDeque};
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    Break, EditTarget, ListLevel, ListSuffix, Model, ObjectId, RevisionKind, TextFormat,
};
use eoc_text::{
    Cluster, Feature, FontIssue, Glyph, LineBox, Paragraph, StyledRange, TextLayout, TextStyle,
};

use super::{Pager, PaginationError, Result, typography::word_features};
use crate::{ListLabel, ReviewView, review_text};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Mark {
    Insert,
    Delete,
    Format,
}

pub(super) struct Piece {
    pub display: Range<usize>,
    pub source: Option<usize>,
    pub mark: Option<Mark>,
}

pub(super) struct Content {
    pub object: ObjectId,
    pub text: Arc<str>,
    pub formats: Vec<TextFormat>,
    pub pieces: Vec<Piece>,
    pub breaks: BTreeMap<usize, Break>,
    pub color: [u8; 3],
    pub rtl: Option<bool>,
    pub styles: Vec<StyledRange>,
    pub mark_style: Option<TextStyle>,
    pub marker: Option<(eoc_text::LineMetrics, Option<eoc_text::FontId>)>,
    pub exact: bool,
    pub char_pitch: Option<i64>,
    pub hyphens: Vec<usize>,
    pub hyphens_missing: bool,
    pub inline: Vec<(ObjectId, eoc_text::InlineBox)>,
    pub note_marks: Vec<super::notes::Anchor>,
    pub note_page: usize,
}

fn copy(
    result: &mut Vec<TextFormat>,
    formats: &[TextFormat],
    source: Range<usize>,
    destination: usize,
) {
    let first = formats.partition_point(|run| run.bytes.end <= source.start);
    for run in formats[first..]
        .iter()
        .take_while(|run| run.bytes.start < source.end)
    {
        let a = run.bytes.start.max(source.start) - source.start;
        let b = run.bytes.end.min(source.end) - source.start;
        result.push(TextFormat {
            bytes: destination + a..destination + b,
            format: run.format.clone(),
        });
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
            note_marks: Vec::new(),
            note_page: 0,
        }
    }

    pub fn styled(&mut self, base: &TextStyle, formats: Vec<TextFormat>) {
        self.styles = eoc_render::styled_ranges(base, formats.clone());
        self.formats = formats;
    }

    pub fn paragraph(
        model: &Model,
        id: ObjectId,
        base: &TextStyle,
        view: ReviewView,
        label: Option<&ListLabel>,
        level: Option<&ListLevel>,
    ) -> Result<Self> {
        let projected = review_text(model, id, view)?;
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
        let resolved = model.layout_formats(EditTarget::Object(id))?;
        let mut result = Self::plain(id, &value);
        let mut formats = Vec::new();
        let props = model.paragraph_properties(id)?;
        let mut revisions = model.revisions(id)?.iter();
        for span in &projected.spans {
            let kind = if span.revision.is_some() {
                Some(
                    &revisions
                        .next()
                        .ok_or(PaginationError::InvalidGeometry)?
                        .kind,
                )
            } else {
                None
            };
            if span.bytes.is_empty() {
                continue;
            }
            let display = prefix + span.bytes.start..prefix + span.bytes.end;
            let source = (span.bytes.len() == span.source.len()).then_some(span.source.start);
            if source.is_none()
                || view == ReviewView::Original
                    && matches!(kind, Some(RevisionKind::Formatting { .. }))
            {
                copy(
                    &mut formats,
                    &projected.formats,
                    span.bytes.clone(),
                    display.start,
                );
            } else {
                copy(&mut formats, &resolved, span.source.clone(), display.start);
            }
            let mark = if view == ReviewView::Markup {
                kind.map(|kind| match kind {
                    RevisionKind::MoveTo | RevisionKind::Insertion => Mark::Insert,
                    RevisionKind::MoveFrom { .. } | RevisionKind::Deletion { .. } => Mark::Delete,
                    RevisionKind::Formatting { .. } => Mark::Format,
                })
            } else {
                None
            };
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
                && last.display.end == display.start
                && last.source.map(|s| s + last.display.len()) == source
            {
                last.display.end = display.end;
            } else {
                result.pieces.push(Piece {
                    display,
                    source,
                    mark,
                });
            }
        }
        if projected.spans.is_empty() {
            result.pieces.push(Piece {
                display: prefix..prefix,
                source: Some(0),
                mark: None,
            });
        }
        result.styled(base, formats);
        let inherited = model
            .object_style(id)?
            .map(|style| model.resolve_style(style))
            .transpose()?;
        let inherited = inherited
            .as_ref()
            .unwrap_or(&model.word_settings().default_format);
        let mark = eoc_render::text_style(&eoc_render::text_style(base, inherited), &props.mark);
        if prefix > 0
            && let Some(level) = level
        {
            let style = eoc_render::text_style(&mark, &level.format);
            if &style != base {
                result.styles.insert(
                    0,
                    StyledRange {
                        bytes: 0..prefix,
                        style,
                    },
                );
            }
            let mut format = level.format.clone();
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
        Ok(result)
    }

    fn styles_from(&self, from: usize) -> Vec<StyledRange> {
        let first = self.styles.partition_point(|run| run.bytes.end <= from);
        self.styles[first..]
            .iter()
            .map(|run| StyledRange {
                bytes: run.bytes.start.saturating_sub(from)..run.bytes.end - from,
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

#[derive(Clone)]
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
    pub(super) fn shape(
        &mut self,
        content: &Content,
        from: usize,
        graphemes: usize,
        paragraph: &Paragraph,
    ) -> Result<VecDeque<Measured>> {
        if paragraph.limit < 1 || paragraph.line_height < 1 {
            return Err(PaginationError::InvalidGeometry);
        }
        let text = content
            .text
            .get(from..)
            .ok_or(PaginationError::InvalidGeometry)?;
        if text.chars().count() > self.budget / (size_of::<Cluster>() + size_of::<Glyph>()) {
            return Err(PaginationError::ResourceLimit);
        }
        let mut ranges = content.styles_from(from);
        let mut base = self.options.default_style.clone();
        for style in std::iter::once(&mut base).chain(ranges.iter_mut().map(|r| &mut r.style)) {
            word_features(self.model, style);
        }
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
                let style = content
                    .mark_style
                    .as_ref()
                    .unwrap_or(&self.options.default_style);
                let (marker, missing) = match fallback {
                    None => {
                        let marker = self
                            .fonts
                            .style_metrics_for_printer(style, paragraph.printer.as_deref())?;
                        fallback = Some(marker);
                        marker
                    }
                    Some(marker) => marker,
                };
                marker_fallback = missing;
                if line.bytes.is_empty() {
                    line.metrics = marker;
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
                } else {
                    line.metrics.include(marker);
                }
            }
            line.bytes = line.bytes.start + from..line.bytes.end + from;
            line.graphemes = line.graphemes.start + graphemes..line.graphemes.end + graphemes;
            for cluster in &mut line.clusters {
                cluster.bytes = cluster.bytes.start + from..cluster.bytes.end + from;
                cluster.graphemes =
                    cluster.graphemes.start + graphemes..cluster.graphemes.end + graphemes;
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
