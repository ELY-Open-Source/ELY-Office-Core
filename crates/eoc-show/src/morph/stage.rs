//! The frames of a morph as layers that a presenter draws from texels and edges it already holds.
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use eoc_model::{
    Drawing, EMU_PER_LOGICAL_PX as PX, Fill, ObjectId, Picture, Shadow, Shape, SlideId, Stroke,
    Version,
};
use eoc_render::{
    Affine, Alpha, Contour, DevicePoint, Image, ImageFrame, ImagePage, Ink as Paint, Join, Letters,
    Mark, Picture as Pixels, Placement, Plate, Point, RenderError, Rotation, SceneLayer, Source,
    Viewport, is_vector, paint_border, paint_picture, picture_layer,
};
use eoc_text::Fonts;

use super::look::{Body, Look, Pair, TURN};
use super::outline::Outline;
use super::paint::{Drawn, Glyphs, Painter, connector, drawing, texts};
use super::{Error, Ink, Morph, Part, Result};

/// Outlines are stored against a box of this size, so rounding never depends on the real one.
const UNIT: f64 = (1u32 << 24) as f64;
/// Wider blurs would hold up slow graphics cards.
const MAX_BLUR: u32 = 256;

/// Why the CPU paints a part of an object again for a moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Slow {
    /// A border of at most one pixel is not filled as an outline.
    ThinBorder,
    /// SVG pictures are drawn for each size.
    VectorPicture,
    /// The picture is larger than a texture may be.
    LargePicture,
    /// The blur of the shadow is too wide.
    WideShadow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Repaint {
    /// `None` for a page background or a footer field.
    pub object: Option<ObjectId>,
    pub reason: Slow,
}

/// One moment of a morph for `session::Pages::Morph`.
#[derive(Clone, Debug)]
pub struct Moment {
    pub(crate) version: Version,
    pub(crate) slides: [SlideId; 2],
    pub(crate) viewport: Viewport,
    layers: Vec<SceneLayer>,
    repaints: Vec<Repaint>,
}

impl Moment {
    pub fn layers(&self) -> &[SceneLayer] {
        &self.layers
    }

    /// What the CPU painted for this moment because no equal result is possible without it.
    pub fn repaints(&self) -> &[Repaint] {
        &self.repaints
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Role {
    Border,
    Picture,
    Shadow,
    Chart,
}

/// One painted piece: the part of the plan, its side, and what the piece is for.
type Slot = (usize, usize, Role);

#[derive(Debug)]
struct Raster {
    /// Everything that the pixels depend on.
    key: Vec<u8>,
    image: Arc<Image>,
    origin: [i32; 2],
}

/// A finished object and the slide area its image covers.
type Original = (Arc<Image>, [f64; 4]);

/// Keeps outlines, pictures and finished objects for all moments of one morph in one viewport.
pub struct Stage {
    morph: Arc<Morph>,
    viewport: Viewport,
    tables: BTreeMap<ObjectId, Arc<Image>>,
    letters: Letters,
    /// By the address of the encoded picture, which `morph` keeps alive.
    pictures: HashMap<usize, Option<Arc<Image>>>,
    rasters: HashMap<Slot, Raster>,
    originals: HashMap<(ObjectId, usize), Option<Original>>,
}

/// A picture or plate where the screen shows it.
struct Placed {
    pixels: Pixels,
    frame: ImageFrame,
    opacity: f64,
}

/// An unrotated box with its own pixel grid, turned about its centre on the slide.
struct Grid {
    center: [f64; 2],
    size: [f64; 2],
    cells: [u32; 2],
    turn: Rotation,
}

/// Left, top, right and bottom.
type Area = [f64; 4];

fn union(a: Area, b: Area) -> Area {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

/// Whole pixels around `area` inside `limit`, as origin and size.
fn covering(area: Area, limit: Area) -> Option<([i32; 2], [u32; 2])> {
    let low = [0, 1].map(|i| area[i].max(limit[i]).floor() as i32);
    let high = [2, 3].map(|i| area[i].min(limit[i]).ceil() as i32);
    let size = [0, 1].map(|i| i64::from(high[i]) - i64::from(low[i]));
    size.iter()
        .all(|n| *n > 0)
        .then(|| (low, size.map(|n| n as u32)))
}

fn sheet(marks: Vec<Mark>, limit: Area) -> Result<Option<Arc<Plate>>> {
    let Some(area) = marks.iter().map(Mark::bounds).reduce(union) else {
        return Ok(None);
    };
    let Some((origin, size)) = covering(area, limit) else {
        return Ok(None);
    };
    Ok(Some(Arc::new(Plate::new(origin, size, marks)?)))
}

fn plain(area: Area) -> ImageFrame {
    ImageFrame {
        smooth: false,
        ..area.into()
    }
}

/// A plate at its own place inside another one.
fn layer(plate: Arc<Plate>, opacity: f64, join: Join) -> Mark {
    let [left, top] = plate.origin().map(f64::from);
    let [width, height] = plate.size().map(f64::from);
    Mark::Layer {
        picture: Pixels::Plate(plate),
        frame: plain([left, top, left + width, top + height]),
        window: None,
        opacity,
        join,
    }
}

impl Grid {
    /// Where a grid position shifted by `offset` EMU lies on the screen.
    fn at(&self, [x, y]: [f64; 2], offset: [f64; 2], viewport: Viewport) -> Result<[f64; 2]> {
        let [cx, cy] = self.center;
        let across = (x / f64::from(self.cells[0]) - 0.5) * self.size[0] + offset[0];
        let down = (y / f64::from(self.cells[1]) - 0.5) * self.size[1] + offset[1];
        let (x, y) = self.turn.apply(cx + across, cy + down, cx, cy);
        let at = viewport
            .project(Point { x, y })?
            .ok_or(RenderError::InvalidGeometry)?;
        Ok([at.x, at.y])
    }

    fn frame(
        &self,
        [left, top, right, bottom]: Area,
        offset: [f64; 2],
        viewport: Viewport,
    ) -> Result<ImageFrame> {
        Ok(ImageFrame {
            corners: [
                self.at([left, top], offset, viewport)?,
                self.at([right, top], offset, viewport)?,
                self.at([left, bottom], offset, viewport)?,
            ],
            ..plain([0.; 4])
        })
    }

    /// The grid pixels that can reach the screen.
    fn window(&self, offset: [f64; 2], viewport: Viewport) -> Result<Area> {
        let [x, y] = self.at([0.; 2], offset, viewport)?;
        let [right, below] = [[1., 0.], [0., 1.]].map(|at| self.at(at, offset, viewport));
        let ([a, c], [b, d]) = (right?, below?);
        let (a, b, c, d) = (a - x, b - x, c - y, d - y);
        let area = a * d - b * c;
        if !area.is_finite() || area == 0. {
            return Err(RenderError::InvalidGeometry.into());
        }
        let (width, height) = (f64::from(viewport.width()), f64::from(viewport.height()));
        let corners = [[0., 0.], [width, 0.], [0., height], [width, height]].map(|[u, v]| {
            let (u, v) = (u - x, v - y);
            [(d * u - b * v) / area, (a * v - c * u) / area]
        });
        let around = corners.map(|[x, y]| [x - 1., y - 1., x + 1., y + 1.]);
        Ok(around.into_iter().fold(around[0], union))
    }
}

impl Stage {
    /// Takes the finished frames of `Morph::tables` as straight RGBA8.
    pub fn new(
        morph: Arc<Morph>,
        viewport: Viewport,
        images: &BTreeMap<ObjectId, ImagePage>,
    ) -> Result<Self> {
        morph.check(images)?;
        let tables = morph
            .tables
            .iter()
            .filter_map(|id| Some((*id, images.get(id)?)))
            .map(|(id, page)| {
                let size = [page.width, page.height];
                let image = Image::owned(size, Alpha::Straight, page.rgba.clone())?;
                Ok((id, Arc::new(image)))
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            morph,
            viewport,
            tables,
            letters: Letters::default(),
            pictures: HashMap::new(),
            rasters: HashMap::new(),
            originals: HashMap::new(),
        })
    }

    pub fn morph(&self) -> &Arc<Morph> {
        &self.morph
    }

    /// The same picture as `Morph::frame`, described for a presenter.
    pub fn moment(&mut self, fonts: &mut Fonts, progress: f64) -> Result<Moment> {
        self.moment_until(fonts, progress, &mut || false)
    }

    pub fn moment_until(
        &mut self,
        fonts: &mut Fonts,
        progress: f64,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Moment> {
        let morph = self.morph.clone();
        let mut draft = Draft {
            stage: self,
            fonts,
            cancelled,
            repaints: BTreeSet::new(),
            part: 0,
            side: 0,
            varies: false,
            bends: false,
        };
        let mut layers = Vec::new();
        for (index, part) in morph.sequence(progress)? {
            draft.part = index;
            for placed in draft.part(part, progress)? {
                let source = match placed.pixels {
                    Pixels::Image(image) => Source::Image(image, placed.frame),
                    Pixels::Plate(plate) => Source::Plate(plate, placed.frame),
                };
                let placement = Placement {
                    opacity: placed.opacity,
                    ..Placement::default()
                };
                layers.push(SceneLayer { source, placement });
            }
        }
        draft.check()?;
        let repaints = draft.repaints.into_iter().collect();
        Ok(Moment {
            version: morph.version(),
            slides: morph.slides(),
            viewport: self.viewport,
            layers,
            repaints,
        })
    }
}

struct Draft<'a> {
    stage: &'a mut Stage,
    fonts: &'a mut Fonts,
    cancelled: &'a mut dyn FnMut() -> bool,
    repaints: BTreeSet<Repaint>,
    part: usize,
    side: usize,
    /// Whether borders and painted pixels can differ at another moment.
    varies: bool,
    /// Whether the outline itself changes.
    bends: bool,
}

fn numbers(values: impl IntoIterator<Item = u64>) -> Vec<u8> {
    values.into_iter().flat_map(u64::to_le_bytes).collect()
}

/// The shape of a look and the size against which its outline is given.
fn outlined(look: &Look, drawing: &Drawing) -> (Shape, [f64; 2]) {
    match &look.body {
        Body::Path(outline) => (Shape::Path(outline.vector([UNIT; 2])), [UNIT; 2]),
        _ => (
            drawing.shape.clone(),
            [drawing.width_emu as f64, drawing.height_emu as f64],
        ),
    }
}

fn unit_box(cells: [u32; 2]) -> Affine {
    let [x, y] = cells.map(|n| 1. / f64::from(n));
    [[x, 0., 0.], [0., y, 0.]]
}

impl Draft<'_> {
    fn check(&mut self) -> Result<()> {
        if (self.cancelled)() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }

    /// Paints a piece only when something it depends on has changed.
    fn raster(
        &mut self,
        role: Role,
        key: Vec<u8>,
        slow: Option<(Option<ObjectId>, Slow)>,
        paint: impl FnOnce(&mut Self) -> Result<(Image, [i32; 2])>,
    ) -> Result<(Arc<Image>, [i32; 2])> {
        let slot = (self.part, self.side, role);
        let old = self.stage.rasters.get(&slot);
        let changed = old.is_some_and(|raster| raster.key != key);
        if let Some((object, reason)) = slow
            && (changed || self.varies)
        {
            self.repaints.insert(Repaint { object, reason });
        }
        if let Some(raster) = old.filter(|_| !changed) {
            return Ok((raster.image.clone(), raster.origin));
        }
        self.check()?;
        let (image, origin) = paint(self)?;
        let image = Arc::new(image);
        let raster = Raster {
            key,
            image: image.clone(),
            origin,
        };
        self.stage.rasters.insert(slot, raster);
        Ok((image, origin))
    }

    fn painted(image: Arc<Image>, [left, top]: [i32; 2]) -> Mark {
        let [left, top] = [left, top].map(f64::from);
        let [width, height] = image.size().map(f64::from);
        Mark::Layer {
            picture: Pixels::Image(image),
            frame: plain([left, top, left + width, top + height]),
            window: None,
            opacity: 1.,
            join: Join::Over,
        }
    }

    fn picture(&mut self, look: &Look, picture: &Picture, cells: [u32; 2]) -> Result<Mark> {
        let address = picture.data.bytes().as_ptr() as usize;
        let decoded = match self.stage.pictures.get(&address) {
            Some(decoded) => decoded.clone(),
            None => {
                self.check()?;
                let decoded = picture_layer(picture, self.fonts)?.map(Arc::new);
                self.stage.pictures.insert(address, decoded.clone());
                decoded
            }
        };
        if let Some(image) = decoded {
            return Ok(Mark::picture(image, picture.crop, cells));
        }
        let reason = if is_vector(picture)? {
            Slow::VectorPicture
        } else {
            Slow::LargePicture
        };
        let crop = picture.crop;
        let key = numbers(
            [crop.left(), crop.top(), crop.right(), crop.bottom()]
                .into_iter()
                .chain(cells)
                .map(u64::from),
        );
        let (image, origin) =
            self.raster(Role::Picture, key, Some((look.owner, reason)), |draft| {
                Ok((paint_picture(picture, cells, draft.fonts)?, [0; 2]))
            })?;
        Ok(Self::painted(image, origin))
    }

    /// The fill and picture of a drawing in the pixels of its box.
    fn fill(
        &mut self,
        look: &Look,
        (drawing, style): &Drawn,
        cells: [u32; 2],
    ) -> Result<Vec<Mark>> {
        let mut marks = Vec::new();
        if let Some(fill) = &style.fill
            && !matches!(fill, Fill::Solid([.., 0]))
        {
            let grid = cells.map(f64::from);
            let size = [drawing.width_emu as f64, drawing.height_emu as f64];
            let (shape, unit) = outlined(look, drawing);
            marks.push(Mark::Figure {
                contour: Arc::new(Contour::shape(&shape, unit, grid, self.bends)?),
                place: unit_box(cells),
                ink: Paint::new(fill, size, grid)?,
            });
        }
        if let Body::Picture(picture) = &look.body {
            marks.push(self.picture(look, picture, cells)?);
        }
        Ok(marks)
    }

    fn border(
        &mut self,
        look: &Look,
        (drawing, style): &Drawn,
        cells: [u32; 2],
    ) -> Result<Option<Mark>> {
        let Some(Stroke { width_emu, rgba }) = style.stroke.filter(|s| s.rgba[3] > 0) else {
            return Ok(None);
        };
        let scale = (f64::from(cells[0]) / drawing.width_emu as f64)
            .min(f64::from(cells[1]) / drawing.height_emu as f64);
        let width = width_emu as f64 * scale;
        let (shape, unit) = outlined(look, drawing);
        let grid = cells.map(f64::from);
        if let Some(contour) = Contour::stroke(&shape, unit, grid, width, self.varies)? {
            return Ok(Some(Mark::Figure {
                contour: Arc::new(contour),
                place: [[1., 0., 0.], [0., 1., 0.]],
                ink: Paint::Solid(rgba),
            }));
        }
        let mut key = numbers([
            u64::from(cells[0]),
            u64::from(cells[1]),
            width.to_bits(),
            u32::from_le_bytes(rgba).into(),
        ]);
        key.extend_from_slice(Contour::shape(&shape, unit, grid, true)?.digest());
        if let Body::Line(points) = &look.body {
            key.extend(numbers(points.as_flattened().iter().map(|v| v.to_bits())));
        }
        let slow = Some((look.owner, Slow::ThinBorder));
        let (image, origin) = self.raster(Role::Border, key, slow, |_| {
            Ok(paint_border(&shape, unit, grid, width, rgba)?)
        })?;
        Ok(Some(Self::painted(image, origin)))
    }

    /// The shadow that a finished body casts, below it.
    fn shadow(
        &mut self,
        look: &Look,
        marks: &[Mark],
        shadow: Shadow,
        grid: &Grid,
        opacity: f64,
    ) -> Result<Option<Placed>> {
        let viewport = self.stage.viewport;
        let step = [0, 1].map(|i| grid.size[i] / f64::from(grid.cells[i]));
        let radius = step.map(|n| (shadow.blur_emu as f64 / n).ceil() as u32);
        let offset: [f64; 2] = std::array::from_fn(|i| {
            let value = shadow.offset_emu[i] as f64;
            if look.size[i] < 0. { -value } else { value }
        });
        let [x, y] = radius.map(f64::from);
        let [left, top, right, bottom] = grid.window(offset, viewport)?;
        let limit = [left - x, top - y, right + x, bottom + y];
        let Some(body) = sheet(marks.to_vec(), limit)? else {
            return Ok(None);
        };
        let grown = |plate: Arc<Plate>, axis: usize, tint| -> Result<Arc<Plate>> {
            let (mut origin, mut size) = (plate.origin(), plate.size());
            let by = radius[axis];
            origin[axis] = origin[axis].checked_sub_unsigned(by).ok_or(Error::Limit)?;
            size[axis] = by
                .checked_mul(2)
                .and_then(|n| n.checked_add(size[axis]))
                .ok_or(Error::Limit)?;
            let blur = Mark::Blur {
                plate,
                radius: by,
                vertical: axis == 1,
                tint,
            };
            Ok(Arc::new(Plate::new(origin, size, vec![blur])?))
        };
        let plate = grown(grown(body, 0, None)?, 1, Some(shadow.rgba))?;
        let [left, top] = plate.origin().map(f64::from);
        let [width, height] = plate.size().map(f64::from);
        let frame = grid.frame([left, top, left + width, top + height], offset, viewport)?;
        let pixels = if radius.iter().any(|&n| n > MAX_BLUR) {
            let slow = Some((look.owner, Slow::WideShadow));
            let key = plate.digest().to_vec();
            let (image, _) = self.raster(Role::Shadow, key, slow, |_| {
                Ok((plate.rasterize()?, [0; 2]))
            })?;
            Pixels::Image(image)
        } else {
            Pixels::Plate(plate)
        };
        Ok(Some(Placed {
            pixels,
            frame,
            opacity,
        }))
    }

    /// Everything but text, like `Painter::solid`.
    fn solid(&mut self, look: &Look) -> Result<Vec<Placed>> {
        let item = if let Body::Line(points) = &look.body {
            Some(connector(look, points))
        } else {
            let corner = std::array::from_fn(|i| look.center[i] - look.size[i].abs() / 2.);
            drawing(look, corner, look.size, 1.)
        };
        let opacity = (look.opacity * 255.).round() / 255.;
        let Some(item) = item.filter(|_| opacity > 0.) else {
            return Ok(Vec::new());
        };
        let viewport = self.stage.viewport;
        let (body, style) = &item;
        let size = [body.width_emu as f64, body.height_emu as f64];
        let grid = Grid {
            center: [
                body.left_emu as f64 + size[0] / 2.,
                body.top_emu as f64 + size[1] / 2.,
            ],
            size,
            cells: viewport.texels(size)?,
            turn: Rotation::new(look.angle.round().rem_euclid(TURN) as i32),
        };
        let mut marks = self.fill(look, &item, grid.cells)?;
        marks.extend(self.border(look, &item, grid.cells)?);
        if style.clip.is_some()
            && let Some(clip) = &look.clip
        {
            marks.push(self.clip(clip, grid.cells)?);
        }
        flip(&mut marks, look, grid.cells);
        let mut placed = Vec::new();
        if let Some(shadow) = look.shadow.filter(|s| s.rgba[3] > 0) {
            placed.extend(self.shadow(look, &marks, shadow, &grid, opacity)?);
        }
        placed.extend(self.sheet(marks, &grid, None, opacity)?);
        Ok(placed)
    }

    fn clip(&self, clip: &Outline, cells: [u32; 2]) -> Result<Mark> {
        let shape = Shape::Path(clip.vector([UNIT; 2]));
        let grid = cells.map(f64::from);
        Ok(Mark::Clip {
            contour: Arc::new(Contour::shape(&shape, [UNIT; 2], grid, self.bends)?),
            place: unit_box(cells),
        })
    }

    fn sheet(
        &self,
        marks: Vec<Mark>,
        grid: &Grid,
        limit: Option<Area>,
        opacity: f64,
    ) -> Result<Option<Placed>> {
        let viewport = self.stage.viewport;
        let mut window = grid.window([0.; 2], viewport)?;
        if let Some([left, top, right, bottom]) = limit {
            window = [
                window[0].max(left),
                window[1].max(top),
                window[2].min(right),
                window[3].min(bottom),
            ];
        }
        let Some(plate) = sheet(marks, window)? else {
            return Ok(None);
        };
        let [left, top] = plate.origin().map(f64::from);
        let [width, height] = plate.size().map(f64::from);
        let area = [left, top, left + width, top + height];
        Ok(Some(Placed {
            frame: grid.frame(area, [0.; 2], viewport)?,
            pixels: Pixels::Plate(plate),
            opacity,
        }))
    }

    fn grid(&self, look: &Look) -> Result<Option<Grid>> {
        let size = look.size.map(f64::abs);
        if size[0] < 1. || size[1] < 1. || look.opacity <= 0. {
            return Ok(None);
        }
        Ok(Some(Grid {
            center: look.center,
            size,
            cells: self.stage.viewport.texels(size)?,
            turn: Rotation::new(look.angle.round().rem_euclid(TURN) as i32),
        }))
    }

    fn glyphs<'r>(
        &mut self,
        look: &Look,
        cells: [u32; 2],
        runs: impl Iterator<Item = Glyphs<'r>>,
    ) -> Result<Vec<Mark>> {
        let scale: [f64; 2] = std::array::from_fn(|i| f64::from(cells[i]) / look.content[i]);
        let mut marks = Vec::new();
        for (run, [x, y], ratio, angle, [r, g, b]) in runs {
            marks.extend(self.stage.letters.line(
                self.fonts,
                &run.line,
                DevicePoint {
                    x: x * scale[0],
                    y: y * scale[1],
                },
                scale.map(|n| n * ratio),
                angle.round().rem_euclid(TURN) as i32,
                [r, g, b, 255],
            )?);
        }
        Ok(marks)
    }

    /// Fill, text and border in the order of `Painter::boxed`.
    fn boxed(&mut self, look: &Look, grid: &Grid, text: Vec<Mark>) -> Result<Vec<Placed>> {
        let mut placed = if look.shadow.is_some() {
            self.solid(look)?
        } else {
            Vec::new()
        };
        let area = grid.cells.map(|n| f64::from(n) * PX as f64);
        let factor = (area[0] / look.content[0]).min(area[1] / look.content[1]);
        let mut marks = Vec::new();
        let item = drawing(look, [0.; 2], area, factor);
        if let Some(item) = &item {
            marks = self.fill(look, item, grid.cells)?;
        }
        marks.extend(text);
        if let Some(item) = &item {
            marks.extend(self.border(look, item, grid.cells)?);
        }
        flip(&mut marks, look, grid.cells);
        let [width, height] = grid.cells.map(f64::from);
        let limit = Some([0., 0., width, height]);
        placed.extend(self.sheet(marks, grid, limit, look.opacity)?);
        Ok(placed)
    }

    fn finished(&self, look: &Look, grid: &Grid, image: Arc<Image>) -> Result<Vec<Placed>> {
        let [width, height] = grid.cells.map(f64::from);
        let [mut left, mut top, mut right, mut bottom] = [0., 0., width, height];
        if look.size[0] < 0. {
            (left, right) = (right, left);
        }
        if look.size[1] < 0. {
            (top, bottom) = (bottom, top);
        }
        let area = [left, top, right, bottom];
        Ok(vec![Placed {
            frame: grid.frame(area, [0.; 2], self.stage.viewport)?,
            pixels: Pixels::Image(image),
            opacity: look.opacity,
        }])
    }

    fn look(&mut self, look: &Look) -> Result<Vec<Placed>> {
        if look.text.runs.is_empty() && !matches!(look.body, Body::Chart(_) | Body::Table(_)) {
            return self.solid(look);
        }
        let Some(grid) = self.grid(look)? else {
            return Ok(Vec::new());
        };
        match &look.body {
            Body::Table(id) => {
                let image = self.stage.tables.get(id).ok_or(Error::MissingImage(*id))?;
                self.finished(look, &grid, image.clone())
            }
            Body::Chart(id) => {
                let morph = self.stage.morph.clone();
                let layout = morph.charts.get(id).ok_or(Error::UnsupportedObject(*id))?;
                let [width, height] = grid.cells;
                let key = numbers([width.into(), height.into()]);
                let (image, _) = self.raster(Role::Chart, key, None, |draft| {
                    let page = layout.paint_until(width, height, || draft.check())?;
                    let size = [page.width, page.height];
                    Ok((Image::owned(size, Alpha::Straight, page.rgba)?, [0; 2]))
                })?;
                self.finished(look, &grid, image)
            }
            _ => {
                let source = Arc::clone(&look.text);
                let runs = source.runs.iter().map(|r| (r, r.at, 1., r.angle, r.rgb));
                let text = self.glyphs(look, grid.cells, runs)?;
                self.boxed(look, &grid, text)
            }
        }
    }

    fn morph(&mut self, pair: &Pair, t: f64) -> Result<Vec<Placed>> {
        let look = pair.mix(t);
        if pair.from.text.runs.is_empty() && pair.to.text.runs.is_empty() {
            return self.solid(&look);
        }
        let Some(grid) = self.grid(&look)? else {
            return Ok(Vec::new());
        };
        let [width, height] = grid.cells.map(f64::from);
        let texts = texts(pair, &look, t);
        let mut sides = Vec::new();
        for (runs, weight) in texts.fading.into_iter().zip([1. - t, t]) {
            let marks = self.glyphs(&look, grid.cells, runs.into_iter())?;
            if weight > 0.
                && let Some(plate) = sheet(marks, [0., 0., width, height])?
            {
                sides.push((plate, weight));
            }
        }
        let faded = match sides.as_slice() {
            [(plate, weight)] => Some(layer(plate.clone(), *weight, Join::Over)),
            _ => {
                let marks = sides
                    .into_iter()
                    .map(|(plate, weight)| layer(plate, weight, Join::Add));
                sheet(marks.collect(), [0., 0., width, height])?
                    .map(|plate| layer(plate, 1., Join::Over))
            }
        };
        let moved = self.glyphs(&look, grid.cells, texts.moved.into_iter())?;
        self.boxed(&look, &grid, faded.into_iter().chain(moved).collect())
    }

    /// A finished object that stays where it is for the whole morph.
    fn original(&mut self, id: ObjectId, side: usize) -> Result<Vec<Placed>> {
        if !self.stage.originals.contains_key(&(id, side)) {
            let morph = self.stage.morph.clone();
            let viewport = self.stage.viewport;
            let images = BTreeMap::new();
            let mut painter =
                Painter::new(&morph, self.fonts, viewport, &images, &mut *self.cancelled);
            let mut pixels = painter.blank()?;
            painter.original(id, side, &mut pixels)?;
            let width = viewport.width() as usize;
            let used = |(index, _): (usize, &[u8; 4])| {
                let (x, y) = ((index % width) as f64, (index / width) as f64);
                [x, y, x + 1., y + 1.]
            };
            let area = pixels
                .iter()
                .enumerate()
                .filter(|(_, pixel)| pixel[3] > 0)
                .map(used)
                .reduce(union);
            let kept = area
                .map(|area| {
                    let [left, top, right, bottom] = area.map(|n| n as usize);
                    let rows = pixels.chunks_exact(width).take(bottom).skip(top);
                    let rgba = rows.flat_map(|row| row[left..right].as_flattened());
                    let size = [right - left, bottom - top].map(|n| n as u32);
                    let image = Image::owned(size, Alpha::Premultiplied, rgba.copied().collect())?;
                    Ok::<_, Error>((Arc::new(image), area))
                })
                .transpose()?;
            self.stage.originals.insert((id, side), kept);
        }
        let kept = self.stage.originals.get(&(id, side)).cloned().flatten();
        let placed = kept.map(|(image, area)| Placed {
            pixels: Pixels::Image(image),
            frame: plain(area),
            opacity: 1.,
        });
        Ok(placed.into_iter().collect())
    }

    fn ink(&mut self, ink: &Ink) -> Result<Vec<Placed>> {
        match ink {
            Ink::Look(look) => self.look(look),
            Ink::Original(id, side) => self.original(*id, *side),
        }
    }

    /// Draws several layers as one, on the pixels of the screen.
    fn group(&self, placed: Vec<Placed>, join: Join) -> Result<Option<Placed>> {
        let marks = placed.into_iter().map(|p| Mark::Layer {
            picture: p.pixels,
            frame: p.frame,
            window: None,
            opacity: p.opacity,
            join,
        });
        let viewport = self.stage.viewport;
        let screen = [viewport.width(), viewport.height()].map(f64::from);
        let plate = sheet(marks.collect(), [0., 0., screen[0], screen[1]])?;
        Ok(plate.map(|plate| {
            let [left, top] = plate.origin().map(f64::from);
            let [width, height] = plate.size().map(f64::from);
            Placed {
                pixels: Pixels::Plate(plate),
                frame: plain([left, top, left + width, top + height]),
                opacity: 1.,
            }
        }))
    }

    fn faded(&self, mut placed: Vec<Placed>, weight: f64) -> Result<Option<Placed>> {
        let single = if placed.len() > 1 {
            self.group(placed, Join::Over)?
        } else {
            placed.pop()
        };
        Ok(single.map(|placed| Placed {
            opacity: placed.opacity * weight,
            ..placed
        }))
    }

    fn part(&mut self, part: &Part, t: f64) -> Result<Vec<Placed>> {
        self.check()?;
        self.side = 0;
        (self.varies, self.bends) = match part {
            Part::Morph(pair) => (pair.varies(), pair.bends()),
            Part::Blend {
                from: Ink::Look(a),
                to: Ink::Look(b),
            } => (a.size != b.size, false),
            _ => (false, false),
        };
        match part {
            Part::Still(ink) => self.ink(ink),
            Part::Morph(pair) => self.morph(pair, t),
            Part::Fade { ink, enter } => {
                let weight = if *enter { t } else { 1. - t };
                if weight == 0. {
                    return Ok(Vec::new());
                }
                let placed = self.ink(ink)?;
                Ok(self.faded(placed, weight)?.into_iter().collect())
            }
            Part::Blend { from, to } => {
                let mut sides = Vec::new();
                for (side, (ink, weight)) in [(from, 1. - t), (to, t)].into_iter().enumerate() {
                    if weight == 0. {
                        continue;
                    }
                    self.side = side;
                    let placed = match ink.between(from, to, t) {
                        Some(look) => self.look(&look)?,
                        None => self.ink(ink)?,
                    };
                    sides.extend(self.faded(placed, weight)?);
                }
                if sides.len() < 2 {
                    return Ok(sides);
                }
                Ok(self.group(sides, Join::Add)?.into_iter().collect())
            }
        }
    }
}

fn flip(marks: &mut [Mark], look: &Look, cells: [u32; 2]) {
    for axis in (0..2).filter(|&axis| look.size[axis] < 0.) {
        for mark in &mut *marks {
            mark.mirror(axis, f64::from(cells[axis]));
        }
    }
}
