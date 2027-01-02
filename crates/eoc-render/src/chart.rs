//! Chart geometry, hit testing and CPU painting from one immutable calculation snapshot.

mod axes;
mod buttons;
mod depth;
mod disc;
mod errors;
mod extended;
mod fit;
mod ink;
mod paint;
mod part;
mod series;
mod solid;
mod table;
#[cfg(test)]
mod tests;
mod text;
mod trend;

use crate::{EMU_PER_LOGICAL_PX, ImagePage, Part, Point, Rect, RenderError, image, styled_ranges};
use eoc_model::format::{DateSystem, Locale};
use eoc_model::memory::{Category, claim};
use eoc_model::{
    Chart, ChartData, ChartKind, ChartTheme, ModelError, Object, ObjectId, SlideFonts, Snapshot,
    TextFormat, Theme,
};
use eoc_text::{FontIssue, Fonts, LayoutError, TextStyle};
pub use paint::{Mark, Shape, arc_segments};
use std::mem::size_of;
use tiny_skia::{Color, Pixmap, Transform};

pub use axes::ChartAxes;
pub use buttons::ChartButton;
pub use extended::extended_layout;
pub use ink::Gradient;
pub use text::{ChartLabel, LabelKind};

type Result<T> = std::result::Result<T, RenderError>;

/// Field buttons of pivot charts look different on the screen and on paper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChartForm {
    Screen,
    Print,
}

/// Series and point indices are zero-based source indices, including gaps in the source range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChartHit {
    pub series: usize,
    pub point: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChartPoint {
    pub series: usize,
    pub point: usize,
    pub kind: ChartKind,
    /// Device-pixel position inside the mark, including the middle of a column or sector.
    pub position: Point,
    /// Value coordinate on a Cartesian chart or the interior position on a sector.
    pub anchor: Point,
    pub rgba: [u8; 4],
}

#[derive(Debug)]
pub struct ChartLayout {
    width: u32,
    height: u32,
    data: ChartData,
    plot: Rect,
    axes: [Option<ChartAxes>; 2],
    points: Vec<ChartPoint>,
    labels: Vec<ChartLabel>,
    marks: Vec<Mark>,
    /// Legend keys come first and stay with the frame.
    frame_marks: usize,
    white: bool,
    complete: bool,
    buttons: Vec<(Rect, ChartButton)>,
    layout_bytes: usize,
}

impl ChartLayout {
    /// Whether the chart stands on white. A stored area fill is a mark instead.
    pub fn white(&self) -> bool {
        self.white
    }

    /// False when field buttons are missing because their pivot table is not known.
    pub fn complete(&self) -> bool {
        self.complete
    }

    pub fn data(&self) -> &ChartData {
        &self.data
    }

    /// Like all chart coordinates, this rectangle is in the output image's pixels.
    pub fn plot(&self) -> Rect {
        self.plot
    }

    pub fn axes(&self, secondary: bool) -> Option<ChartAxes> {
        self.axes[usize::from(secondary)]
    }

    pub fn points(&self) -> &[ChartPoint] {
        &self.points
    }

    pub fn labels(&self) -> &[ChartLabel] {
        &self.labels
    }

    /// Vector primitives in paint order, before labels and after the white background.
    pub fn marks(&self) -> &[Mark] {
        &self.marks
    }

    /// Layout budget consumed, including glyph outlines and intermediate geometry.
    pub fn layout_bytes(&self) -> usize {
        self.layout_bytes
    }

    pub fn font_issues(&self) -> impl Iterator<Item = (&ChartLabel, &FontIssue)> {
        self.labels
            .iter()
            .flat_map(|label| label.issues.iter().map(move |issue| (label, issue)))
    }

    /// The button of a pivot chart under a point of the chart.
    pub fn button_at(&self, x: f64, y: f64) -> Option<ChartButton> {
        let mut buttons = self.buttons.iter().rev();
        let found = buttons.find(|(area, _)| area.contains(Point { x, y }))?;
        Some(found.1)
    }

    pub fn hit_test(&self, x: f64, y: f64) -> Option<ChartHit> {
        if !(0.0..f64::from(self.width)).contains(&x) || !(0.0..f64::from(self.height)).contains(&y)
        {
            return None;
        }
        let at = Point { x, y };
        for label in self.labels.iter().rev() {
            if let LabelKind::Legend(hit) | LabelKind::Data(hit) = label.kind
                && label.bounds.contains(at)
            {
                return Some(hit);
            }
        }
        self.marks
            .iter()
            .rev()
            .find_map(|mark| mark.hit.filter(|_| mark.shape.contains(at)))
    }

    pub fn paint(&self) -> Result<ImagePage> {
        self.paint_until(self.width, self.height, || Ok(()))
    }

    /// Scale the original vector layout to a device surface without reshaping the text.
    pub fn paint_until<E: From<RenderError>>(
        &self,
        width: u32,
        height: u32,
        checkpoint: impl FnMut() -> std::result::Result<(), E>,
    ) -> std::result::Result<ImagePage, E> {
        self.paint_selected(Part::Object, width, height, checkpoint)
    }

    fn paint_selected<E: From<RenderError>>(
        &self,
        part: Part,
        width: u32,
        height: u32,
        mut checkpoint: impl FnMut() -> std::result::Result<(), E>,
    ) -> std::result::Result<ImagePage, E> {
        checkpoint()?;
        let bytes = image::pixel_bytes(width, height).map_err(|_| RenderError::ResourceLimit)?;
        claim(Category::Tiles, bytes as u64).map_err(RenderError::Memory)?;
        let mut canvas = Pixmap::new(width, height).ok_or(RenderError::ResourceLimit)?;
        let scale = Transform::from_scale(
            width as f32 / self.width as f32,
            height as f32 / self.height as f32,
        );
        if self.white && matches!(part, Part::Object | Part::ChartFrame) {
            canvas.fill(Color::WHITE);
        }
        for (index, mark) in self.marks.iter().enumerate() {
            if index.is_multiple_of(64) {
                checkpoint()?;
            }
            if self.paints_mark(part, index) {
                mark.draw(&mut canvas, scale)?;
            }
        }
        for label in &self.labels {
            checkpoint()?;
            if self.paints_label(part, label.kind) {
                label.draw(&mut canvas, scale);
            }
        }
        checkpoint()?;
        Ok(ImagePage {
            width,
            height,
            rgba: crate::graphic::straight(canvas),
        })
    }
}

struct Builder<'a> {
    chart: &'a Chart,
    data: &'a ChartData,
    fonts: &'a mut Fonts,
    style: TextStyle,
    color: [u8; 4],
    theme: Option<&'a Theme>,
    scripts: Option<&'a SlideFonts>,
    locale: Locale,
    system: DateSystem,
    em: f64,
    whole: Rect,
    /// What titles, legend and buttons have left over, without any distance.
    free: Rect,
    /// The place of every series in the automatic colors.
    colors: Vec<u32>,
    plot: Rect,
    fields: [Option<axes::Field>; 2],
    axes: [Option<ChartAxes>; 2],
    /// What lies behind the plot area of a chart with depth.
    depth: Option<depth::Depth>,
    grid: Option<table::Grid>,
    points: Vec<ChartPoint>,
    labels: Vec<ChartLabel>,
    marks: Vec<Mark>,
    buttons: Vec<(Rect, ChartButton)>,
    form: ChartForm,
    remaining: usize,
}

/// Points from the frame to titles and legend, and around the plot area. Excel 16.0.20625.
const EDGE: f64 = 6.;
const AROUND: f64 = 11.;

impl Builder<'_> {
    /// One point in pixels of the image. Small charts shrink all distances with their text.
    fn pt(&self) -> f64 {
        let usual = self.style.size_emu as f64 / EMU_PER_LOGICAL_PX as f64;
        ink::PX_PER_PT * (self.em / usual).min(1.)
    }

    fn frame_plot(&mut self) {
        let space = AROUND * self.pt();
        self.plot = Rect {
            left: self.free.left + space,
            top: self.free.top + space,
            right: self.free.right - space,
            bottom: self.free.bottom - space,
        };
    }

    fn reserve(&mut self, bytes: usize) -> Result<()> {
        self.remaining = self
            .remaining
            .checked_sub(bytes)
            .ok_or(RenderError::ResourceLimit)?;
        Ok(())
    }

    fn mark(&mut self, shape: Shape, rgba: [u8; 4], hit: Option<ChartHit>) -> Result<()> {
        self.filled(shape, rgba, None, hit, hit.and_then(|hit| hit.point))
    }

    fn filled(
        &mut self,
        shape: Shape,
        rgba: [u8; 4],
        gradient: Option<Gradient>,
        hit: Option<ChartHit>,
        step: Option<usize>,
    ) -> Result<()> {
        let points = match &shape {
            Shape::Polygon(points) | Shape::Stroke { points, .. } => points.len(),
            _ => 0,
        };
        self.reserve(size_of::<Mark>() + points * size_of::<Point>())?;
        self.marks.push(Mark {
            shape,
            rgba,
            gradient,
            hit,
            step,
        });
        Ok(())
    }

    fn stroke(
        &mut self,
        points: Vec<Point>,
        closed: bool,
        pen: &ink::Pen,
        hit: Option<ChartHit>,
        step: Option<usize>,
    ) -> Result<()> {
        let shape = Shape::Stroke {
            points,
            closed,
            width: pen.width,
            dash: pen.dash.clone(),
        };
        self.filled(shape, pen.rgba, None, hit, step)
    }

    /// A line or area between two points appears with the later one.
    fn segment(&mut self, shape: Shape, rgba: [u8; 4], series: usize, step: usize) -> Result<()> {
        let hit = Some(ChartHit {
            series,
            point: None,
        });
        self.filled(shape, rgba, None, hit, Some(step))
    }
}

/// Text without a stored color.
const INK: [u8; 4] = [36, 48, 64, 255];

fn circular(kind: ChartKind) -> bool {
    matches!(kind, ChartKind::Pie | ChartKind::Doughnut)
}

fn palette(index: usize) -> [u8; 4] {
    const COLORS: [[u8; 3]; 10] = [
        [41, 101, 188],
        [216, 100, 42],
        [14, 143, 131],
        [135, 82, 178],
        [188, 65, 104],
        [47, 143, 201],
        [183, 136, 25],
        [76, 121, 77],
        [91, 78, 132],
        [83, 111, 139],
    ];
    let [r, g, b] = COLORS[index % COLORS.len()];
    [r, g, b, 255]
}

fn invalid() -> RenderError {
    ModelError::InvalidChart.into()
}

/// The chart as it is printed.
pub fn layout(
    snapshot: &Snapshot,
    id: ObjectId,
    fonts: &mut Fonts,
    style: &TextStyle,
    width: u32,
    height: u32,
) -> Result<ChartLayout> {
    layout_as(
        ChartForm::Print,
        snapshot,
        id,
        fonts,
        style,
        [width, height],
    )
}

pub fn layout_as(
    form: ChartForm,
    snapshot: &Snapshot,
    id: ObjectId,
    fonts: &mut Fonts,
    style: &TextStyle,
    size: [u32; 2],
) -> Result<ChartLayout> {
    let model = snapshot.model();
    let Object::Chart(chart) = model.object(id)? else {
        return Err(RenderError::UnsupportedObject(id));
    };
    let mut style = style.clone();
    let mut color = INK;
    let mut own_face = false;
    if let Some(style_id) = model.object_style(id)? {
        let format = model.resolve_style(style_id)?;
        own_face = format.font_family.is_some();
        if let Some([r, g, b]) = format.color_rgb {
            color = [r, g, b, 255];
        }
        if let Some(range) = styled_ranges(
            &style,
            vec![TextFormat {
                bytes: 0..1,
                format,
            }],
        )
        .pop()
        {
            style = range.style;
        }
    }
    let round = chart.series.first().is_some_and(|s| circular(s.kind));
    if chart.series.iter().any(|s| circular(s.kind) != round) {
        return Err(RenderError::UnsupportedObject(id));
    }
    let theme = model.chart_theme(id)?;
    let scripts = match model.slide_of(id)? {
        Some(slide) => model.effective_slide_fonts(slide)?,
        None => None,
    };
    let source = Source {
        form,
        chart,
        theme: theme.as_ref(),
        scripts,
        color,
        own_face,
        object: Some(id),
    };
    arrange(source, snapshot, fonts, style, size)
}

/// A chart above a worksheet, which is no object of its own. Its cells come from the snapshot.
pub fn layout_drawing(
    form: ChartForm,
    snapshot: &Snapshot,
    (chart, theme): (&Chart, Option<&ChartTheme>),
    fonts: &mut Fonts,
    style: &TextStyle,
    size: [u32; 2],
) -> Result<ChartLayout> {
    let source = Source {
        form,
        chart,
        theme: theme.map(|t| &t.theme).or(snapshot.model().theme()),
        scripts: theme.map(|t| &t.scripts),
        color: INK,
        own_face: false,
        object: None,
    };
    arrange(source, snapshot, fonts, style.clone(), size)
}

struct Source<'a> {
    form: ChartForm,
    chart: &'a Chart,
    theme: Option<&'a Theme>,
    scripts: Option<&'a SlideFonts>,
    color: [u8; 4],
    /// The style of the object names a font.
    own_face: bool,
    /// None for a chart above a worksheet.
    object: Option<ObjectId>,
}

fn arrange(
    source: Source<'_>,
    snapshot: &Snapshot,
    fonts: &mut Fonts,
    mut style: TextStyle,
    [width, height]: [u32; 2],
) -> Result<ChartLayout> {
    let Source {
        form,
        chart,
        theme,
        scripts,
        color,
        own_face,
        object,
    } = source;
    // Text that names no font takes the one for the body of the theme. Without it a font for
    // another script would come first and draw Latin letters too.
    let body = theme
        .map(|theme| &theme.minor)
        .filter(|name| !name.is_empty());
    if let Some(name) = body.filter(|_| !own_face) {
        style.families.retain(|family| family != name);
        style.families.insert(0, name.clone());
    }
    if width == 0 || height == 0 {
        return Err(RenderError::InvalidGeometry);
    }
    image::pixel_bytes(width, height).map_err(|_| RenderError::ResourceLimit)?;
    chart.validate()?;
    let data = match object {
        Some(id) => snapshot.chart_data(id)?,
        None => snapshot.chart_points(chart)?,
    };
    if !(1..=i64::from(i32::MAX)).contains(&style.size_emu) {
        return Err(LayoutError::InvalidMetric.into());
    }
    let round = circular(chart.series.first().ok_or_else(invalid)?.kind);
    if chart.series.iter().any(|s| circular(s.kind) != round) {
        return Err(invalid());
    }
    let w = f64::from(width);
    let h = f64::from(height);
    let em = (style.size_emu as f64 / EMU_PER_LOGICAL_PX as f64)
        .min(w / 19.)
        .min(h / 13.);
    let whole = Rect {
        left: 0.,
        top: 0.,
        right: w,
        bottom: h,
    };
    let locale = chart.look.language.as_deref();
    let mut builder = Builder {
        theme,
        scripts,
        locale: locale
            .map_or(Ok(Locale::EnUs), Locale::from_tag)
            .unwrap_or(Locale::EnUs),
        system: if chart.look.dates_1904 {
            DateSystem::Excel1904
        } else {
            DateSystem::Excel1900
        },
        fields: [None, None],
        whole,
        colors: chart.color_indices(),
        chart,
        data: &data,
        fonts,
        style,
        color,
        em,
        free: whole,
        plot: whole,
        axes: [None; 2],
        depth: None,
        grid: None,
        points: Vec::new(),
        labels: Vec::new(),
        marks: Vec::new(),
        buttons: Vec::new(),
        form,
        remaining: image::MAX_PIXEL_BYTES,
    };
    let radius = if chart.look.rounded { em * 0.7 } else { 0. };
    let framed = chart.look.area.line.is_some();
    builder.panel(whole, &chart.look.area, if framed { radius } else { 0. })?;
    let known = buttons::Buttons::new(snapshot.model(), chart);
    let complete = known.is_some();
    let fields = known.unwrap_or_default();
    builder.edge_buttons(&fields)?;
    builder.heading_and_legend(round, &fields.columns)?;
    builder.frame_plot();
    let frame_marks = builder.marks.len();
    if round {
        builder.sectors()?;
    } else if chart.series.iter().any(|s| s.kind.is_radar()) {
        builder.web()?;
    } else {
        builder.cartesian()?;
    }
    let Builder {
        plot,
        axes,
        points,
        labels,
        marks,
        buttons,
        remaining,
        ..
    } = builder;
    Ok(ChartLayout {
        width,
        height,
        data,
        plot,
        axes,
        points,
        labels,
        marks,
        frame_marks,
        white: chart.look.area.fill.is_none(),
        complete,
        buttons,
        layout_bytes: image::MAX_PIXEL_BYTES - remaining,
    })
}
