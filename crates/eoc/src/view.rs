use crate::ime::CompositionId;
use crate::model::{EditTarget, ModelError, Version};
use crate::render::{
    DevicePoint, DisplayList, FrameKey, Layout, Point, Rect, RenderError, Viewport,
};
use crate::{Session, TextRange, Typeset, View};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompositionState {
    pub id: CompositionId,
    pub version: Version,
    pub preedit: String,
}

/// Everything a host can observe about one view at one document version.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewState {
    pub version: Version,
    pub resources: u64,
    pub layout: Layout,
    pub viewport: Option<Viewport>,
    pub focused: bool,
    pub targets: Vec<EditTarget>,
    /// Each range ends at its caret. An empty range is a bare caret.
    pub ranges: Vec<TextRange>,
    pub composition: Option<CompositionState>,
    pub can_go_back: bool,
    /// The frame that hit tests accept. `None` means that a repaint is due.
    pub frame: Option<FrameKey>,
}

/// Caret and selection rectangles in document EMUs, valid only for `frame`.
#[derive(Clone, Debug, PartialEq)]
pub struct SelectionGeometry {
    pub frame: FrameKey,
    pub carets: Vec<(EditTarget, Rect)>,
    pub selected: Vec<(EditTarget, Rect)>,
}

impl View {
    pub fn viewport(&self) -> Option<Viewport> {
        self.viewport
    }

    pub fn set_viewport(&mut self, viewport: Viewport) -> bool {
        let changed = self.viewport != Some(viewport);
        if changed {
            self.viewport = Some(viewport);
            self.frame = None;
        }
        changed
    }

    /// Zoom while the document point under `anchor` stays in place, up to the document's origin.
    pub fn zoom_at(&mut self, zoom: f64, anchor: DevicePoint) -> Result<bool, RenderError> {
        let old = self.viewport.ok_or(RenderError::InvalidGeometry)?;
        let kept = old.unproject(anchor)?;
        let next = old.with_zoom(zoom)?;
        let moved = next.unproject(anchor)?;
        let (scroll, frozen) = (next.scroll(), next.frozen());
        let axis = |scroll: f64, frozen: f64, kept: f64, moved: f64| {
            // A frozen pane does not scroll.
            if frozen > 0.0 && kept < frozen {
                scroll
            } else if moved < frozen {
                // The enlarged pane covers the anchor, so the point stops at its edge.
                kept - frozen
            } else {
                (scroll + kept - moved).max(0.0)
            }
        };
        let scroll = Point {
            x: axis(scroll.x, frozen.x, kept.x, moved.x),
            y: axis(scroll.y, frozen.y, kept.y, moved.y),
        };
        Ok(self.set_viewport(next.with_scroll(scroll)?))
    }

    /// Scroll as little as possible to show a document rectangle. An oversized one shows its start.
    pub fn reveal(&mut self, rect: Rect) -> Result<bool, RenderError> {
        let viewport = self.viewport.ok_or(RenderError::InvalidGeometry)?;
        if viewport.is_rotated() {
            return Err(RenderError::InvalidGeometry);
        }
        let plain = viewport
            .with_frozen(Point::default())?
            .with_scroll(Point::default())?
            .with_rtl(false);
        let size = plain.unproject(DevicePoint {
            x: f64::from(viewport.width()),
            y: f64::from(viewport.height()),
        })?;
        let (scroll, frozen) = (viewport.scroll(), viewport.frozen());
        let axis = |scroll: f64, frozen: f64, size: f64, start: f64, end: f64| {
            if start < frozen {
                return scroll;
            }
            let least = (end - size).max(0.0);
            let most = start - frozen;
            scroll.max(least).min(most)
        };
        let next = Point {
            x: axis(scroll.x, frozen.x, size.x, rect.left, rect.right),
            y: axis(scroll.y, frozen.y, size.y, rect.top, rect.bottom),
        };
        Ok(self.set_viewport(viewport.with_scroll(next)?))
    }
}

impl Session<'_> {
    pub fn view_state(&self, view: &View) -> Result<ViewState, ModelError> {
        let snapshot = self.document(view.document())?.snapshot()?;
        Ok(ViewState {
            version: snapshot.version(),
            resources: self.resources,
            layout: view.layout(),
            viewport: view.viewport,
            focused: view.focused(),
            targets: view.selected_targets(),
            ranges: view.selection.resolve(&snapshot)?,
            composition: view.composition_state(),
            can_go_back: !view.navigation.is_empty(),
            frame: view.frame.filter(|key| {
                key.version == snapshot.version()
                    && key.resources == self.resources
                    && key.layout == view.layout
            }),
        })
    }

    /// Locate the selection on text already laid out for this frame. Other targets are skipped.
    pub fn selection_geometry(
        &self,
        view: &View,
        frame: &DisplayList,
        texts: &[Typeset],
    ) -> Result<SelectionGeometry, RenderError> {
        self.check_frame(view, frame.key())?;
        let mut geometry = SelectionGeometry {
            frame: frame.key(),
            carets: Vec::new(),
            selected: Vec::new(),
        };
        for range in self.text_ranges(view)? {
            for text in texts.iter().filter(|text| text.target() == range.target) {
                let caret = text.caret(self, view, frame, range.focus.grapheme)?;
                geometry.carets.push((range.target, caret));
                let (a, b) = (range.anchor.grapheme, range.focus.grapheme);
                let rects = text.selection_rects(self, view, frame, a.min(b)..a.max(b))?;
                geometry
                    .selected
                    .extend(rects.into_iter().map(|rect| (range.target, rect)));
            }
        }
        Ok(geometry)
    }
}
