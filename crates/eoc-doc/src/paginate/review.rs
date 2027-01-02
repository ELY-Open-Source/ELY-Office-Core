mod balloons;
mod visible;

use std::collections::BTreeMap;

use eoc_model::{CommentTarget, Model, Section};

use super::{Pager, PaginationError, PrintOptions, PrintedRect, Result, emu, runs::Content};
use crate::{ReviewView, WrapRect};

pub(super) fn comments_visible(model: &Model, options: &PrintOptions) -> Result<bool> {
    if !options.comments {
        return Ok(false);
    }
    let mut targets = BTreeMap::<_, Vec<_>>::new();
    for (_, comment) in model.comments() {
        match &comment.target {
            CommentTarget::Text { paragraph, bytes } => {
                targets.entry(*paragraph).or_default().push(bytes);
            }
            CommentTarget::Cell(_) => return Ok(true),
            CommentTarget::Slide { .. } => return Err(PaginationError::InvalidGeometry),
        }
    }
    for (id, ranges) in targets {
        let content = Content::paragraph(model, id, options, None, None)?;
        let sources: Vec<_> = content
            .pieces
            .iter()
            .filter_map(|piece| piece.source.map(|s| s..s + piece.display.len()))
            .collect();
        for bytes in ranges {
            let i = sources.partition_point(|r| r.end <= bytes.start);
            if sources
                .get(i)
                .is_some_and(|r| r.start < bytes.end.max(bytes.start + 1))
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

// The outer strip is capped at two inches and uses the existing outside margin first.
fn strip(section: &Section, comments: bool, view: ReviewView) -> u32 {
    if comments {
        (section.page.width / 4).clamp(1, 2880)
    } else if view == ReviewView::Markup {
        (section.page.width / 16).clamp(1, 120)
    } else {
        0
    }
}

pub(super) fn reserve(section: &mut Section, comments: bool, view: ReviewView) -> Result<()> {
    let width = strip(section, comments, view);
    if width <= section.page.right {
        return Ok(());
    }
    section.validate()?;
    section.page.right = width;
    let available = section
        .page
        .content_size()
        .map_err(|_| PaginationError::InvalidGeometry)?
        .0;
    let count = u32::try_from(section.columns.len()).map_err(|_| PaginationError::ResourceLimit)?;
    if count == 0 {
        return Ok(());
    }
    let gaps = section.columns[..section.columns.len() - 1]
        .iter()
        .map(|c| c.gap_after)
        .sum::<u32>();
    let space = available
        .checked_sub(gaps)
        .filter(|&n| n >= count)
        .ok_or(PaginationError::InvalidGeometry)?;
    let previous = section.columns.iter().map(|c| c.width).sum::<u32>();
    if previous > space {
        // Keep column gaps and apportion the remaining width in whole twips.
        let mut cumulative = 0_u64;
        let mut used = 0;
        for column in &mut section.columns {
            cumulative += u64::from(column.width - 1);
            let next = (cumulative * u64::from(space - count) / u64::from(previous - count)) as u32;
            column.width = next - used + 1;
            used = next;
        }
    }
    Ok(())
}

pub(super) fn area(
    section: &Section,
    physical: u32,
    comments: bool,
    view: ReviewView,
) -> Option<WrapRect> {
    let page = section.page;
    let width = strip(section, comments, view);
    let left = if page.mirror && physical.is_multiple_of(2) {
        0
    } else {
        page.width - width
    };
    (width != 0).then_some(WrapRect {
        left: emu(left),
        right: emu(left + width),
        top: emu(page.top.unsigned_abs()),
        bottom: emu(page.height - page.bottom.unsigned_abs()),
    })
}

fn gutter(area: WrapRect) -> i64 {
    ((area.right - area.left) / 8).min(emu(100))
}

impl Pager<'_> {
    pub(super) fn review_output(&mut self, kept: &[bool], costs: &mut [usize]) -> Result<()> {
        if self.options.review_view() == ReviewView::Markup {
            for page in 0..self.pages.len() {
                let Some(area) = self.pages[page].review_area.filter(|_| !kept[page]) else {
                    continue;
                };
                let before = self.budget;
                let inset = gutter(area);
                let width = (inset / 3).clamp(1, emu(12));
                let x = if area.left == 0 {
                    area.right - 2 * width
                } else {
                    area.left + width
                };
                let mut last = None;
                for index in 0..self.pages[page].lines.len() {
                    let item = &self.pages[page].lines[index];
                    if item.revision.is_none() {
                        continue;
                    }
                    let bounds = item.bounds();
                    let (y, height) = (bounds.top, bounds.bottom - bounds.top);
                    if last != Some((y, height)) {
                        last = Some((y, height));
                        self.rect(
                            page,
                            PrintedRect {
                                x,
                                y,
                                width,
                                height,
                                color: item.color,
                            },
                        )?;
                    }
                }
                costs[page] += before - self.budget;
            }
        }
        if self.comments {
            self.balloons()?;
        }
        Ok(())
    }
}
