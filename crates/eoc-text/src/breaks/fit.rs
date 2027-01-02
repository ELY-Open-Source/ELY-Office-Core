//! How Word 16.0.20625 takes one more letter into a line, and how it fills a justified one. Measured for
//! Chinese and English text in compatibility modes 12 and 15, see tests/word/filled.
use super::{Edge, Line, Plan, Unit, Width};
use crate::{Justification, LayoutError, Paragraph, Squeeze, TabAlignment};
use std::ops::Range;
use unicode_linebreak::BreakClass;

/// What the text after the last tab of a line can give up or take.
#[derive(Default)]
struct Room {
    /// Width of the line without spaces at its end.
    ink: i128,
    last: usize,
    /// First unit after the last tab.
    start: usize,
    /// Empty halves of the marks before the last unit, and that of the last unit.
    marks: i128,
    end: i128,
    spaces: i128,
    gaps: i128,
    /// Sum of the ems of all letters before the last that no gap follows.
    letters: i128,
}

impl Room {
    /// What spaces and gaps give up, in twentieths.
    fn narrow(&self, p: &Paragraph) -> i128 {
        match p.squeeze {
            Squeeze::Balanced => 5 * self.spaces + 10 * self.gaps,
            Squeeze::Half if p.compress => 4 * self.spaces + 10 * self.gaps,
            _ => 0,
        }
    }
}

/// Most for places that share equally.
const EQUAL: i64 = 1 << 40;

/// Shares an amount in proportion to what each place can take at most.
fn spread(amount: i64, most: &[(usize, i64)], mut give: impl FnMut(usize, i64)) {
    let mut left = i128::from(amount.max(0));
    let mut total: i128 = most.iter().map(|&(_, most)| i128::from(most)).sum();
    left = left.min(total);
    for &(at, most) in most.iter().filter(|&&(_, most)| most > 0) {
        let part = left * i128::from(most) / total;
        give(at, part as i64);
        left -= part;
        total -= i128::from(most);
    }
}

impl Plan<'_> {
    /// The empty half that a unit gives up. A mark that begins the line keeps it.
    fn half(&self, index: usize, first: usize) -> i64 {
        if !self.paragraph.compress || index == first {
            return 0;
        }
        self.rules[index].shrink.iter().sum()
    }

    fn room(&self, range: Range<usize>) -> Result<Room, LayoutError> {
        let first = range.start;
        let solid = |&i: &usize| !matches!(self.rules[i].width, Width::Space | Width::Zero);
        let Some(last) = range.clone().rfind(solid) else {
            return Ok(Room {
                last: first,
                start: range.end,
                ..Room::default()
            });
        };
        let mut room = Room {
            last,
            start: first,
            ..Room::default()
        };
        let mut aligned = true;
        let mut inked = false;
        for i in first..=last {
            let rule = &self.rules[i];
            let gap = i128::from(if i > first { rule.gap } else { 0 });
            room.ink += gap;
            let natural = self.shrink(i, first, false);
            let amount = self.amount(i, room.ink, natural)?;
            room.ink += i128::from(amount.width);
            if rule.width == Width::Tab {
                aligned = amount.alignment == TabAlignment::Start;
                inked = false;
                room = Room {
                    ink: room.ink,
                    last,
                    start: i + 1,
                    ..Room::default()
                };
                continue;
            }
            room.gaps += gap;
            if rule.width == Width::Space {
                room.spaces += i128::from(if inked { amount.width } else { 0 });
                continue;
            }
            inked = true;
            let half = i128::from(self.half(i, first));
            if i == last {
                room.ink -= self.slack(i);
                room.end = half;
            } else {
                room.marks += half;
                if self.rules[i + 1].gap == 0 {
                    room.letters += i128::from(rule.asian);
                }
            }
        }
        // A measured end, center or decimal tab anchors the text after it.
        if !aligned {
            room = Room {
                ink: room.ink,
                last,
                start: last + 1,
                ..Room::default()
            };
        }
        Ok(room)
    }

    /// The end of a line that takes one more piece than fits. From mode 15 on the part that marks, gaps and
    /// spaces give up of all they can must not exceed the part that they would gain without the piece.
    /// Before, the line takes the piece if less is missing than would stay empty.
    pub(super) fn taken(&self, start: usize, end: usize) -> Result<Option<usize>, LayoutError> {
        let p = self.paragraph;
        if p.squeeze == Squeeze::Never {
            return Ok(None);
        }
        let ends = |&i: &usize| {
            matches!(
                self.rules[i].edge,
                Edge::Allowed | Edge::Hyphen | Edge::Required
            )
        };
        let Some(next) = (end..self.units.len()).find(ends).map(|i| i + 1) else {
            return Ok(None);
        };
        if self.rules[next - 1].edge == Edge::Hyphen
            || (end..next).any(|i| self.rules[i].width == Width::Tab)
        {
            return Ok(None);
        }
        let limit = i128::from(p.limit);
        let short = self.room(start..end)?;
        let long = self.room(start..next)?;
        let missing = long.ink - limit;
        let empty = limit - short.ink;
        // A mark that hangs over the edge counts as if it gave up all of its width.
        let hangs = self.rules[long.last].hanging && long.last != start;
        let mark = if hangs {
            i128::from(self.units[long.last].advance)
        } else {
            long.end
        };
        let most = 20 * (long.marks + mark) + long.narrow(p);
        let fits = 20 * missing <= most
            && if p.squeeze == Squeeze::Balanced {
                let gain = 64 * short.gaps + 32 * short.spaces + short.letters;
                20 * missing * gain <= 64 * most * empty
            } else {
                // A mark at the end comes with its letter and does not count itself.
                let alone = if mark > 0 {
                    i128::from(self.units[long.last].advance)
                } else {
                    0
                };
                missing - alone <= empty
            };
        Ok(fits.then_some(next))
    }

    /// Takes what is missing from a mark at the end, then from spaces, other marks and automatic gaps.
    pub(super) fn fit(&self, line: &mut Line) -> Result<(), LayoutError> {
        let p = self.paragraph;
        let range = line.units.clone();
        let after = |i: usize| {
            if i + 1 < range.end {
                self.rules[i + 1].gap
            } else {
                0
            }
        };
        line.gaps = range.clone().map(after).collect();
        line.asian = range.clone().map(|i| self.rules[i].asian > 0).collect();
        line.kerned = range.clone().map(|i| self.rules[i].kerned).collect();
        let room = self.room(range.clone())?;
        let missing = room.ink - i128::from(p.limit);
        if missing <= 0 || line.hyphenated || p.squeeze == Squeeze::Never {
            return Ok(());
        }
        let missing = i64::try_from(missing).map_err(|_| LayoutError::ResourceLimit)?;
        let last = room.last;
        let mark = room.end as i64;
        let narrow = room.narrow(p);
        let rest = (room.marks + narrow / 20) as i64;
        let advance = self.units[last].advance;
        let (cut, mut less) = if !self.rules[last].hanging || last == range.start {
            let cut = mark.min(missing);
            (cut, missing - cut)
        } else if missing <= mark {
            line.stretched = true;
            (mark, 0)
        } else if missing <= rest {
            (0, missing)
        } else if missing <= mark + rest {
            (mark, missing - mark)
        } else {
            line.hanging = advance;
            line.stretched = missing < advance;
            (0, (missing - advance).max(0))
        };
        let at = |i: usize| i - range.start;
        let take = |line: &mut Line, i: usize, amount: i64| {
            line.advances[at(i)] -= amount;
            let [before, after] = self.rules[i].shrink;
            line.insets[at(i)] +=
                (i128::from(amount) * i128::from(before) / i128::from(before + after)) as i64;
        };
        if cut > 0 {
            take(line, last, cut);
        }
        let part = match narrow {
            0 => i64::MAX,
            _ if p.squeeze == Squeeze::Balanced => 4,
            _ => 5,
        };
        let spaces: Vec<_> = (room.start..last)
            .skip_while(|&i| matches!(self.rules[i].width, Width::Space | Width::Zero))
            .filter(|&i| self.rules[i].width == Width::Space)
            .map(|i| (i, self.units[i].advance / part))
            .collect();
        spread(less, &spaces, |i, amount| line.advances[at(i)] -= amount);
        less -= less.min(spaces.iter().map(|&(_, most)| most).sum());
        let marks: Vec<_> = (room.start..last)
            .map(|i| (i, self.half(i, range.start)))
            .collect();
        spread(less, &marks, |i, amount| take(line, i, amount));
        less -= less.min(room.marks as i64);
        if narrow == 0 {
            return Ok(());
        }
        let gaps: Vec<_> = (room.start..last).map(|i| (i, after(i) / 2)).collect();
        spread(less, &gaps, |i, amount| {
            line.advances[at(i)] -= amount;
            line.gaps[at(i)] -= amount;
        });
        Ok(())
    }
}

/// Fills a justified line: its spaces grow by half, then its automatic gaps to twice their width. What is
/// left goes to all places after an East Asian letter, after a gap and after a space in equal parts.
pub(super) fn fill(
    text: &str,
    units: &[Unit],
    p: &Paragraph,
    order: &[usize],
    line: &mut Line,
) -> Result<(), LayoutError> {
    if !line.stretched && !regular(text, units, p) {
        return Ok(());
    }
    let at = |index: usize| &text[units[index].bytes.clone()];
    let start = (0..units.len())
        .rfind(|&i| at(i) == "\t")
        .map_or(0, |i| i + 1);
    if line.last_tab != TabAlignment::Start {
        return Ok(());
    }
    let ink = |i: usize| line.advances[i] > 0 && at(i) != " ";
    let Some(first) = (start..units.len()).find(|&i| ink(i)) else {
        return Ok(());
    };
    let end = (first..units.len()).rfind(|&i| ink(i)).unwrap_or(first);
    let extra = p.limit + line.hanging - line.advances[..=end].iter().sum::<i64>();
    if extra <= 0 {
        return Ok(());
    }
    // Before mode 15 the room that a mark at the end leaves in a line that is not justified goes to all letters.
    if p.squeeze == Squeeze::Half && line.hanging == 0 && !regular(text, units, p) {
        let all: Vec<_> = (first..end).map(|i| (i, EQUAL)).collect();
        spread(extra, &all, |i, amount| line.advances[i] += amount);
        return Ok(());
    }
    let mut places = Vec::new();
    let mut plain = true;
    for pair in order.windows(2) {
        let (left, right) = (pair[0], pair[1]);
        let inside = |i| (first..=end).contains(&i) && line.advances[i] > 0;
        if !inside(left) || !inside(right) {
            continue;
        }
        if at(left) == " " {
            places.push(left);
            continue;
        }
        let a = at(left)
            .chars()
            .next_back()
            .ok_or(LayoutError::InvalidRange)?;
        let b = at(right).chars().next().ok_or(LayoutError::InvalidRange)?;
        let locked = |ch| {
            matches!(
                super::class(ch),
                BreakClass::WordJoiner | BreakClass::NonBreakingGlue
            )
        };
        let object = a == '\u{fffc}'
            && (p.inline_boxes)
                .binary_search_by_key(&units[left].bytes.start, |object| object.byte)
                .is_ok();
        // With pair kerning a place beside a Latin letter or a space has a share only if it holds a gap.
        let kerned = line.kerned[left] && line.kerned[right] && line.gaps[left] == 0;
        let takes = match [line.asian[left], line.asian[right]] {
            [true, true] => true,
            [false, false] => false,
            _ => !kerned,
        };
        if takes && !(locked(a) || locked(b) || object) {
            places.push(left);
            plain = false;
        }
    }
    let mut extra = extra;
    if !plain {
        let spaces: Vec<_> = (first..end)
            .filter(|&i| at(i) == " ")
            .map(|i| (i, line.advances[i] / 2))
            .collect();
        let gaps: Vec<_> = (first..end).map(|i| (i, line.gaps[i])).collect();
        for most in [spaces, gaps] {
            spread(extra, &most, |i, amount| line.advances[i] += amount);
            extra -= extra.min(most.iter().map(|&(_, most)| most).sum());
        }
    }
    let even: Vec<_> = places.iter().map(|&i| (i, EQUAL)).collect();
    spread(extra, &even, |i, amount| line.advances[i] += amount);
    Ok(())
}

/// Whether the paragraph asks Word to fill the line.
fn regular(text: &str, units: &[Unit], p: &Paragraph) -> bool {
    let Some(last) = units.last() else {
        return false;
    };
    let goes_on = last.bytes.end < text.len()
        && (p.justify_hard_breaks || !text[last.bytes.clone()].starts_with(super::hard));
    p.justify == Justification::Justify && goes_on
}
