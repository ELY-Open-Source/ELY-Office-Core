//! Treemap and sunburst charts.
use std::f64::consts::TAU;

use eoc_model::{
    Branch, ChartColor, ChartFill, ChartShape, ColorChange, ExtendedData, ExtendedKind,
    ExtendedLabels, GroupLabels, ThemeColor, branches,
};

use super::super::ink::{Font, Ink, formatted};
use super::super::paint::polar;
use super::super::{ChartHit, ChartKind, ChartPoint, LabelKind, Point, Rect, Result, Shape};
use super::plan::Key;
use super::{Painter, merged, order, readable};

/// From the edge of a tile to its text.
const INSET: f64 = 5.3;
/// Tiles end here before the edge of the chart.
const EDGE: f64 = 0.67;
/// The second tile of a row has to win this much, which is 1 / sqrt(golden ratio).
const SECOND: f64 = 0.786;
const LATER: f64 = 0.95;
/// Degrees between two points of a drawn arc.
const ARC_STEP: f64 = 2.;

/// Columns or rows along the shorter side, as square as Excel makes them.
fn tiles(sizes: &[f64], mut area: Rect) -> Vec<Rect> {
    let total: f64 = sizes.iter().sum();
    let scale = (area.right - area.left) * (area.bottom - area.top) / total;
    let areas: Vec<f64> = sizes.iter().map(|size| size * scale).collect();
    let mut rest = areas.as_slice();
    let mut places = Vec::with_capacity(sizes.len());
    while !rest.is_empty() {
        let (width, height) = (area.right - area.left, area.bottom - area.top);
        let column = width >= height;
        let side = width.min(height);
        let worst = |count: usize, ratio: f64| {
            let row = &rest[..count];
            let thick = row.iter().sum::<f64>() / side;
            row.iter()
                .map(|area| {
                    let shape = if column {
                        thick * thick / area
                    } else {
                        area / (thick * thick)
                    };
                    (shape / ratio).max(ratio / shape)
                })
                .fold(0., f64::max)
        };
        let mut count = 1;
        while count < rest.len() {
            let ratio = if count == 1 { SECOND } else { LATER };
            if worst(count + 1, ratio) > worst(count, ratio) {
                break;
            }
            count += 1;
        }
        let (row, later) = rest.split_at(count);
        let thick = row.iter().sum::<f64>() / side;
        let mut at = if column { area.top } else { area.left };
        for size in row {
            let long = size / thick;
            places.push(if column {
                Rect {
                    left: area.left,
                    right: area.left + thick,
                    top: at,
                    bottom: at + long,
                }
            } else {
                Rect {
                    left: at,
                    right: at + long,
                    top: area.top,
                    bottom: area.top + thick,
                }
            });
            at += long;
        }
        if column {
            area.left += thick;
        } else {
            area.top += thick;
        }
        rest = later;
    }
    places
}

/// The largest first.
fn sorted(list: &[Branch], size: impl Fn(&Branch) -> f64) -> Vec<(&Branch, f64)> {
    let mut found: Vec<_> = list
        .iter()
        .map(|branch| (branch, size(branch)))
        .filter(|(_, size)| *size > 0.)
        .collect();
    order::falling(&mut found);
    found
}

/// Rings run from the largest to the smallest.
fn clockwise(list: &[Branch]) -> Vec<(&Branch, f64)> {
    let mut found: Vec<_> = list
        .iter()
        .map(|branch| (branch, branch.size))
        .filter(|(_, size)| *size > 0.)
        .collect();
    order::rising_reversed(&mut found);
    found
}

/// A treemap has no room for the own value of a group.
fn leaves(branch: &Branch) -> f64 {
    if branch.children.is_empty() {
        branch.own
    } else {
        branch.children.iter().map(leaves).sum()
    }
}

fn depth(list: &[Branch]) -> usize {
    let inner = list.iter().map(|branch| depth(&branch.children)).max();
    inner.map_or(0, |inner| inner + 1)
}

struct Tree<'a> {
    series: usize,
    cells: &'a ExtendedData,
    labels: Option<&'a ExtendedLabels>,
    font: Font,
    line: f64,
}

/// The place of a group among the colors. In a sunburst an empty group takes none.
fn palette(all: &[Branch], group: &Branch, rings: bool) -> usize {
    let colored = all.iter().filter(|other| !rings || other.size > 0.);
    let place = colored.take_while(|other| other.index != group.index);
    place.count()
}

/// What a node takes from the ones around it.
#[derive(Clone, Copy)]
struct Look<'a> {
    color: usize,
    own: Option<&'a ChartShape>,
}

impl<'b> Painter<'_, 'b> {
    pub(super) fn tree_keys(&self, series: usize, cells: &ExtendedData) -> Vec<Key> {
        let rings = matches!(self.chart.series[series].kind, ExtendedKind::Sunburst);
        let groups = branches(&cells.levels, &cells.values);
        let keys = groups.iter().filter(|group| group.outer);
        keys.map(|group| {
            let color = palette(&groups, group, rings);
            let point = Some(group.index as u32);
            let mut key = Key::series(group.name.clone(), series).painted(color, point);
            key.plain = rings && group.size <= 0.;
            key
        })
        .collect()
    }

    fn tree<'c>(&mut self, series: usize, cells: &'c ExtendedData) -> Result<Tree<'c>>
    where
        'b: 'c,
    {
        let chart = self.chart;
        let labels = chart.series[series].labels.as_ref();
        let own = labels.map(|labels| labels.look.text.clone());
        let font = self.font(&own.unwrap_or_default(), &chart.look.style.labels);
        let line = self.line_height(&font)?;
        Ok(Tree {
            series,
            cells,
            labels,
            font,
            line,
        })
    }

    /// The look of a node, which its points state or its group hands down.
    fn inherited(&self, series: usize, branch: &Branch, outer: Look<'b>) -> Look<'b> {
        let chart = self.chart;
        let own = chart.series[series].points.get(&(branch.index as u32));
        Look {
            own: own.or(outer.own),
            ..outer
        }
    }

    fn tree_text(&self, tree: &Tree<'_>, branch: &Branch) -> String {
        let Some(labels) = tree.labels else {
            return String::new();
        };
        let look = &labels.look;
        let stated = look.number_format.as_ref().filter(|format| !format.linked);
        let code = stated.map(|format| format.code.as_str());
        let code = code.or(tree.cells.value_format.as_deref());
        let (locale, system) = (self.builder.locale, self.builder.system);
        let parts = super::text::Parts {
            series: &tree.cells.name,
            category: &super::text::name_or_number(&branch.name, branch.index),
            value: formatted(branch.size, code.unwrap_or("General"), locale, system)
                .unwrap_or_else(|| branch.size.to_string()),
            percent: None,
        };
        let separator = look.separator.as_deref().unwrap_or(", ");
        let mut shown = labels.shown;
        // A group has no value of its own.
        shown.value &= branch.children.is_empty();
        super::text::data_text(shown, parts, separator)
    }

    pub(super) fn treemap(
        &mut self,
        series: usize,
        groups: GroupLabels,
        outer: Rect,
        cells: &ExtendedData,
    ) -> Result<()> {
        let chart = self.chart;
        let tree = self.tree(series, cells)?;
        let plot = Rect {
            left: outer.left + EDGE,
            right: outer.right - EDGE,
            top: outer.top + EDGE,
            bottom: outer.bottom - EDGE,
        };
        if plot.right <= plot.left || plot.bottom <= plot.top {
            return Ok(());
        }
        self.builder.plot = plot;
        self.builder.panel(
            plot,
            &merged(&chart.look.plot, &chart.look.style.plot.shape),
            0.,
        )?;
        let all = branches(&cells.levels, &cells.values);
        let found = sorted(&all, leaves);
        let sizes: Vec<f64> = found.iter().map(|(_, size)| *size).collect();
        for ((branch, _), mut area) in found.iter().zip(tiles(&sizes, plot)) {
            let look = Look {
                color: palette(&all, branch, false),
                own: None,
            };
            let look = self.inherited(series, branch, look);
            let grouped = !branch.children.is_empty();
            let strip = tree.line + 2. * INSET;
            let whole = area;
            if grouped && groups == GroupLabels::Banner {
                area.top = (area.top + strip).min(area.bottom);
                let grey = ChartColor::theme(ThemeColor::Background1)
                    .with(&[ColorChange::LuminanceModulate(65_000)]);
                let shape = ChartShape {
                    fill: Some(ChartFill::Solid(grey)),
                    line: None,
                };
                let hit = ChartHit {
                    series,
                    point: Some(branch.index),
                };
                let banner = Rect {
                    bottom: area.top,
                    ..whole
                };
                self.bar(banner, &[Some(&shape)], look.color, hit)?;
            }
            let first = self.tile(
                &tree,
                branch,
                look,
                area,
                grouped && groups == GroupLabels::Overlapping,
            )?;
            let shown = tree.labels.is_some_and(|labels| labels.shown.category);
            if !grouped || !shown || groups == GroupLabels::None {
                continue;
            }
            let room = match groups {
                GroupLabels::Banner => Rect {
                    bottom: area.top,
                    ..whole
                },
                _ => match first {
                    Some(first) if first.bottom - first.top >= strip * 2. => Rect {
                        bottom: first.top + strip,
                        ..first
                    },
                    _ => continue,
                },
            };
            let hit = ChartHit {
                series,
                point: Some(branch.index),
            };
            let text = self.tree_text(&tree, branch);
            self.tile_text(&tree, &text, room, hit)?;
        }
        Ok(())
    }

    /// Draws a node with everything inside and returns the place of its largest tile.
    fn tile(
        &mut self,
        tree: &Tree<'_>,
        branch: &Branch,
        look: Look<'b>,
        area: Rect,
        named: bool,
    ) -> Result<Option<Rect>> {
        let chart = self.chart;
        if branch.children.is_empty() {
            let hit = ChartHit {
                series: tree.series,
                point: Some(branch.index),
            };
            let own = [look.own, Some(&chart.series[tree.series].shape)];
            let rgba = self.bar(area, &own, look.color, hit)?;
            self.builder.points.push(ChartPoint {
                series: tree.series,
                point: branch.index,
                kind: ChartKind::Column,
                position: area.center(),
                anchor: area.center(),
                rgba,
            });
            let strip = tree.line + 2. * INSET;
            let mut room = area;
            if named && area.bottom - area.top >= strip * 2. {
                room.top += strip;
            }
            let text = self.tree_text(tree, branch);
            self.tile_text(tree, &text, room, hit)?;
            return Ok(Some(area));
        }
        let found = sorted(&branch.children, leaves);
        let sizes: Vec<f64> = found.iter().map(|(_, size)| *size).collect();
        let mut first = None;
        for ((child, _), place) in found.iter().zip(tiles(&sizes, area)) {
            let look = self.inherited(tree.series, child, look);
            let named = named && first.is_none();
            let place = self.tile(tree, child, look, place, named)?;
            first = first.or(place);
        }
        Ok(first)
    }

    /// Text in the lower left corner of a tile.
    fn tile_text(&mut self, tree: &Tree<'_>, text: &str, area: Rect, hit: ChartHit) -> Result<()> {
        let width = area.right - area.left - INSET * 2.;
        let height = area.bottom - area.top - INSET * 2.;
        let rows = (height / tree.line + 1e-6).floor().max(0.) as usize;
        let lines = self.wrapped(text, width, rows, true, &tree.font)?;
        for (index, (line, width)) in lines.iter().rev().enumerate() {
            let center = [
                area.left + INSET + width / 2.,
                area.bottom - INSET - (index as f64 + 0.5) * tree.line,
            ];
            self.write(LabelKind::Data(hit), line, center, &tree.font, 0.)?;
        }
        Ok(())
    }

    /// Lines of whole words, and parts of a word that is too long for a line of its own.
    fn wrapped(
        &mut self,
        text: &str,
        width: f64,
        rows: usize,
        cut: bool,
        font: &Font,
    ) -> Result<Vec<(String, f64)>> {
        let mut lines: Vec<(String, f64)> = Vec::new();
        let mut line = String::new();
        for word in text.split_whitespace() {
            let longer = if line.is_empty() {
                word.to_owned()
            } else {
                format!("{line} {word}")
            };
            if self.measure(&longer, font)? <= width {
                line = longer;
                continue;
            }
            if !line.is_empty() {
                let size = self.measure(&line, font)?;
                lines.push((std::mem::take(&mut line), size));
            }
            for letter in word.chars() {
                let mut longer = line.clone();
                longer.push(letter);
                if self.measure(&longer, font)? > width {
                    if line.is_empty() {
                        return Ok(Vec::new());
                    }
                    let size = self.measure(&line, font)?;
                    lines.push((std::mem::take(&mut line), size));
                    longer = letter.to_string();
                }
                line = longer;
            }
        }
        if !line.is_empty() {
            let size = self.measure(&line, font)?;
            lines.push((line, size));
        }
        if lines.len() <= rows {
            return Ok(lines);
        }
        if !cut || rows == 0 {
            return Ok(Vec::new());
        }
        let rest: Vec<String> = lines.drain(rows - 1..).map(|(line, _)| line).collect();
        let mut rest = rest.join(" ");
        while rest.pop().is_some() {
            let short = format!("{}\u{2026}", rest.trim_end());
            let size = self.measure(&short, font)?;
            if size <= width {
                lines.push((short, size));
                return Ok(lines);
            }
        }
        Ok(Vec::new())
    }

    pub(super) fn sunburst(
        &mut self,
        series: usize,
        outer: Rect,
        cells: &ExtendedData,
    ) -> Result<()> {
        let tree = self.tree(series, cells)?;
        let all = branches(&cells.levels, &cells.values);
        let (width, height) = (outer.right - outer.left, outer.bottom - outer.top);
        let radius = width.min(height) / 2. - 1.;
        let levels = depth(&all);
        let total: f64 = all.iter().map(|branch| branch.size).sum();
        if radius <= 0. || total <= 0. {
            return Ok(());
        }
        let center = outer.center();
        self.builder.plot = Rect {
            left: center.x - radius,
            right: center.x + radius,
            top: center.y - radius,
            bottom: center.y + radius,
        };
        // The hole is as wide as one ring.
        let ring = radius / (levels + 1) as f64;
        let mut from = 0.;
        for (branch, size) in clockwise(&all) {
            let look = Look {
                color: palette(&all, branch, true),
                own: None,
            };
            let turn = size / total * TAU;
            self.sector(
                &tree,
                branch,
                look,
                [center.x, center.y],
                ring,
                1,
                [from, from + turn],
            )?;
            from += turn;
        }
        Ok(())
    }

    #[expect(clippy::too_many_arguments)]
    fn sector(
        &mut self,
        tree: &Tree<'_>,
        branch: &Branch,
        look: Look<'b>,
        center: [f64; 2],
        ring: f64,
        level: usize,
        [start, end]: [f64; 2],
    ) -> Result<()> {
        let chart = self.chart;
        let look = self.inherited(tree.series, branch, look);
        let at = Point {
            x: center[0],
            y: center[1],
        };
        let (inner, outer) = (level as f64 * ring, (level + 1) as f64 * ring);
        let hit = ChartHit {
            series: tree.series,
            point: Some(branch.index),
        };
        let own = [look.own, Some(&chart.series[tree.series].shape)];
        let (ink, pen) = self.mark_look(&own, &chart.look.style.point, look.color);
        let rgba = ink.plain().unwrap_or([0; 4]);
        if !matches!(ink, Ink::None) {
            let shape = Shape::Sector {
                center: at,
                inner,
                outer,
                start,
                end,
            };
            self.builder.mark(shape, rgba, Some(hit))?;
        }
        let steps = ((end - start).to_degrees() / ARC_STEP).ceil().max(1.) as usize;
        let arc = |radius: f64| {
            (0..=steps).map(move |step| {
                let part = step as f64 / steps as f64;
                polar(at, radius, start + (end - start) * part)
            })
        };
        if let Some(pen) = pen {
            let outline: Vec<Point> = arc(outer)
                .chain(arc(inner).collect::<Vec<_>>().into_iter().rev())
                .collect();
            self.builder
                .stroke(outline, true, &pen, Some(hit), hit.point)?;
        }
        let middle = (start + end) / 2.;
        let place = polar(at, (inner + outer) / 2., middle);
        self.builder.points.push(ChartPoint {
            series: tree.series,
            point: branch.index,
            kind: ChartKind::Doughnut,
            position: place,
            anchor: place,
            rgba,
        });
        let text = self.tree_text(tree, branch);
        let chord = 2. * inner * ((end - start) / 2.).min(TAU / 4.).sin();
        let rows = (chord / tree.line).floor().max(0.) as usize;
        let lines = self.wrapped(&text, ring - 3., rows, false, &tree.font)?;
        let mut font = tree.font.clone();
        let stated = tree
            .labels
            .is_some_and(|labels| labels.look.text.color.is_some());
        if !stated && rgba[3] == 255 {
            font.rgba = readable(rgba);
        }
        // Texts run outwards on the right and inwards on the left.
        let turn = middle.to_degrees() - if middle <= TAU / 2. { 90. } else { 270. };
        let (sin, cos) = turn.to_radians().sin_cos();
        let half = lines.len() as f64 / 2.;
        for (index, (line, _)) in lines.iter().enumerate() {
            let down = (index as f64 + 0.5 - half) * tree.line;
            let center = [place.x - sin * down, place.y + cos * down];
            self.write(LabelKind::Data(hit), line, center, &font, turn)?;
        }
        // The value of the group itself leaves a gap in the next ring.
        let gap = if branch.children.is_empty() {
            0.
        } else {
            branch.own
        };
        let found = clockwise(&branch.children);
        let scale = (end - start) / branch.size;
        let mut from = start;
        let mut open = gap > 0.;
        for (child, size) in found {
            if open && gap >= size {
                from += gap * scale;
                open = false;
            }
            let to = from + size * scale;
            self.sector(tree, child, look, center, ring, level + 1, [from, to])?;
            from = to;
        }
        Ok(())
    }
}
