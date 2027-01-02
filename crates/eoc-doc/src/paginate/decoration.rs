//! Borders and shading of paragraphs.
use std::collections::BTreeMap;
use std::ops::Range;

use eoc_model::{
    EMU_PER_PT, Model, Object, ObjectId, ParagraphBorder, ParagraphBorders, ParagraphFlow,
    RuleStyle, ShadePattern, Shading,
};

use super::{Pager, PaginationError, PrintedRect, Result, emu};
use crate::ListLabel;

/// Word keeps this distance beside the text even where no edge is drawn.
const BESIDE: i64 = 3 * EMU_PER_PT / 2;

/// Word draws boxes on whole dots of 1/600 inch.
pub(super) const DOT: i64 = EMU_PER_PT * 12 / 100;

/// A distance or thickness in whole dots, as Word cuts it off.
pub(super) fn cut(length: i64) -> i64 {
    length / DOT * DOT
}

/// The place of the nearest dot.
pub(super) fn nearest(place: i64) -> i64 {
    (place + DOT / 2).div_euclid(DOT) * DOT
}

/// What stands around the lines of one paragraph.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Decoration {
    borders: ParagraphBorders,
    fill: Option<[u8; 3]>,
    left: i64,
    right: i64,
    /// Whether the paragraph before or behind it is in the same box.
    joined: [bool; 2],
    /// Whether the gap to that paragraph is shaded.
    filled: [bool; 2],
}

/// A box whose lower end is not drawn yet.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct OpenBox {
    look: Decoration,
    /// Where the left and right side begin. An object beside a line leaves one out.
    from: [Option<i64>; 2],
    /// Inner ends of the last line.
    ends: (i64, i64),
}

pub(super) fn shown(line: Option<ParagraphBorder>) -> Option<ParagraphBorder> {
    line.filter(|line| line.style != RuleStyle::None)
}

fn points(eighths: i64) -> i64 {
    eighths * EMU_PER_PT / 8
}

/// One line of a border: its distance from the upper or left end, its width and its shade.
#[derive(Clone, Copy)]
pub(super) struct Stroke {
    pub(super) offset: i64,
    pub(super) width: i64,
    /// A step of brightness for the lines of embossed borders.
    pub(super) shade: Option<f64>,
}

/// The step of the middle line in an embossed border.
const MIDDLE: f64 = -30.;

/// The color of a line in an embossed border. Word moves the brightness, which it counts to 240, by fixed
/// steps, from a lighter start for dark colors and a darker one for light colors. Measured for 284 colors.
fn shaded(color: Option<[u8; 3]>, step: f64) -> [u8; 3] {
    let gray = |light: u8, middle: u8, dark: u8| match step {
        40. => [light; 3],
        MIDDLE => [middle; 3],
        _ => [dark; 3],
    };
    let color = match color {
        None | Some([0, 0, 0]) => return gray(192, 96, 0),
        Some([255, 255, 255]) => return gray(255, 160, 128),
        Some(color) => color,
    };
    let [max, min] = [color.iter().max(), color.iter().min()].map(|v| f64::from(*v.unwrap_or(&0)));
    let sum = max + min;
    let light = sum * 240. / 510.;
    let start = match light.round() {
        ..60.0 => light + 40.,
        120.0.. => light - 40.,
        _ => light,
    };
    let pure = (max - min) / sum.min(510. - sum).max(1.);
    let moved = |target: f64| {
        let target = target.clamp(0., 240.) / 240.;
        let spread = (1. - (2. * target - 1.).abs()) * pure;
        color.map(|part| {
            let place = (f64::from(part) - min) / (max - min).max(1.) - 0.5;
            let part = if max > min { spread * place } else { 0. };
            (target + part) * 255.
        })
    };
    let parts = match step == MIDDLE && start.round() < 64. {
        true => moved(start).map(|part| part / 2.),
        false => moved(start + step),
    };
    parts.map(|part| part.round().clamp(0., 255.) as u8)
}

/// The lines of a border from above or from the left, and the room for all of them.
/// Measured in Word for widths from 1/4 to 6 points. All four sides have the same order.
/// The room in the text is exact, and what is drawn is cut off to whole dots.
pub(super) fn strokes(line: ParagraphBorder, fit: fn(i64) -> i64) -> (Vec<Stroke>, i64) {
    use RuleStyle as S;
    let width = points(line.width_eighth_pt.into());
    let (thin, wide, half) = (fit(points(6)), fit(points(12)), fit(width / 2));
    let width = fit(width);
    // Lines and the gaps between them in turn.
    let parts: Vec<i64> = match line.style {
        S::Double => vec![width; 3],
        S::Triple => vec![width; 5],
        S::ThinThickSmallGap => vec![width, thin, thin],
        S::ThickThinSmallGap => vec![thin, thin, width],
        S::ThinThickThinSmallGap => vec![thin, thin, width, thin, thin],
        S::ThinThickMediumGap => vec![width, half, half],
        S::ThickThinMediumGap => vec![half, half, width],
        S::ThinThickThinMediumGap => vec![half, half, width, half, half],
        S::ThinThickLargeGap => vec![wide, width, thin],
        S::ThickThinLargeGap => vec![thin, width, wide],
        S::ThinThickThinLargeGap => vec![thin, width, wide, width, thin],
        S::Emboss | S::Engrave => {
            let edge = if line.width_eighth_pt < 24 {
                thin
            } else {
                wide
            };
            let mut lights = [40., MIDDLE, -40.];
            if line.style == S::Engrave {
                lights.reverse();
            }
            let places = [(0, edge), (edge, width), (edge + width, edge)];
            let strokes = places.into_iter().zip(lights);
            let strokes = strokes.map(|((offset, width), step)| Stroke {
                offset,
                width,
                shade: Some(step),
            });
            return (strokes.collect(), width + 2 * edge);
        }
        // These have one size for every width.
        S::Wave | S::DashDotStroked => vec![fit(points(24))],
        S::DoubleWave => vec![fit(points(21)), 0, fit(points(21))],
        _ => vec![width],
    };
    let mut found = Vec::new();
    let mut offset = 0;
    for (index, width) in parts.into_iter().enumerate() {
        if index % 2 == 0 {
            found.push(Stroke {
                offset,
                width,
                shade: None,
            });
        }
        offset += width;
    }
    (found, offset)
}

/// What one line of a border paints from `(x, y)` to the right or down.
pub(super) fn marks(
    line: ParagraphBorder,
    Stroke {
        offset,
        width,
        shade,
    }: Stroke,
    horizontal: bool,
    (x, y): (i64, i64),
    length: i64,
) -> Vec<(Range<i64>, Range<i64>, [u8; 3])> {
    let color = match shade {
        Some(step) => shaded(line.color, step),
        None => line.color.unwrap_or([0; 3]),
    };
    let mark = |along: Range<i64>, across: Range<i64>| {
        if horizontal {
            let y = y + across.start..y + across.end;
            (x + along.start..x + along.end, y, color)
        } else {
            let x = x + across.start..x + across.end;
            (x, y + along.start..y + along.end, color)
        }
    };
    if matches!(line.style, RuleStyle::Wave | RuleStyle::DoubleWave) {
        // Word draws it a dot wide. Steps of two dots show the same slopes.
        let step = 2 * DOT;
        let steps = width / step - 1;
        let wave = (0..length / step).map(|index| {
            let phase = index % (2 * steps);
            let across = offset + phase.min(2 * steps - phase) * step;
            mark(index * step..(index + 1) * step, across..across + step)
        });
        return wave.collect();
    }
    // A line without a width takes no room, but Word shows a hairline.
    let across = offset..offset + width.max(DOT);
    let pattern = dashes(line.style);
    if pattern.is_empty() || width == 0 {
        return vec![mark(0..length, across)];
    }
    let mut found = Vec::new();
    let mut at = 0;
    for (index, count) in pattern.iter().cycle().enumerate() {
        if at >= length {
            break;
        }
        let end = (at + count * width).min(length);
        if index % 2 == 0 {
            found.push(mark(at..end, across.clone()));
        }
        at = end;
    }
    found
}

/// Drawn and empty lengths in turn, in widths of the line. None for a line without gaps.
fn dashes(style: RuleStyle) -> &'static [i64] {
    match style {
        RuleStyle::Dotted => &[1, 1],
        RuleStyle::Dashed => &[4, 4],
        RuleStyle::DashSmallGap => &[4, 1],
        RuleStyle::DotDash => &[7, 3, 3, 3],
        RuleStyle::DotDotDash => &[6, 2, 2, 2, 2, 2],
        _ => &[],
    }
}

fn exact(length: i64) -> i64 {
    length
}

fn space(line: ParagraphBorder) -> i64 {
    i64::from(line.space_pt) * EMU_PER_PT
}

/// Room that an upper or lower edge takes: its distance from the text and its thickness.
fn room(line: Option<ParagraphBorder>) -> i64 {
    shown(line).map_or(0, |line| {
        // A shadow lies below the box, and Word keeps as much room above.
        let width = strokes(line, exact).1;
        space(line) + width + if line.shadow { width } else { 0 }
    })
}

/// From the text to the inner side of a left or right edge, which is also the end of the shading.
fn beside(line: Option<ParagraphBorder>) -> i64 {
    BESIDE + shown(line).map_or(0, space)
}

/// The ground as one color. Word repeats its stripes every 0.96 points, which looks like their mixture.
fn paint(shade: Shading) -> Option<[u8; 3]> {
    use ShadePattern as P;
    let share = match shade.pattern {
        P::Clear => return shade.fill,
        P::Solid => 1000,
        P::Percent(share) => u32::from(share.min(1000)),
        P::HorizontalStripe | P::VerticalStripe | P::ReverseDiagonalStripe | P::DiagonalStripe => {
            500
        }
        P::HorizontalCross | P::DiagonalCross => 750,
        P::ThinHorizontalStripe
        | P::ThinVerticalStripe
        | P::ThinReverseDiagonalStripe
        | P::ThinDiagonalStripe => 250,
        P::ThinHorizontalCross | P::ThinDiagonalCross => 437,
    };
    let (front, back) = (
        shade.color.unwrap_or([0; 3]),
        shade.fill.unwrap_or([255; 3]),
    );
    Some(std::array::from_fn(|i| {
        let mixed = u32::from(front[i]) * share + u32::from(back[i]) * (1000 - share);
        ((mixed + 500) / 1000) as u8
    }))
}

/// Left and right indents of the text. A hanging first line widens the box.
fn indents(flow: &ParagraphFlow, label: Option<&ListLabel>) -> [i64; 2] {
    let start = flow.start.or_else(|| label.map(|l| l.indent)).unwrap_or(0);
    let first = flow.first_line.or_else(|| label.map(|l| l.first_line));
    let start = emu(start + first.unwrap_or(0).min(0));
    let end = emu(flow.end.unwrap_or(0));
    if flow.bidi == Some(true) {
        [end, start]
    } else {
        [start, end]
    }
}

/// Finds the decoration of body paragraphs, which depends on the ones around them.
#[derive(Default)]
pub(super) struct Decorations {
    places: std::sync::OnceLock<BTreeMap<ObjectId, usize>>,
}

impl Decorations {
    fn place(&self, ids: &[ObjectId], id: ObjectId) -> Option<usize> {
        let index = || ids.iter().enumerate().map(|(at, &id)| (id, at)).collect();
        self.places.get_or_init(index).get(&id).copied()
    }

    /// The object that follows in the body.
    pub(super) fn next(&self, ids: &[ObjectId], id: ObjectId) -> Option<ObjectId> {
        ids.get(self.place(ids, id)? + 1).copied()
    }

    pub(super) fn of(
        &self,
        model: &Model,
        ids: &[ObjectId],
        labels: &BTreeMap<ObjectId, ListLabel>,
        id: ObjectId,
        flow: &ParagraphFlow,
    ) -> Result<Option<Decoration>> {
        let borders = flow.borders.as_deref().filter(|lines| lines.shows());
        let fill = flow.shading.and_then(paint);
        if borders.is_none() && fill.is_none() {
            return Ok(None);
        }
        let at = self
            .place(ids, id)
            .ok_or(PaginationError::InvalidGeometry)?;
        let [left, right] = indents(flow, labels.get(&id));
        // Joined, and filled without a gap.
        let near = |other: Option<&ObjectId>| -> Result<(bool, bool)> {
            let Some(&other) = other else {
                return Ok((false, false));
            };
            if !matches!(model.object(other)?, Object::Paragraph(_)) {
                return Ok((false, false));
            }
            let next = model.resolved_paragraph(other)?.1;
            let same = next.borders.as_deref().filter(|lines| lines.shows()) == borders
                && next.frame == flow.frame
                && indents(&next, labels.get(&other)) == [left, right];
            let shaded = fill.is_some() && next.shading.and_then(paint).is_some();
            let joined = same && borders.is_some();
            // A common box is shaded through the gap even if only this paragraph is.
            Ok((joined, joined || same && shaded))
        };
        let above = near(at.checked_sub(1).and_then(|at| ids.get(at)))?;
        let below = near(ids.get(at + 1))?;
        Ok(Some(Decoration {
            borders: borders.copied().unwrap_or_default(),
            fill,
            left,
            right,
            joined: [above.0, below.0],
            filled: [above.1, below.1],
        }))
    }
}

impl Decoration {
    /// Room above the first line. The paragraph before has added the other distance of a line between.
    pub(super) fn above(&self) -> i64 {
        room(if self.joined[0] {
            self.borders.between
        } else {
            self.borders.top
        })
    }

    /// Room that the lower edge needs under the last line.
    pub(super) fn below(&self) -> i64 {
        if self.joined[1] {
            0
        } else {
            room(self.borders.bottom)
        }
    }

    /// How far the left and right edges reach from the text.
    pub(super) fn reach(&self) -> [i64; 2] {
        [self.borders.left, self.borders.right]
            .map(|line| shown(line).map_or(0, |edge| beside(Some(edge)) + strokes(edge, exact).1))
    }

    fn text(&self, column: &Range<i64>) -> Range<i64> {
        column.start + self.left..column.end - self.right
    }

    /// The inner sides of the left and right edge. Word rounds the ends of the text and goes on from there.
    fn sides(&self, column: &Range<i64>) -> Range<i64> {
        let text = self.text(column);
        let [left, right] = [self.borders.left, self.borders.right].map(|line| cut(beside(line)));
        nearest(text.start) - left..nearest(text.end) + right
    }

    /// The ground of a line. Beside an object it ends close to the text.
    fn ground(&self, column: &Range<i64>, band: &Range<i64>) -> Range<i64> {
        let (text, mut sides) = (self.text(column), self.sides(column));
        if band.start > text.start {
            sides.start = nearest(band.start) - cut(BESIDE);
        }
        if band.end < text.end {
            sides.end = nearest(band.end) + cut(BESIDE);
        }
        sides
    }
}

/// A line of a paragraph with a box or a ground.
pub(super) struct Row {
    pub(super) y: Range<i64>,
    /// The ends that objects beside the line leave to it, without the indent of a first line.
    pub(super) band: Range<i64>,
    /// For a first line its distance from the shading before it, and what its height leaves above
    /// the glyphs.
    pub(super) first: Option<(i64, i64)>,
    pub(super) last: bool,
}

impl Pager<'_> {
    /// Draws within the paper. A border in the margin can reach over its edge.
    fn piece(&mut self, x: Range<i64>, y: Range<i64>, color: [u8; 3]) -> Result<()> {
        let index = self.pages.len() - 1;
        let (left, right) = (x.start.max(0), x.end.min(self.pages[index].width));
        let (top, bottom) = (y.start.max(0), y.end.min(self.pages[index].height));
        if left >= right || top >= bottom {
            return Ok(());
        }
        self.rect(
            index,
            PrintedRect {
                x: left,
                y: top,
                width: right - left,
                height: bottom - top,
                color,
            },
        )
    }

    /// A border from `(x, y)` to the right or down.
    fn stroke(
        &mut self,
        line: ParagraphBorder,
        horizontal: bool,
        (x, y): (i64, i64),
        length: i64,
    ) -> Result<()> {
        for stroke in strokes(line, cut).0 {
            for (x, y, color) in marks(line, stroke, horizontal, (x, y), length) {
                self.piece(x, y, color)?;
            }
        }
        Ok(())
    }

    fn fill(&mut self, look: &Decoration, x: Range<i64>, y: Range<i64>) -> Result<()> {
        match look.fill {
            Some(color) => self.piece(x, nearest(y.start)..nearest(y.end), color),
            None => Ok(()),
        }
    }

    /// An upper or lower edge between the inner ends of the sides, and over the sides that stand there.
    fn level(&mut self, line: ParagraphBorder, open: &OpenBox, y: i64) -> Result<()> {
        let [left, right] = open.widths();
        let start = open.ends.0 - left;
        self.stroke(line, true, (start, y), open.ends.1 + right - start)
    }

    /// The ground of a line, and the upper edge of the box at a first one.
    pub(super) fn decorate(&mut self, look: &Decoration, row: &Row) -> Result<()> {
        let below = if row.last && !look.joined[1] {
            shown(look.borders.bottom).map_or(0, space)
        } else {
            0
        };
        let (top, bottom) = (row.y.start, row.y.end + below);
        let column = self.horizontal();
        let ground = look.ground(&column, &row.band);
        let text = look.text(&column);
        let free = [row.band.start <= text.start, row.band.end >= text.end];
        let mut edge = None;
        let mut upper = top;
        let mut from = top;
        if let Some((gap, raised)) = row.first {
            edge = shown(if look.joined[0] {
                look.borders.between
            } else {
                look.borders.top
            });
            let raised = if look.joined[0] { 0 } else { raised };
            from = nearest(top + raised - edge.map_or(0, space));
            upper = from - edge.map_or(0, |line| strokes(line, cut).1);
            if look.filled[0] && edge.is_none() {
                from = top - gap;
            }
        }
        self.fill(look, ground.clone(), from..bottom)?;
        let goes_on = row.first.is_none() || look.joined[0];
        let mut open = self.open_box.take().filter(|_| goes_on).unwrap_or(OpenBox {
            look: *look,
            from: free.map(|free| free.then_some(upper)),
            ends: (ground.start, ground.end),
        });
        // A side stops above an object beside the text and starts again below it.
        let stops = [
            open.from[0].filter(|_| !free[0]),
            open.from[1].filter(|_| !free[1]),
        ];
        if stops != [None; 2] {
            self.sides(
                &OpenBox {
                    from: stops,
                    ..open
                },
                top,
            )?;
        }
        for (from, free) in open.from.iter_mut().zip(free) {
            *from = if free { from.or(Some(upper)) } else { None };
        }
        open.look = *look;
        open.ends = (ground.start, ground.end);
        if let Some(edge) = edge {
            self.level(edge, &open, upper)?;
        }
        self.open_box = Some(open);
        Ok(())
    }

    /// The end of a paragraph. Its spacing is shaded if the next one goes on with the ground.
    pub(super) fn end_decoration(&mut self, look: &Decoration, after: i64) -> Result<()> {
        let between = shown(look.borders.between).filter(|_| look.joined[1]);
        let between = between.map_or(0, space);
        if look.filled[1] {
            let end = self.y.saturating_add(after + between);
            let sides = look.sides(&self.horizontal());
            self.fill(look, sides, self.y..end.min(self.vertical().end))?;
        }
        self.y += between;
        if !look.joined[1] {
            self.close_box(true)?;
        }
        Ok(())
    }

    /// The left and right edge down to `bottom`.
    fn sides(&mut self, open: &OpenBox, bottom: i64) -> Result<()> {
        let [left, _] = open.widths();
        let lines = [
            (open.look.borders.left, open.from[0], open.ends.0 - left),
            (open.look.borders.right, open.from[1], open.ends.1),
        ];
        for (line, from, x) in lines {
            if let (Some(line), Some(from)) = (shown(line), from) {
                let (from, bottom) = (nearest(from), nearest(bottom));
                self.stroke(line, false, (x, from), bottom - from)?;
            }
        }
        Ok(())
    }

    /// Draws the sides down to the current place. A box that goes on elsewhere stays open below.
    pub(super) fn close_box(&mut self, ends: bool) -> Result<()> {
        let Some(open) = self.open_box.take() else {
            return Ok(());
        };
        let Some(line) = shown(open.look.borders.bottom).filter(|_| ends) else {
            return self.sides(&open, self.y);
        };
        let y = nearest(self.y + space(line));
        let bottom = y + strokes(line, cut).1;
        self.level(line, &open, y)?;
        self.sides(&open, bottom)?;
        let [_, right] = open.widths();
        if line.shadow {
            let depth = strokes(line, cut).1;
            let edge = open.ends.1 + right;
            self.piece(open.ends.0..edge + depth, bottom..bottom + depth, [0; 3])?;
            if let Some(from) = open.from[1] {
                let from = from + depth;
                self.piece(edge..edge + depth, from..bottom, [0; 3])?;
            }
        }
        self.y += room(Some(line));
        Ok(())
    }
}

impl OpenBox {
    /// Thickness of the left and right edge where they are drawn, in whole dots.
    fn widths(&self) -> [i64; 2] {
        let width = |line, from: Option<i64>| {
            shown(line)
                .filter(|_| from.is_some())
                .map_or(0, |line| strokes(line, cut).1)
        };
        [
            width(self.look.borders.left, self.from[0]),
            width(self.look.borders.right, self.from[1]),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Word 16.0.20625: the light, the middle and the dark line.
    #[test]
    fn embossed_lines_have_the_shades_of_word() {
        for (color, expected) in [
            (Some([255, 0, 0]), [[255, 0, 0], [107, 0, 0], [85, 0, 0]]),
            (Some([192; 3]), [[192; 3], [117; 3], [107; 3]]),
            (Some([64; 3]), [[106; 3], [32; 3], [21; 3]]),
            (
                Some([0, 51, 170]),
                [[0, 77, 255], [0, 32, 107], [0, 26, 85]],
            ),
            (None, [[192; 3], [96; 3], [0; 3]]),
            (Some([0; 3]), [[192; 3], [96; 3], [0; 3]]),
            (Some([255; 3]), [[255; 3], [160; 3], [128; 3]]),
            (Some([1; 3]), [[86; 3], [22; 3], [1; 3]]),
            (Some([61; 3]), [[145; 3], [71; 3], [60; 3]]),
            (Some([126; 3]), [[168; 3], [94; 3], [83; 3]]),
            (Some([127; 3]), [[127; 3], [53; 3], [42; 3]]),
            (
                Some([17, 34, 51]),
                [[60, 119, 179], [22, 45, 67], [17, 34, 51]],
            ),
            (Some([0, 255, 0]), [[0, 255, 0], [0, 107, 0], [0, 85, 0]]),
        ] {
            for (step, expected) in [40., -30., -40.].into_iter().zip(expected) {
                let found = shaded(color, step);
                // Word rounds in its own way, which moves a part by one.
                let near = found.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 1);
                assert!(near, "{color:?} {step} {found:?} {expected:?}");
            }
        }
    }
}
