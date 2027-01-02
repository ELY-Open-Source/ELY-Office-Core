use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    BoxOverflow, Drawing, Fill, Model, ModelError, Object, ObjectId, PlaceholderKind, ResolvedBox,
    Shape, SlideId, SlideOverflowTarget, SlideRect, Snapshot, Version,
};
use eoc_render::{
    ImageError, RenderError, SlideTextInk, SlideTextLine, decode_picture, layout_slide_text,
};
use eoc_text::Fonts;

use super::area::{Area, Quad};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Extent {
    Partial,
    Whole,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Boundary {
    Box,
    Group(ObjectId),
}

/// What recorded evidence says about text that EOC cuts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reference {
    Unknown,
    Fits,
    Overflows,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cause {
    SourceClip,
    ReferenceOverflow {
        application: Arc<str>,
    },
    EngineTruncation {
        boundary: Boundary,
        reference: Reference,
    },
    /// An animated object may enter from here, so its position is part of the effect.
    OutsideSlide {
        animated: bool,
    },
    Covered {
        by: ObjectId,
        animated: bool,
    },
    /// The target is a picture above other content whose opacity cannot be read.
    UnreadableCover {
        error: ImageError,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HiddenText {
    /// UTF-8 range in the presented text. A list marker has an empty range at its paragraph start.
    pub bytes: Range<usize>,
    pub marker: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub version: Version,
    pub slide: SlideId,
    pub target: SlideOverflowTarget,
    /// None when the finding is about the object itself.
    pub text: Option<HiddenText>,
    /// None when recorded overflow stays visible in the reference application, or for an unreadable cover.
    pub hidden: Option<Extent>,
    pub cause: Cause,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReferenceRange {
    pub bytes: Range<usize>,
    /// None when the reference application still shows the overflowing text.
    pub hidden: Option<Extent>,
}

/// Overflow observed in the reference application for one text object of one snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReferenceCheck {
    version: Version,
    slide: SlideId,
    target: SlideOverflowTarget,
    application: Arc<str>,
    overflow: Vec<ReferenceRange>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisibilityError {
    Model(ModelError),
    Text {
        slide: SlideId,
        target: SlideOverflowTarget,
        error: RenderError,
    },
}

impl From<ModelError> for VisibilityError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

type Result<T> = std::result::Result<T, VisibilityError>;

impl ReferenceCheck {
    /// An empty list records that the reference application shows all text inside the box.
    pub fn new(
        snapshot: &Snapshot,
        slide: SlideId,
        target: SlideOverflowTarget,
        application: &str,
        overflow: Vec<ReferenceRange>,
    ) -> std::result::Result<Self, ModelError> {
        let model = snapshot.model();
        let content = match target {
            SlideOverflowTarget::Object(id) if model.slide_of(id)? == Some(slide) => {
                model.presented_box(id)?
            }
            SlideOverflowTarget::Object(_) => return Err(ModelError::InvalidLocation),
            SlideOverflowTarget::Field(kind) => model
                .slide_fields_by_kind(slide)?
                .into_iter()
                .find(|(k, ..)| *k == kind)
                .map(|(_, _, content)| content)
                .ok_or(ModelError::InvalidLocation)?,
        };
        let mut end = 0;
        for range in &overflow {
            let bytes = &range.bytes;
            if bytes.is_empty() || bytes.start < end || content.text().get(bytes.clone()).is_none()
            {
                return Err(ModelError::InvalidLocation);
            }
            end = bytes.end;
        }
        if application.trim().is_empty() {
            return Err(ModelError::InvalidLocation);
        }
        Ok(Self {
            version: snapshot.version(),
            slide,
            target,
            application: application.into(),
            overflow,
        })
    }

    fn at(&self, text: &HiddenText) -> (Reference, Option<Extent>) {
        if text.marker {
            return (Reference::Unknown, None);
        }
        let mut found = self
            .overflow
            .iter()
            .filter(|r| r.bytes.start < text.bytes.end && text.bytes.start < r.bytes.end)
            .map(|r| r.hidden)
            .peekable();
        if found.peek().is_none() {
            (Reference::Fits, None)
        } else {
            (Reference::Overflows, found.max().flatten())
        }
    }
}

struct Cover {
    id: ObjectId,
    level: usize,
    area: Area,
    ellipse: bool,
    picture: bool,
}

struct Page<'a> {
    model: &'a Model,
    version: Version,
    slide: SlideId,
    area: Area,
    parents: BTreeMap<ObjectId, ObjectId>,
    animated: BTreeSet<ObjectId>,
    covers: Vec<Cover>,
    pictures: BTreeMap<ObjectId, bool>,
    findings: Vec<Finding>,
}

fn opaque(fill: Option<&Fill>) -> bool {
    match fill {
        Some(Fill::Solid(rgba)) => rgba[3] == 255,
        Some(
            Fill::Linear { stops, .. } | Fill::Radial { stops, .. } | Fill::Center { stops, .. },
        ) => stops.iter().all(|s| s.rgba[3] == 255),
        Some(Fill::Pattern {
            foreground,
            background,
            ..
        }) => foreground[3] == 255 && background[3] == 255,
        // Its clear parts are only known after decoding.
        Some(Fill::Picture(_)) => false,
        None => false,
    }
}

fn corners(rect: SlideRect) -> Quad {
    let left = rect.left_emu as f64;
    let top = rect.top_emu as f64;
    let right = left + rect.width_emu as f64;
    let bottom = top + rect.height_emu as f64;
    [[left, top], [right, top], [right, bottom], [left, bottom]]
}

impl Page<'_> {
    fn lineage(&self, id: ObjectId) -> impl Iterator<Item = ObjectId> + '_ {
        std::iter::successors(Some(id), |id| self.parents.get(id).copied())
    }

    fn animated(&self, id: ObjectId) -> bool {
        self.lineage(id).any(|id| self.animated.contains(&id))
    }

    fn cover(&self, id: ObjectId, level: usize) -> std::result::Result<Option<Cover>, ModelError> {
        let Object::Drawing(drawing) = self.model.object(id)? else {
            return Ok(None);
        };
        for item in self.lineage(id) {
            if self
                .model
                .drawing_style(item)?
                .is_some_and(|s| s.opacity != u8::MAX || s.clip.is_some())
            {
                return Ok(None);
            }
        }
        let picture = matches!(drawing.shape, Shape::Picture(_));
        let filled = match drawing.shape {
            Shape::TextBox(_) => opaque(self.model.presented_box(id)?.style.fill.as_ref()),
            Shape::Rectangle | Shape::Ellipse | Shape::Picture(_) | Shape::Group(_) => {
                opaque(self.model.drawing_style(id)?.and_then(|s| s.fill.as_ref()))
            }
            Shape::Path(_) | Shape::Connector { .. } | Shape::StoryBox(_) => return Ok(None),
        };
        // The box around an outline says nothing about what the outline covers.
        let formed = self
            .model
            .drawing_style(id)?
            .is_some_and(|s| s.form.is_some());
        if !filled && !picture || formed {
            return Ok(None);
        }
        Ok(Some(Cover {
            id,
            level,
            area: Area::object(self.model.slide_geometry(id)?),
            ellipse: matches!(drawing.shape, Shape::Ellipse),
            picture: picture && !filled,
        }))
    }

    fn solid_picture(&mut self, id: ObjectId) -> std::result::Result<bool, ModelError> {
        if let Some(&known) = self.pictures.get(&id) {
            return Ok(known);
        }
        let Object::Drawing(Drawing {
            shape: Shape::Picture(picture),
            ..
        }) = self.model.object(id)?
        else {
            return Err(ModelError::InvalidLocation);
        };
        let solid = match decode_picture(&picture.data) {
            Ok(image) => {
                let pixels = image.page.rgba.as_chunks::<4>().0;
                pixels.iter().all(|p| p[3] == 255)
            }
            Err(error) => {
                let target = SlideOverflowTarget::Object(id);
                self.push(target, None, None, Cause::UnreadableCover { error });
                false
            }
        };
        self.pictures.insert(id, solid);
        Ok(solid)
    }

    fn covered(
        &mut self,
        quad: &Quad,
        level: usize,
    ) -> std::result::Result<Option<(ObjectId, Extent)>, ModelError> {
        let mut best: Option<(ObjectId, Extent)> = None;
        for index in 0..self.covers.len() {
            let cover = &self.covers[index];
            if cover.level <= level {
                continue;
            }
            let Some(extent) = cover.area.covers(&cover.area.local(quad)?, cover.ellipse) else {
                continue;
            };
            let (id, picture) = (cover.id, cover.picture);
            if best.is_some_and(|(_, seen)| seen >= extent) || picture && !self.solid_picture(id)? {
                continue;
            }
            best = Some((id, extent));
        }
        Ok(best)
    }

    fn push(
        &mut self,
        target: SlideOverflowTarget,
        text: Option<HiddenText>,
        hidden: Option<Extent>,
        cause: Cause,
    ) {
        self.findings.push(Finding {
            version: self.version,
            slide: self.slide,
            target,
            text,
            hidden,
            cause,
        });
    }

    fn whole(
        &mut self,
        target: SlideOverflowTarget,
        quad: &Quad,
        level: usize,
    ) -> std::result::Result<(), ModelError> {
        let animated = self.target_animated(target);
        let outside = self.area.outside(quad);
        if outside.is_some() {
            self.push(target, None, outside, Cause::OutsideSlide { animated });
        }
        if outside != Some(Extent::Whole)
            && let Some((by, Extent::Whole)) = self.covered(quad, level)?
        {
            let animated = animated || self.animated(by);
            self.push(
                target,
                None,
                Some(Extent::Whole),
                Cause::Covered { by, animated },
            );
        }
        Ok(())
    }

    fn target_animated(&self, target: SlideOverflowTarget) -> bool {
        match target {
            SlideOverflowTarget::Object(id) => self.animated(id),
            SlideOverflowTarget::Field(_) => false,
        }
    }

    fn causes(
        &mut self,
        target: SlideOverflowTarget,
        level: usize,
        text: &HiddenText,
        block: &Block<'_>,
        ink: &Quad,
    ) -> std::result::Result<Vec<(Extent, Cause)>, ModelError> {
        let mut result = Vec::new();
        let edges = [0, 1].map(|axis| block.bounds.beyond(ink, axis));
        let clips = [
            block.content.clip_horizontal,
            block.content.vertical_overflow != BoxOverflow::Visible,
        ];
        let pick = |clip: bool| {
            (0..2)
                .filter(|&axis| clips[axis] == clip)
                .filter_map(|axis| edges[axis])
                .max()
        };
        if let Some(extent) = pick(true) {
            result.push((extent, Cause::SourceClip));
            if extent == Extent::Whole {
                return Ok(result);
            }
        }
        let (reference, hidden) = block
            .evidence
            .map_or((Reference::Unknown, None), |e| e.at(text));
        let truncated = |extent, boundary| {
            // Text the reference application hides to the same degree is not lost by EOC.
            (hidden < Some(extent)).then_some((
                extent,
                Cause::EngineTruncation {
                    boundary,
                    reference,
                },
            ))
        };
        if let Some(extent) = pick(false) {
            result.extend(truncated(extent, Boundary::Box));
            if extent == Extent::Whole {
                return Ok(result);
            }
        }
        let quad = block.place(ink);
        if let SlideOverflowTarget::Object(id) = target {
            for group in self.lineage(id).skip(1) {
                let area = Area::object(self.model.slide_geometry(group)?);
                if let Some(extent) = area.outside(&area.local(&quad)?) {
                    result.extend(truncated(extent, Boundary::Group(group)));
                    if extent == Extent::Whole {
                        return Ok(result);
                    }
                }
            }
        }
        let animated = self.target_animated(target);
        if let Some(extent) = self.area.outside(&quad) {
            result.push((extent, Cause::OutsideSlide { animated }));
            if extent == Extent::Whole {
                return Ok(result);
            }
        }
        if let Some((by, extent)) = self.covered(&quad, level)? {
            let animated = animated || self.animated(by);
            result.push((extent, Cause::Covered { by, animated }));
        }
        Ok(result)
    }

    fn text(
        &mut self,
        target: SlideOverflowTarget,
        level: usize,
        mut inks: Vec<SlideTextInk>,
        block: &Block<'_>,
    ) -> std::result::Result<(), ModelError> {
        inks.sort_by_key(|ink| (ink.bytes.start, !ink.marker));
        let mut found: Vec<Finding> = Vec::new();
        for ink in inks {
            let text = HiddenText {
                bytes: ink.bytes,
                marker: ink.marker,
            };
            let quad = ink.corners.map(|p| [p.x, p.y]);
            for (extent, cause) in self.causes(target, level, &text, block, &quad)? {
                let hidden = Some(extent);
                let joined = found.iter_mut().rev().find_map(|f| {
                    let last = f.text.as_mut()?;
                    let same = f.hidden == hidden && f.cause == cause && last.marker == text.marker;
                    let gap = block
                        .content
                        .text()
                        .get(last.bytes.end.min(text.bytes.start)..text.bytes.start)?;
                    let paragraph = !text.marker || last.bytes == text.bytes;
                    (same && paragraph && gap.trim().is_empty()).then_some(last)
                });
                if let Some(last) = joined {
                    last.bytes.end = last.bytes.end.max(text.bytes.end);
                } else {
                    found.push(Finding {
                        version: self.version,
                        slide: self.slide,
                        target,
                        text: Some(text.clone()),
                        hidden,
                        cause,
                    });
                }
            }
        }
        self.findings.extend(found);
        Ok(())
    }
}

/// One laid out text box and the affine map from its painted area to the slide.
struct Block<'a> {
    content: &'a ResolvedBox,
    evidence: Option<&'a ReferenceCheck>,
    bounds: Area,
    corners: Quad,
}

impl Block<'_> {
    fn place(&self, quad: &Quad) -> Quad {
        let [origin, right, _, bottom] = self.corners;
        let size = self.bounds.size();
        quad.map(|p| {
            [0, 1].map(|axis| {
                origin[axis]
                    + (right[axis] - origin[axis]) * p[0] / size[0]
                    + (bottom[axis] - origin[axis]) * p[1] / size[1]
            })
        })
    }
}

/// Resizing keeps the unrotated top left corner, then turns the box around its new centre.
fn grown(corners: Quad, content: &ResolvedBox, width: u64, height: u64) -> Quad {
    let [origin, right, _, bottom] = corners;
    let old = [content.width as f64, content.height as f64];
    let new = [width as f64, height as f64];
    if old == new {
        return corners;
    }
    let (sin, cos) = (f64::from(content.style.angle) / 60_000.)
        .to_radians()
        .sin_cos();
    let flip = |on: bool| if on { -1. } else { 1. };
    let half = [(new[0] - old[0]) / 2., (new[1] - old[1]) / 2.];
    // The centre moves along the parent's axes, expressed here in the turned and flipped box.
    let shift = [
        (cos * half[0] + sin * half[1]) * flip(content.style.flip_x),
        (cos * half[1] - sin * half[0]) * flip(content.style.flip_y),
    ];
    let place = |x: f64, y: f64| {
        let p = [
            (x - half[0] + shift[0]) / old[0],
            (y - half[1] + shift[1]) / old[1],
        ];
        [0, 1].map(|axis| {
            origin[axis]
                + (right[axis] - origin[axis]) * p[0]
                + (bottom[axis] - origin[axis]) * p[1]
        })
    };
    [
        place(0., 0.),
        place(new[0], 0.),
        place(new[0], new[1]),
        place(0., new[1]),
    ]
}

/// Reports cut, off-slide and covered content. The snapshot, its font sizes and its positions stay as they are.
pub fn inspect_visibility(
    snapshot: &Snapshot,
    fonts: &mut Fonts,
    evidence: &[ReferenceCheck],
) -> Result<Vec<Finding>> {
    let model = snapshot.model();
    let version = snapshot.version();
    let size = model.slide_size().ok_or(ModelError::InvalidLocation)?;
    for (index, check) in evidence.iter().enumerate() {
        if check.version != version
            || evidence[..index]
                .iter()
                .any(|e| e.slide == check.slide && e.target == check.target)
        {
            return Err(ModelError::InvalidLocation.into());
        }
    }
    let mut layers = model.slide_layers_by_page()?;
    let mut findings = Vec::new();
    for &slide in model.slides() {
        let layers = layers.remove(&slide).unwrap_or_default();
        let mut page = Page {
            model,
            version,
            slide,
            area: Area::plain(size.width_emu, size.height_emu),
            parents: layers
                .iter()
                .filter_map(|l| Some((l.id, l.parent?)))
                .collect(),
            animated: model
                .slide_animations(slide)?
                .iter()
                .map(|a| a.target)
                .collect(),
            covers: Vec::new(),
            pictures: BTreeMap::new(),
            findings: Vec::new(),
        };
        let mut shown = BTreeMap::new();
        for (index, layer) in layers.iter().enumerate() {
            let visible = match model.object(layer.id)? {
                Object::Drawing(_) => model.slide_geometry(layer.id)?.visible_bounds.is_some(),
                _ => {
                    !model.slide_object_settings(layer.id)?.hidden
                        && model.slide_frame(layer.id)?.is_some()
                }
            };
            if visible {
                shown.insert(index, layer.id);
                page.covers.extend(page.cover(layer.id, index + 1)?);
            }
        }
        for check in evidence.iter().filter(|e| e.slide == slide) {
            for range in &check.overflow {
                page.push(
                    check.target,
                    Some(HiddenText {
                        bytes: range.bytes.clone(),
                        marker: false,
                    }),
                    range.hidden,
                    Cause::ReferenceOverflow {
                        application: check.application.clone(),
                    },
                );
            }
        }
        let recorded = |target| {
            evidence
                .iter()
                .find(|e| e.slide == slide && e.target == target)
        };
        let mut inspect = |page: &mut Page<'_>, target, level, content: &ResolvedBox, corners| {
            let failed = |error| VisibilityError::Text {
                slide,
                target,
                error,
            };
            let layout = layout_slide_text(fonts, content).map_err(failed)?;
            let (width, height) = (layout.width, layout.height);
            let corners = grown(corners, content, width, height);
            let block = Block {
                content,
                evidence: recorded(target),
                bounds: Area::plain(width, height),
                corners,
            };
            let ink = SlideTextLine::ink(fonts, content, layout).map_err(failed)?;
            let style = &content.style;
            if !content.text().is_empty() || style.fill.is_some() || style.stroke.is_some() {
                page.whole(target, &corners, level)?;
            }
            page.text(target, level, ink, &block)?;
            Ok::<_, VisibilityError>(())
        };
        // Inherited fields are painted below every object.
        let fields: Vec<(PlaceholderKind, SlideRect, ResolvedBox)> =
            model.slide_fields_by_kind(slide)?;
        for (kind, rect, content) in &fields {
            let target = SlideOverflowTarget::Field(*kind);
            inspect(&mut page, target, usize::MIN, content, corners(*rect))?;
        }
        for (&index, &id) in &shown {
            let target = SlideOverflowTarget::Object(id);
            let level = index + 1;
            match model.object(id)? {
                Object::Drawing(drawing) => {
                    let quad = model.slide_geometry(id)?.corners_emu;
                    match drawing.shape {
                        Shape::Group(_) => {}
                        Shape::TextBox(_) => {
                            let content = model.presented_box(id)?;
                            inspect(&mut page, target, level, &content, quad)?;
                        }
                        _ => page.whole(target, &quad, level)?,
                    }
                }
                _ => {
                    if let Some(rect) = model.slide_frame(id)? {
                        page.whole(target, &corners(rect), level)?;
                    }
                }
            }
        }
        findings.append(&mut page.findings);
    }
    eprintln!(
        "stage=show_visibility revision={} slides={} evidence={} findings={}",
        version.revision,
        model.slides().len(),
        evidence.len(),
        findings.len()
    );
    Ok(findings)
}
