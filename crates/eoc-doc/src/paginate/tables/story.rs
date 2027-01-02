//! ECMA-376-1 §17.4.65. A cell holds paragraphs with the properties they have in the body.
use std::collections::VecDeque;
use std::sync::Arc;

use eoc_model::{
    Alignment, CellAddress, CellDirection, CellLayout, LineSpacing, Object, ObjectId,
    ParagraphFlow, Place, Shape, StyleId, Table, WrapMode,
};

use super::{
    CellLine, CellText, Item, Pager, PaginationError, Result, UnfinishedCause, emu, measure::Input,
    plus,
};
use crate::ListLabel;
use crate::paginate::{
    anchors::{Anchors, framed, side},
    body::Body,
    output::fits,
    runs::{Content, Measured},
    spacing::{Previous, height, natural, reserve_marks, set_height, sizes},
};

pub(super) enum Block<'a> {
    Text(Box<Text>),
    Table(Input<'a>),
}

pub(super) struct Text {
    pub content: Content,
    pub flow: ParagraphFlow,
    pub label: Option<ListLabel>,
    unfinished: Vec<(usize, ObjectId, UnfinishedCause)>,
    align: Alignment,
    style: Option<StyleId>,
    start: i64,
    first: i64,
    end: i64,
}

impl Text {
    /// Indents of the first line, the other lines and the trailing edge.
    pub fn indents(&self) -> [i64; 3] {
        [self.start + self.first, self.start, self.end]
    }
}

impl<'m> Pager<'m> {
    /// The blocks of a cell. Pictures anchored in a paragraph belong to that paragraph.
    pub(super) fn story(
        &mut self,
        ids: &[ObjectId],
        cell: &CellLayout,
        context: &Body,
    ) -> Result<Vec<Block<'m>>> {
        let model = self.model;
        let mut blocks = Vec::with_capacity(ids.len());
        for &id in ids {
            if model.picture_anchor(id)?.is_some() {
                continue;
            }
            blocks.push(match model.object(id)? {
                Object::Paragraph(_) => Block::Text(Box::new(self.cell_text(id, cell, context)?)),
                Object::Table(table) => Block::Table(self.measure_table(id, table, None, context)?),
                object => Block::Text(Box::new(self.lone_object(id, object, cell)?)),
            });
        }
        Ok(blocks)
    }

    /// A block without a paragraph of its own stands in a line as an inline object.
    fn lone_object(&mut self, id: ObjectId, object: &Object, cell: &CellLayout) -> Result<Text> {
        let mut unfinished = Vec::new();
        let boxed = |advance, ascent, descent| eoc_text::InlineBox {
            gap: 0,
            byte: 0,
            advance,
            ascent,
            descent,
        };
        let item = match object {
            Object::Equation(equation) => {
                let (formula, (metrics, _), _) = self.math(id, equation)?;
                boxed(formula.0.width_emu(), metrics.ascent, metrics.descent)
            }
            Object::Drawing(drawing) if matches!(drawing.shape, Shape::Picture(_)) => {
                let (frame, layout) = framed(self.model, id)?;
                let plain = self.model.drawing_style(id)?;
                if !plain.is_none_or(|style| style.transform_only()) {
                    unfinished.push((0, id, UnfinishedCause::Undrawn));
                }
                if layout.wrap != WrapMode::Inline {
                    unfinished.push((0, id, UnfinishedCause::NoWrapInCell));
                }
                self.inline_metrics(id, frame, &layout, 0)?
            }
            Object::Drawing(drawing) => {
                unfinished.push((0, id, UnfinishedCause::Undrawn));
                let size = |value| i64::try_from(value).map_err(|_| PaginationError::ResourceLimit);
                let (width, height) = (size(drawing.width_emu)?, size(drawing.height_emu)?);
                boxed(width.max(1), height.max(1), 0)
            }
            _ => {
                // The model has no size for a chart in a text document yet.
                unfinished.push((0, id, UnfinishedCause::Undrawn));
                let (metrics, _) = self.mark_metrics(&self.options.default_style)?;
                boxed(metrics.ascent, metrics.ascent, metrics.descent)
            }
        };
        let mut content = Content::plain(id, "\u{fffc}");
        if !unfinished
            .iter()
            .any(|u| u.2 == UnfinishedCause::NoWrapInCell)
        {
            content.inline = vec![(id, item)];
        } else {
            content.text = "".into();
        }
        let [start, end] = match object {
            Object::Equation(_) => self.model.word_settings().equation_margins.map(emu),
            _ => [0; 2],
        };
        Ok(Text {
            content,
            flow: ParagraphFlow::default(),
            label: None,
            unfinished,
            align: match object {
                Object::Equation(_) => side(self.model.equation_alignment(id)?),
                _ => cell.horizontal.unwrap_or(Alignment::Start),
            },
            style: None,
            start,
            first: 0,
            end,
        })
    }

    fn cell_text(&mut self, id: ObjectId, cell: &CellLayout, context: &Body) -> Result<Text> {
        let (mut format, mut flow) = self.resolved_paragraph(id)?;
        self.center_equations(context.inline.get(&id), &mut format, &mut flow)?;
        if flow.line.is_none() {
            flow.line = self.model.cell_line_spacing(cell.line)?;
        }
        if self.options.show_full_content
            && let Some(LineSpacing::Exact(size)) = flow.line
        {
            flow.line = Some(LineSpacing::AtLeast(size));
        }
        if flow.bidi.is_none() && cell.direction == CellDirection::RightToLeft {
            flow.bidi = Some(true);
        }
        let label = context.labels.get(&id).cloned();
        let level = flow
            .numbering
            .as_ref()
            .map(|n| &n.levels[usize::from(n.level)]);
        let mut content = Content::paragraph(self.model, id, self.options, label.as_ref(), level)?;
        self.show_fields(&mut content)?;
        self.charge(content.text.len())?;
        if let Some(pictures) = context.inline.get(&id) {
            self.prepare_inline(&mut content, pictures, None)?;
        }
        self.prepare_cell_notes(&mut content)?;
        let mut unfinished = Vec::new();
        if let Some(pictures) = context.anchors.get(&id) {
            let places = Anchors::new(&content, pictures).places();
            let cause = UnfinishedCause::NoWrapInCell;
            unfinished.extend(places.into_iter().map(|(byte, id)| (byte, id, cause)));
        }
        if self.notes_restart_on_pages() {
            let marks = content.note_marks.iter().map(|mark| mark.display.start);
            unfinished.extend(marks.map(|byte| (byte, id, UnfinishedCause::NoteNumbers)));
        }
        content.exact = matches!(flow.line, Some(LineSpacing::Exact(_)));
        content.rtl = self.direction(&flow);
        content.hyphenate(self.model, self.options, &flow);
        self.character_grid(&mut content, &self.section)?;
        let shift = self.number_offset(&content, label.as_ref(), &flow)?;
        let mark = content
            .mark_style
            .as_ref()
            .unwrap_or(&self.options.default_style);
        content.marker = Some(self.mark_metrics(mark)?);
        let listed = |value: fn(&ListLabel) -> i32| label.as_ref().map(value);
        Ok(Text {
            start: emu(flow.start.or(listed(|l| l.indent)).unwrap_or(0)),
            first: emu(flow.first_line.or(listed(|l| l.first_line)).unwrap_or(0)) - shift,
            end: emu(flow.end.unwrap_or(0)),
            align: format
                .alignment
                .or(cell.horizontal)
                .unwrap_or(Alignment::Start),
            style: self.paragraph_style(id)?,
            unfinished,
            label,
            flow,
            content,
        })
    }

    /// Lines with their left and right indents.
    fn cell_lines(
        &mut self,
        text: &Text,
        inner: i64,
        grid: Option<i64>,
    ) -> Result<Vec<(Measured, [i64; 2])>> {
        let Text { content, flow, .. } = text;
        let overflow = PaginationError::Overflow(content.object);
        let [first, start, end] = text.indents();
        let mut lines = Vec::new();
        let (mut byte, mut graphemes, mut indent) = (0, 0, first);
        loop {
            let mut trailing = end;
            if let Some(pitch) = content.char_pitch
                && flow.adjust_right_indent != Some(false)
            {
                let room = inner - indent - end;
                let remainder = room.rem_euclid(pitch);
                if remainder < room {
                    trailing += remainder;
                }
            }
            let width = inner - indent - trailing;
            if width <= 0 {
                return Err(overflow);
            }
            let label = text.label.as_ref().filter(|_| byte == 0);
            let mut p = self.paragraph(content, width, indent, flow, text.align, label)?;
            content.hyphens_from(self.model, byte, &mut p);
            let pictures = content.inline.partition_point(|(_, item)| item.byte < byte);
            for (_, item) in &content.inline[pictures..] {
                let mut placed = *item;
                placed.byte -= byte;
                p.inline_boxes.push(placed);
            }
            let mut shaped = self.shape(content, byte, graphemes, &p)?;
            if let (Some(label), Some(line)) = (label, shaped.front())
                && line.line.bytes.end < label.text.len()
            {
                return Err(overflow);
            }
            // The other lines are broken again when the first one has an indent of its own.
            let split = byte == 0 && first != start && shaped.len() > 1;
            if split {
                shaped.truncate(1);
            }
            let sides = if flow.bidi == Some(true) {
                [trailing, indent]
            } else {
                [indent, trailing]
            };
            for mut measured in shaped {
                let line = &mut measured.line;
                reserve_marks(self.model, line, flow.line, grid)?;
                set_height(
                    line,
                    height(self.model, sizes(line), flow.line, grid, false)?,
                );
                if !fits(&content.text, line, width) {
                    return Err(overflow);
                }
                (byte, graphemes) = (line.bytes.end, line.graphemes.end);
                lines.push((measured, sides));
            }
            if !split {
                return Ok(lines);
            }
            indent = start;
        }
    }

    fn paragraph_style(&self, id: ObjectId) -> Result<Option<StyleId>> {
        Ok(self.model.object_style(id)?.or(self.model.normal_style()))
    }

    /// The space below a paragraph that a table follows. Contextual spacing compares it with the
    /// first paragraph of the first cell.
    pub(super) fn space_above(&self, table: &Table, previous: Previous) -> Result<i64> {
        let first = table.story(0, table.cell_columns(0).start).first();
        let Some(&first) = first.filter(|_| previous.contextual) else {
            return Ok(previous.after);
        };
        let same = matches!(self.model.object(first)?, Object::Paragraph(_))
            && self.paragraph_style(first)? == previous.style.or(self.model.normal_style());
        Ok(if same { 0 } else { previous.after })
    }

    /// Styles of the paragraphs before and after a cell in the order of the document. Word counts
    /// the end of a row and a covered cell as a paragraph in the default style.
    fn styles_beside(&self, cell: CellAddress) -> Result<[Option<Option<StyleId>>; 2]> {
        let model = self.model;
        let Object::Table(table) = model.object(cell.table)? else {
            return Err(PaginationError::InvalidGeometry);
        };
        let style = |id: Option<&ObjectId>| -> Result<Option<Option<StyleId>>> {
            match id {
                Some(&id) if matches!(model.object(id)?, Object::Paragraph(_)) => {
                    self.paragraph_style(id).map(Some)
                }
                _ => Ok(None),
            }
        };
        let cells = table.row_cells(cell.row);
        let index = cells.iter().position(|&at| at == (cell.row, cell.column));
        let index = index.ok_or(PaginationError::InvalidGeometry)?;
        let normal = Some(model.normal_style());
        let beside = |at: (u32, u32), last: bool| {
            if at.0 != cell.row {
                return Ok(normal);
            }
            let story = table.story(at.0, at.1);
            style(if last { story.last() } else { story.first() })
        };
        let before = if index > 0 {
            beside(cells[index - 1], true)?
        } else if cell.row > 0 {
            normal
        } else {
            let (blocks, place) = match model.place(cell.table)? {
                Place::Body(place) => (model.order(), place),
                Place::Story { story, index } => (model.story(story)?, index),
                Place::ChartData(_) => return Err(PaginationError::InvalidGeometry),
            };
            style(blocks[..place].last())?
        };
        let after = match cells.get(index + 1) {
            Some(&at) => beside(at, false)?,
            None => normal,
        };
        Ok([before, after])
    }

    /// Lines and nested tables of a cell from top to bottom, and the height they need.
    pub(super) fn story_items(
        &mut self,
        blocks: Vec<Block<'m>>,
        cell: CellAddress,
        inner: i64,
        pitch: Option<i64>,
    ) -> Result<(VecDeque<Item>, i64)> {
        let mut items = VecDeque::new();
        let mut total = 0;
        let mut previous: Option<Previous> = None;
        let contextual = |block: &Block<'_>| matches!(block, Block::Text(text) if text.flow.contextual_spacing == Some(true));
        let [above, below] = if blocks.iter().any(contextual) {
            self.styles_beside(cell)?
        } else {
            [None; 2]
        };
        let settings = self.model.word_settings();
        let html = !settings.enabled("doNotUseHTMLParagraphAutoSpacing");
        // Word leaves out the spacing at the top and the bottom of a cell only when it is automatic
        // or when the paragraph beside the cell has the same style. A page edge changes nothing.
        let drops = |auto: Option<bool>, contextual: bool, same: bool| {
            html && auto == Some(true) || contextual && same
        };
        let mut last = false;
        let count = blocks.len();
        for (index, block) in blocks.into_iter().enumerate() {
            let mut text = match block {
                Block::Text(text) => *text,
                Block::Table(table) => {
                    let before = match previous.take() {
                        Some(previous) => self.space_above(table.table(), previous)?,
                        None => 0,
                    };
                    let (grid, start) = self.child_grid(table, inner)?;
                    total = plus(total, plus(before, grid.remaining)?)?;
                    items.push_back(Item::Nested {
                        before,
                        start,
                        grid: Box::new(grid),
                    });
                    continue;
                }
            };
            let grid = pitch.filter(|_| text.flow.snap_to_grid != Some(false));
            let [first, start, end] = text.indents();
            let room = (inner - first.max(start) - end).max(1);
            for (id, item) in &mut text.content.inline {
                if item.advance > room {
                    item.advance = room;
                    let cause = UnfinishedCause::WiderThanCell;
                    text.unfinished.push((item.byte, *id, cause));
                }
            }
            let lines = self.cell_lines(&text, inner, grid)?;
            self.charge(lines.len() * size_of::<Measured>())?;
            let contextual = text.flow.contextual_spacing == Some(true);
            let (top, _) = lines.first().ok_or(PaginationError::InvalidGeometry)?;
            let single = natural(top.line.metrics)?;
            let first = items.is_empty();
            let mut before =
                if first && drops(text.flow.before_auto, contextual, above == Some(text.style)) {
                    0
                } else {
                    self.gap_before(previous, text.style, &text.flow, single)?
                };
            let (bottom, _) = lines.last().ok_or(PaginationError::InvalidGeometry)?;
            let single = natural(bottom.line.metrics)?;
            previous = Some(Previous {
                style: text.style,
                after: self.space(&text.flow, false, single)?,
                contextual,
                numbered: text.flow.numbering.is_some(),
                automatic: text.flow.after_auto == Some(true),
            });
            last = drops(text.flow.after_auto, contextual, below == Some(text.style));
            // Word gives no height to the one empty paragraph that has to follow a nested table at the
            // end of a cell. Its line stands over the end of that table.
            if self.words()
                && index + 1 == count
                && matches!(items.back(), Some(Item::Nested { .. }))
                && text.content.inline.is_empty()
                && matches!(self.model.object(text.content.object)?, Object::Paragraph(text) if text.is_empty())
            {
                before = -lines.iter().map(|(m, _)| m.line.thickness).sum::<i64>();
                last = true;
            }
            let object = text.content.object;
            let shared = Arc::new(CellText {
                content: text.content,
                align: text.align,
                unfinished: text.unfinished,
            });
            for (measured, indent) in lines {
                total = plus(total, plus(before, measured.line.thickness)?)?;
                items.push_back(Item::Line(CellLine {
                    text: Arc::clone(&shared),
                    measured: Arc::new(measured),
                    before: std::mem::take(&mut before),
                    indent,
                    held: false,
                }));
            }
            for index in self.unread_in(object) {
                let room = self.unread_room(index);
                total = plus(total, room.height)?;
                items.push_back(Item::Unread(room));
            }
        }
        let after = previous.filter(|_| !last).map_or(0, |p| p.after);
        Ok((items, plus(total, after)?))
    }
}
