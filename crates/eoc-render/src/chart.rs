//! Chart geometry, hit testing and CPU painting from one immutable calculation snapshot.

mod axes;
mod ink;
mod paint;
mod part;
mod series;
#[cfg(test)]
mod tests;
mod text;
mod trend;

use crate::{EMU_PER_LOGICAL_PX, ImagePage, Part, Point, Rect, RenderError, image, styled_ranges};
use eoc_model::format::{DateSystem, Locale};
use eoc_model::memory::{Category, claim};
use eoc_model::{
    Chart, ChartData, ChartKind, ModelError, Object, ObjectId, Snapshot, TextFormat, Theme,
};
use eoc_text::{FontIssue, Fonts, LayoutError, TextStyle};
pub use paint::{Mark, Shape, arc_segments};
use std::mem::size_of;
use tiny_skia::{Color, Pixmap, Transform};

pub use axes::ChartAxes;
pub use ink::Gradient;
pub use text::{ChartLabel, LabelKind};

type Result<T> = std::result::Result<T, RenderError>;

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
    layout_bytes: usize,
}

impl ChartLayout {
    /// Whether the chart stands on white. A stored area fill is a mark instead.
    pub fn white(&self) -> bool {
        self.white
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
    locale: Locale,
    system: DateSystem,
    em: f64,
    whole: Rect,
    /// The place of every series in the automatic colors.
    colors: Vec<u32>,
    plot: Rect,
    fields: [Option<axes::Field>; 2],
    axes: [Option<ChartAxes>; 2],
    points: Vec<ChartPoint>,
    labels: Vec<ChartLabel>,
    marks: Vec<Mark>,
    remaining: usize,
}

impl Builder<'_> {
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

pub fn layout(
    snapshot: &Snapshot,
    id: ObjectId,
    fonts: &mut Fonts,
    style: &TextStyle,
    width: u32,
    height: u32,
) -> Result<ChartLayout> {
    if width == 0 || height == 0 {
        return Err(RenderError::InvalidGeometry);
    }
    image::pixel_bytes(width, height).map_err(|_| RenderError::ResourceLimit)?;
    let model = snapshot.model();
    let Object::Chart(chart) = model.object(id)? else {
        return Err(RenderError::UnsupportedObject(id));
    };
    chart.validate()?;
    let data = snapshot.chart_data(id)?;
    let mut style = style.clone();
    let mut color = [36, 48, 64, 255];
    if let Some(style_id) = model.object_style(id)? {
        let format = model.resolve_style(style_id)?;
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
    if !(1..=i64::from(i32::MAX)).contains(&style.size_emu) {
        return Err(LayoutError::InvalidMetric.into());
    }
    let round = circular(chart.series.first().ok_or_else(invalid)?.kind);
    if chart.series.iter().any(|s| circular(s.kind) != round) {
        return Err(RenderError::UnsupportedObject(id));
    }
    let w = f64::from(width);
    let h = f64::from(height);
    let em = (style.size_emu as f64 / EMU_PER_LOGICAL_PX as f64)
        .min(w / 19.)
        .min(h / 13.);
    let margin = em * 0.85;
    let theme = model.chart_theme(id)?;
    let whole = Rect {
        left: 0.,
        top: 0.,
        right: w,
        bottom: h,
    };
    let locale = chart.look.language.as_deref();
    let mut builder = Builder {
        theme: theme.as_ref(),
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
        plot: Rect {
            left: margin,
            top: margin,
            right: w - margin,
            bottom: h - margin,
        },
        axes: [None; 2],
        points: Vec::new(),
        labels: Vec::new(),
        marks: Vec::new(),
        remaining: image::MAX_PIXEL_BYTES,
    };
    let radius = if chart.look.rounded { em * 0.7 } else { 0. };
    let framed = chart.look.area.line.is_some();
    builder.panel(whole, &chart.look.area, if framed { radius } else { 0. })?;
    builder.heading_and_legend(round)?;
    let frame_marks = builder.marks.len();
    if round {
        builder.sectors()?;
    } else {
        builder.cartesian()?;
    }
    let Builder {
        plot,
        axes,
        points,
        labels,
        marks,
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
        layout_bytes: image::MAX_PIXEL_BYTES - remaining,
    })
}
