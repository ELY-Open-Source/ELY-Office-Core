//! Page borders and line numbers, drawn when a page is finished. Measured in Word 16.0.20625.
use std::ops::Range;

use eoc_model::{
    Alignment, BorderPages, EMU_PER_PT, Format, LineRestart, ParagraphBorder, RuleStyle, Section,
    StyleKind, TextFormat,
};

use super::decoration::{DOT, Stroke, cut, marks, nearest, shown, strokes};
use super::runs::Content;
use super::{Pager, PaginationError, PrintedRect, Result, emu};
use crate::page_layout;

/// The numbers that one page shows.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Numbers {
    lines: Vec<Number>,
    format: Format,
}

#[derive(Clone, PartialEq)]
struct Number {
    /// The place of the line in the flow of the page.
    line: usize,
    value: u32,
    /// The end of the number that faces the text.
    at: i64,
    rtl: bool,
}

/// Word fills the gaps of compound lines around a page with the ground of its window, which is dark
/// only while Windows shows programs dark.
const GAP: [u8; 3] = [255; 3];

/// One side of a border with its lines from outside to inside.
struct Side {
    line: ParagraphBorder,
    strokes: Vec<Stroke>,
    /// Where the line begins on the outer side.
    outer: i64,
    /// The room for all lines.
    width: i64,
    /// The right or the lower side, whose lines follow each other backwards.
    far: bool,
}

impl Side {
    /// Places of a stroke, from the smaller to the larger one.
    fn across(&self, offset: i64, width: i64) -> Range<i64> {
        if self.far {
            self.outer - offset - width..self.outer - offset
        } else {
            self.outer + offset..self.outer + offset + width
        }
    }

    /// Whether its lines meet those of the other side like frames inside each other.
    fn frames(&self, other: &Self) -> bool {
        (self.line.style, self.line.width_eighth_pt)
            == (other.line.style, other.line.width_eighth_pt)
    }
}

impl Pager<'_> {
    fn number_format(&self) -> Result<Format> {
        let mut format = match &self.model.word_settings().normal_style {
            Some(key) => match self.model.style_by_key(key) {
                Some(id) => self.model.resolve_style(id)?,
                None => self.model.default_format().clone(),
            },
            None => self.model.default_format().clone(),
        };
        for id in self.model.style_ids() {
            if let Some(name) = self.model.named_style(id)?
                && name.kind == StyleKind::Character
                && name.name.eq_ignore_ascii_case("line number")
            {
                format.overlay(&self.model.style(id)?.format);
                break;
            }
        }
        Ok(format)
    }

    /// Counts the lines of all pages. A section without numbers ends a count that goes on.
    pub(super) fn count_lines(&self) -> Result<Vec<Numbers>> {
        let mut pages = vec![Numbers::default(); self.pages.len()];
        let sections = self.running.sections();
        if sections
            .iter()
            .all(|(_, section)| section.line_numbers.is_none())
        {
            return Ok(pages);
        }
        let format = self.number_format()?;
        let (mut count, mut last) = (0_u32, None::<(usize, usize)>);
        for (index, (page, numbers)) in self.pages.iter().zip(&mut pages).enumerate() {
            for (line, flow) in page.flow.iter().enumerate() {
                let (Some([left, right]), Some(owner)) = (flow.counted, flow.section) else {
                    continue;
                };
                let known = last.filter(|&(_, at)| sections[at].0 == owner);
                let at = match known {
                    Some((_, at)) => Some(at),
                    None => sections.iter().position(|&(id, _)| id == owner),
                };
                let Some((at, rules)) =
                    at.and_then(|at| sections[at].1.line_numbers.map(|rules| (at, rules)))
                else {
                    continue;
                };
                let fresh = last.is_none_or(|(before, old)| match rules.restart {
                    LineRestart::Page => before != index,
                    LineRestart::Section => old != at,
                    LineRestart::Never => sections[(old + 1).min(at)..at]
                        .iter()
                        .any(|(_, section)| section.line_numbers.is_none()),
                });
                if fresh {
                    count = rules.start;
                }
                last = Some((index, at));
                count = count.checked_add(1).ok_or(PaginationError::ResourceLimit)?;
                if !count.is_multiple_of(u32::from(rules.every)) {
                    continue;
                }
                let automatic = if sections[at].1.columns.len() > 1 {
                    9 * EMU_PER_PT
                } else {
                    18 * EMU_PER_PT
                };
                let distance = rules.distance.map_or(automatic, emu);
                let rtl = self.model.resolved_paragraph(flow.object)?.1.bidi == Some(true);
                numbers.lines.push(Number {
                    line,
                    value: count,
                    at: if rtl {
                        right.saturating_add(distance)
                    } else {
                        left.saturating_sub(distance)
                    },
                    rtl,
                });
            }
            if !numbers.lines.is_empty() {
                numbers.format.clone_from(&format);
            }
        }
        Ok(pages)
    }

    /// Writes the numbers on the baselines of their lines. One that the paper does not hold is left out.
    pub(super) fn print_numbers(&mut self, index: usize, numbers: &Numbers) -> Result<()> {
        let Some(owner) = self.pages[index].section else {
            return Ok(());
        };
        for number in &numbers.lines {
            let page = &self.pages[index];
            let baseline = page
                .flow
                .get(number.line)
                .and_then(|flow| page.lines.get(flow.runs.start))
                .ok_or(PaginationError::InvalidGeometry)?
                .baseline;
            let paper = page.width;
            let text = number.value.to_string();
            self.charge(text.len())?;
            let mut content = Content::plain(owner, &text);
            let format = TextFormat {
                bytes: 0..text.len(),
                format: numbers.format.clone(),
            };
            content.styled(&self.options.default_style, vec![format]);
            let (mut lines, _) = self.fixed_lines(&content, paper, Alignment::Start, None, None)?;
            let Some(line) = lines.pop_front() else {
                continue;
            };
            let width = line.line.advance;
            let start = if number.rtl {
                number.at
            } else {
                number.at - width
            };
            let top = baseline - line.line.ascent;
            if start < 0 || start + width > paper || top < 0 {
                continue;
            }
            let band = start..start + width;
            self.emit(index, &content, line, band, top, Alignment::Start)?;
        }
        Ok(())
    }

    fn paint(
        &mut self,
        index: usize,
        (x, y): (Range<i64>, Range<i64>),
        color: [u8; 3],
    ) -> Result<()> {
        let (width, height) = (self.pages[index].width, self.pages[index].height);
        let (left, right) = (x.start.max(0), x.end.min(width));
        let (top, bottom) = (y.start.max(0), y.end.min(height));
        if left >= right || top >= bottom {
            return Ok(());
        }
        let rect = PrintedRect {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
            color,
        };
        self.rect(index, rect)
    }

    /// The border of a page. `running` tells whether it has a header and a footer.
    pub(super) fn edge_page(
        &mut self,
        index: usize,
        section: &Section,
        running: [bool; 2],
    ) -> Result<()> {
        let Some(borders) = section.borders else {
            return Ok(());
        };
        let page = &self.pages[index];
        let first = page.in_section == 1;
        if borders.pages == BorderPages::First && !first
            || borders.pages == BorderPages::NotFirst && first
        {
            return Ok(());
        }
        let size = [page.width, page.height];
        let layout = page_layout(section, page.physical)?;
        let inside = self.model.word_settings().borders_leave_out;
        let mut text = [
            [emu(layout.body_x.start), emu(layout.body_x.end)],
            [emu(layout.body_y.start), emu(layout.body_y.end)],
        ];
        if running[0] && !inside[0] {
            text[1][0] = emu(section.page.header);
        }
        if running[1] && !inside[1] {
            text[1][1] = size[1] - emu(section.page.footer);
        }
        let lines = [
            [borders.lines.left, borders.lines.right],
            [borders.lines.top, borders.lines.bottom],
        ];
        // For both directions the two sides, and where the lines of the other direction end.
        let mut sides: [[Option<Side>; 2]; 2] = Default::default();
        let mut ends = [[0; 2]; 2];
        for axis in 0..2 {
            for far in [false, true] {
                let edge = text[axis][usize::from(far)];
                let paper = if far { nearest(size[axis]) } else { 0 };
                let sign = if far { 1 } else { -1 };
                let Some(line) = shown(lines[axis][usize::from(far)]) else {
                    ends[axis][usize::from(far)] = if borders.from_text {
                        nearest(edge)
                    } else {
                        paper
                    };
                    continue;
                };
                let (mut found, width) = strokes(line, cut);
                if far && !borders.mirrored {
                    for stroke in &mut found {
                        stroke.offset = width - stroke.offset - stroke.width;
                    }
                    found.reverse();
                }
                let space = i64::from(line.space_pt) * EMU_PER_PT;
                let outer = if borders.from_text {
                    nearest(edge + sign * space) + sign * width
                } else {
                    // A shadow takes its room at the right and below, and Word keeps as much on the other sides.
                    let shadow = if line.shadow { width } else { 0 };
                    paper - sign * (cut(space) + shadow)
                };
                ends[axis][usize::from(far)] = outer;
                sides[axis][usize::from(far)] = Some(Side {
                    line,
                    strokes: found,
                    outer,
                    width,
                    far,
                });
            }
        }
        for axis in 0..2 {
            let other = 1 - axis;
            for side in sides[axis].iter().flatten() {
                let level = axis == 1;
                // Unlike lines do not meet in a corner: the upper and the lower ones run through it.
                let length = |at: usize, gap: bool| {
                    let span = |far: usize| match &sides[other][far] {
                        Some(next) if next.frames(side) => {
                            let own = next.strokes[at];
                            let own = own.offset + if gap { own.width } else { 0 };
                            if far == 0 {
                                next.outer + own
                            } else {
                                next.outer - own
                            }
                        }
                        Some(next) if level => next.outer,
                        Some(next) if far == 0 => next.outer + next.width,
                        Some(next) => next.outer - next.width,
                        None => ends[other][far],
                    };
                    span(0)..span(1)
                };
                for (at, &stroke) in side.strokes.iter().enumerate() {
                    let along = length(at, false);
                    let across = side.across(stroke.offset, stroke.width.max(DOT));
                    let from = if level {
                        (along.start, across.start)
                    } else {
                        (across.start, along.start)
                    };
                    let plain = Stroke {
                        offset: 0,
                        ..stroke
                    };
                    let size = along.end - along.start;
                    for (x, y, color) in marks(side.line, plain, level, from, size) {
                        self.paint(index, (x, y), color)?;
                    }
                    let end = stroke.offset + stroke.width;
                    let next = side.strokes.get(at + 1).map_or(end, |next| next.offset);
                    if next > end && side.line.style != RuleStyle::DoubleWave {
                        let (along, across) = (length(at, true), side.across(end, next - end));
                        let place = if level {
                            (along, across)
                        } else {
                            (across, along)
                        };
                        self.paint(index, place, GAP)?;
                    }
                }
            }
        }
        self.shade_edge(index, &sides, ends)
    }

    /// The shadow at the right and below.
    fn shade_edge(
        &mut self,
        index: usize,
        sides: &[[Option<Side>; 2]; 2],
        ends: [[i64; 2]; 2],
    ) -> Result<()> {
        for axis in 0..2 {
            let Some(side) = sides[axis][1].as_ref().filter(|side| side.line.shadow) else {
                continue;
            };
            let depth = strokes(side.line, cut).1;
            let other = ends[1 - axis];
            let (across, along) = (
                side.outer..side.outer + depth,
                other[0] + depth..other[1] + depth,
            );
            let place = if axis == 0 {
                (across, along)
            } else {
                (along, across)
            };
            self.paint(index, place, [0; 3])?;
        }
        Ok(())
    }
}
