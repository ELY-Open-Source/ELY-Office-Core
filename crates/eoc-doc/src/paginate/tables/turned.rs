//! Cells whose text runs down or up the page. Word lays it out in the height the cell gets on its page.
use std::sync::Arc;

use eoc_model::{Alignment, CellDirection, CellLayout, LineSpacing, Object, Shared, TableLayout};

use super::{
    CellBox, CellLine, CellText, Item, Pager, PaginationError, Result, draw::Position, emu,
    measure::Filling, noted,
};
use crate::WrapRect;
use crate::paginate::{
    BodyOverflow, OutputPage, OverflowCause, PrintedRect, Turn, runs::Content, runs::Measured,
    spacing::line_pitch,
};

/// Room without an end for text that is measured before its cell has a height, in twips.
const ENDLESS: u32 = 31_680;

#[derive(Clone)]
pub(super) struct Turned {
    turn: Turn,
    /// Inner margin at the lower end of the cell, which the grid decides.
    pub below: i64,
    /// Room for the line below the table, when the cell ends with it.
    pub closing: i64,
    /// Height of the first line, which the row has at least.
    pub least: i64,
    /// Height of all lines, one for each paragraph.
    pub natural: i64,
    pub noted: bool,
    /// Text of a cell without paragraphs of its own.
    plain: Option<(Arc<CellText>, Option<LineSpacing>)>,
}

pub(super) fn turn(direction: CellDirection) -> Turn {
    match direction {
        CellDirection::LeftToRight | CellDirection::RightToLeft => Turn::None,
        CellDirection::TopToBottom => Turn::Clockwise,
        CellDirection::BottomToTop => Turn::Counterclockwise,
    }
}

/// The room for text of a cell, and the way its lines run.
struct Frame {
    turn: Turn,
    bounds: WrapRect,
}

impl Frame {
    /// Takes a distance along the lines and one across them.
    fn point(&self, along: i64, across: i64) -> (i64, i64) {
        let b = self.bounds;
        match self.turn {
            Turn::Counterclockwise => (b.left + across, b.bottom - along),
            Turn::None | Turn::Clockwise => (b.right - across, b.top + along),
        }
    }

    fn bounds(&self, inner: WrapRect) -> WrapRect {
        let a = self.point(inner.left, inner.top);
        let b = self.point(inner.right, inner.bottom);
        WrapRect {
            left: a.0.min(b.0),
            top: a.1.min(b.1),
            right: a.0.max(b.0),
            bottom: a.1.max(b.1),
        }
    }

    /// The left upper corner of an object that stays upright in the middle of its turned place.
    fn corner(&self, [x, y, width, height]: [i64; 4]) -> (i64, i64) {
        let (x, y) = self.point(x + width / 2, y + height / 2);
        (x - width / 2, y - height / 2)
    }
}

impl<'m> Pager<'m> {
    fn table_pitch(&self) -> Option<i64> {
        let settings = self.model.word_settings();
        let applies = settings.enabled("adjustLineHeightInTable");
        line_pitch(&self.section).filter(|_| applies)
    }

    fn plain_lines(
        &mut self,
        text: &Arc<CellText>,
        spacing: Option<LineSpacing>,
        inner: i64,
    ) -> Result<(std::collections::VecDeque<Item>, i64)> {
        let pitch = self.table_pitch();
        let (lines, height) = self.fixed_lines(&text.content, inner, text.align, pitch, spacing)?;
        self.charge(lines.len() * size_of::<Measured>())?;
        let item = |line| {
            Item::Line(CellLine {
                text: Arc::clone(text),
                measured: Arc::new(line),
                before: 0,
                indent: [0; 2],
                held: false,
            })
        };
        Ok((lines.into_iter().map(item).collect(), height))
    }

    /// What a row has to know about a turned cell before it has a height.
    pub(super) fn measure_turned(
        &mut self,
        filling: Filling<'m>,
        style: &CellLayout,
        address: eoc_model::CellAddress,
    ) -> Result<Turned> {
        let room = emu(ENDLESS);
        let (items, natural, plain) = match filling {
            Filling::Story(blocks) => {
                let (items, height) =
                    self.story_items(blocks, address, room, self.table_pitch())?;
                (items, height, None)
            }
            Filling::Plain(_, nested) if !nested.is_empty() => {
                return Err(PaginationError::Unsupported(address.table));
            }
            Filling::Turned(cell) => return Ok(*cell),
            Filling::Plain(content, _) => {
                let mut content: Content = *content;
                let spacing = self.cell_spacing(style)?;
                content.exact = matches!(spacing, Some(LineSpacing::Exact(_)));
                let text = Arc::new(CellText {
                    content,
                    align: style.horizontal.unwrap_or(Alignment::Start),
                    unfinished: Vec::new(),
                });
                let (items, height) = self.plain_lines(&text, spacing, room)?;
                (items, height, Some((text, spacing)))
            }
        };
        let least = match items.front() {
            Some(Item::Line(line)) => line.before + line.measured.line.thickness,
            Some(Item::Nested { before, grid, .. }) => before + grid.remaining,
            Some(Item::Unread(place)) => place.height,
            None => 0,
        };
        Ok(Turned {
            turn: turn(style.direction),
            below: 0,
            closing: 0,
            least,
            natural,
            noted: items.iter().any(noted),
            plain,
        })
    }

    pub(super) fn draw_turned(
        &mut self,
        cell: &CellBox,
        turned: &Turned,
        pos: Position<'_>,
        (right, bottom): (i64, i64),
        closed: bool,
    ) -> Result<()> {
        // A cell that goes on to the next page has the line of the page break below its room.
        let closing = if closed { turned.closing } else { 0 };
        let left = pos.x + cell.left;
        let top = pos.y + cell.before;
        let frame = Frame {
            turn: turned.turn,
            bounds: WrapRect {
                left,
                top,
                right: (right - cell.right).max(left + 1),
                bottom: (bottom - turned.below - closing).max(top + 1),
            },
        };
        let b = frame.bounds;
        let (length, across) = (b.bottom - b.top, b.right - b.left);
        let (items, needed) = if let Some((text, spacing)) = &turned.plain {
            self.plain_lines(text, *spacing, length)?
        } else {
            let model = self.model;
            let Object::Table(table) = model.object(cell.address.table)? else {
                return Err(PaginationError::InvalidGeometry);
            };
            let at = (cell.address.row, cell.address.column);
            let blank = TableLayout::default();
            let plain = CellLayout::default();
            let layout = table.document_layout().unwrap_or(&blank);
            let style = layout.cells.get(&at).unwrap_or(&plain);
            let blocks = self.story(table.story(at.0, at.1), style, pos.context)?;
            self.story_items(blocks, cell.address, length, self.table_pitch())?
        };
        let mut inner = CellBox {
            address: cell.address,
            path: cell.path.clone(),
            columns: 0..1,
            end: 1,
            borders: [None; 4],
            ends: [None; 2],
            align: cell.align,
            fill: None,
            left: 0,
            right: 0,
            before: 0,
            remaining: needed,
            continued: false,
            items,
            turned: None,
        };
        let end = if self.options.show_full_content {
            across.max(needed)
        } else {
            across
        };
        // The lines are printed on a sheet of their own, which is then turned into the cell.
        let page = self.pages.len() - 1;
        let size = emu(ENDLESS).max(length).max(end);
        let sheet = OutputPage::blank(self.pages[page].physical, self.owner, [size; 2]);
        let real = std::mem::replace(&mut self.pages[page], sheet);
        let notes = self.cell_notes.len();
        let at = Position {
            x: 0,
            y: 0,
            full: across,
            ..pos
        };
        self.draw_cell(&mut inner, at, length, end, true, None)?;
        for note in &mut self.cell_notes[notes..] {
            note.bottom = bottom;
        }
        let sheet = std::mem::replace(&mut self.pages[page], real);
        self.take_sheet(cell, &frame, sheet)
    }

    fn take_sheet(&mut self, cell: &CellBox, frame: &Frame, sheet: OutputPage) -> Result<()> {
        let page = self.page();
        let first = page.lines.len();
        for mut flow in sheet.flow {
            flow.runs = first + flow.runs.start..first + flow.runs.end;
            page.flow.push(flow);
        }
        for mut line in sheet.lines {
            (line.x, line.baseline) = frame.point(line.x, line.baseline);
            line.turn = match (frame.turn, line.turn) {
                (turn, Turn::None) => turn,
                (Turn::Clockwise, Turn::Counterclockwise)
                | (Turn::Counterclockwise, Turn::Clockwise) => Turn::None,
                (turn, _) => turn,
            };
            let bounds = line.bounds();
            if bounds.top < 0 || bounds.bottom > page.height {
                if !line.repeated {
                    page.overflow.push(BodyOverflow {
                        object: line.object,
                        cell: Some(cell.address),
                        path: cell.path.clone(),
                        bytes: line.source.clone().unwrap_or(line.line.bytes.clone()),
                        cause: OverflowCause::FixedRow,
                    });
                }
                line.line.clusters = Shared::default();
                line.rules = Arc::default();
                line.line.bytes.end = line.line.bytes.start;
                line.baseline = line.baseline.clamp(0, page.height);
            }
            page.lines.push(line);
        }
        let paper = page.width;
        for rect in sheet.rects {
            let bounds = frame.bounds(WrapRect {
                left: rect.x,
                top: rect.y,
                right: rect.x + rect.width,
                bottom: rect.y + rect.height,
            });
            let limits = frame.bounds;
            let (x, y) = (
                bounds.left.max(limits.left).max(0),
                bounds.top.max(limits.top),
            );
            let width = bounds.right.min(limits.right).min(paper) - x;
            let height = bounds.bottom.min(limits.bottom) - y;
            if width > 0 && height > 0 {
                page.rects.push(PrintedRect {
                    x,
                    y,
                    width,
                    height,
                    color: rect.color,
                });
            }
        }
        for mut image in sheet.images {
            (image.x, image.y) = frame.corner([image.x, image.y, image.width, image.height]);
            image.bounds = frame.bounds(image.bounds);
            page.images.push(image);
        }
        for mut item in sheet.equations {
            let layout = Arc::clone(&item.layout);
            let size = [item.x, item.y, layout.width_emu(), layout.height_emu()];
            (item.x, item.y) = frame.corner(size);
            item.baseline = item.y + layout.baseline_emu();
            page.equations.push(item);
        }
        for mut mark in sheet.unread {
            mark.bounds = frame.bounds(mark.bounds);
            page.unread.push(mark);
        }
        for mut item in sheet.unfinished {
            item.bounds = frame.bounds(item.bounds);
            page.unfinished.push(item);
        }
        for mut fragment in sheet.fragments {
            fragment.bounds = frame.bounds(fragment.bounds);
            page.fragments.push(fragment);
        }
        for item in sheet.overflow {
            page.overflow.push(item);
        }
        for item in sheet.marker_printer_fallbacks {
            page.marker_printer_fallbacks.push(item);
        }
        Ok(())
    }
}
