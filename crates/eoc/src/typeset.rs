use crate::model::{ModelError, TextFormat};
use crate::render::{
    CaretLine, DevicePoint, DisplayList, EMU_PER_LOGICAL_PX, EMU_PER_PT, Flow, FrameKey, Point,
    Rect, RenderError,
};
use crate::text::{Cluster, Fonts, LayoutError, Paragraph, StyledRange, TextLayout, TextStyle};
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

/// The immutable layout of one editing target on a particular frame.
#[derive(Debug)]
pub struct Typeset {
    key: FrameKey,
    target: EditTarget,
    origin: Point,
    layout: TextLayout,
    bounds: Vec<(EditTarget, Rect)>,
}

fn ranges(base: &TextStyle, formats: Vec<TextFormat>) -> Vec<StyledRange> {
    let mut result: Vec<StyledRange> = Vec::new();
    for TextFormat { bytes, format } in formats {
        let mut style = base.clone();
        if let Some(family) = format.font_family {
            style.families.retain(|name| name != &family);
            style.families.insert(0, family);
        }
        if let Some(size) = format.font_size_hundredths_pt {
            style.size_emu = i64::from(size.get()) * (EMU_PER_PT / 100);
        }
        if let Some(bold) = format.bold {
            style.style.weight = if bold { 700 } else { 400 };
            style.axes.retain(|axis| axis.tag != *b"wght");
        }
        if let Some(italic) = format.italic {
            style.style.italic = italic;
            style
                .axes
                .retain(|axis| !matches!(&axis.tag, b"ital" | b"slnt"));
        }
        // Changes to ink color alone must not interrupt joining or ligatures.
        if &style == base {
            continue;
        }
        if let Some(last) = result.last_mut()
            && last.bytes.end == bytes.start
            && last.style == style
        {
            last.bytes.end = bytes.end;
        } else {
            result.push(StyledRange { bytes, style });
        }
    }
    result
}

impl Session<'_> {
    pub fn document_fonts(&self, id: crate::model::DocumentId) -> Result<Fonts, TypesetError> {
        let mut fonts = Fonts::default();
        if let Some(package) = &self.lookup(id)?.package {
            for (family, data) in package.embedded_fonts().map_err(TypesetError::File)? {
                fonts.add_embedded_as(&family, data.into())?;
            }
        }
        Ok(fonts)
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
        let ranges = ranges(style, model.layout_formats(target)?);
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
