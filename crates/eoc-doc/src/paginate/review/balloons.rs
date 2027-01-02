use std::cmp::Reverse;
use std::collections::{BTreeMap, VecDeque};
use std::ops::Range;

use eoc_model::{Alignment, CommentId, CommentTarget, ObjectId, ParagraphFlow};

use super::super::{
    OutputPage, Pager, PaginationError, PrintedBalloon, PrintedLine, PrintedRect, Result, emu,
    runs::{Content, Measured},
    spacing,
};
use crate::WrapRect;

const INK: [u8; 3] = [66, 77, 102];

#[derive(Clone, Copy)]
struct Anchor {
    comment: CommentId,
    object: ObjectId,
    page: usize,
    bounds: WrapRect,
}

// Page-anchored drawings and boxes keep their absolute coordinates when the body shrinks.
fn occupied(pages: &[OutputPage]) -> BTreeMap<usize, Vec<Range<i64>>> {
    let mut occupied = BTreeMap::new();
    for (index, page) in pages.iter().enumerate() {
        let Some(area) = page.review_area else {
            continue;
        };
        let mut bands = Vec::new();
        let inset = super::gutter(area) / 2;
        let mut add = |left, right, top: i64, bottom: i64| {
            if left < area.right - inset
                && right > area.left + inset
                && top < area.bottom
                && bottom > area.top
            {
                bands.push(top.max(area.top)..bottom.min(area.bottom));
            }
        };
        for image in &page.images {
            let b = image.bounds;
            add(b.left, b.right, b.top, b.bottom);
        }
        for line in &page.lines {
            let b = line.bounds();
            add(b.left, b.right, b.top, b.bottom);
        }
        for r in &page.rects {
            add(r.x, r.x + r.width, r.y, r.y + r.height);
        }
        for item in &page.equations {
            add(
                item.x,
                item.x + item.layout.width_emu(),
                item.y,
                item.y + item.layout.height_emu(),
            );
        }
        if !bands.is_empty() {
            bands.sort_unstable_by_key(|b| b.start);
            occupied.insert(index, bands);
        }
    }
    occupied
}

fn room(
    available: Range<i64>,
    height: i64,
    anchor: i64,
    obstacles: &[Range<i64>],
) -> Option<Range<i64>> {
    let mut top = available.start;
    let mut before = None;
    for obstacle in obstacles {
        if obstacle.start - top >= height {
            let slot = top..obstacle.start;
            if anchor < slot.end {
                return Some(slot);
            }
            before = Some(slot);
        }
        top = top.max(obstacle.end);
    }
    if available.end - top >= height {
        Some(top..available.end)
    } else {
        before
    }
}

// Locate the first visible cluster in the range, including a whole ligature at either edge.
fn bounds(page: &OutputPage, line: &PrintedLine, byte: Option<usize>) -> Result<WrapRect> {
    let (x, advance) = if let Some(byte) = byte {
        let index = line.line.clusters.partition_point(|c| c.bytes.end <= byte);
        let cluster = line
            .line
            .clusters
            .get(index)
            .filter(|c| c.bytes.contains(&byte))
            .ok_or(PaginationError::InvalidGeometry)?;
        (line.x + cluster.start, cluster.advance)
    } else {
        (line.x, line.line.advance)
    };
    if line.turn != super::super::Turn::None {
        return Ok(line.bounds());
    }
    let top = line.baseline - line.line.ascent;
    let left = x.min(page.width - 1);
    Ok(WrapRect {
        left,
        right: (left + advance.max(emu(12))).min(page.width),
        top,
        bottom: top + line.line.thickness,
    })
}

impl Pager<'_> {
    fn comment_anchors(&mut self) -> Result<Vec<Anchor>> {
        let mut text = BTreeMap::<_, Vec<_>>::new();
        let mut cells = BTreeMap::new();
        let model = self.model;
        for (id, comment) in model.comments() {
            self.charge(size_of::<Anchor>())?;
            match &comment.target {
                CommentTarget::Text { paragraph, bytes } => {
                    text.entry(*paragraph).or_default().push((bytes, id));
                }
                CommentTarget::Cell(address) => {
                    cells.insert(*address, id);
                }
                CommentTarget::Slide { .. } => return Err(PaginationError::InvalidGeometry),
            }
        }
        for ranges in text.values_mut() {
            ranges.sort_unstable_by_key(|(r, id)| Reverse((r.start, r.end, *id)));
        }
        let mut anchors = Vec::new();
        for (page, sheet) in self.pages.iter().enumerate() {
            for line in &sheet.lines {
                if line.repeated {
                    continue;
                }
                if let Some(cell) = line.cell
                    && let Some(comment) = cells.remove(&cell)
                {
                    anchors.push(Anchor {
                        comment,
                        object: line.object,
                        page,
                        bounds: bounds(sheet, line, None)?,
                    });
                }
                let (Some(source), Some(ranges)) = (&line.source, text.get_mut(&line.object))
                else {
                    continue;
                };
                if source.is_empty() {
                    continue;
                }
                // A comment on removed text alone stands at a point, also behind the last letter.
                while ranges.last().is_some_and(|(r, _)| {
                    r.start < source.end || r.is_empty() && r.start == source.end
                }) {
                    let (bytes, comment) = ranges.pop().ok_or(PaginationError::InvalidGeometry)?;
                    if bytes.end <= source.start && !bytes.is_empty() {
                        continue;
                    }
                    let byte = line.line.bytes.start + bytes.start.saturating_sub(source.start);
                    anchors.push(Anchor {
                        comment,
                        object: line.object,
                        page,
                        bounds: bounds(sheet, line, Some(byte))?,
                    });
                }
            }
        }
        Ok(anchors)
    }

    pub(super) fn balloons(&mut self) -> Result<()> {
        let model = self.model;
        let obstacles = occupied(&self.pages);
        self.charge(
            obstacles
                .values()
                .map(|bands| size_of_val(bands.as_slice()))
                .sum(),
        )?;
        let mut page = 0;
        for anchor in self.comment_anchors()? {
            page = page.max(anchor.page);
            let comment = model.comment(anchor.comment)?;
            let thread = model.comment_thread(anchor.comment)?;
            let root = (None, &comment.author, &comment.text);
            let replies = thread
                .replies
                .iter()
                .enumerate()
                .map(|(i, r)| (Some(i), &r.author, &r.text));
            for (reply, author, value) in std::iter::once(root).chain(replies) {
                self.charge(author.len() + 1 + value.len())?;
                let mut note = Content::plain(anchor.object, &format!("{author}\t{value}"));
                note.color = INK;
                page = self.balloon(page, anchor, reply, &note, &obstacles)?;
            }
        }
        Ok(())
    }

    fn note_lines(
        &mut self,
        note: &Content,
        width: i64,
        from: Option<&Measured>,
    ) -> Result<VecDeque<Measured>> {
        let mut p = self.paragraph(
            note,
            width,
            0,
            &ParagraphFlow::default(),
            Alignment::Start,
            None,
        )?;
        p.hanging = false;
        p.tab_interval = (width / 2)
            .min(self.options.default_style.size_emu.saturating_mul(2))
            .max(1);
        let (byte, grapheme) =
            from.map_or((0, 0), |m| (m.line.bytes.start, m.line.graphemes.start));
        let mut lines = self.shape(note, byte, grapheme, &p)?;
        for measured in &mut lines {
            let line = &mut measured.line;
            let geometry = spacing::height(self.model, spacing::sizes(line), None, None, false)?;
            spacing::set_height(line, geometry);
        }
        Ok(lines)
    }

    fn balloon(
        &mut self,
        mut page: usize,
        anchor: Anchor,
        reply: Option<usize>,
        note: &Content,
        obstacles: &BTreeMap<usize, Vec<Range<i64>>>,
    ) -> Result<usize> {
        let mut previous_width = 0;
        let mut pending = VecDeque::new();
        let mut first = true;
        loop {
            if page == self.pages.len() {
                self.append_sheet()?;
            }
            let sheet = &self.pages[page];
            if sheet.parity_blank {
                page += 1;
                continue;
            }
            let area = sheet.review_area.ok_or(PaginationError::InvalidGeometry)?;
            let gap = super::gutter(area);
            let inset = (gap / 2).max(1);
            let left = area.left + if area.left == 0 { inset } else { gap };
            let right = area.right - if area.left == 0 { gap } else { inset };
            let width = right - left - 2 * inset;
            let next = sheet
                .balloons
                .last()
                .map_or(area.top, |b| b.bounds.bottom + inset);
            if width <= 0 {
                return Err(PaginationError::InvalidGeometry);
            }
            if width != previous_width {
                pending = self.note_lines(note, width, pending.front())?;
                previous_width = width;
            }
            let line_height = pending
                .front()
                .ok_or(PaginationError::InvalidGeometry)?
                .line
                .thickness;
            let full = area.bottom - area.top;
            if line_height > full {
                if page + 1 == self.pages.len() {
                    return Err(PaginationError::Overflow(anchor.object));
                }
                page += 1;
                continue;
            }
            let wanted = if page == anchor.page {
                anchor.bounds.top
            } else {
                next
            };
            let Some(slot) = room(
                next..area.bottom,
                line_height,
                wanted,
                obstacles.get(&page).map_or(&[], Vec::as_slice),
            ) else {
                page += 1;
                continue;
            };
            let pad = inset.min((slot.end - slot.start - line_height) / 2);
            let latest = slot.end - line_height - 2 * pad;
            let top = wanted.clamp(slot.start, latest);
            let start = self.pages[page].lines.len();
            let mut y = top + pad;
            while pending
                .front()
                .is_some_and(|m| m.line.thickness <= slot.end - pad - y)
            {
                let line = pending
                    .pop_front()
                    .ok_or(PaginationError::InvalidGeometry)?;
                let height = line.line.thickness;
                self.emit(
                    page,
                    note,
                    line,
                    left + inset..right - inset,
                    y,
                    Alignment::Start,
                )?;
                y += height;
            }
            let bounds = WrapRect {
                left,
                right,
                top,
                bottom: y + pad,
            };
            self.balloon_frame(page, bounds, area)?;
            if first && reply.is_none() {
                self.comment_mark(anchor, (page == anchor.page).then_some(bounds))?;
            }
            let item = PrintedBalloon {
                comment: anchor.comment,
                reply,
                lines: start..self.pages[page].lines.len(),
                bounds,
                anchor_page: self.pages[anchor.page].physical,
                anchor: anchor.bounds,
            };
            self.charge(size_of::<PrintedBalloon>())?;
            self.pages[page].balloons.push(item);
            if pending.is_empty() {
                return Ok(page);
            }
            if slot.end == area.bottom {
                page += 1;
            }
            first = false;
        }
    }

    fn balloon_frame(&mut self, page: usize, bounds: WrapRect, area: WrapRect) -> Result<()> {
        let width = bounds.right - bounds.left;
        let height = bounds.bottom - bounds.top;
        self.rect(
            page,
            PrintedRect {
                x: bounds.left,
                y: bounds.top,
                width,
                height,
                color: [241, 245, 250],
            },
        )?;
        let rule = (width / 16).clamp(1, emu(8));
        let x = if area.left == 0 {
            bounds.right - rule
        } else {
            bounds.left
        };
        self.rect(
            page,
            PrintedRect {
                x,
                y: bounds.top,
                width: rule,
                height,
                color: INK,
            },
        )
    }

    fn comment_mark(&mut self, anchor: Anchor, balloon: Option<WrapRect>) -> Result<()> {
        let page = anchor.page;
        let mark = anchor.bounds;
        let rule = (mark.bottom - mark.top).min(emu(6));
        self.rect(
            page,
            PrintedRect {
                x: mark.left,
                y: mark.bottom - rule,
                width: mark.right - mark.left,
                height: rule,
                color: INK,
            },
        )?;
        let Some(bounds) = balloon else { return Ok(()) };
        let area = self.pages[page]
            .review_area
            .ok_or(PaginationError::InvalidGeometry)?;
        let left = area.left == 0;
        let x = if left { bounds.right } else { area.left };
        let width = super::gutter(area);
        let y = (mark.top + mark.bottom - rule) / 2;
        let joint = y.clamp(bounds.top, (bounds.bottom - rule).max(bounds.top));
        let pivot = x + width / 2;
        self.rect(
            page,
            PrintedRect {
                x: if left { pivot } else { x },
                y,
                width: width / 2,
                height: rule,
                color: INK,
            },
        )?;
        self.rect(
            page,
            PrintedRect {
                x: pivot,
                y: joint.min(y),
                width: rule,
                height: joint.abs_diff(y) as i64 + rule,
                color: INK,
            },
        )?;
        self.rect(
            page,
            PrintedRect {
                x: if left { x } else { pivot },
                y: joint,
                width: width - width / 2,
                height: rule,
                color: INK,
            },
        )
    }
}
