//! Lines of data labels, and the places of labels at the rim of a pie. Measured in Excel 16.0.20625.
use super::{Builder, Point, Result, ink};
use eoc_text::Paragraph;
use std::f64::consts::{FRAC_PI_2, PI};

/// The space around the text of a label in its box, beside and above it, in points.
pub(super) const INSETS: [f64; 2] = [3., 1.5];
/// The largest box of a label as a part of the chart.
const LARGEST: [f64; 2] = [0.2, 0.5];
const CUT: char = '\u{2026}';

#[derive(Clone, Copy)]
pub(super) enum Rim {
    Inside,
    Outside,
    /// Outside without a gap, where a label goes that finds no place in its slice.
    Touching,
}

/// The room in points that a label needs in a slice of a disc with depth before Excel leaves it there.
/// Measured between 2.6 and 5.2.
const ROOM: f64 = 4.;

/// A slice as it stands in the picture, for its label.
#[derive(Clone, Debug)]
pub(super) struct Slice {
    /// Its part of the whole.
    pub fraction: f64,
    /// Where its sides meet, and the middle and the ends of its arc.
    pub tip: Point,
    pub arc: Point,
    pub ends: [Point; 2],
    /// The middle of the slice itself.
    pub center: Point,
    /// The middle of the pie and of the arc where labels stand outside. In front of a disc with
    /// depth that is the lower rim.
    pub outside: [Point; 2],
    /// Its direction on the pie, and how far the pie reaches beside and above its middle.
    pub angle: f64,
    pub radii: [f64; 2],
    /// The whole rim around the slice where depth foreshortens it. Empty for a circle.
    pub rim: Vec<Point>,
}

/// The direction clockwise from the top, and the distance.
fn toward(from: Point, to: Point) -> (f64, f64) {
    let (x, y) = (to.x - from.x, from.y - to.y);
    (x.atan2(y), x.hypot(y))
}

/// The sides of a slice, as far as a label can touch them. Both sides of half a circle are one line,
/// so a little less stands for it and for all above.
pub(super) fn sides(angle: f64, fraction: f64) -> [f64; 2] {
    let side = (fraction * PI).min(0.999 * FRAC_PI_2);
    [angle - side, angle + side]
}

impl Slice {
    /// The middle of a label at the rim. The gap outside is a fit for circles from 50 to 160 points.
    pub fn beside(&self, half: [f64; 2], place: Rim) -> Point {
        let pt = ink::PX_PER_PT;
        let [wide, high] = half.map(|half| half / pt);
        let [middle, rim] = match place {
            Rim::Inside => [self.tip, self.arc],
            Rim::Outside | Rim::Touching => self.outside,
        };
        let (angle, radius) = toward(middle, rim);
        let (sin, cos) = angle.sin_cos();
        let (right, up) = (sin.abs(), cos.abs());
        let [x, y] = match place {
            Rim::Inside => {
                let back = 3. + radius / pt / 48. + (wide / right).min(high / up);
                [-back * right, -back * up]
            }
            Rim::Outside => {
                let [across, along] = self.radii.map(|r| r / pt * (0.02 + 0.000_125 * r / pt));
                let slide = [(3. * right / up).min(1.), (up / right).min(1.)];
                let (sin, cos) = self.angle.sin_cos();
                [
                    1.3 * across * sin.abs() + wide * slide[0],
                    along * cos.abs() + high * slide[1],
                ]
            }
            Rim::Touching => {
                let slide = [(right / up).min(1.), (up / right).min(1.)];
                [wide * slide[0] - right, high * slide[1] - up]
            }
        };
        Point {
            x: rim.x + x * sin.signum() * pt,
            y: rim.y - y * cos.signum() * pt,
        }
    }

    /// Whether Excel leaves a text in the slice.
    pub fn holds(&self, half: [f64; 2]) -> bool {
        let least = if self.rim.is_empty() { 0. } else { ROOM };
        self.inside(half, 0.).1 >= least
    }

    /// The place that Excel chooses in the slice, and the way from where the label touches both
    /// sides. Less than nothing means that the slice is too narrow.
    pub fn inside(&self, half: [f64; 2], margin: f64) -> (Point, f64) {
        let pt = ink::PX_PER_PT;
        let (angle, radius) = toward(self.tip, self.arc);
        let sides = self.ends.map(|end| toward(self.tip, end).0);
        let half = half.map(|half| half / pt);
        let ([x, y], way) = if self.rim.is_empty() {
            in_slice(radius / pt - margin, angle, sides, half)
        } else {
            let (sin, cos) = angle.sin_cos();
            let [x, y] = corner(sides, half);
            let way = self.way_to_rim([x, y], [sin, cos], half) - margin;
            ([x + way * sin, y + way * cos], way)
        };
        let at = Point {
            x: self.tip.x + x * pt,
            y: self.tip.y - y * pt,
        };
        (at, way)
    }

    /// How far a label can move before its box meets the rim as it is drawn, in points.
    fn way_to_rim(&self, start: [f64; 2], way: [f64; 2], half: [f64; 2]) -> f64 {
        let pt = ink::PX_PER_PT;
        let from = |p: &Point| [(p.x - self.tip.x) / pt, (self.tip.y - p.y) / pt];
        let next = self.rim.iter().skip(1).chain(self.rim.first());
        let edges = self.rim.iter().zip(next).filter_map(|(one, other)| {
            let ([x, y], [u, v]) = (from(one), from(other));
            let length = (u - x).hypot(v - y);
            // The rim runs clockwise, so this points away from its middle.
            let out = [(y - v) / length, (u - x) / length];
            let speed = out[0] * way[0] + out[1] * way[1];
            let free = out[0] * (x - start[0]) + out[1] * (y - start[1])
                - out[0].abs() * half[0]
                - out[1].abs() * half[1];
            (length > 1e-9 && speed > 1e-9).then(|| free / speed)
        });
        edges.fold(f64::MAX, f64::min)
    }
}

/// The middle of a label that touches both sides of its slice.
fn corner([first, second]: [f64; 2], half: [f64; 2]) -> [f64; 2] {
    let reach = |at: f64| at.cos().abs() * half[0] + at.sin().abs() * half[1];
    let [one, two] = [reach(first), reach(second)];
    let between = (second - first).sin();
    [
        (one * second.sin() + two * first.sin()) / between,
        (one * second.cos() + two * first.cos()) / between,
    ]
}

/// The same from the middle of the pie, to the right and up.
pub(super) fn in_slice(
    radius: f64,
    angle: f64,
    sides: [f64; 2],
    half: [f64; 2],
) -> ([f64; 2], f64) {
    let start = corner(sides, half);
    let way = radius - (start[0].abs() + half[0]).hypot(start[1].abs() + half[1]);
    let (sin, cos) = angle.sin_cos();
    ([start[0] + way * sin, start[1] + way * cos], way)
}

/// Whether a line ends within a word. Ideographs may stand apart.
fn splits_word(text: &str, at: usize) -> bool {
    let before = text[..at].chars().next_back();
    let after = text[at..].chars().next();
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() && c < '\u{2e80}');
    word(before) && word(after)
}

fn joined(lines: &[String]) -> String {
    let lines: Vec<_> = lines.iter().map(|line| line.trim_end()).collect();
    lines.join("\n")
}

impl Builder<'_> {
    pub(super) fn text_size(&mut self, text: &str, font: &ink::Font) -> Result<[f64; 2]> {
        let mut size = [0_f64; 2];
        for line in text.split('\n') {
            let (wide, high) = self.measure(line, font)?;
            size[0] = size[0].max(wide * font.em);
            size[1] += high * font.em;
        }
        Ok(size)
    }

    /// The lines of a text in a limited width, and whether one of them ends within a word.
    pub(super) fn lines_within(
        &mut self,
        text: &str,
        font: &ink::Font,
        limit: f64,
    ) -> Result<(Vec<String>, bool)> {
        let size = font.style.size_emu;
        let limit = (limit / font.em * size as f64).max(1.) as i64;
        let mut paragraph = Paragraph::new(limit, size);
        paragraph.compress = false;
        paragraph.word_metrics = true;
        let shaped = self.fonts.layout(text, &font.style, &[], &paragraph)?;
        let split = shaped.lines.iter().any(|l| splits_word(text, l.bytes.end));
        let lines = shaped.lines.iter();
        let lines = lines.map(|line| text[line.bytes.clone()].to_owned());
        Ok((lines.collect(), split))
    }

    /// Breaks the text of a label into lines, and cuts what is too high for the chart. The text of
    /// an upright label runs along the height of the chart.
    pub(super) fn label_lines(
        &mut self,
        text: &str,
        font: &ink::Font,
        upright: bool,
    ) -> Result<String> {
        let pt = ink::PX_PER_PT;
        let chart = [
            self.whole.right - self.whole.left,
            self.whole.bottom - self.whole.top,
        ];
        let largest = [0, 1].map(|i| LARGEST[i] * chart[i]);
        let [wide, high] = if upright {
            [largest[1], largest[0]]
        } else {
            largest
        };
        let [wide, high] = [wide - 2. * INSETS[0] * pt, high - 2. * INSETS[1] * pt];
        let (mut lines, _) = self.lines_within(text, font, wide)?;
        let step = self.measure(text, font)?.1 * font.em;
        let most = ((high / step) as usize).max(1);
        if lines.len() > most {
            lines.truncate(most);
            let last = lines.pop().unwrap_or_default();
            lines.push(self.cut(&last, font, wide)?);
        }
        Ok(joined(&lines))
    }

    /// Leaves out whole words first. At least one character stays.
    fn cut(&mut self, line: &str, font: &ink::Font, limit: f64) -> Result<String> {
        let mut kept = line.trim_end();
        let mut gap = if kept.len() < line.len() { " " } else { "" };
        loop {
            let text = format!("{kept}{gap}{CUT}");
            if self.measure(&text, font)?.0 * font.em <= limit {
                return Ok(text);
            }
            if let Some((rest, _)) = kept.rsplit_once(char::is_whitespace) {
                (kept, gap) = (rest.trim_end(), " ");
            } else if !gap.is_empty() {
                gap = "";
            } else {
                match kept.char_indices().next_back() {
                    Some((at, _)) if at > 0 => kept = &kept[..at],
                    _ => return Ok(text),
                }
            }
        }
    }

    /// The same text in narrower lines, if its words allow that and the chart is high enough.
    pub(super) fn narrower(
        &mut self,
        text: &str,
        font: &ink::Font,
        width: f64,
    ) -> Result<Option<String>> {
        let (lines, split) = self.lines_within(text, font, width - 0.01 * font.em)?;
        let narrow = joined(&lines);
        let [wide, high] = self.text_size(&narrow, font)?;
        let most = LARGEST[1] * (self.whole.bottom - self.whole.top);
        Ok((!split && wide < width && high <= most).then_some(narrow))
    }
}
