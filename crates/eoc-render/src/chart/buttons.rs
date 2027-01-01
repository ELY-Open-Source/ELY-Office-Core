//! Field buttons of the chart of a pivot table, with the sizes and colors of Excel 16.0.20625.
use super::{Builder, ChartForm, Gradient, LabelKind, Point, Rect, Result, Shape, ink};
use crate::EMU_PER_LOGICAL_PX;
use eoc_model::{
    Chart, ChartColor, ChartFill, ChartKind, ChartLine, ChartShape, ChartText, ColorStop, Model,
    Object, PivotAxis, PivotField,
};

// Points from the edges of the chart and sizes in points.
const HEIGHT: f64 = 13.78;
const EDGE: f64 = 6.;
const ROW: f64 = HEIGHT + EDGE;
/// Space behind the text, which holds the arrow of a list on the screen.
const LIST: f64 = 13.;
const PLAIN: f64 = 2.25;
/// The buttons that open and close groups, and their distance from the right edge.
const SIGN: f64 = 11.5;
const SIGN_EDGE: f64 = 9.;
/// Buttons on the screen have no frame but a gap.
const GAP: f64 = 0.5;
const SHADES: [[u8; 4]; 2] = [[223, 223, 223, 255], [192, 192, 192, 255]];
const ARROW: [u8; 4] = [50, 50, 50, 255];
const MARK: [u8; 4] = [124, 124, 124, 255];

/// What a click on a button of a pivot chart is about.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChartButton {
    /// The list of a field, by its place on the axis.
    Field { axis: PivotAxis, position: usize },
    /// Open all groups.
    Open,
    /// Close all groups.
    Close,
}

/// The text of a button. A field has a list to choose from.
pub(super) struct Name {
    text: String,
    button: Option<ChartButton>,
}

/// The names on the buttons of each part of the pivot table.
#[derive(Default)]
pub(super) struct Buttons {
    filters: Vec<Name>,
    values: Vec<Name>,
    rows: Vec<Name>,
    pub columns: Vec<Name>,
    /// Buttons that open and close groups.
    signs: bool,
}

impl Buttons {
    /// None when the chart asks for buttons whose pivot table is not known.
    pub fn new(model: &Model, chart: &Chart) -> Option<Self> {
        let Some(wanted) = chart.look.pivot_buttons else {
            return Some(Self::default());
        };
        let cells = chart.series.first()?.values;
        let Ok(Object::Table(table)) = model.object(cells.table) else {
            return None;
        };
        let pivot = table.pivots().iter().find(|pivot| {
            let output = pivot.output;
            cells.first_row.wrapping_sub(output.first_row) < output.row_count
                && cells.first_column.wrapping_sub(output.first_column) < output.column_count
        })?;
        let layout = &pivot.layout;
        let names = |shown: bool, axis, fields: &[PivotField]| -> Option<Vec<Name>> {
            let fields = fields.iter().enumerate().filter(|_| shown);
            let name = |(position, field): (usize, &PivotField)| {
                Some(Name {
                    text: pivot.cache.fields().get(field.field as usize)?.clone(),
                    button: Some(ChartButton::Field { axis, position }),
                })
            };
            fields.map(name).collect()
        };
        let plain = |text: String| Name { text, button: None };
        let named = wanted.series && chart.legend.is_some();
        let mut columns = names(named, PivotAxis::Columns, &layout.columns)?;
        if named && layout.values.len() > 1 {
            columns.push(plain(layout.report.as_ref()?.values.clone()?));
        }
        let values = layout.values.iter().filter(|_| wanted.values);
        Some(Self {
            filters: names(wanted.filters, PivotAxis::Pages, &layout.pages)?,
            values: values.map(|value| plain(value.caption.clone())).collect(),
            rows: names(wanted.categories, PivotAxis::Rows, &layout.rows)?,
            columns,
            signs: wanted.groups && layout.rows.len() > 1,
        })
    }
}

impl Builder<'_> {
    /// One point in pixels of the image. Small charts shrink their buttons with their text.
    fn button_point(&self) -> f64 {
        let usual = self.style.size_emu as f64 / EMU_PER_LOGICAL_PX as f64;
        ink::PX_PER_PT * (self.em / usual).min(1.)
    }

    fn sideways(&self) -> bool {
        self.chart.series.iter().any(|s| s.kind == ChartKind::Bar)
    }

    fn button_font(&self) -> ink::Font {
        let round = self.chart.series.iter().any(|s| super::circular(s.kind));
        let mut font = self.font(&ChartText::default(), 0.);
        font.em = if round { 9. } else { 10. } * self.button_point();
        font.rgba = [0, 0, 0, 255];
        font.angle = None;
        font
    }

    fn text_width(&mut self, text: &str) -> Result<f64> {
        let font = self.button_font();
        Ok(self.measure(text, &font)?.0 * font.em)
    }

    fn button(&mut self, name: &Name, area: Rect, list: bool) -> Result<()> {
        let pt = self.button_point();
        match self.form {
            ChartForm::Screen => self.shaded(area)?,
            ChartForm::Print => {
                let solid = |rgb| Some(ChartFill::Solid(ChartColor::rgb(rgb)));
                let look = ChartShape {
                    fill: solid([255; 3]),
                    line: Some(ChartLine {
                        width_emu: Some(9_525),
                        fill: solid([217; 3]),
                        dash: None,
                    }),
                };
                self.panel(area, &look, 0.)?;
            }
        }
        if list && self.form == ChartForm::Screen {
            let (x, y) = (area.right - 4.75 * pt, area.center().y);
            let corner = |dx: f64, dy: f64| Point {
                x: x + dx * pt,
                y: y + dy * pt,
            };
            let arrow = [
                corner(-4.25, -1.25),
                corner(0., -1.25),
                corner(-2.125, 1.25),
            ];
            self.mark(Shape::Polygon(arrow.to_vec()), ARROW, None)?;
        }
        self.buttons
            .extend(name.button.map(|button| (area, button)));
        let font = self.button_font();
        let wide = self.text_width(&name.text)?.min(area.right - area.left);
        let center = Point {
            x: area.left + 0.5 * wide,
            y: area.center().y,
        };
        // The line of some fonts is higher than the button, and the text keeps its size.
        let slot = (wide.max(pt), 1.5 * (area.bottom - area.top));
        let kind = LabelKind::Field;
        self.label(kind, name.text.clone(), center, slot, &font, 0.)
    }

    fn shaded(&mut self, area: Rect) -> Result<()> {
        let area = Rect {
            right: area.right - GAP * self.button_point(),
            ..area
        };
        let x = area.center().x;
        let [light, dark] = SHADES;
        let gradient = Gradient {
            start: Point { x, y: area.top },
            end: Point { x, y: area.bottom },
            stops: [(0, light), (100_000, dark)]
                .map(|(offset, rgba)| ColorStop { offset, rgba })
                .to_vec(),
        };
        let corners = [
            (area.left, area.top),
            (area.right, area.top),
            (area.right, area.bottom),
            (area.left, area.bottom),
        ];
        let shape = Shape::Polygon(corners.map(|(x, y)| Point { x, y }).to_vec());
        self.filled(shape, light, Some(gradient), None, None)
    }

    /// Plus and minus, which Excel shows on the screen only.
    fn signs(&mut self) -> Result<()> {
        let pt = self.button_point();
        let Rect { right, bottom, .. } = self.whole;
        // They stand below the buttons of the rows, which a bar chart has at its left.
        let left = if self.sideways() {
            EDGE * pt
        } else {
            right - (SIGN_EDGE + 2. * (SIGN + GAP) - GAP) * pt
        };
        for (place, button) in [ChartButton::Open, ChartButton::Close]
            .into_iter()
            .enumerate()
        {
            let left = left + place as f64 * (SIGN + GAP) * pt;
            let area = Rect {
                left,
                right: left + (SIGN + GAP) * pt,
                top: bottom - ROW * pt,
                bottom: bottom - EDGE * pt,
            };
            self.shaded(area)?;
            let middle = Point {
                x: left + 0.5 * SIGN * pt,
                y: area.center().y,
            };
            let arm = 3.1 * pt;
            let ends = |dx: f64, dy: f64| {
                [-1., 1.].map(|sign| Point {
                    x: middle.x + sign * dx,
                    y: middle.y + sign * dy,
                })
            };
            let [a, b] = ends(arm, 0.);
            self.mark(Shape::Line(a, b, 1.25 * pt), MARK, None)?;
            if button == ChartButton::Open {
                let [a, b] = ends(0., arm);
                self.mark(Shape::Line(a, b, 1.25 * pt), MARK, None)?;
            }
            self.buttons.push((area, button));
        }
        Ok(())
    }

    fn button_row(&mut self, names: &[Name], left: f64, top: f64, list: bool) -> Result<()> {
        let pt = self.button_point();
        let space = if list { LIST } else { PLAIN };
        let mut left = left * pt;
        for name in names {
            let right = left + self.text_width(&name.text)? + space * pt;
            let area = Rect {
                left,
                right,
                top: top * pt,
                bottom: (top + HEIGHT) * pt,
            };
            self.button(name, area, list)?;
            left = right;
        }
        Ok(())
    }

    fn widest(&mut self, names: &[Name]) -> Result<f64> {
        let mut widest = 0_f64;
        for name in names {
            widest = widest.max(self.text_width(&name.text)?);
        }
        Ok(widest + LIST * self.button_point())
    }

    /// Buttons of one width below each other.
    fn button_column(&mut self, names: &[Name], area: Rect) -> Result<()> {
        let height = HEIGHT * self.button_point();
        for (index, name) in names.iter().enumerate() {
            let top = area.top + index as f64 * height;
            let bottom = top + height;
            self.button(
                name,
                Rect {
                    top,
                    bottom,
                    ..area
                },
                true,
            )?;
        }
        Ok(())
    }

    /// The buttons at the edges, which take their space from everything else.
    pub(super) fn edge_buttons(&mut self, buttons: &Buttons) -> Result<()> {
        let pt = self.button_point();
        let mut top = EDGE;
        for (names, left, list) in [(&buttons.filters, 4., true), (&buttons.values, 8., false)] {
            if !names.is_empty() {
                self.button_row(names, left, top, list)?;
                top += ROW;
            }
        }
        if top > EDGE {
            self.plot.top = self.plot.top.max((top - 4.) * pt);
        }
        if buttons.signs && self.form == ChartForm::Screen {
            self.signs()?;
        }
        if buttons.rows.is_empty() {
            return Ok(());
        }
        let bottom = self.whole.bottom;
        if self.sideways() {
            // On the screen the buttons that open and close all groups stand below.
            let below = if buttons.rows.len() > 1 { 12. } else { 0. };
            let middle = ((top - EDGE) * pt + bottom - below * pt) / 2.;
            let height = buttons.rows.len() as f64 * HEIGHT * pt;
            let left = EDGE * pt;
            let area = Rect {
                left,
                right: left + self.widest(&buttons.rows)?,
                top: middle - height / 2.,
                bottom: middle + height / 2.,
            };
            self.button_column(&buttons.rows, area)?;
            self.plot.left = self.plot.left.max(area.right + 7.6 * pt);
        } else {
            let top = bottom / pt - ROW;
            self.button_row(&buttons.rows, 8., top, true)?;
            self.plot.bottom = self.plot.bottom.min((top - 4.2) * pt);
        }
        Ok(())
    }

    pub(super) fn legend_buttons_height(&self, names: &[Name]) -> f64 {
        names.len() as f64 * HEIGHT * self.button_point()
    }

    /// The buttons above the entries of the legend, from `area.top` on.
    pub(super) fn legend_buttons(
        &mut self,
        names: &[Name],
        area: Rect,
        centered: bool,
    ) -> Result<()> {
        if names.is_empty() {
            return Ok(());
        }
        let width = self.widest(names)?.min(area.right - area.left);
        let left = if centered {
            area.center().x - 0.5 * width
        } else {
            area.left
        };
        let right = left + width;
        self.button_column(
            names,
            Rect {
                left,
                right,
                ..area
            },
        )
    }
}
