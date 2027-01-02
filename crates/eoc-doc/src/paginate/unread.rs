//! Room on the pages for content that the model cannot hold, so that what follows stays plausible.

use std::collections::BTreeMap;
use std::ops::Range;

use eoc_model::{
    EMU_PER_PT, Model, ObjectId, RunningPages, Section, UnreadContent, UnreadKind, UnreadPlace,
};

use super::{Pager, PrintedUnread, Result, emu};
use crate::pages::Sections;
use crate::{PageText, WrapRect, page_layout};

/// Body items by the object they belong to, in the order of the source.
pub(super) type Index = BTreeMap<Option<ObjectId>, Vec<usize>>;

pub(super) fn index(model: &Model) -> Index {
    let mut found = Index::new();
    for (index, item) in model.unread().iter().enumerate() {
        let object = match item.place {
            UnreadPlace::After(object) => object,
            UnreadPlace::Inside(object) => Some(object),
            UnreadPlace::Running { .. } => continue,
        };
        found.entry(object).or_default().push(index);
    }
    found
}

pub(super) const LINE: i64 = 12 * EMU_PER_PT * 6 / 5;

/// What an unread item takes up in a cell.
#[derive(Clone)]
pub(super) struct Room {
    pub index: usize,
    /// Zero for an object that text does not make room for.
    pub height: i64,
    size: [i64; 2],
}

impl Room {
    pub fn bounds(&self, x: &Range<i64>, y: i64) -> WrapRect {
        WrapRect {
            left: x.start,
            top: y,
            right: x.end.min(x.start + self.size[0]),
            bottom: y + self.size[1],
        }
    }
}

impl Pager<'_> {
    pub(super) fn unread_in(&self, object: ObjectId) -> Vec<usize> {
        self.unread.get(&Some(object)).cloned().unwrap_or_default()
    }

    /// A tall item gets no more than a page, because rows cannot divide it.
    pub(super) fn unread_room(&self, index: usize) -> Room {
        let item = &self.model.unread()[index];
        let page = emu(self.layout.body_y.end - self.layout.body_y.start) / 2;
        let size = item.size.map(|side| if side > 0 { side } else { LINE });
        let size = [size[0], size[1].min(page)];
        Room {
            index,
            height: if item.flows { size[1] } else { 0 },
            size,
        }
    }

    pub(super) fn mark_unread(
        &mut self,
        page: usize,
        index: usize,
        bounds: WrapRect,
    ) -> Result<()> {
        self.charge(size_of::<PrintedUnread>())?;
        self.pages[page]
            .unread
            .push(PrintedUnread { index, bounds });
        Ok(())
    }

    /// Places everything recorded after or inside a finished object, or before the first one.
    pub(super) fn unread_after(&mut self, object: Option<ObjectId>) -> Result<()> {
        let model = self.model;
        for index in self.unread.get(&object).cloned().unwrap_or_default() {
            self.unread(index, &model.unread()[index])?;
        }
        Ok(())
    }

    fn unread(&mut self, index: usize, item: &UnreadContent) -> Result<()> {
        let [width, height] = item.size;
        let height = if height > 0 { height } else { LINE };
        if !item.flows {
            let page = self.pages.len() - 1;
            let column = self.horizontal();
            let paper = (self.pages[page].width, self.pages[page].height);
            let width = if width > 0 { width } else { height }.min(paper.0 - column.start);
            let height = height.min(paper.1);
            let text = matches!(
                item.kind,
                UnreadKind::Text | UnreadKind::Note | UnreadKind::Equation
            );
            let top = if text { self.y - height } else { self.y };
            let top = top.clamp(0, paper.1 - height);
            return self.mark_unread(
                page,
                index,
                WrapRect {
                    left: column.start,
                    top,
                    right: column.start + width,
                    bottom: top + height,
                },
            );
        }
        self.flush_gap();
        let mut rest = height;
        while rest > 0 {
            let room = self.vertical().end - self.y;
            if room <= 0 {
                self.next_column()?;
                continue;
            }
            let part = rest.min(room);
            let column = self.horizontal();
            let right = if width > 0 {
                column.end.min(column.start + width)
            } else {
                column.end
            };
            let bounds = WrapRect {
                left: column.start,
                top: self.y,
                right,
                bottom: self.y + part,
            };
            self.mark_unread(self.pages.len() - 1, index, bounds)?;
            self.y += part;
            rest -= part;
        }
        Ok(())
    }

    /// The unread parts of the header and footer that each page prints.
    pub(super) fn unread_running(
        &self,
        texts: &[Option<Result<PageText>>],
    ) -> Result<Vec<Vec<PrintedUnread>>> {
        let mut found = vec![Vec::new(); self.pages.len()];
        let items: Vec<_> = (self.model.unread().iter().enumerate())
            .filter(|(_, item)| matches!(item.place, UnreadPlace::Running { .. }))
            .collect();
        if items.is_empty() {
            return Ok(found);
        }
        let all = Sections::new(self.model)?;
        for ((marks, page), text) in found.iter_mut().zip(&self.pages).zip(texts) {
            let (Some(owner), Some(Ok(text)), false) = (page.section, text, page.parity_blank)
            else {
                continue;
            };
            let chain = all.through(owner)?;
            let Some(&(_, current)) = chain.last() else {
                continue;
            };
            let pages = if current.different_first && text.in_section == 1 {
                RunningPages::First
            } else if current.different_even && self.ordinal(owner, page.physical).is_multiple_of(2)
            {
                RunningPages::Even
            } else {
                RunningPages::Odd
            };
            let paper = page_layout(current, page.physical)?;
            for footer in [false, true] {
                let source = chain.iter().rev().find(|(_, section)| {
                    let part = if footer {
                        &section.footer
                    } else {
                        &section.header
                    };
                    match pages {
                        RunningPages::First => part.first.is_some(),
                        RunningPages::Even => part.even.is_some(),
                        RunningPages::Odd => part.odd.is_some(),
                    }
                });
                let Some(&(section, _)) = source else {
                    continue;
                };
                let place = UnreadPlace::Running {
                    section,
                    footer,
                    pages,
                };
                let here = items.iter().filter(|(_, item)| item.place == place);
                marks.extend(here.map(|&(index, item)| PrintedUnread {
                    index,
                    bounds: running_bounds(item, footer, current, &paper, page.height),
                }));
            }
        }
        Ok(found)
    }
}

fn running_bounds(
    item: &UnreadContent,
    footer: bool,
    section: &Section,
    paper: &crate::PageLayout,
    sheet: i64,
) -> WrapRect {
    let [width, height] = item.size.map(|side| if side > 0 { side } else { LINE });
    let (start, end) = (emu(paper.body_x.start), emu(paper.body_x.end));
    let height = height.min(sheet);
    let top = if footer {
        sheet - emu(section.page.footer) - height
    } else {
        emu(section.page.header)
    };
    let top = top.clamp(0, sheet - height);
    WrapRect {
        left: start,
        top,
        right: end.min(start + width),
        bottom: top + height,
    }
}
