use std::ops::Range;

use crate::model::ModelError;
use crate::model::memory::Priority;
use crate::render::{
    CaretLine, DevicePoint, DisplayList, EMU_PER_LOGICAL_PX, Flow, FrameKey, Point, Rect,
    RenderError, styled_ranges,
};
use crate::text::{
    Cluster, DeclaredFont, FontKind, Fonts, LayoutError, OfficeApp, OfficeFonts, Paragraph,
    TextLayout, TextStyle,
};
use crate::{
    Boundary, CompositionId, EditTarget, Position, SelectMode, Session, TextLine, View, text,
};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypesetError {
    Model(ModelError),
    File(crate::FileError),
    Layout(LayoutError),
    Render(RenderError),
}

impl From<ModelError> for TypesetError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

impl From<LayoutError> for TypesetError {
    fn from(error: LayoutError) -> Self {
        Self::Layout(error)
    }
}

impl From<RenderError> for TypesetError {
    fn from(error: RenderError) -> Self {
        Self::Render(error)
    }
}

/// The fonts of a file in the terms of the program that made it.
fn office_fonts(app: crate::DocumentApp, entries: Vec<crate::FontEntry>) -> OfficeFonts {
    let app = match app {
        crate::DocumentApp::Doc => OfficeApp::Word,
        crate::DocumentApp::Table => OfficeApp::Excel,
        crate::DocumentApp::Show => OfficeApp::PowerPoint,
    };
    let declared = entries.into_iter().map(|entry| {
        let kind = entry.family.and_then(|family| match family {
            1 => Some(FontKind::Serif),
            2 => Some(FontKind::Sans),
            3 => Some(FontKind::Fixed),
            4 | 5 => Some(FontKind::Other),
            _ => None,
        });
        let charset = entry.charset;
        (entry.name, DeclaredFont { charset, kind })
    });
    OfficeFonts::new(app, declared)
}

/// The immutable layout of one editing target on a particular frame.
#[derive(Debug)]
pub struct Typeset {
    key: FrameKey,
    target: EditTarget,
    origin: Point,
    layout: TextLayout,
    bounds: Vec<(EditTarget, Rect)>,
}

impl Session<'_> {
    pub fn document_fonts(&self, id: crate::model::DocumentId) -> Result<Fonts, TypesetError> {
        let mut fonts = Fonts::default();
        self.add_embedded_fonts(id, &mut fonts)?;
        Ok(fonts)
    }

    pub(crate) fn add_embedded_fonts(
        &self,
        id: crate::model::DocumentId,
        fonts: &mut Fonts,
    ) -> Result<(), TypesetError> {
        let opened = self.lookup(id)?;
        fonts.set_scope(&opened.account.scope(Priority::Ordinary));
        self.work(id, || {
            if let Some(package) = &opened.package {
                for (family, data) in package.embedded_fonts().map_err(TypesetError::File)? {
                    fonts.add_embedded_as(&family, data.into())?;
                }
                if let Some(entries) = package.font_entries().map_err(TypesetError::File)? {
                    fonts.follow_office(office_fonts(package.input().app(), entries));
                }
            }
            Ok(())
        })
    }

    /// Origin is the top left for rows or the top right for vertical columns, in document EMUs.
    pub fn typeset(
        &self,
        frame: &DisplayList,
        target: EditTarget,
        fonts: &mut Fonts,
        style: &TextStyle,
        paragraph: &Paragraph,
        origin: Point,
    ) -> Result<Typeset, TypesetError> {
        let key = frame.key();
        if key.resources != self.resources {
            return Err(RenderError::StaleFrame.into());
        }
        let snapshot = self.checked_snapshot(key.version)?;
        let model = snapshot.model();
        let text = target.text(model)?;
        let ranges = styled_ranges(style, model.layout_formats(target)?);
        let layout = fonts.layout(text, style, &ranges, paragraph)?;
        let mut bounds = Vec::new();
        bounds
            .try_reserve_exact(layout.lines.len())
            .map_err(|_| RenderError::ResourceLimit)?;
        for line in &layout.lines {
            let offset = line.offset as f64;
            let thickness = line.thickness as f64;
            // A blank line has a single editable stop with one logical pixel of hit area.
            let advance = if line.advance == 0 {
                EMU_PER_LOGICAL_PX
            } else {
                line.advance
            };
            let rect = if layout.vertical {
                let right = origin.x - offset;
                Rect {
                    left: right - thickness,
                    top: origin.y,
                    right,
                    bottom: origin.y + advance as f64,
                }
            } else {
                let top = origin.y + offset;
                Rect {
                    left: origin.x,
                    top,
                    right: origin.x + advance as f64,
                    bottom: top + thickness,
                }
            };
            rect.validate()?;
            bounds.push((target, rect));
        }
        self.checked_snapshot(key.version)?;
        Ok(Typeset {
            key,
            target,
            origin,
            layout,
            bounds,
        })
    }
}

// Each visual cluster is a monotonic fragment, including a ligature spanning several graphemes.
struct Fragment {
    first: usize,
    line: CaretLine,
}

impl Fragment {
    fn text_line(&self, target: EditTarget) -> TextLine<'_> {
        TextLine {
            target,
            first: self.first,
            line: &self.line,
        }
    }
}

impl Typeset {
    pub fn key(&self) -> FrameKey {
        self.key
    }

    pub fn target(&self) -> EditTarget {
        self.target
    }

    pub fn origin(&self) -> Point {
        self.origin
    }

    pub fn layout(&self) -> &TextLayout {
        &self.layout
    }

    fn check(
        &self,
        session: &Session<'_>,
        view: &View,
        frame: &DisplayList,
    ) -> Result<(), RenderError> {
        if self.key != frame.key() {
            return Err(RenderError::StaleFrame);
        }
        session.check_frame(view, self.key)
    }

    /// Line rectangles for Session::semantics, excluding non-editable ruby annotations.
    pub fn bounds(
        &self,
        session: &Session<'_>,
        view: &View,
        frame: &DisplayList,
    ) -> Result<&[(EditTarget, Rect)], RenderError> {
        self.check(session, view, frame)?;
        Ok(&self.bounds)
    }

    fn fragment(
        &self,
        index: usize,
        cluster: Option<&Cluster>,
        anchor: usize,
    ) -> Result<Fragment, RenderError> {
        let mut bounds = self.bounds[index].1;
        let start = cluster.map_or(0, |c| c.start) as f64;
        let visible = cluster.filter(|c| c.advance > 0);
        let end = start + visible.map_or(EMU_PER_LOGICAL_PX, |c| c.advance) as f64;
        let rtl = visible.is_some_and(|c| c.rtl);
        let (flow, span) = if self.layout.vertical {
            bounds.top = self.origin.y + start;
            bounds.bottom = self.origin.y + end;
            (
                if rtl { Flow::Up } else { Flow::Down },
                bounds.bottom - bounds.top,
            )
        } else {
            bounds.left = self.origin.x + start;
            bounds.right = self.origin.x + end;
            (
                if rtl { Flow::Left } else { Flow::Right },
                bounds.right - bounds.left,
            )
        };
        let Some(c) = visible else {
            return Ok(Fragment {
                first: anchor,
                line: CaretLine::new(bounds, flow, &[0.0])?,
            });
        };
        let count = c.graphemes.len();
        let mut stops = Vec::new();
        stops
            .try_reserve_exact(count + 1)
            .map_err(|_| RenderError::ResourceLimit)?;
        stops.extend((0..count).map(|i| span * (i as f64 / count as f64)));
        stops.push(span);
        Ok(Fragment {
            first: c.graphemes.start,
            line: CaretLine::new(bounds, flow, &stops)?,
        })
    }

    fn at_point(&self, point: DevicePoint) -> Result<Option<(Fragment, Point)>, RenderError> {
        let viewport = self.key.viewport;
        let at = viewport.unproject(point)?;
        if !(0.0..f64::from(viewport.width())).contains(&point.x)
            || !(0.0..f64::from(viewport.height())).contains(&point.y)
        {
            return Ok(None);
        }
        let (index, origin, coordinate) = if self.layout.vertical {
            (
                self.bounds.partition_point(|(_, r)| r.left > at.x),
                self.origin.y,
                at.y,
            )
        } else {
            (
                self.bounds.partition_point(|(_, r)| r.bottom <= at.y),
                self.origin.x,
                at.x,
            )
        };
        if !self
            .bounds
            .get(index)
            .is_some_and(|(_, rect)| rect.contains(at))
        {
            return Ok(None);
        }
        let line = &self.layout.lines[index];
        let i = line
            .clusters
            .partition_point(|c| origin + (c.start as f64 + c.advance as f64) <= coordinate);
        let fragment = self.fragment(index, line.clusters.get(i), line.graphemes.start)?;
        Ok(Some((fragment, at)))
    }

    /// Resolve a device point to a logical grapheme boundary without changing the view.
    pub fn hit(
        &self,
        session: &Session<'_>,
        view: &View,
        frame: &DisplayList,
        point: DevicePoint,
    ) -> Result<Option<Boundary>, RenderError> {
        self.check(session, view, frame)?;
        let Some((fragment, at)) = self.at_point(point)? else {
            return Ok(None);
        };
        let Some(stop) = fragment.line.hit(at) else {
            return Ok(None);
        };
        let snapshot = session.checked_snapshot(self.key.version)?;
        let value = self.target.text(snapshot.model())?;
        Ok(text::boundary(
            value,
            Position::Grapheme(fragment.first + stop),
        ))
    }

    pub fn select(
        &self,
        session: &Session<'_>,
        view: &mut View,
        frame: &DisplayList,
        point: DevicePoint,
        mode: SelectMode,
    ) -> Result<(), RenderError> {
        self.check(session, view, frame)?;
        let (fragment, _) = self.at_point(point)?.ok_or(RenderError::InvalidSelection)?;
        session.point_text(view, frame, fragment.text_line(self.target), point, mode)
    }

    // At a wrap or directional boundary, prefer the following logical grapheme.
    fn at_stop(&self, grapheme: usize) -> Result<Fragment, RenderError> {
        let lines = &self.layout.lines;
        let index = lines
            .partition_point(|line| line.graphemes.start <= grapheme)
            .checked_sub(1)
            .ok_or(RenderError::InvalidSelection)?;
        let line = &lines[index];
        if grapheme > line.graphemes.end {
            return Err(RenderError::InvalidSelection);
        }
        let cluster = line.clusters.iter().find(|c| {
            c.graphemes.contains(&grapheme)
                || (grapheme == line.graphemes.end && c.graphemes.end == grapheme)
        });
        self.fragment(index, cluster, grapheme)
    }

    /// One logical pixel thick in document coordinates, suitable for a caret overlay.
    pub fn caret(
        &self,
        session: &Session<'_>,
        view: &View,
        frame: &DisplayList,
        grapheme: usize,
    ) -> Result<Rect, RenderError> {
        self.check(session, view, frame)?;
        let fragment = self.at_stop(grapheme)?;
        fragment
            .line
            .caret(grapheme - fragment.first, EMU_PER_LOGICAL_PX as f64)
    }

    /// Document rectangles covering a grapheme range, merged along each line.
    pub fn selection_rects(
        &self,
        session: &Session<'_>,
        view: &View,
        frame: &DisplayList,
        graphemes: Range<usize>,
    ) -> Result<Vec<Rect>, RenderError> {
        self.check(session, view, frame)?;
        let mut rects = Vec::new();
        for (index, line) in self.layout.lines.iter().enumerate() {
            let mut spans = Vec::new();
            for cluster in line.clusters.iter().filter(|c| c.advance > 0) {
                let start = cluster.graphemes.start.max(graphemes.start);
                let end = cluster.graphemes.end.min(graphemes.end);
                if start >= end {
                    continue;
                }
                let count = cluster.graphemes.len() as f64;
                let part = |at: usize| {
                    let share = (at - cluster.graphemes.start) as f64 / count;
                    let share = if cluster.rtl { 1. - share } else { share };
                    cluster.start as f64 + cluster.advance as f64 * share
                };
                let (a, b) = (part(start), part(end));
                spans.push((a.min(b), a.max(b)));
            }
            spans.sort_by(|a, b| a.0.total_cmp(&b.0));
            spans.dedup_by(|next, last| {
                let joined = next.0 <= last.1;
                if joined {
                    last.1 = last.1.max(next.1);
                }
                joined
            });
            for (start, end) in spans {
                let bounds = self.bounds[index].1;
                rects.push(if self.layout.vertical {
                    Rect {
                        top: self.origin.y + start,
                        bottom: self.origin.y + end,
                        ..bounds
                    }
                } else {
                    Rect {
                        left: self.origin.x + start,
                        right: self.origin.x + end,
                        ..bounds
                    }
                });
            }
        }
        Ok(rects)
    }

    pub fn candidate_rect(
        &self,
        session: &Session<'_>,
        view: &View,
        frame: &DisplayList,
        ime: CompositionId,
    ) -> Result<Option<[DevicePoint; 4]>, RenderError> {
        self.check(session, view, frame)?;
        let (target, anchor) = session.ime_anchor(view, ime)?;
        if target != self.target {
            return Err(RenderError::InvalidSelection);
        }
        let fragment = self.at_stop(anchor.grapheme)?;
        session.candidate_rect(view, frame, fragment.text_line(self.target), ime)
    }
}
