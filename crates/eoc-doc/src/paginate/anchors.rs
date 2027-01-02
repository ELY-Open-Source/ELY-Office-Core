use std::borrow::Cow;
use std::collections::{BTreeMap, VecDeque};
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    Alignment, EMU_PER_PT, EMU_PER_TWIP, EquationAlignment, Model, Object, ObjectId, ParagraphFlow,
    ParagraphFormat, PictureLayout, Shape, SlideRect, VerticalOrigin, WrapMode,
};
use eoc_text::LineBox;

use super::flow::Formula;
use super::{
    Pager, PaginationError, PrintedImage, Result,
    runs::{Content, Measured, Parts},
};
use crate::wrap::place_frame;
use crate::{PlacedPicture, WrapContext};

pub(super) fn side(alignment: EquationAlignment) -> Alignment {
    match alignment {
        EquationAlignment::Left => Alignment::Start,
        EquationAlignment::Right => Alignment::End,
        EquationAlignment::Center | EquationAlignment::Group => Alignment::Center,
    }
}

/// The frame and wrapping of an object that stands in the text.
pub(super) fn framed(model: &Model, id: ObjectId) -> Result<(SlideRect, Cow<'_, PictureLayout>)> {
    match model.object(id)? {
        Object::Drawing(drawing) if matches!(drawing.shape, Shape::Picture(_)) => {
            let layout = match model.picture_layout(id)? {
                Some(layout) => Cow::Borrowed(layout),
                None => Cow::Owned(PictureLayout::for_drawing(drawing)),
            };
            Ok((drawing.into(), layout))
        }
        _ => Err(PaginationError::InvalidGeometry),
    }
}

/// A distance, which belongs to it, and what the line needs.
type EquationLine = (Formula, i64, eoc_text::LineMetrics);

pub(super) struct Anchors {
    display: Vec<(usize, ObjectId)>,
    next: usize,
    tentative: Option<(usize, bool)>,
    paragraph: Option<(usize, usize, i64)>,
}

impl Anchors {
    pub fn new(content: &Content, source: &[(usize, ObjectId)]) -> Self {
        let mut result = Self {
            display: Vec::with_capacity(source.len()),
            next: 0,
            tentative: None,
            paragraph: None,
        };
        result.project(content, source);
        result
    }

    /// Display byte and object of each anchor.
    pub fn places(self) -> Vec<(usize, ObjectId)> {
        self.display
    }

    pub fn project(&mut self, content: &Content, source: &[(usize, ObjectId)]) {
        let mut spans = content
            .pieces
            .iter()
            .filter_map(|p| p.source.map(|s| (s, &p.display)))
            .peekable();
        self.display.clear();
        for &(at, id) in source {
            while spans.next_if(|&(s, span)| s + span.len() < at).is_some() {}
            let byte = spans.peek().map_or(content.text.len(), |&(s, span)| {
                span.start + at.saturating_sub(s)
            });
            self.display.push((byte, id));
        }
    }

    pub fn due(&self, line: &LineBox, last: bool) -> bool {
        self.display
            .get(self.next)
            .is_some_and(|&(byte, _)| byte < line.bytes.end || (last && byte == line.bytes.end))
    }

    pub fn accept(&mut self, pager: &Pager<'_>) {
        self.tentative = None;
        if !self.display.is_empty()
            && !self
                .paragraph
                .is_some_and(|(p, c, _)| p == pager.pages.len() && c == pager.column)
        {
            self.paragraph = Some((pager.pages.len(), pager.column, pager.y));
        }
    }

    pub fn retry(&mut self, pager: &mut Pager<'_>) {
        if let Some((first, true)) = self.tentative.take() {
            let count = self.next - first;
            pager.pictures.truncate(pager.pictures.len() - count);
            let images = &mut pager.page().images;
            let left = images.len() - count;
            images.truncate(left);
            pager.budget += count * size_of::<PrintedImage>();
            self.next = first;
        }
    }

    pub fn place(
        &mut self,
        pager: &mut Pager<'_>,
        lines: &VecDeque<Measured>,
        x: i64,
        line: Range<i64>,
        baseline: i64,
    ) -> Result<bool> {
        let body = pager.vertical();
        let physical = pager.pages.len();
        let top = self
            .paragraph
            .filter(|&(page, column, _)| page == physical && column == pager.column)
            .map_or(line.start, |(_, _, start)| start);
        let measured = &lines.front().ok_or(PaginationError::InvalidGeometry)?.line;
        let mut bottom = line.end;
        for item in lines.iter().skip(1) {
            if item.line.thickness > body.end - bottom {
                break;
            }
            bottom += item.line.thickness;
        }
        self.tentative
            .get_or_insert((self.next, pager.y > body.start));
        while self.due(measured, lines.len() == 1) {
            let (at, id) = self.display[self.next];
            let (frame, layout) = framed(pager.model, id)?;
            let character =
                if let Some(cluster) = measured.clusters.iter().find(|c| c.bytes.contains(&at)) {
                    let start = x + cluster.start;
                    start..start + cluster.advance
                } else {
                    let end = measured
                        .clusters
                        .iter()
                        .find(|c| c.bytes.end == at)
                        .map_or(x + measured.advance, |c| {
                            x + c.start + if c.rtl { 0 } else { c.advance }
                        });
                    end..end
                };
            let placed = place_frame(
                frame,
                &layout,
                &WrapContext {
                    section: &pager.section,
                    style: pager.model.drawing_style(id)?,
                    physical: physical as u32,
                    column: pager.column,
                    paragraph: top..bottom,
                    line: line.clone(),
                    character,
                    baseline,
                    cell: None,
                },
                &pager.pictures,
            )?;
            if leaves_page(&layout, &placed, pager.page().height)
                && self.tentative.is_some_and(|(_, retry)| retry)
            {
                return Ok(false);
            }
            pager.record_image(id, frame, placed)?;
            self.next += 1;
        }
        Ok(true)
    }
}

/// No text fits below such a picture, so the line it belongs to cannot stay on the page either.
pub(super) fn leaves_page(layout: &PictureLayout, placed: &PlacedPicture, height: i64) -> bool {
    placed.wrap == WrapMode::TopBottom
        && matches!(
            layout.vertical,
            VerticalOrigin::Paragraph | VerticalOrigin::Line
        )
        && placed.bounds.bottom > height
}

impl Pager<'_> {
    pub(super) fn inline_metrics(
        &self,
        id: ObjectId,
        frame: SlideRect,
        layout: &PictureLayout,
        byte: usize,
    ) -> Result<eoc_text::InlineBox> {
        let w = i64::try_from(frame.width_emu).map_err(|_| PaginationError::ResourceLimit)?;
        let h = i64::try_from(frame.height_emu).map_err(|_| PaginationError::ResourceLimit)?;
        let (dx, dy) = crate::wrap::box_delta(w, h, self.model.drawing_style(id)?)?;
        let [top, right, bottom, left] = layout.distances.map(i64::from);
        let extent = |length: i64, delta: i64, padding: i64| {
            length
                .checked_add(2 * delta)
                .and_then(|v| v.checked_add(padding))
                .ok_or(PaginationError::ResourceLimit)
        };
        Ok(eoc_text::InlineBox {
            byte,
            advance: extent(w, dx, left + right)?,
            gap: 0,
            ascent: extent(h, dy, top)?,
            descent: bottom,
        })
    }

    /// Word 16 sets equations without text beside them between the indents of their paragraph,
    /// whatever its alignment and the indent of its first line are. Mostly they are centred.
    pub(super) fn center_equations(
        &self,
        objects: Option<&Vec<(usize, ObjectId)>>,
        format: &mut ParagraphFormat,
        flow: &mut ParagraphFlow,
    ) -> Result<()> {
        for &(_, id) in objects.into_iter().flatten() {
            if !matches!(self.model.object(id)?, Object::Equation(_))
                || !self.model.equation_stands_alone(id)?
            {
                return Ok(());
            }
        }
        // The last one decides for all in the same line.
        if let Some(&(_, id)) = objects.and_then(|objects| objects.last()) {
            format.alignment = Some(side(self.model.equation_alignment(id)?));
            flow.first_line = Some(0);
            // Left stays left in a paragraph from right to left.
            flow.bidi = None;
            let margins = self.model.word_settings().equation_margins;
            for (indent, margin) in [&mut flow.start, &mut flow.end].into_iter().zip(margins) {
                let margin = i32::try_from(margin).map_err(|_| PaginationError::ResourceLimit)?;
                if margin > 0 {
                    *indent = Some(indent.unwrap_or(0).saturating_add(margin));
                }
            }
        }
        Ok(())
    }

    /// Whether nothing but equations stands in this paragraph.
    pub(super) fn only_equations(
        &self,
        inline: &[(ObjectId, eoc_text::InlineBox)],
    ) -> Result<bool> {
        for (id, _) in inline {
            if !matches!(self.model.object(*id)?, Object::Equation(_))
                || !self.model.equation_stands_alone(*id)?
            {
                return Ok(false);
            }
        }
        Ok(!inline.is_empty())
    }

    /// The line of an equation that stands alone has the height of its own font in Word, not that of
    /// the paragraph mark. Word takes the plain face, whose lines are not as high as those of the
    /// one for mathematics.
    pub(super) fn equation_line(&self, style: &eoc_text::TextStyle) -> eoc_text::TextStyle {
        let mut style = style.clone();
        if self.model.has_word_settings() {
            style.families.insert(0, "Cambria".into());
        }
        style
    }

    /// The lines of an equation without text that is too wide for its column, with their places in it
    /// and the room that they need.
    pub(super) fn equation_lines(
        &mut self,
        id: ObjectId,
        width: i64,
    ) -> Result<Option<Vec<EquationLine>>> {
        let Object::Equation(equation) = self.model.object(id)? else {
            return Ok(None);
        };
        if !self.model.has_word_settings() || !self.model.equation_stands_alone(id)? {
            return Ok(None);
        }
        let ((layout, color), (_, text), _) = self.math(id, equation)?;
        if width <= 0 || layout.width_emu() <= width {
            return Ok(None);
        }
        let indent = self.model.word_settings().equation_indent.unwrap_or(1440);
        let indent = i64::from(indent) * EMU_PER_TWIP;
        let indent = if indent < width { indent } else { 0 };
        let lines = layout.divided(width, width - indent, indent);
        if lines.is_empty() {
            return Ok(None);
        }
        let others = lines[1..].iter().map(|line| indent + line.width_emu());
        let widest = others.chain([lines[0].width_emu()]).max().unwrap_or(0);
        let alignment = self.model.equation_alignment(id)?;
        let group = match alignment {
            EquationAlignment::Group => (width - widest).max(0) / 2,
            _ => 0,
        };
        let lines = lines.into_iter().enumerate().map(|(index, line)| {
            let spare = (width - line.width_emu()).max(0);
            let offset = match alignment {
                _ if index > 0 => group + indent,
                EquationAlignment::Left | EquationAlignment::Group => group,
                EquationAlignment::Right => spare,
                EquationAlignment::Center => spare / 2,
            };
            let metrics = self.around(&line, text);
            ((Arc::new(line), color), offset, metrics)
        });
        Ok(Some(lines.collect()))
    }

    /// An equation beside text and its parts, between which a line may end, each with the room behind
    /// it and what the line needs.
    fn equation_parts(&mut self, id: ObjectId) -> Result<Option<(Formula, Vec<EquationLine>)>> {
        let Object::Equation(equation) = self.model.object(id)? else {
            return Ok(None);
        };
        if !self.model.has_word_settings() || self.model.equation_stands_alone(id)? {
            return Ok(None);
        }
        let (whole, (_, text), _) = self.math(id, equation)?;
        let parts = whole.0.segments();
        if parts.is_empty() {
            return Ok(None);
        }
        let parts = parts.into_iter().map(|(part, gap)| {
            let metrics = self.around(&part, text);
            ((Arc::new(part), whole.1), gap, metrics)
        });
        let parts = parts.collect();
        Ok(Some((whole, parts)))
    }

    /// The room in a line for an object that stands in the text.
    fn inline_box(&mut self, id: ObjectId, byte: usize) -> Result<eoc_text::InlineBox> {
        if let Object::Equation(equation) = self.model.object(id)? {
            let (formula, (line, _), _) = self.math(id, equation)?;
            let (height, baseline) = (formula.0.height_emu(), formula.0.baseline_emu());
            let word = self.model.has_word_settings();
            return Ok(eoc_text::InlineBox {
                byte,
                advance: formula.0.width_emu(),
                gap: 0,
                ascent: if word { line.ascent } else { baseline },
                descent: if word {
                    line.descent
                } else {
                    height - baseline
                },
            });
        }
        let (frame, layout) = framed(self.model, id)?;
        self.inline_metrics(id, frame, &layout, byte)
    }

    pub(super) fn prepare_inline(
        &mut self,
        content: &mut Content,
        ids: &[(usize, ObjectId)],
        width: Option<i64>,
    ) -> Result<()> {
        let anchors = Anchors::new(content, ids);
        let mut text = String::new();
        let mut marks = Vec::with_capacity(ids.len());
        let mut inline: Vec<(ObjectId, eoc_text::InlineBox)> = Vec::with_capacity(ids.len());
        let mut previous = 0;
        for (index, (at, id)) in anchors.display.into_iter().enumerate() {
            self.charge(size_of::<eoc_text::InlineBox>() + size_of::<super::runs::Piece>())?;
            text.push_str(
                content
                    .text
                    .get(previous..at)
                    .ok_or(PaginationError::InvalidGeometry)?,
            );
            let byte = text.len();
            if let Some(width) = width
                && let Some(lines) = self.equation_lines(id, width)?
            {
                let mut parts = Vec::with_capacity(lines.len());
                for (formula, offset, metrics) in lines {
                    // As wide as the column, so that no line takes two of them.
                    let item = eoc_text::InlineBox {
                        byte: text.len(),
                        advance: width,
                        gap: 0,
                        ascent: metrics.ascent,
                        descent: metrics.descent,
                    };
                    self.charge(
                        size_of::<eoc_text::InlineBox>() + size_of::<super::runs::Piece>(),
                    )?;
                    text.push('\u{fffc}');
                    inline.push((id, item));
                    parts.push((offset, formula));
                }
                let whole = None;
                content.parts.insert(id, Parts { whole, each: parts });
                marks.push(super::notes::Anchor {
                    index,
                    at,
                    display: byte..text.len(),
                    family: None,
                });
                previous = at;
                continue;
            }
            if index > 0
                && previous == at
                && self.model.has_word_settings()
                && let Some((left, item)) = inline.last_mut()
                && let Object::Equation(own) = self.model.object(*left)?
                && let Object::Equation(next) = self.model.object(id)?
            {
                let (formula, ..) = self.math(*left, own)?;
                let gap = formula.0.room_before(own, next);
                item.advance = item
                    .advance
                    .checked_add(gap)
                    .ok_or(PaginationError::InvalidGeometry)?;
                item.gap += gap;
            }
            if let Some((whole, parts)) = self.equation_parts(id)? {
                let mut each = Vec::with_capacity(parts.len());
                for (formula, gap, metrics) in parts {
                    let item = eoc_text::InlineBox {
                        byte: text.len(),
                        advance: formula.0.width_emu() + gap,
                        gap,
                        ascent: metrics.ascent,
                        descent: metrics.descent,
                    };
                    self.charge(
                        size_of::<eoc_text::InlineBox>() + size_of::<super::runs::Piece>(),
                    )?;
                    text.push('\u{fffc}');
                    inline.push((id, item));
                    each.push((0, formula));
                }
                let whole = Some(whole);
                content.parts.insert(id, Parts { whole, each });
                marks.push(super::notes::Anchor {
                    index,
                    at,
                    display: byte..text.len(),
                    family: None,
                });
                previous = at;
                continue;
            }
            let metrics = self.inline_box(id, byte)?;
            text.push('\u{fffc}');
            inline.push((id, metrics));
            marks.push(super::notes::Anchor {
                index,
                at,
                display: byte..text.len(),
                family: None,
            });
            previous = at;
        }
        text.push_str(&content.text[previous..]);
        super::notes::marks::insert(content, &marks, None);
        if self.only_equations(&inline)? {
            let mark = content.mark_style.as_ref();
            content.mark_style =
                Some(self.equation_line(mark.unwrap_or(&self.options.default_style)));
        }
        content.inline = inline;
        content.text = text.into();
        Ok(())
    }

    pub(super) fn emit_inline(
        &mut self,
        id: ObjectId,
        item: &eoc_text::InlineBox,
        x: i64,
        line: Range<i64>,
        baseline: i64,
    ) -> Result<()> {
        if let Object::Equation(equation) = self.model.object(id)? {
            let (formula, ..) = self.math(id, equation)?;
            return self.print_math(id, formula, x, baseline);
        }
        let (frame, layout) = match framed(self.model, id) {
            Ok(found) => found,
            Err(PaginationError::InvalidGeometry) => {
                let size = (item.advance, item.ascent + item.descent);
                return self.marked_box(x, baseline - item.ascent, size);
            }
            Err(error) => return Err(error),
        };
        let placed = place_frame(
            frame,
            &layout,
            &WrapContext {
                section: &self.section,
                style: self.model.drawing_style(id)?,
                physical: self.pages.len() as u32,
                column: self.column,
                paragraph: line.clone(),
                line,
                character: x..x,
                baseline,
                cell: None,
            },
            &self.pictures,
        )?;
        self.record_image(id, frame, placed)
    }

    pub(super) fn marked_box(&mut self, x: i64, y: i64, (width, height): (i64, i64)) -> Result<()> {
        let pen = (EMU_PER_PT / 2).min(width).min(height);
        for (x, y, width, height) in [
            (x, y, width, pen),
            (x, y + height - pen, width, pen),
            (x, y, pen, height),
            (x + width - pen, y, pen, height),
        ] {
            let color = [128; 3];
            self.rect(
                self.pages.len() - 1,
                super::PrintedRect {
                    x,
                    y,
                    width,
                    height,
                    color,
                },
            )?;
        }
        Ok(())
    }

    pub(super) fn order_images(&mut self) -> Result<()> {
        if self.pages.iter().all(|p| p.images.len() < 2) {
            return Ok(());
        }
        let levels = self.model.picture_layers()?;
        let ranks: BTreeMap<_, _> = self
            .model
            .walk()
            .enumerate()
            .filter_map(|(i, id)| levels.get(&id).map(|&layer| (id, (layer, i))))
            .collect();
        for page in &mut self.pages {
            for behind in [true, false] {
                let mut images = page
                    .images
                    .iter()
                    .filter(|i| i.behind == behind)
                    .filter_map(|i| ranks.get(&i.object).map(|rank| (rank, *i)))
                    .collect::<Vec<_>>();
                if images.len() < 2 {
                    continue;
                }
                images.sort_unstable_by_key(|(key, _)| *key);
                let slots = page
                    .images
                    .iter_mut()
                    .filter(|i| i.behind == behind && ranks.contains_key(&i.object));
                for (slot, (_, image)) in slots.zip(images) {
                    *slot = image;
                }
            }
        }
        Ok(())
    }
}
