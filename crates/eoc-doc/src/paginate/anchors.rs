use std::collections::{BTreeMap, VecDeque};
use std::ops::Range;

use eoc_model::{Drawing, Object, ObjectId, PictureLayout, VerticalOrigin, WrapMode};
use eoc_text::LineBox;

use super::{
    Pager, PaginationError, PrintedImage, Result,
    runs::{Content, Measured},
};
use crate::{PlacedPicture, WrapContext, place_picture};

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
            let Object::Drawing(drawing) = pager.model.object(id)? else {
                return Err(PaginationError::InvalidGeometry);
            };
            let default = PictureLayout::for_drawing(drawing);
            let layout = pager.model.picture_layout(id)?.unwrap_or(&default);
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
            let placed = place_picture(
                drawing,
                layout,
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
            if leaves_page(layout, &placed, pager.page().height)
                && self.tentative.is_some_and(|(_, retry)| retry)
            {
                return Ok(false);
            }
            pager.record_image(id, drawing, placed)?;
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
        drawing: &Drawing,
        layout: &PictureLayout,
        byte: usize,
    ) -> Result<eoc_text::InlineBox> {
        let w = i64::try_from(drawing.width_emu).map_err(|_| PaginationError::ResourceLimit)?;
        let h = i64::try_from(drawing.height_emu).map_err(|_| PaginationError::ResourceLimit)?;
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
            ascent: extent(h, dy, top)?,
            descent: bottom,
        })
    }

    pub(super) fn prepare_inline(
        &mut self,
        content: &mut Content,
        ids: &[(usize, ObjectId)],
    ) -> Result<()> {
        let anchors = Anchors::new(content, ids);
        let mut text = String::new();
        let mut marks = Vec::with_capacity(ids.len());
        let mut inline = Vec::with_capacity(ids.len());
        let mut previous = 0;
        for (index, (at, id)) in anchors.display.into_iter().enumerate() {
            let Object::Drawing(drawing) = self.model.object(id)? else {
                return Err(PaginationError::InvalidGeometry);
            };
            self.charge(size_of::<eoc_text::InlineBox>() + size_of::<super::runs::Piece>())?;
            text.push_str(
                content
                    .text
                    .get(previous..at)
                    .ok_or(PaginationError::InvalidGeometry)?,
            );
            let byte = text.len();
            let default = PictureLayout::for_drawing(drawing);
            let layout = self.model.picture_layout(id)?.unwrap_or(&default);
            let metrics = self.inline_metrics(id, drawing, layout, byte)?;
            text.push('\u{fffc}');
            inline.push((id, metrics));
            marks.push(super::notes::Anchor {
                index,
                at,
                display: byte..text.len(),
            });
            previous = at;
        }
        text.push_str(&content.text[previous..]);
        super::notes::marks::insert(content, &marks, None);
        content.inline = inline;
        content.text = text.into();
        Ok(())
    }

    pub(super) fn emit_inline(
        &mut self,
        id: ObjectId,
        x: i64,
        line: Range<i64>,
        baseline: i64,
    ) -> Result<()> {
        let Object::Drawing(drawing) = self.model.object(id)? else {
            return Err(PaginationError::InvalidGeometry);
        };
        let default = PictureLayout::for_drawing(drawing);
        let layout = self.model.picture_layout(id)?.unwrap_or(&default);
        let placed = place_picture(
            drawing,
            layout,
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
        self.record_image(id, drawing, placed)
    }

    pub(super) fn order_images(&mut self) -> Result<()> {
        if self.pages.iter().all(|p| p.images.len() < 2) {
            return Ok(());
        }
        let levels = self.model.picture_layers()?;
        let ranks: BTreeMap<_, _> = self
            .model
            .order()
            .iter()
            .enumerate()
            .filter_map(|(i, &id)| levels.get(&id).map(|&layer| (id, (layer, i))))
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
