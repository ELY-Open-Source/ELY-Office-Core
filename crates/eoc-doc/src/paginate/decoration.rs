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

fn shown(line: Option<ParagraphBorder>) -> Option<ParagraphBorder> {
    line.filter(|line| line.style != RuleStyle::None)
}

fn points(eighths: i64) -> i64 {
    eighths * EMU_PER_PT / 8
}

/// One line of a border: its distance from the upper or left end, its width and the share of the color.
struct Stroke {
    offset: i64,
    width: i64,
    light: u32,
}

const FULL: u32 = 255;

/// The lines of a border from above or from the left, and the room for all of them.
/// Measured in Word for widths from 1/4 to 6 points. All four sides have the same order.
fn strokes(line: ParagraphBorder) -> (Vec<Stroke>, i64) {
    use RuleStyle as S;
    let width = points(line.width_eighth_pt.into());
    let (thin, wide, half) = (points(6), points(12), width / 2);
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
            let mut lights = [FULL, 107, 85];
            if line.style == S::Engrave {
                lights.reverse();
            }
            let places = [(0, edge), (edge, width), (edge + width, edge)];
            let strokes = places.into_iter().zip(lights);
            let strokes = strokes.map(|((offset, width), light)| Stroke {
                offset,
                width,
                light,
            });
            return (strokes.collect(), width + 2 * edge);
        }
        // These have one size for every width.
        S::Wave | S::DashDotStroked => vec![points(24)],
        S::DoubleWave => vec![points(21), 0, points(21)],
        _ => vec![width],
    };
    let mut found = Vec::new();
    let mut offset = 0;
    for (index, width) in parts.into_iter().enumerate() {
        if index % 2 == 0 {
            found.push(Stroke {
                offset,
                width,
                light: FULL,
            });
        }
        offset += width;
    }
    (found, offset)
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

fn space(line: ParagraphBorder) -> i64 {
    i64::from(line.space_pt) * EMU_PER_PT
}

/// Room that an upper or lower edge takes: its distance from the text and its thickness.
fn room(line: Option<ParagraphBorder>) -> i64 {
    shown(line).map_or(0, |line| {
        // A shadow lies below the box, and Word keeps as much room above.
        let shadow = if line.shadow { strokes(line).1 } else { 0 };
        space(line) + strokes(line).1 + shadow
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
            .map(|line| shown(line).map_or(0, |edge| beside(Some(edge)) + strokes(edge).1))
    }

    fn text(&self, column: &Range<i64>) -> Range<i64> {
        column.start + self.left..column.end - self.right
    }

    /// The inner sides of the left and right edge.
    fn sides(&self, column: &Range<i64>) -> Range<i64> {
        let text = self.text(column);
        text.start - beside(self.borders.left)..text.end + beside(self.borders.right)
    }

    /// The ground of a line. Beside an object it ends close to the text.
    fn ground(&self, column: &Range<i64>, band: &Range<i64>) -> Range<i64> {
        let (text, mut sides) = (self.text(column), self.sides(column));
        if band.start > text.start {
            sides.start = band.start - BESIDE;
        }
        if band.end < text.end {
            sides.end = band.end + BESIDE;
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
        let ink = line.color.unwrap_or([0; 3]);
        for stroke in strokes(line).0 {
            let color = ink.map(|part| (u32::from(part) * stroke.light / FULL) as u8);
            let mut mark = |along: Range<i64>, across: Range<i64>| {
                if horizontal {
                    let y = y + across.start..y + across.end;
                    self.piece(x + along.start..x + along.end, y, color)
                } else {
                    let x = x + across.start..x + across.end;
                    self.piece(x, y + along.start..y + along.end, color)
                }
            };
            let (offset, width) = (stroke.offset, stroke.width);
            if matches!(line.style, RuleStyle::Wave | RuleStyle::DoubleWave) {
                // Word draws it a dot wide. Steps of a quarter point show the same slopes.
                let step = points(2);
                let steps = width / step - 1;
                for index in 0..length / step {
                    let phase = index % (2 * steps);
                    let across = offset + phase.min(2 * steps - phase) * step;
                    mark(index * step..(index + 1) * step, across..across + step)?;
                }
                continue;
            }
            // A line without a width takes no room, but Word shows a hairline.
            let across = offset..offset + width.max(points(1));
            let pattern = dashes(line.style);
            if pattern.is_empty() || width == 0 {
                mark(0..length, across)?;
                continue;
            }
            let mut at = 0;
            for (index, count) in pattern.iter().cycle().enumerate() {
                if at >= length {
                    break;
                }
                let end = (at + count * width).min(length);
                if index % 2 == 0 {
                    mark(at..end, across.clone())?;
                }
                at = end;
            }
        }
        Ok(())
    }

    fn fill(&mut self, look: &Decoration, x: Range<i64>, y: Range<i64>) -> Result<()> {
        match look.fill {
            Some(color) => self.piece(x, y, color),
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
            from = top + raised - edge.map_or(0, space);
            upper = from - edge.map_or(0, |line| strokes(line).1);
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
        let y = self.y + space(line);
        let bottom = y + strokes(line).1;
        self.level(line, &open, y)?;
        self.sides(&open, bottom)?;
        let [_, right] = open.widths();
        if line.shadow {
            let depth = strokes(line).1;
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
    /// Thickness of the left and right edge where they are drawn.
    fn widths(&self) -> [i64; 2] {
        let width = |line, from: Option<i64>| {
            shown(line)
                .filter(|_| from.is_some())
                .map_or(0, |line| strokes(line).1)
        };
        [
            width(self.look.borders.left, self.from[0]),
            width(self.look.borders.right, self.from[1]),
        ]
    }
}
