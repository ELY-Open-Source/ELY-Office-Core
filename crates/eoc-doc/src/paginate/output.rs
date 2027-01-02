use std::ops::Range;

use eoc_model::{Alignment, ObjectId, RevisionId};
use eoc_text::{Cluster, Glyph, LineBox};

use super::{
    Pager, PaginationError, PrintedLine, PrintedRect, Result,
    runs::{Content, Mark, Measured, issues_at},
};

struct Group {
    delta: Option<i64>,
    color: [u8; 3],
    revision: Option<RevisionId>,
    clusters: Range<usize>,
}

/// The part of a line that counts for its place. Word lets spaces at the end of a line hang outside it.
/// The line breaker keeps their caret advances, which stand before the text in a right-to-left paragraph.
pub(super) fn extent(text: &str, line: &LineBox) -> Range<i64> {
    let content = text.get(line.bytes.clone()).unwrap_or_default();
    let content = content.trim_end_matches(eoc_text::is_hard_break);
    let end = line.bytes.start + content.trim_end_matches(' ').len();
    let mut found: Option<Range<i64>> = None;
    for cluster in line.clusters.iter().filter(|c| c.bytes.start < end) {
        let stop = cluster.start + cluster.advance;
        found = Some(match found {
            Some(all) => all.start.min(cluster.start)..all.end.max(stop),
            None => cluster.start..stop,
        });
    }
    found.unwrap_or(0..0)
}

pub(super) fn fits(text: &str, line: &LineBox, width: i64) -> bool {
    let width = width.saturating_add(line.hanging);
    let content = extent(text, line);
    line.advance <= width || content.end - content.start <= width
}

pub(super) fn aligned_x(
    band: &Range<i64>,
    (text, line): (&str, &LineBox),
    align: Alignment,
    rtl: Option<bool>,
) -> i64 {
    let rtl = rtl == Some(true);
    let width = band.end - band.start;
    let mut content = extent(text, line);
    // Word counts the spaces that end a right-to-left paragraph.
    if rtl && line.bytes.end == text.len() && line.advance <= width {
        content = 0..line.advance;
    }
    let spare = (width - (content.end - content.start)).max(0);
    let before = match align {
        Alignment::Center => spare / 2,
        Alignment::End if !rtl => spare,
        Alignment::Start | Alignment::Justify | Alignment::Distribute if rtl => spare,
        Alignment::End | Alignment::Start | Alignment::Justify | Alignment::Distribute => 0,
    };
    band.start + before - content.start
}

impl Pager<'_> {
    /// Whether a line box of this height still shows every glyph of the line.
    pub(super) fn ink_within(&self, line: &LineBox, ascent: i64, height: i64) -> Result<bool> {
        Ok(self
            .fonts
            .line_ink(line)?
            .is_none_or(|(above, below)| above <= ascent && below <= height - ascent))
    }

    pub(super) fn rect(&mut self, index: usize, rect: PrintedRect) -> Result<()> {
        self.charge(size_of::<PrintedRect>())?;
        let page = &mut self.pages[index];
        if rect.y < 0 || rect.width <= 0 || rect.height <= 0 || rect.height > page.height - rect.y {
            return Err(PaginationError::InvalidGeometry);
        }
        let end = rect.x.checked_add(rect.width);
        let end = end.ok_or(PaginationError::ResourceLimit)?;
        let x = rect.x.max(0);
        let width = end.min(page.width) - x;
        if width > 0 {
            page.rects.push(PrintedRect { x, width, ..rect });
        }
        Ok(())
    }

    /// Names an object of which the paper does not hold this whole range.
    pub(super) fn beside_page(
        &mut self,
        page: usize,
        object: ObjectId,
        x: Range<i64>,
        bytes: Range<usize>,
    ) -> Result<()> {
        if x.is_empty() || x.start >= 0 && x.end <= self.pages[page].width {
            return Ok(());
        }
        self.charge(size_of::<super::BodyOverflow>())?;
        self.pages[page].overflow.push(super::BodyOverflow {
            object,
            cell: None,
            path: Vec::new(),
            bytes,
            cause: super::OverflowCause::BesidePage,
        });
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
        let body = self.region.active || content.note.is_some();
        let first = self.pages[page].lines.len();
        let width = band.end - band.start;
        self.marker_fallback(page, content.object, marker_fallback)?;
        let h = line.thickness;
        if !fits(&content.text, &line, width) || y < 0 || h > self.pages[page].height - y {
            return Err(PaginationError::Overflow(content.object));
        }
        let x = aligned_x(&band, (&content.text, &line), align, content.rtl);
        let baseline = y + line.ascent;
        let clip = content.exact
            && (line.metrics.ascent > line.ascent
                || line.metrics.descent > line.thickness - line.ascent);
        let trailing_spaces = self.model.word_settings().enabled("ulTrailSpace");
        let mut rules = eoc_render::text_rules(
            self.fonts,
            &line,
            &content.formats,
            eoc_render::LineRules::Word {
                trailing_spaces,
                asian: super::spacing::asian_text(self.model),
            },
        )
        .map_err(|reason| PaginationError::Render {
            object: content.object,
            reason,
        })?;
        for rule in &mut rules {
            rule.rgb = rule.rgb.or(Some(content.color));
            self.charge(size_of_val(rule) + size_of_val(rule.corners.as_slice()))?;
        }
        let mut clusters = std::mem::take(&mut line.clusters);
        if !clusters.is_sorted_by_key(|c| c.bytes.start) {
            clusters.sort_unstable_by_key(|c| c.bytes.start);
        }
        let mut groups: Vec<Group> = Vec::new();
        let mut cursor = line.bytes.start;
        for (index, cluster) in clusters.iter().enumerate() {
            if cluster.bytes.start != cursor {
                return Err(PaginationError::InvalidGeometry);
            }
            cursor = cluster.bytes.end;
            let at = cluster.bytes.start;
            if let Ok(object) = content
                .inline
                .binary_search_by_key(&at, |(_, item)| item.byte)
            {
                let (id, item) = content.inline[object];
                if page + 1 != self.pages.len()
                    || !cluster.glyphs.is_empty()
                    || cluster.advance < item.advance - item.gap
                {
                    return Err(PaginationError::InvalidGeometry);
                }
                let before = content.inline[..object].iter().rev();
                let part = before.take_while(|(other, _)| *other == id).count();
                let parts = content.parts.get(&id);
                if let Some(parts) = parts {
                    let first = object - part;
                    let last = &content.inline[first + parts.each.len() - 1].1;
                    let inside = |byte| (line.bytes.start..line.bytes.end).contains(&byte);
                    let whole = inside(content.inline[first].1.byte) && inside(last.byte);
                    let at = x + cluster.start;
                    match &parts.whole {
                        Some(formula) if whole && part == 0 => {
                            self.print_math(id, formula.clone(), at, baseline)?;
                        }
                        Some(_) if whole => {}
                        _ => {
                            let (offset, formula) = &parts.each[part];
                            self.print_math(id, formula.clone(), at + offset, baseline)?;
                        }
                    }
                } else {
                    self.emit_inline(id, &item, x + cluster.start, y..y + h, baseline)?;
                }
                continue;
            }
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
                let first = issues.partition_point(|issue| issue.bytes.end <= at);
                let reported = issues[first..]
                    .iter()
                    .take_while(|issue| issue.bytes.start <= at)
                    .any(|issue| {
                        issue.kind == eoc_text::FontIssueKind::MissingGlyph
                            && issue.used == cluster.font
                            && issue.bytes.end >= cursor
                    });
                if !reported {
                    return Err(PaginationError::MissingGlyph {
                        object: content.object,
                        physical: self.pages[page].physical,
                        font: cluster.font,
                        text: content.text.clone(),
                        bytes: cluster.bytes.clone(),
                        source: delta
                            .map(|d| (at as i64 + d) as usize..(cursor as i64 + d) as usize),
                    });
                }
            }
            let mark = piece.and_then(|p| p.mark);
            let revision = piece.and_then(|p| p.revision).map(|(id, _)| id);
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
            if let Some(group) = groups.last_mut()
                && group.delta == delta
                && group.color == color
                && group.revision == revision
                && group.clusters.end == index
            {
                group.clusters.end += 1;
            } else {
                groups.push(Group {
                    delta,
                    color,
                    revision,
                    clusters: index..index + 1,
                });
            }
        }
        if cursor != line.bytes.end {
            return Err(PaginationError::InvalidGeometry);
        }
        if groups.is_empty() && !line.bytes.is_empty() {
            line.bytes.end = line.bytes.start;
            line.graphemes.end = line.graphemes.start;
            groups.push(Group {
                delta: None,
                color: content.color,
                revision: None,
                clusters: 0..0,
            });
        }
        if groups.is_empty() {
            let shift = content
                .pieces
                .last()
                .and_then(|p| p.source.map(|s| s as i64 - p.display.start as i64));
            groups.push(Group {
                delta: shift,
                color: content.color,
                revision: None,
                clusters: 0..0,
            });
        }
        for Group {
            delta,
            color,
            revision,
            clusters: range,
        } in groups
        {
            let mut part = line.clone();
            let group = &clusters[range];
            let left = group.iter().map(|c| c.start).min().unwrap_or(0);
            if let (Some(first), Some(last)) = (group.first(), group.last()) {
                part.bytes = first.bytes.start..last.bytes.end;
                part.graphemes = first.graphemes.start..last.graphemes.end;
                part.advance = group.iter().map(|c| c.start + c.advance).max().unwrap_or(0) - left;
            }
            // A line drawn in one piece shares its clusters with the shaped paragraph.
            part.clusters = if left == 0 && group.len() == clusters.len() {
                clusters.clone()
            } else {
                let moved = |cluster: &Cluster| Cluster {
                    start: cluster.start - left,
                    ..cluster.clone()
                };
                group.iter().map(moved).collect()
            };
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
            let ink = extent(&content.text, &part);
            let bytes = source.clone().unwrap_or_else(|| part.bytes.clone());
            let ink = x + left + ink.start..x + left + ink.end;
            self.beside_page(page, content.object, ink, bytes)?;
            if clip && !self.ink_within(&part, part.ascent, part.thickness)? {
                self.charge(size_of::<super::BodyOverflow>())?;
                self.pages[page].overflow.push(super::BodyOverflow {
                    object: content.object,
                    cell: None,
                    path: Vec::new(),
                    bytes: source.clone().unwrap_or_else(|| part.bytes.clone()),
                    cause: super::OverflowCause::ExactLine,
                });
            }
            // The first part of a line draws the lines of all.
            let mut rules = std::mem::take(&mut rules);
            for [x, _] in rules.iter_mut().flat_map(|rule| &mut rule.corners) {
                *x -= left as f64;
            }
            self.charge(size_of::<PrintedLine>() + size_of_val(issues.as_slice()))?;
            self.pages[page].lines.push(PrintedLine {
                object: content.object,
                revision,
                cell: None,
                path: Vec::new(),
                repeated: false,
                text: content.text.clone(),
                line: part,
                issues,
                clip,
                hyphens_missing,
                source,
                turn: super::Turn::None,
                x: x + left,
                baseline,
                color,
                rules: rules.into(),
            });
        }
        if body {
            let end = self.pages[page].lines.len();
            self.charge(size_of::<super::FlowLine>())?;
            self.pages[page].flow.push(super::FlowLine {
                object: content.object,
                section: self.owner,
                column: self.column,
                bytes: line.bytes,
                runs: first..end,
                note: content.note,
                counted: None,
            });
        }
        Ok(())
    }
}
