use std::ops::Range;

use eoc_model::Alignment;
use eoc_text::{Cluster, Glyph, LineBox};

use super::{
    Pager, PaginationError, PrintedLine, PrintedRect, Result,
    runs::{Content, Mark, Measured, issues_at},
};

// The line breaker preserves the caret advances of hanging spaces beyond the column.
pub(super) fn fits(text: &str, line: &LineBox, width: i64) -> bool {
    let width = width.saturating_add(line.hanging);
    line.advance <= width
        || line.clusters.iter().all(|cluster| {
            cluster.advance == 0
                || cluster.start + cluster.advance <= width
                || &text[cluster.bytes.clone()] == " "
        })
}

impl Pager<'_> {
    pub(super) fn rect(&mut self, index: usize, rect: PrintedRect) -> Result<()> {
        self.charge(size_of::<PrintedRect>())?;
        let page = &mut self.pages[index];
        if rect.x < 0
            || rect.y < 0
            || rect.width <= 0
            || rect.height <= 0
            || rect.width > page.width - rect.x
            || rect.height > page.height - rect.y
        {
            return Err(PaginationError::InvalidGeometry);
        }
        page.rects.push(rect);
        Ok(())
    }

    pub(super) fn emit(
        &mut self,
        page: usize,
        content: &Content,
        Measured {
            mut line,
            issues,
            marker_fallback,
        }: Measured,
        band: Range<i64>,
        y: i64,
        align: Alignment,
    ) -> Result<()> {
        let width = band.end - band.start;
        self.marker_fallback(page, content.object, marker_fallback)?;
        let spare = (width - line.advance).max(0);
        let h = line.thickness;
        if !fits(&content.text, &line, width)
            || band.start < 0
            || band.end > self.pages[page].width
            || line.advance > self.pages[page].width - band.start
            || y < 0
            || h > self.pages[page].height - y
        {
            return Err(PaginationError::Overflow(content.object));
        }
        let x = band.start
            + match align {
                Alignment::End => {
                    if content.rtl == Some(true) {
                        0
                    } else {
                        spare
                    }
                }
                Alignment::Center => spare / 2,
                Alignment::Start | Alignment::Justify | Alignment::Distribute => {
                    if content.rtl == Some(true) { spare } else { 0 }
                }
            };
        let baseline = y + line.ascent;
        let clip = content.exact
            && (line.metrics.ascent > line.ascent
                || line.metrics.descent > line.thickness - line.ascent);
        let mut clusters = std::mem::take(&mut line.clusters);
        clusters.sort_unstable_by_key(|c| c.bytes.start);
        let mut groups: Vec<(Option<i64>, [u8; 3], Vec<Cluster>)> = Vec::new();
        let mut cursor = line.bytes.start;
        let mut notdef = None;
        for cluster in clusters {
            if cluster.bytes.start != cursor {
                return Err(PaginationError::InvalidGeometry);
            }
            cursor = cluster.bytes.end;
            let at = cluster.bytes.start;
            let run = content.formats.partition_point(|f| f.bytes.end <= at);
            let style = content
                .formats
                .get(run)
                .filter(|r| r.bytes.contains(&at))
                .map(|r| &r.format);
            let span = content.pieces.partition_point(|p| p.display.end <= at);
            let piece = content
                .pieces
                .get(span)
                .filter(|p| p.display.start <= at && p.display.end >= cursor);
            let delta = piece.and_then(|p| p.source.map(|s| s as i64 - p.display.start as i64));
            if cluster.glyphs.iter().any(|g| g.id == 0) {
                let key = (cluster.font, cluster.axes.clone());
                let first = issues.partition_point(|issue| issue.bytes.end <= at);
                let reported = issues[first..]
                    .iter()
                    .take_while(|issue| issue.bytes.start <= at)
                    .any(|issue| {
                        issue.kind == eoc_text::FontIssueKind::MissingGlyph
                            && issue.used == cluster.font
                            && issue.bytes.end >= cursor
                    });
                if !reported
                    || notdef.as_ref() != Some(&key)
                        && !self.fonts.has_notdef(cluster.font, &cluster.axes)?
                {
                    return Err(PaginationError::MissingGlyph {
                        object: content.object,
                        physical: self.pages[page].physical,
                        font: cluster.font,
                        text: content.text.clone(),
                        bytes: cluster.bytes,
                        source: delta
                            .map(|d| (at as i64 + d) as usize..(cursor as i64 + d) as usize),
                    });
                }
                notdef = Some(key);
            }
            let mark = piece.and_then(|p| p.mark);
            let color = match mark {
                Some(Mark::Insert) => [0, 67, 156],
                Some(Mark::Delete) => [175, 24, 39],
                Some(Mark::Format) => [98, 55, 163],
                None => style.and_then(|f| f.color_rgb).unwrap_or(content.color),
            };
            if cluster.advance > 0 {
                let left = x + cluster.start;
                if let Some(fill) = style.and_then(|f| f.highlight_rgb) {
                    self.rect(
                        page,
                        PrintedRect {
                            x: left,
                            y,
                            width: cluster.advance,
                            height: h,
                            color: fill,
                        },
                    )?;
                }
                if let Some(mark) = mark {
                    self.rect(
                        page,
                        PrintedRect {
                            x: left,
                            y: y + if mark == Mark::Delete {
                                h / 2
                            } else {
                                h * 9 / 10
                            },
                            width: cluster.advance,
                            height: (h / 24).max(1),
                            color,
                        },
                    )?;
                }
            }
            self.charge(size_of::<Cluster>() + cluster.glyphs.len() * size_of::<Glyph>())?;
            if let Some((shift, ink, group)) = groups.last_mut()
                && *shift == delta
                && *ink == color
            {
                group.push(cluster);
            } else {
                groups.push((delta, color, vec![cluster]));
            }
        }
        if cursor != line.bytes.end {
            return Err(PaginationError::InvalidGeometry);
        }
        if groups.is_empty() {
            let shift = content
                .pieces
                .last()
                .and_then(|p| p.source.map(|s| s as i64 - p.display.start as i64));
            groups.push((shift, content.color, Vec::new()));
        }
        for (delta, color, mut group) in groups {
            let mut part = line.clone();
            let left = group.iter().map(|c| c.start).min().unwrap_or(0);
            if let (Some(first), Some(last)) = (group.first(), group.last()) {
                part.bytes = first.bytes.start..last.bytes.end;
                part.graphemes = first.graphemes.start..last.graphemes.end;
                part.advance = group.iter().map(|c| c.start + c.advance).max().unwrap_or(0) - left;
                for cluster in &mut group {
                    cluster.start -= left;
                }
            }
            part.clusters = group;
            let source = delta.map(|d| {
                (part.bytes.start as i64 + d) as usize..(part.bytes.end as i64 + d) as usize
            });
            let issues = if part.bytes.is_empty() {
                issues.clone()
            } else {
                issues_at(&issues, part.bytes.clone(), 0)
            };
            let hyphens_missing =
                content.hyphens_missing && source.as_ref().is_some_and(|bytes| !bytes.is_empty());
            part.hyphenated &= part.bytes.end == line.bytes.end;
            if part.bytes.end != line.bytes.end {
                part.hanging = 0;
            }
            self.charge(size_of::<PrintedLine>() + size_of_val(issues.as_slice()))?;
            self.pages[page].lines.push(PrintedLine {
                object: content.object,
                text: content.text.clone(),
                line: part,
                issues,
                clip,
                hyphens_missing,
                source,
                x: x + left,
                baseline,
                color,
            });
        }
        Ok(())
    }
}
