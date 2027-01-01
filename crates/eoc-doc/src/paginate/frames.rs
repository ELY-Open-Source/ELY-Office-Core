//! Text frames and drop caps. Paragraphs in a row with the same frame stand in it together, and the
//! text that follows runs around it.
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    DropCap, EMU_PER_TWIP, FrameHeight, FrameWrap, HorizontalOrigin, Model, Object, ObjectId,
    StyleId, TextFrame, VerticalOrigin, WrapMode,
};

use super::{
    BodyOverflow, OverflowCause, Pager, PaginationError, Result, body::Body, columns::Begins, emu,
};
use crate::wrap::position;
use crate::{PlacedPicture, WrapRect};

/// Lower end of the text while a frame is measured. Its own height decides where it ends.
const ENDLESS: u32 = i32::MAX as u32;

/// The frame of every framed paragraph, by the first paragraph in it.
#[derive(Default)]
pub(super) struct Frames {
    groups: BTreeMap<ObjectId, (Arc<TextFrame>, Vec<ObjectId>)>,
    first: BTreeMap<ObjectId, ObjectId>,
}

impl Frames {
    pub(super) fn new(model: &Model, ids: &[ObjectId]) -> Result<Self> {
        let mut styles = BTreeMap::<StyleId, Option<Arc<TextFrame>>>::new();
        let mut found = Self::default();
        let mut open: Option<ObjectId> = None;
        for &id in ids {
            let mut frame = None;
            if matches!(model.object(id)?, Object::Paragraph(_)) {
                frame.clone_from(&model.paragraph_properties(id)?.flow.frame);
                if frame.is_none()
                    && let Some(style) = model.object_style(id)?
                {
                    frame = match styles.get(&style) {
                        Some(known) => known.clone(),
                        None => {
                            let known = model.resolved_paragraph(id)?.1.frame;
                            styles.insert(style, known.clone());
                            known
                        }
                    };
                }
            }
            let Some(frame) = frame else {
                open = None;
                continue;
            };
            let first = match open.filter(|first| found.groups[first].0 == frame) {
                Some(first) => first,
                None => {
                    found.groups.insert(id, (frame, Vec::new()));
                    id
                }
            };
            found
                .groups
                .get_mut(&first)
                .ok_or(PaginationError::InvalidGeometry)?
                .1
                .push(id);
            found.first.insert(id, first);
            open = Some(first);
        }
        Ok(found)
    }

    pub(super) fn holds(&self, id: ObjectId) -> bool {
        self.first.contains_key(&id)
    }
}

/// The place of one frame on the page in EMU, without the edges of its border.
struct Place {
    x: i64,
    y: i64,
    width: i64,
    height: i64,
}

impl Pager<'_> {
    fn frame_place(
        &self,
        frame: &TextFrame,
        anchor: i64,
        (width, height): (i64, i64),
    ) -> Result<Place> {
        let page = &self.pages[self.pages.len() - 1];
        let even = page.physical.is_multiple_of(2);
        let body_x = emu(self.layout.body_x.start)..emu(self.layout.body_x.end);
        let body_y = emu(self.layout.body_y.start)..emu(self.layout.body_y.end);
        let column = self.horizontal();
        let x = if frame.drop_cap == DropCap::Margin {
            i128::from(column.start - width - emu(frame.horizontal_space))
        } else {
            let across = match frame.horizontal {
                HorizontalOrigin::Page => 0..page.width,
                HorizontalOrigin::Margin => body_x,
                HorizontalOrigin::Column | HorizontalOrigin::Character => column,
            };
            position(across, emu(frame.x), width, frame.align_x, even)
        };
        // Measured in Word: before mode 15 a frame without an offset stands at its text.
        let inline =
            frame.y == 0 && frame.align_y.is_none() && self.model.word_settings().mode() != 15;
        let down = match frame.vertical {
            _ if inline => anchor..anchor,
            VerticalOrigin::Page => 0..page.height,
            VerticalOrigin::Margin => body_y,
            VerticalOrigin::Paragraph | VerticalOrigin::Line => anchor..anchor,
        };
        let y = position(down, emu(frame.y), height, frame.align_y, even);
        let fit = |at: i128, size: i64, limit: i64| {
            let last = (limit - size).max(0);
            i64::try_from(at.clamp(0, i128::from(last)))
                .map_err(|_| PaginationError::InvalidGeometry)
        };
        Ok(Place {
            // Word keeps the start on the paper, but not the end.
            x: fit(x, 1, page.width)?,
            y: fit(y, height, page.height)?,
            width,
            height,
        })
    }

    /// Lays out the paragraphs in a column of their own and returns where their text ends.
    fn frame_text(
        &mut self,
        members: &[ObjectId],
        context: &Body,
        x: Range<i64>,
        y: i64,
    ) -> Result<i64> {
        // Columns are whole twips. The text keeps its width if the start is rounded down.
        let twips = |at: i64| {
            u32::try_from(at.div_euclid(EMU_PER_TWIP)).map_err(|_| PaginationError::ResourceLimit)
        };
        let start = twips(x.start)?;
        let paper = self.pages[self.pages.len() - 1].width;
        let end = (start + twips(x.end - x.start + EMU_PER_TWIP - 1)?).min(twips(paper)?);
        let layout = self.layout.clone();
        let (region, column, top) = (self.region, self.column, self.y);
        let (previous, open_box) = (self.previous.take(), self.open_box.take());
        let (first_line, balance) = (self.first_line, self.balance.take());
        let pictures = std::mem::take(&mut self.pictures);
        self.layout.columns = std::iter::once(start..end).collect();
        self.layout.body_y.end = ENDLESS;
        self.column = 0;
        self.region.top = y;
        self.region.begins = Begins::Section;
        self.y = y;
        let mut result = Ok(());
        for &id in members {
            result = self.paragraph_through(id, context, &mut None, usize::MAX);
            if result.is_err() {
                break;
            }
        }
        let after = self.previous.map_or(0, |previous| previous.after);
        let bottom = self.y.saturating_add(after);
        self.layout = layout;
        (self.region, self.column, self.y) = (region, column, top);
        (self.previous, self.open_box) = (previous, open_box);
        (self.first_line, self.balance) = (first_line, balance);
        self.pictures = pictures;
        result.map(|()| bottom)
    }

    /// The width of the longest line. Several paragraphs take the whole column.
    fn content_width(
        &mut self,
        members: &[ObjectId],
        context: &Body,
        saved: &super::columns::Resume,
    ) -> Result<i64> {
        let column = self.horizontal();
        let limit = column.end - column.start;
        if members.len() > 1 {
            return Ok(limit);
        }
        let page = self.pages.len() - 1;
        let from = self.pages[page].lines.len();
        self.frame_text(members, context, column.clone(), self.region.top)?;
        let mut lines: BTreeMap<ObjectId, i64> = BTreeMap::new();
        for line in &self.pages[page].lines[from..] {
            let longest = lines.entry(line.object).or_default();
            *longest = line.line.advance.max(*longest);
        }
        let mut width = 1;
        for (id, line) in lines {
            let flow = self.model.resolved_paragraph(id)?.1;
            let indents = [flow.start, flow.end, flow.first_line];
            let indents: i64 = indents.iter().flatten().map(|&n| emu(n.max(0))).sum();
            width = width.max(line + indents);
        }
        self.restore_position(saved);
        Ok(width.min(limit))
    }

    /// Hides what does not fit into a frame of fixed height, and says so.
    fn clip_frame(&mut self, from: (usize, usize), bottom: i64) -> Result<()> {
        let page = self.pages.len() - 1;
        let (lines, flows) = from;
        // Word shows the first line in any case.
        let top = self.pages[page].lines.get(lines).map(|line| line.baseline);
        let cut = self.pages[page].lines[lines..].iter().position(|line| {
            Some(line.baseline) != top
                && line.baseline - line.line.ascent + line.line.thickness > bottom
        });
        let Some(cut) = cut.map(|at| lines + at) else {
            return Ok(());
        };
        let hidden: Vec<_> = self.pages[page].lines[cut..]
            .iter()
            .filter_map(|line| Some((line.object, line.source.clone()?)))
            .filter(|(_, bytes)| !bytes.is_empty())
            .collect();
        for (object, bytes) in hidden {
            self.charge(size_of::<BodyOverflow>())?;
            self.page().overflow.push(BodyOverflow {
                object,
                cell: None,
                path: Vec::new(),
                bytes,
                cause: OverflowCause::TextBox,
            });
        }
        let page = self.page();
        page.lines.truncate(cut);
        let kept = page.flow[flows..]
            .iter()
            .take_while(|line| line.runs.end <= cut)
            .count();
        page.flow.truncate(flows + kept);
        Ok(())
    }

    /// Places a frame and its text at the paragraph that follows. Returns whether `id` is framed.
    pub(super) fn framed_text(&mut self, id: ObjectId, context: &Body) -> Result<bool> {
        let Some((frame, members)) = context.frames.groups.get(&id) else {
            return Ok(context.frames.holds(id));
        };
        let edges = self.frame_edges(context, members)?;
        let saved = self.save_position();
        let width = match frame.width.filter(|width| *width > 0) {
            Some(width) => emu(width),
            None => self.content_width(members, context, &saved)?,
        };
        let anchor = self.y + self.previous.map_or(0, |previous| previous.after);
        let trial = self.frame_place(frame, anchor, (width, 1))?;
        let needed = match frame.height {
            FrameHeight::Exact(height) => emu(height),
            FrameHeight::Content | FrameHeight::AtLeast(_) => {
                let top = self.region.top;
                let bottom = self.frame_text(members, context, trial.x..trial.x + width, top)?;
                self.restore_position(&saved);
                let least = match frame.height {
                    FrameHeight::AtLeast(height) => emu(height),
                    _ => 0,
                };
                (bottom - top).max(least)
            }
        };
        let mut place = self.frame_place(frame, anchor, (width, needed))?;
        // A frame at its text goes to the next page or column together with it.
        let bound = frame.vertical == VerticalOrigin::Paragraph && frame.align_y.is_none();
        if bound && place.y + needed > self.vertical().end && self.y > self.region.top {
            self.next_column()?;
            place = self.frame_place(frame, self.y, (width, needed))?;
        }
        let start = self.fixed_start();
        let page = &self.pages[self.pages.len() - 1];
        let from = (page.lines.len(), page.flow.len());
        self.frame_text(members, context, place.x..place.x + width, place.y)?;
        if matches!(frame.height, FrameHeight::Exact(_)) {
            self.clip_frame(from, place.y + needed)?;
        }
        self.fixed_end(start)?;
        let next = context.after(*members.last().ok_or(PaginationError::InvalidGeometry)?);
        let beside_text = match next {
            Some(next) => matches!(self.model.object(next)?, Object::Paragraph(_)),
            None => false,
        };
        if !beside_text {
            // Measured in Word: a table does not run around it.
            self.y = self.y.max((place.y + needed).min(self.vertical().end));
            return Ok(true);
        }
        if frame.wrap == FrameWrap::None {
            return Ok(true);
        }
        let space =
            |twips: u32| u32::try_from(emu(twips)).map_err(|_| PaginationError::ResourceLimit);
        let (beside, over) = (space(frame.horizontal_space)?, space(frame.vertical_space)?);
        let mut obstacle = PlacedPicture::for_table(
            WrapRect {
                left: place.x - edges[0],
                top: place.y,
                right: place.x + place.width + edges[1],
                bottom: place.y + place.height,
            },
            [over, beside, over, beside],
            true,
            &self.pictures,
        )?;
        obstacle.text_frame = true;
        if frame.wrap == FrameWrap::NotBeside {
            obstacle.wrap = WrapMode::TopBottom;
        }
        self.pictures.push(obstacle);
        Ok(true)
    }

    /// How far the edges of the border reach out of the frame on the left and right.
    fn frame_edges(&self, context: &Body, members: &[ObjectId]) -> Result<[i64; 2]> {
        let mut reach = [0; 2];
        for &id in members {
            let flow = self.model.resolved_paragraph(id)?.1;
            if let Some(look) = context.decoration(self.model, id, &flow)? {
                for (side, edge) in reach.iter_mut().zip(look.reach()) {
                    *side = edge.max(*side);
                }
            }
        }
        Ok(reach)
    }
}
