//! Value axes, the names below the plot and everything that belongs to them.
use eoc_model::{ChartLine, ChartText, ExtendedAxis, ExtendedScale, ExtendedTitle, Scalar};
use eoc_model::{StyledPart, TickMark};
use eoc_text::ChartWord;

use super::super::ink::{Font, formatted};
use super::names::{Arrangement, Names};
use super::plan::{Scale, scale, value_axis};
use super::{AXIS_ROOM, Painter, merged, with_line};
use super::{LabelKind, Rect, RenderError, Result, invalid};

/// An axis with everything that the chart or its style says about it.
pub(super) struct Side<'a> {
    pub axis: Option<&'a ExtendedAxis>,
    pub style: &'a StyledPart,
    pub kind: LabelKind,
}

impl<'a> Side<'a> {
    pub fn hidden(&self) -> bool {
        self.axis.is_some_and(|axis| axis.hidden)
    }

    pub fn shown(&self) -> bool {
        self.axis.is_none_or(|axis| axis.labels && !axis.hidden)
    }

    pub fn title(&self) -> Option<&'a ExtendedTitle> {
        self.axis
            .filter(|axis| !axis.hidden)
            .and_then(|axis| axis.title.as_ref())
    }

    pub fn line(&self) -> Option<&'a ChartLine> {
        let own = self.axis.and_then(|axis| axis.look.shape.line.as_ref());
        own.or(self.style.shape.line.as_ref())
    }

    pub fn font(&self) -> ChartText {
        self.axis
            .map(|axis| axis.look.font.clone())
            .unwrap_or_default()
    }
}

/// The places of one value axis.
pub(super) struct Measured {
    pub scale: Scale,
    texts: Vec<String>,
    widest: f64,
}

/// The settled places of both axes and the plot between them.
pub(super) struct Axes<'a> {
    outer: Rect,
    pub plot: Rect,
    pub slot: f64,
    count: usize,
    value: Side<'a>,
    value_font: Font,
    pub main: Measured,
    main_shown: bool,
    second: Option<Side<'a>>,
    pub other: Option<(Measured, bool, Font)>,
    bottom: Side<'a>,
    name_font: Font,
    name_line: f64,
    names: Names,
}

impl Axes<'_> {
    pub fn y(&self, scale: &Scale, value: f64) -> f64 {
        let value = value.clamp(scale.low, scale.high);
        let part = (value - scale.low) / (scale.high - scale.low);
        self.plot.bottom - part * (self.plot.bottom - self.plot.top)
    }

    pub fn center(&self, index: usize) -> f64 {
        self.plot.left + (index as f64 + 0.5) * self.slot
    }

    /// Space between the bars as a part of one bar.
    pub fn gap(&self) -> f64 {
        let gap = self.bottom.axis.and_then(|axis| match axis.scale {
            ExtendedScale::Category { gap } => gap.map(Scalar::get),
            ExtendedScale::Value { .. } => None,
        });
        gap.unwrap_or(0.5)
    }
}

impl<'b> Painter<'_, 'b> {
    fn measured(
        &mut self,
        side: &Side<'_>,
        scale: Scale,
        code: &str,
        font: &Font,
    ) -> Result<Measured> {
        let axis = side.axis;
        let stated = axis
            .and_then(|axis| axis.number_format.as_ref())
            .filter(|format| !format.linked);
        let code = match stated {
            Some(format) => format.code.as_str(),
            None if axis.is_some_and(|axis| axis.percent) => "0%",
            None => code,
        };
        let text = |&value: &f64| {
            formatted(value, code, self.builder.locale, self.builder.system)
                .unwrap_or_else(|| value.to_string())
        };
        let texts: Vec<String> = scale.ticks.iter().map(text).collect();
        let mut widest = 0f64;
        for text in &texts {
            widest = widest.max(self.measure(text, font)?);
        }
        Ok(Measured {
            scale,
            texts,
            widest,
        })
    }

    pub(super) fn axis_title(
        &mut self,
        side: &Side<'_>,
        font_style: &StyledPart,
        place: impl Fn(f64) -> ([f64; 2], f64),
    ) -> Result<()> {
        let Some(title) = side.title() else {
            return Ok(());
        };
        let font = self.font(&title.font, font_style);
        let height = self.line_height(&font)?;
        let text = self.axis_text(title)?;
        let (center, angle) = place(height);
        let LabelKind::Tick { secondary, x } = side.kind else {
            return Err(invalid());
        };
        let kind = LabelKind::AxisTitle { secondary, x };
        self.write(kind, &text, center, &font, angle)
    }

    pub(super) fn axis_text(&self, title: &ExtendedTitle) -> Result<String> {
        let linked = match title.cell {
            Some(cell) => self.snapshot.linked_text(cell)?,
            None => None,
        };
        let text = linked.or_else(|| title.text.clone());
        Ok(text.unwrap_or_else(|| self.word(ChartWord::AxisTitle)))
    }

    pub(super) fn title_room(&mut self, side: &Side<'_>, style: &StyledPart) -> Result<f64> {
        let Some(title) = side.title() else {
            return Ok(0.);
        };
        let font = self.font(&title.font, style);
        Ok(self.line_height(&font)? + AXIS_ROOM)
    }

    /// Settles scale, plot and names, and draws the grid. None when nothing of the chart is left.
    pub(super) fn axes(
        &mut self,
        series: usize,
        second: Option<usize>,
        texts: &[&str],
        range: [f64; 2],
        code: &str,
        outer: Rect,
    ) -> Result<Option<Axes<'b>>> {
        let chart = self.chart;
        let style = &chart.look.style;
        let tick = |secondary, x| LabelKind::Tick { secondary, x };
        let value = Side {
            axis: value_axis(chart, series),
            style: &style.value_axis,
            kind: tick(false, false),
        };
        let second = second.map(|series| Side {
            axis: value_axis(chart, series),
            style: &style.value_axis,
            kind: tick(true, false),
        });
        let is_names = |axis: &&ExtendedAxis| matches!(axis.scale, ExtendedScale::Category { .. });
        let bottom = Side {
            axis: chart.axes.iter().find(is_names),
            style: &style.category_axis,
            kind: tick(false, true),
        };
        let value_font = self.font(&value.font(), value.style);
        let value_line = self.line_height(&value_font)?;
        let name_font = self.font(&bottom.font(), bottom.style);
        let name_line = self.line_height(&name_font)?;
        let mut area = outer;
        area.left += self.title_room(&value, &style.axis_title)?;
        area.bottom -= self.title_room(&bottom, &style.axis_title)?;
        if let Some(second) = &second {
            area.right -= self.title_room(second, &style.axis_title)?;
            area.left += AXIS_ROOM;
            area.right -= AXIS_ROOM;
        }
        // The names need the width of the plot, which needs the height that the names leave.
        let mut names: Option<Names> = None;
        let mut settled = None;
        let mut push = 0.;
        for _ in 0..4 {
            let height = names.as_ref().map_or(name_line, |names| names.height);
            let mut plot = area;
            plot.bottom -= match (bottom.shown(), bottom.hidden()) {
                (true, _) => AXIS_ROOM + height,
                (false, false) => AXIS_ROOM,
                // The lowest number still needs its lower half.
                (false, true) if value.shown() => value_line / 2.,
                (false, true) => 1.,
            };
            let free = plot.bottom - plot.top - 1.;
            let fits = |line: f64| ((free + 10.7) / line).floor().max(1.) as usize;
            let main = scale(value.axis, range, fits(value_line))?;
            let main = self.measured(&value, main, code, &value_font)?;
            let visible = |count: usize, line: f64| (count.max(1) - 1) as f64 * line <= free - 1.5;
            let main_shown = value.shown() && visible(main.texts.len(), value_line);
            let mut other = None;
            // A number at the upper end needs room for its upper half.
            let top = main.scale.ticks.last().copied();
            let reaches = top.is_some_and(|top| top > 0. && top >= main.scale.high);
            let mut over = if main_shown && reaches {
                value_line / 2.
            } else {
                1.
            };
            plot.left += match (main_shown, value.hidden()) {
                (true, _) => AXIS_ROOM + main.widest,
                (false, false) => AXIS_ROOM,
                (false, true) => 1.,
            };
            plot.left = plot.left.max(push);
            if let Some(second) = &second {
                let font = self.font(&second.font(), second.style);
                let line = self.line_height(&font)?;
                let scale = scale(second.axis, [0., 1.], fits(line))?;
                let found = self.measured(second, scale, "General", &font)?;
                let shown = second.shown() && visible(found.texts.len(), line);
                plot.right -= match (shown, second.hidden()) {
                    (true, _) => AXIS_ROOM + found.widest,
                    (false, false) => AXIS_ROOM,
                    (false, true) => 0.,
                };
                over = over.max(8.33);
                other = Some((found, shown, font));
            } else {
                plot.right -= 1.;
            }
            plot.top += over;
            let slot = (plot.right - plot.left) / texts.len().max(1) as f64;
            if slot <= 0. || plot.bottom - plot.top < value_line {
                // Excel leaves the plot out when title and legend take the whole chart.
                return Ok(None);
            }
            let height = outer.bottom - outer.top;
            let next = self.arrange(texts, height, slot, name_line, &name_font)?;
            let mut same = names.as_ref().is_some_and(|old| old.height == next.height);
            if let Arrangement::Turned(angle) = next.arrangement {
                // The first name must not leave the chart. Excel keeps this room even when the
                // narrower bars then need a steeper angle.
                let (sin, cos) = angle.to_radians().sin_cos();
                let reach = next.first * cos + name_line * sin / 2.;
                let needed = outer.left + reach - slot / 2.;
                same &= needed <= plot.left + 0.5;
                push = push.max(needed);
            }
            names = Some(next);
            settled = Some((plot, main, main_shown, other));
            if same || !bottom.shown() {
                break;
            }
        }
        let (Some(names), Some((plot, main, main_shown, other))) = (names, settled) else {
            return Err(RenderError::InvalidGeometry);
        };
        self.builder.plot = plot;
        self.builder
            .panel(plot, &merged(&chart.look.plot, &style.plot.shape), 0.)?;
        let axes = Axes {
            outer,
            plot,
            slot: (plot.right - plot.left) / texts.len().max(1) as f64,
            count: texts.len(),
            value,
            value_font,
            main,
            main_shown,
            second,
            other,
            bottom,
            name_font,
            name_line,
            names,
        };
        self.grid(axes.value.axis, &axes.main.scale, plot, |value| {
            axes.y(&axes.main.scale, value)
        })?;
        Ok(Some(axes))
    }

    /// The lines of the axes, above the bars.
    pub(super) fn axis_lines(&mut self, axes: &Axes<'_>) -> Result<()> {
        let style = &self.chart.look.style;
        let plot = axes.plot;
        // Without a line of its own the value axis looks like the lines of the grid.
        let plain = style.major_grid.shape.line.as_ref();
        let shown = |side: &Side<'_>| side.axis.is_none_or(|axis| !axis.hidden);
        if shown(&axes.value)
            && let Some(pen) = self.pen(axes.value.line().or(plain))
        {
            self.stroke(&pen, [plot.left, plot.top], [plot.left, plot.bottom])?;
        }
        if let Some(second) = &axes.second
            && shown(second)
            && let Some(pen) = self.pen(second.line().or(plain))
        {
            self.stroke(&pen, [plot.right, plot.top], [plot.right, plot.bottom])?;
        }
        if shown(&axes.bottom)
            && let Some(pen) = self.pen(axes.bottom.line())
        {
            self.stroke(&pen, [plot.left, plot.bottom], [plot.right, plot.bottom])?;
        }
        self.value_ticks(&axes.value, &axes.main.scale, plot.left, 1., |v| {
            axes.y(&axes.main.scale, v)
        })?;
        if let (Some(second), Some((found, ..))) = (&axes.second, &axes.other) {
            self.value_ticks(second, &found.scale, plot.right, -1., |v| {
                axes.y(&found.scale, v)
            })?;
        }
        if let Some(axis) = axes.bottom.axis
            && axis.look.major_tick != TickMark::None
            && let Some(pen) = self.pen(axis.look.shape.line.as_ref())
        {
            let (inside, outside) = reach(axis.look.major_tick, 4.);
            for index in 0..=axes.count {
                let x = plot.left + index as f64 * axes.slot;
                let ends = [plot.bottom - inside, plot.bottom + outside];
                self.stroke(&pen, [x, ends[0]], [x, ends[1]])?;
            }
        }
        Ok(())
    }

    /// Numbers, names and titles, above everything else.
    pub(super) fn axis_texts(&mut self, axes: &Axes<'_>) -> Result<()> {
        let plot = axes.plot;
        if axes.main_shown {
            for (&tick, text) in axes.main.scale.ticks.iter().zip(&axes.main.texts) {
                let width = self.measure(text, &axes.value_font)?;
                let at = [
                    plot.left - AXIS_ROOM - width / 2.,
                    axes.y(&axes.main.scale, tick),
                ];
                self.write(axes.value.kind, text, at, &axes.value_font, 0.)?;
            }
        }
        if let (Some(second), Some((found, true, font))) = (&axes.second, &axes.other) {
            for (&tick, text) in found.scale.ticks.iter().zip(&found.texts) {
                let width = self.measure(text, font)?;
                let at = [
                    plot.right + AXIS_ROOM + width / 2.,
                    axes.y(&found.scale, tick),
                ];
                self.write(second.kind, text, at, font, 0.)?;
            }
        }
        if axes.bottom.shown() {
            self.names(axes)?;
        }
        let middle = [(plot.left + plot.right) / 2., (plot.top + plot.bottom) / 2.];
        let title = &self.chart.look.style.axis_title;
        self.axis_title(&axes.value, title, |height| {
            ([axes.outer.left + 0.7 + height / 2., middle[1]], -90.)
        })?;
        self.axis_title(&axes.bottom, title, |height| {
            ([middle[0], axes.outer.bottom - 0.7 - height / 2.], 0.)
        })?;
        if let Some(second) = &axes.second {
            self.axis_title(second, title, |height| {
                ([axes.outer.right - 0.7 - height / 2., middle[1]], -90.)
            })?;
        }
        Ok(())
    }

    fn grid(
        &mut self,
        axis: Option<&ExtendedAxis>,
        scale: &Scale,
        plot: Rect,
        y: impl Fn(f64) -> f64,
    ) -> Result<()> {
        let Some(axis) = axis else {
            return Ok(());
        };
        let style = &self.chart.look.style;
        let lines = [
            (&axis.look.minor_grid, &style.minor_grid, minor(axis, scale)),
            (
                &axis.look.major_grid,
                &style.major_grid,
                scale.ticks.clone(),
            ),
        ];
        for (own, style, places) in lines {
            let Some(own) = own else { continue };
            let look = with_line(own, style.shape.line.as_ref());
            if let Some(pen) = self.pen(Some(&look)) {
                for value in places {
                    let at = y(value);
                    self.stroke(&pen, [plot.left, at], [plot.right, at])?;
                }
            }
        }
        Ok(())
    }

    /// Excel draws marks only on an axis whose line is stated. `inward` points into the plot.
    fn value_ticks(
        &mut self,
        side: &Side<'_>,
        scale: &Scale,
        x: f64,
        inward: f64,
        y: impl Fn(f64) -> f64,
    ) -> Result<()> {
        let Some(axis) = side.axis.filter(|axis| !axis.hidden) else {
            return Ok(());
        };
        let Some(pen) = self.pen(side.line()) else {
            return Ok(());
        };
        let marks = [
            (axis.look.minor_tick, 2.5, minor(axis, scale)),
            (axis.look.major_tick, 4., scale.ticks.clone()),
        ];
        for (mark, length, places) in marks {
            let (inside, outside) = reach(mark, length);
            if inside + outside <= 0. {
                continue;
            }
            for value in places {
                let at = y(value);
                self.stroke(&pen, [x - inward * outside, at], [x + inward * inside, at])?;
            }
        }
        Ok(())
    }

    fn names(&mut self, axes: &Axes<'_>) -> Result<()> {
        let Axes {
            names,
            bottom: side,
            name_font: font,
            plot,
            ..
        } = axes;
        let (line, slot) = (axes.name_line, axes.slot);
        let top = plot.bottom + AXIS_ROOM - 0.5;
        for (index, (text, width)) in names.texts.iter().zip(&names.widths).enumerate() {
            let x = plot.left + (index as f64 + 0.5) * slot;
            let (center, angle) = match names.arrangement {
                Arrangement::Rows(rows) => {
                    let row = (index + rows - 1) % rows;
                    ([x, top + (row as f64 + 0.5) * line], 0.)
                }
                Arrangement::Turned(angle) => {
                    let (sin, cos) = angle.to_radians().sin_cos();
                    let tall = width * sin + line * cos;
                    let x = if angle == 90. {
                        x
                    } else {
                        x - width * cos / 2.
                    };
                    ([x, top + tall / 2.], -angle)
                }
            };
            self.write(side.kind, text, center, font, angle)?;
        }
        Ok(())
    }
}

fn reach(mark: TickMark, length: f64) -> (f64, f64) {
    match mark {
        TickMark::None => (0., 0.),
        TickMark::Inside => (length, 0.),
        TickMark::Outside => (0., length),
        TickMark::Cross => (length, length),
    }
}

/// Places between the ticks, five to an interval unless the axis says otherwise.
fn minor(axis: &ExtendedAxis, scale: &Scale) -> Vec<f64> {
    let stated = match axis.scale {
        ExtendedScale::Value { minor, .. } => minor.map(Scalar::get),
        ExtendedScale::Category { .. } => None,
    };
    let step = stated.unwrap_or(scale.step / 5.);
    let first = (scale.low / step - 1e-9).ceil();
    let count = (scale.high / step + 1e-9).floor() - first;
    if !(0. ..10_000.).contains(&count) {
        return Vec::new();
    }
    (0..=count as usize)
        .map(|index| (first + index as f64) * step)
        .collect()
}
