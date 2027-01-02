//! Funnel charts: one centered bar for every value, from the top down.
use eoc_model::{ExtendedData, ExtendedScale, LabelPosition, Scalar};

use super::super::ink::formatted;
use super::super::{ChartHit, ChartKind, ChartPoint, LabelKind, Rect, Result};
use super::axes::Side;
use super::{AXIS_ROOM, Painter, half_bar, merged, readable};

impl Painter<'_, '_> {
    pub(super) fn funnel(
        &mut self,
        series: usize,
        outer: Rect,
        cells: &ExtendedData,
    ) -> Result<()> {
        let chart = self.chart;
        let style = &chart.look.style;
        let item = &chart.series[series];
        let is_names =
            |axis: &&eoc_model::ExtendedAxis| matches!(axis.scale, ExtendedScale::Category { .. });
        let side = Side {
            axis: chart.axes.iter().find(is_names),
            style: &style.category_axis,
            kind: LabelKind::Tick {
                secondary: false,
                x: false,
            },
        };
        let count = cells.values.len();
        let names: Vec<String> = (0..count)
            .map(|index| match &cells.categories {
                Some(names) => names.get(index).cloned().flatten().unwrap_or_default(),
                None => (index + 1).to_string(),
            })
            .collect();
        let font = self.font(&side.font(), side.style);
        let line = self.line_height(&font)?;
        let mut plot = outer;
        plot.left += self.title_room(&side, &style.axis_title)?;
        plot.top += 1.;
        plot.bottom -= 1.;
        plot.right -= 1.;
        let hidden = side.axis.is_some_and(|axis| axis.hidden);
        let mut texts = Vec::new();
        if side.shown() {
            let limit = (self.builder.whole.right - outer.left * 2.) / 3.;
            let mut widest = 0f64;
            for name in &names {
                // A name that had to be cut keeps the whole room.
                let full = self.measure(name, &font)?;
                let (text, width) = self.shortened(name, limit, &font)?;
                widest = widest.max(full.min(limit));
                texts.push((text, width));
            }
            plot.left += widest;
        }
        plot.left += if hidden { 1. } else { AXIS_ROOM };
        let slot = (plot.bottom - plot.top) / count.max(1) as f64;
        if plot.right <= plot.left || slot <= 0. {
            return Ok(());
        }
        self.builder.plot = plot;
        self.builder
            .panel(plot, &merged(&chart.look.plot, &style.plot.shape), 0.)?;
        let gap = side.axis.and_then(|axis| match axis.scale {
            ExtendedScale::Category { gap } => gap.map(Scalar::get),
            ExtendedScale::Value { .. } => None,
        });
        let half = half_bar(slot, gap.unwrap_or(0.5));
        let most = cells.values.iter().flatten().copied().fold(0., f64::max);
        let middle = (plot.left + plot.right) / 2.;
        let center = |index: usize| plot.top + (index as f64 + 0.5) * slot;
        let mut bars = vec![None; count];
        for (index, value) in cells.values.iter().enumerate() {
            let Some(value) = value.filter(|value| *value > 0.) else {
                continue;
            };
            let reach = value / most * (plot.right - plot.left) / 2.;
            let area = Rect {
                left: middle - reach,
                right: middle + reach,
                top: center(index) - half,
                bottom: center(index) + half,
            };
            let hit = ChartHit {
                series,
                point: Some(index),
            };
            let own = [item.points.get(&(index as u32)), Some(&item.shape)];
            let rgba = self.bar(area, &own, 0, hit)?;
            bars[index] = Some((value, reach, rgba));
            self.builder.points.push(ChartPoint {
                series,
                point: index,
                kind: ChartKind::Bar,
                position: area.center(),
                anchor: area.center(),
                rgba,
            });
        }
        if !hidden && let Some(pen) = self.pen(side.line()) {
            self.stroke(&pen, [plot.left, plot.top], [plot.left, plot.bottom])?;
        }
        if let Some(labels) = &item.labels {
            let look = &labels.look;
            let font = self.font(&look.text, &style.labels);
            let stated = look.number_format.as_ref().filter(|format| !format.linked);
            let code = stated.map(|format| format.code.as_str());
            let code = code.or(cells.value_format.as_deref()).unwrap_or("General");
            for (index, bar) in bars.iter().enumerate() {
                let Some((value, reach, rgba)) = *bar else {
                    continue;
                };
                let parts = super::text::Parts {
                    series: &cells.name,
                    category: &super::text::name_or_number(&names[index], index),
                    value: formatted(value, code, self.builder.locale, self.builder.system)
                        .unwrap_or_else(|| value.to_string()),
                    percent: None,
                };
                let separator = look.separator.as_deref().unwrap_or(", ");
                let text = super::text::data_text(labels.shown, parts, separator);
                let [width, height] = self.size(&text, &font)?;
                let x = match look.position {
                    Some(LabelPosition::Left) => middle - reach - width / 2.,
                    Some(LabelPosition::Right) => middle + reach + width / 2.,
                    // Excel leaves out a label that is wider than its bar.
                    _ if width > reach * 2. || height > slot => continue,
                    _ => middle,
                };
                let x = x.min(plot.right - width / 2.).max(plot.left + width / 2.);
                let mut font = font.clone();
                let inside = (x - middle).abs() < reach;
                if inside && look.text.color.is_none() && rgba[3] == 255 {
                    font.rgba = readable(rgba);
                }
                let hit = ChartHit {
                    series,
                    point: Some(index),
                };
                let area = Rect {
                    left: x - width / 2.,
                    right: x + width / 2.,
                    top: center(index) - height / 2.,
                    bottom: center(index) + height / 2.,
                };
                let look = merged(&look.shape, &style.labels.shape);
                self.builder.panel(area, &look, 0.)?;
                self.write(LabelKind::Data(hit), &text, [x, center(index)], &font, 0.)?;
            }
        }
        // Names that stand too close are left out evenly.
        let every = (line / slot).ceil().max(1.) as usize;
        for (index, (text, width)) in texts.iter().enumerate().step_by(every) {
            let at = [plot.left - AXIS_ROOM - width / 2., center(index)];
            self.write(side.kind, text, at, &font, 0.)?;
        }
        let at = (plot.top + plot.bottom) / 2.;
        self.axis_title(&side, &style.axis_title, |height| {
            ([outer.left + 0.7 + height / 2., at], -90.)
        })
    }
}
