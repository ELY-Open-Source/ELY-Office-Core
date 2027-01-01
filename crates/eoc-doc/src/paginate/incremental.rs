mod checkpoints;

use std::ops::Range;

use eoc_model::{EditTarget, Model, Object, Snapshot, TextAnchor};
use eoc_text::{FontEnvironment, Fonts};

use super::finish::{Finished, used_fonts};
use super::shapes::Shapes;
use super::typography::normal_size;
use super::{
    OutputPage, Pager, PaginationError, PrintOptions, Result, TextPosition, affected, body::Body,
    position, tables::Continuation,
};
use crate::Shown;
use checkpoints::{Checkpoint, Frame, Reuse};

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub struct PaginationProgress {
    /// Only the pages in 1..=confirmed are available for selection.
    pub confirmed: u32,
    pub total: Option<u32>,
    /// Page count of the previous complete revision, never a bound on the new one.
    pub previous_total: Option<u32>,
    pub reused_prefix: u32,
    pub reused_suffix: u32,
    pub reflowed_objects: usize,
    /// Pages whose running text, alignment and review marks were made again for this revision.
    pub finished_pages: usize,
    /// Body paragraphs shaped for this revision, counting each change of width.
    pub shaped_paragraphs: usize,
}

#[derive(Clone)]
struct Tail {
    start: usize,
    at: super::columns::Resume,
}

struct Layout {
    snapshot: Snapshot,
    /// What was laid out, when the view hides paragraph ends.
    shown: Shown,
    options: PrintOptions,
    fonts: FontEnvironment,
    comments: bool,
    body: Body,
    frame: Frame,
    checkpoints: Vec<Checkpoint>,
    table: Option<Continuation>,
    tail: Option<Tail>,
    group: Option<Tail>,
    paragraph: Option<super::flow::Continuation>,
    pages: Vec<OutputPage>,
    finished: Finished,
    shapes: Shapes,
    progress: PaginationProgress,
    /// Content before the first object has its place.
    opened: bool,
}

/// One text document's exact pages and the unfinished body at the last safe break.
#[derive(Default)]
pub struct Pagination {
    current: Option<Layout>,
    reuse: Option<Reuse>,
}

fn needs_count(model: &Model, body: &Body, owner: Option<eoc_model::ObjectId>) -> Result<bool> {
    for id in owner.into_iter().chain(
        body.sections
            .iter()
            .skip(1)
            .map(|range| body.ids[range.start]),
    ) {
        if let Some(section) = model.paragraph_properties(id)?.section.as_deref() {
            for part in [&section.header, &section.footer] {
                for run in [&part.odd, &part.even, &part.first]
                    .into_iter()
                    .flatten()
                    .flatten()
                {
                    if matches!(
                        crate::pages::value(run)?,
                        crate::pages::Value::Total(_) | crate::pages::Value::Section(_)
                    ) {
                        return Ok(true);
                    }
                }
            }
        }
    }
    Ok(false)
}

impl Layout {
    fn compatible(
        &self,
        snapshot: &Snapshot,
        options: &PrintOptions,
        pager: &Pager<'_>,
    ) -> Result<bool> {
        let model = self.snapshot.model();
        Ok(self.snapshot.origin() == snapshot.origin()
            && normal_size(model)? == normal_size(pager.model)?
            && self.fonts == pager.fonts.environment()
            && model.has_word_settings() == pager.model.has_word_settings()
            && model.word_settings() == pager.model.word_settings()
            && model.default_format() == pager.model.default_format()
            && model.theme() == pager.model.theme()
            && self.comments == pager.comments
            && model.unread() == pager.model.unread()
            && self.frame.initial_owner == pager.owner
            && self.options.review == options.review
            && self.options.comments == options.comments
            && self.options.show_hidden == options.show_hidden
            && self.options.print_revisions == options.print_revisions
            && self.options.update_fields == options.update_fields
            && self.options.show_full_content == options.show_full_content
            && self.options.default_style == options.default_style
            && self.options.date == options.date
            && self.options.printer == options.printer)
    }

    fn matches(&self, snapshot: &Snapshot, fonts: &Fonts, options: &PrintOptions) -> bool {
        self.snapshot.version() == snapshot.version()
            && self.options == *options
            && self.fonts == fonts.environment()
    }

    fn check_fonts(&self, fonts: &Fonts) -> Result<()> {
        self.finished.check_fonts(self.pages.len(), fonts)?;
        if self.progress.total.is_none()
            && let Some(pending) = self.frame.pages.last()
        {
            for font in used_fonts(pending) {
                fonts.bytes(font)?;
            }
        }
        Ok(())
    }

    fn fresh(
        snapshot: &Snapshot,
        shown: &Shown,
        options: &PrintOptions,
        pager: &Pager<'_>,
        previous_total: Option<u32>,
    ) -> Result<Self> {
        Ok(Self {
            snapshot: snapshot.clone(),
            shown: shown.clone(),
            options: options.clone(),
            fonts: pager.fonts.environment(),
            comments: pager.comments,
            body: Body::new(pager.model, pager.owner)?,
            frame: Frame::new(pager),
            checkpoints: Vec::new(),
            table: None,
            tail: None,
            group: None,
            paragraph: None,
            pages: Vec::new(),
            finished: Finished::default(),
            shapes: Shapes::default(),
            progress: PaginationProgress {
                previous_total,
                ..Default::default()
            },
            opened: false,
        })
    }

    fn advance(
        &mut self,
        pager: &mut Pager<'_>,
        through: usize,
        reuse: &mut Option<Reuse>,
    ) -> Result<()> {
        self.shapes.made = 0;
        pager.shapes = Some(std::mem::take(&mut self.shapes));
        let mut next = self.frame.resume(pager)?;
        let limit = if through == usize::MAX
            || self.comments
            || needs_count(pager.model, &self.body, self.frame.initial_owner)?
        {
            usize::MAX
        } else {
            through
        };
        let len = self.body.ids.len();
        let mut section = self
            .body
            .sections
            .partition_point(|range| range.end <= next);
        if !self.opened {
            pager.unread_after(None)?;
            self.opened = true;
        }
        if len == 0 {
            pager.end_notes(true)?;
        }
        while next < len && pager.pages.len() <= limit {
            eoc_model::tasks::checkpoint()?;
            let ids = &self.body.ids;
            let range = &self.body.sections[section];
            if next == range.start && next != 0 && self.table.is_none() && self.paragraph.is_none()
            {
                pager.enter_section(ids[next])?;
            }
            let balanced = pager.layout.columns.len() > 1
                && !pager.model.word_settings().enabled("noColumnBalance");
            let id = ids[next];
            if balanced && self.group.is_none() {
                self.group = Some(Tail {
                    start: next,
                    at: pager.save_position(),
                });
            }
            let end = next + pager.group_end(&ids[next..range.end], &self.body)?;
            if let Object::Table(table) = pager.model.object(id)? {
                let pending = (&mut self.table, limit);
                let done = pager.table_through(id, table, &self.body, pending);
                done.map_err(|error| error.of(id))?;
                if self.table.is_some() {
                    break;
                }
                pager.unread_after(Some(id))?;
            } else if end == next + 1
                && matches!(pager.model.object(id)?, Object::Paragraph(_))
                && !self.body.frames.holds(id)
            {
                let done = pager.paragraph_through(id, &self.body, &mut self.paragraph, limit);
                done.map_err(|error| error.of(id))?;
                if self.paragraph.is_some() {
                    break;
                }
                pager.unread_after(Some(id))?;
            } else {
                pager.group(&ids[next..end], &self.body)?;
            }
            if let Some(group) = self.group.take()
                && (self.tail.is_none() || pager.pages.len() != group.at.page)
            {
                self.tail = Some(group);
            }
            if end == range.end {
                if let Some(tail) = self.tail.take() {
                    // The last preliminary column can be replaced by the balance pass.
                    if self
                        .checkpoints
                        .last()
                        .and_then(|c| c.tail.as_ref())
                        .is_some_and(|trial| trial.start == tail.start)
                    {
                        self.checkpoints.pop();
                    }
                    pager.balance_tail(
                        &ids[tail.start..end],
                        &self.body,
                        end == ids.len(),
                        &tail.at,
                    )?;
                } else {
                    pager.end_notes(end == ids.len())?;
                }
            }
            self.progress.reflowed_objects += end - next;
            next = end;
            if next == range.end {
                section += 1;
            }
            if next == ids.len() {
                break;
            }
            if self.checkpoints.last().map_or(1, |c| c.at.page) < pager.pages.len()
                || next == range.end
            {
                let mut checkpoint = Checkpoint::take(pager, next);
                checkpoint.tail = self.tail.clone();
                self.checkpoints.push(checkpoint);
                if self.tail.is_none()
                    && let Some(previous) = reuse.as_ref()
                    && previous.splice(self, pager)?
                {
                    next = self.body.ids.len();
                    break;
                }
            }
        }
        let done = next == self.body.ids.len();
        if done {
            *reuse = None;
        }
        self.frame.store(pager, next);
        if done {
            pager.close_region(true)?;
            pager.flush_notes(true)?;
        } else {
            let count = pager.pages.len() - 1;
            pager.pages.truncate(count);
            pager.closed.retain(|v| v.page < count);
            pager.fixed.retain(|v| v.page < count);
            pager.region.active = false;
        }
        self.progress.finished_pages += pager.finish(&mut self.finished)?;
        if !pager.pages.starts_with(&self.pages) {
            let at = self
                .pages
                .iter()
                .zip(&pager.pages)
                .take_while(|(a, b)| a == b)
                .count();
            let physical = at as u32 + 1;
            let object = self.pages[at]
                .flow
                .first()
                .map(|f| f.object)
                .or(self.pages[at].section);
            eprintln!("stage=resume page={physical} object={object:?} code=ChangedPage");
            return Err(PaginationError::ChangedPage { physical, object });
        }
        self.pages = std::mem::take(&mut pager.pages);
        self.progress.confirmed =
            u32::try_from(self.pages.len()).map_err(|_| PaginationError::ResourceLimit)?;
        self.progress.total = done.then_some(self.progress.confirmed);
        self.shapes = pager.shapes.take().unwrap_or_default();
        self.progress.shaped_paragraphs += self.shapes.made;
        if done {
            self.finished.truncate(self.pages.len());
            self.shapes.trim(pager.model, self.body.ids.len());
        }
        Ok(())
    }
}

/// Where a place of the document stands in what was laid out.
fn shown_target(shown: &Shown, target: EditTarget, byte: usize) -> (EditTarget, usize) {
    match target {
        EditTarget::Object(id) => {
            let (id, byte) = shown.place(id, byte);
            (EditTarget::Object(id), byte)
        }
        EditTarget::Cell(_) => (target, byte),
    }
}

impl Pagination {
    /// The content that the pages of this state show. Their lines name its paragraphs.
    pub fn shown(&self, snapshot: &Snapshot) -> Result<&Shown> {
        Ok(&self.checked(snapshot)?.shown)
    }

    pub fn progress(&self) -> PaginationProgress {
        self.current
            .as_ref()
            .map_or_else(Default::default, |s| s.progress)
    }

    /// Follow the preceding page state to the requested sheet and its neighbor.
    pub fn through(
        &mut self,
        snapshot: &Snapshot,
        fonts: &mut Fonts,
        options: &PrintOptions,
        physical: u32,
    ) -> Result<PaginationProgress> {
        if physical == 0 {
            return Err(PaginationError::UnconfirmedPage(physical));
        }
        self.advance(
            snapshot,
            fonts,
            options,
            (physical as usize).saturating_add(1),
        )?;
        Ok(self.progress())
    }

    /// Paginate current field results. Explicit and print-time updates remain separate operations.
    pub fn finish(
        &mut self,
        snapshot: &Snapshot,
        fonts: &mut Fonts,
        options: &PrintOptions,
    ) -> Result<&[OutputPage]> {
        self.advance(snapshot, fonts, options, usize::MAX)?;
        self.complete(snapshot, fonts, options)
    }

    pub fn complete(
        &self,
        snapshot: &Snapshot,
        fonts: &Fonts,
        options: &PrintOptions,
    ) -> Result<&[OutputPage]> {
        let layout = self.checked(snapshot)?;
        if !layout.matches(snapshot, fonts, options) {
            return Err(PaginationError::StaleLayout);
        }
        if layout.progress.total.is_none() {
            return Err(PaginationError::IncompleteLayout);
        }
        layout.check_fonts(fonts)?;
        Ok(&layout.pages)
    }

    fn checked(&self, snapshot: &Snapshot) -> Result<&Layout> {
        let layout = self
            .current
            .as_ref()
            .ok_or(PaginationError::IncompleteLayout)?;
        if layout.snapshot.version() != snapshot.version() {
            return Err(PaginationError::StaleLayout);
        }
        Ok(layout)
    }

    pub fn page(&self, snapshot: &Snapshot, physical: u32) -> Result<&OutputPage> {
        let pages = &self.checked(snapshot)?.pages;
        physical
            .checked_sub(1)
            .and_then(|n| pages.get(n as usize))
            .ok_or(PaginationError::UnconfirmedPage(physical))
    }

    pub fn hit(
        &self,
        snapshot: &Snapshot,
        physical: u32,
        x: i64,
        y: i64,
    ) -> Result<Option<TextPosition>> {
        let shown = &self.checked(snapshot)?.shown;
        let page = self.page(snapshot, physical)?;
        let mut found = position::hit(&shown.snapshot, page, x, y)?;
        if let Some(stop) = &mut found
            && let EditTarget::Object(id) = stop.target
        {
            let (id, byte) = shown.stop(id, stop.byte, stop.affinity);
            (stop.target, stop.byte) = (EditTarget::Object(id), byte);
        }
        Ok(found)
    }

    /// Page-local rectangles behind a stored byte range of one target.
    pub fn selected(
        &self,
        snapshot: &Snapshot,
        physical: u32,
        target: EditTarget,
        bytes: Range<usize>,
    ) -> Result<Vec<crate::WrapRect>> {
        let shown = &self.checked(snapshot)?.shown;
        let page = self.page(snapshot, physical)?;
        let (target, start) = shown_target(shown, target, 0);
        let bytes = bytes.start + start..bytes.end + start;
        position::selected(&shown.snapshot, page, target, bytes)
    }

    pub fn locate(&self, snapshot: &Snapshot, anchor: &TextAnchor) -> Result<Option<TextPosition>> {
        let layout = self.checked(snapshot)?;
        let byte = snapshot.resolve_utf8(anchor)?;
        let (target, shown) = shown_target(&layout.shown, anchor.target(), byte);
        let result = position::locate(
            &layout.shown.snapshot,
            &layout.pages,
            target,
            shown,
            anchor.affinity(),
        )?
        .map(|found| TextPosition {
            target: anchor.target(),
            byte,
            ..found
        });
        if result.is_none() && layout.progress.total.is_none() {
            return Err(PaginationError::IncompleteLayout);
        }
        Ok(result)
    }

    fn advance(
        &mut self,
        snapshot: &Snapshot,
        fonts: &mut Fonts,
        options: &PrintOptions,
        through: usize,
    ) -> Result<()> {
        let previous = self.current.take();
        let mut reuse = self.reuse.take();
        let effective = crate::metrics::effective(options, snapshot.model());
        let shown = Shown::new(snapshot, &effective)?;
        let earlier = super::earlier(&shown.snapshot, &shown.options)?;
        let model = earlier.as_ref().unwrap_or(shown.snapshot.model());
        let mut pager = Pager::new(model, fonts, &shown.options)?;
        let mut current = if let Some(old) = previous
            && old.compatible(snapshot, options, &pager)?
        {
            old.check_fonts(pager.fonts)?;
            if old.matches(snapshot, pager.fonts, options) {
                old
            } else {
                let mut layout = Layout::fresh(
                    snapshot,
                    &shown,
                    options,
                    &pager,
                    old.progress.total.or(old.progress.previous_total),
                )?;
                let changed = affected::changed((&old.snapshot, &old.shown), (snapshot, &shown))?;
                let mut old = old;
                layout.finished = std::mem::take(&mut old.finished);
                layout.shapes = std::mem::take(&mut old.shapes);
                reuse = Reuse::prepare(old, &mut layout, &changed);
                layout
            }
        } else {
            reuse = None;
            Layout::fresh(snapshot, &shown, options, &pager, None)?
        };
        if current.progress.total.is_none() && current.pages.len() < through {
            current.advance(&mut pager, through, &mut reuse)?;
            eprintln!(
                "stage=paginate revision={} confirmed={} total={:?} prefix={} suffix={} objects={}",
                snapshot.version().revision,
                current.progress.confirmed,
                current.progress.total,
                current.progress.reused_prefix,
                current.progress.reused_suffix,
                current.progress.reflowed_objects
            );
        }
        self.current = Some(current);
        self.reuse = reuse;
        Ok(())
    }
}
