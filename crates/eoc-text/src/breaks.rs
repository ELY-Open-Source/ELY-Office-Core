use std::ops::Range;

use unicode_linebreak::{BreakClass, break_property, linebreaks};
use unicode_segmentation::UnicodeSegmentation;

use crate::{LayoutError, Paragraph, TabAlignment, TabLeader};

mod spacing;
mod tabs;
pub(crate) use spacing::{EastAsian, Hints, justify, western};

#[cfg(test)]
mod tests;

#[derive(Clone, Debug)]
pub(crate) struct Unit {
    pub bytes: Range<usize>,
    pub advance: i64,
    pub hyphen: i64,
    pub ruby: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Line {
    pub units: Range<usize>,
    pub advances: Vec<i64>,
    pub hyphenated: bool,
    pub hanging: i64,
    pub leaders: Vec<(usize, TabLeader)>,
    last_tab: TabAlignment,
    pub insets: Vec<i64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Edge {
    Locked,
    Emergency,
    Allowed,
    Hyphen,
    Required,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Width {
    Fixed,
    Punctuation,
    Space,
    Tab,
    Zero,
}

struct Rule {
    width: Width,
    edge: Edge,
    automatic: bool,
    gap: i64,
    shrink: [i64; 2],
    hanging: bool,
}

fn class(ch: char) -> BreakClass {
    break_property(ch as u32)
}

/// Stands for a typed break that ends no line. It has no width and keeps the directions on both sides
/// apart. Documents cannot hold it.
pub const PASSED_BREAK: char = '\u{1f}';

pub fn hard(ch: char) -> bool {
    use BreakClass::{CarriageReturn, LineFeed, Mandatory, NextLine};
    // Bidi paragraph separators must end a line even when UAX #14 treats them as marks.
    matches!(ch, '\u{1c}'..='\u{1e}')
        || matches!(class(ch), Mandatory | CarriageReturn | LineFeed | NextLine)
}

fn width(ch: char) -> Width {
    use BreakClass::{ClosePunctuation, OpenPunctuation, Space, WordJoiner, ZeroWidthSpace};
    let property = class(ch);
    if ch == '\t' {
        Width::Tab
    } else if hard(ch)
        || matches!(ch, '\u{ad}' | PASSED_BREAK)
        || matches!(property, WordJoiner | ZeroWidthSpace)
    {
        Width::Zero
    } else if property == Space {
        Width::Space
    } else if matches!(ch, '\u{3000}'..='\u{303f}' | '\u{fe10}'..='\u{fe48}' | '\u{ff01}'..='\u{ff60}')
        && (matches!(
            property,
            OpenPunctuation | ClosePunctuation | BreakClass::Exclamation
        ) || matches!(ch, '：' | '；' | '・'))
    {
        Width::Punctuation
    } else {
        Width::Fixed
    }
}

fn wide(ch: char) -> bool {
    matches!(ch, '\u{2e80}'..='\u{a4cf}' | '\u{ac00}'..='\u{d7af}' | '\u{f900}'..='\u{faff}'
        | '\u{fe30}'..='\u{fe4f}' | '\u{ff00}'..='\u{ffef}' | '\u{20000}'..='\u{3ffff}')
}

fn edge(
    cluster: &str,
    ch: char,
    next: Option<char>,
    allowed: bool,
    hyphen: bool,
    p: &Paragraph,
) -> Edge {
    use BreakClass::{
        After, BeforeAndAfter, CloseParenthesis, ClosePunctuation, ConditionalJapaneseStarter,
        Exclamation, Hyphen, InfixSeparator, Inseparable, NonBreakingGlue, NonStarter,
        OpenPunctuation, Space, WordJoiner, ZeroWidthSpace,
    };
    let Some(next) = next else {
        return Edge::Required;
    };
    if hard(ch) {
        return Edge::Required;
    }
    let left = class(ch);
    let right = class(next);
    // Emergency wrapping must still honor glue, joiners and strict line-edge prohibitions.
    if hard(next)
        || matches!(left, WordJoiner | NonBreakingGlue)
        || matches!(right, WordJoiner | NonBreakingGlue | Space | ZeroWidthSpace)
        || cluster.ends_with('\u{200d}')
        || ((right == After || right == Hyphen) && next != '\t')
        || (left == BeforeAndAfter && right == BeforeAndAfter)
    {
        return Edge::Locked;
    }
    let restricted = left == OpenPunctuation
        || matches!(ch, '‘' | '“')
        || matches!(
            right,
            ClosePunctuation
                | CloseParenthesis
                | Exclamation
                | NonStarter
                | ConditionalJapaneseStarter
                | Inseparable
                | InfixSeparator
        )
        || matches!(next, '’' | '”');
    // Without the rule a mark may leave ideographs on a slide, but never a word such as "don’t".
    let word = if p.slide {
        !(wide(ch) || wide(next))
    } else {
        ch.is_ascii() && next.is_ascii()
    };
    if restricted && (p.kinsoku || word) {
        Edge::Locked
    } else if restricted {
        Edge::Allowed
    } else if ch == '\u{ad}' {
        Edge::Hyphen
    } else if allowed {
        Edge::Allowed
    } else if hyphen && !ch.is_whitespace() && !next.is_whitespace() {
        Edge::Hyphen
    } else if p.word_wrap {
        Edge::Emergency
    } else {
        Edge::Locked
    }
}

fn rules(
    text: &str,
    units: &[Unit],
    p: &Paragraph,
    hints: &[Hints],
) -> Result<Vec<Rule>, LayoutError> {
    let mut unicode = linebreaks(text).peekable();
    let mut points = p.hyphens.iter().copied().peekable();
    let mut previous = None;
    let mut rules = Vec::new();
    rules
        .try_reserve_exact(units.len())
        .map_err(|_| LayoutError::ResourceLimit)?;
    let mut start = 0;
    for (offset, cluster) in text.grapheme_indices(true) {
        let unit = units.get(rules.len()).ok_or(LayoutError::InvalidRange)?;
        let ch = cluster.chars().next().ok_or(LayoutError::InvalidRange)?;
        let end = offset + cluster.len();
        let single = offset == start && unit.bytes.end == end;
        let hyphen = points.next_if_eq(&end).is_some();
        if unit.bytes.start != start
            || unit.bytes.end < end
            || (!single && (hard(ch) || matches!(ch, '\t' | '\u{ad}')))
            || (hyphen && end == text.len())
        {
            return Err(LayoutError::InvalidRange);
        }
        // Interior grapheme boundaries in a ligature or a ruby group cannot split the unit.
        if unit.bytes.end != end {
            continue;
        }
        if unit.advance < 0 || unit.hyphen < 0 {
            return Err(LayoutError::InvalidMetric);
        }
        let mut allowed = false;
        while let Some((byte, _)) = unicode.next_if(|&(byte, _)| byte <= end) {
            allowed = byte == end;
        }
        let hint = hints.get(rules.len()).copied().unwrap_or_default();
        let hyphen = hyphen && !hint.inline;
        let width = if single && !unit.ruby {
            width(ch)
        } else {
            Width::Fixed
        };
        let first = text[start..end]
            .chars()
            .next()
            .ok_or(LayoutError::InvalidRange)?;
        let gap = previous.map_or(0, |left| spacing::gap(left, (first, hint), p));
        previous = Some((ch, hint));
        rules.push(Rule {
            width,
            edge: edge(cluster, ch, text[end..].chars().next(), allowed, hyphen, p),
            automatic: hyphen && ch != '\u{ad}',
            gap,
            shrink: if single && !unit.ruby {
                spacing::shrink(ch, hint, width, unit.advance)
            } else {
                [0; 2]
            },
            hanging: p.hanging && single && !unit.ruby && hint.language.hang(ch),
        });
        start = end;
    }
    if rules.len() != units.len() || points.next().is_some() {
        return Err(LayoutError::InvalidRange);
    }
    Ok(rules)
}

struct Plan<'a> {
    text: &'a str,
    units: &'a [Unit],
    rules: &'a [Rule],
    paragraph: &'a Paragraph,
}

impl Plan<'_> {
    /// What this unit loses at the end of a line.
    fn slack(&self, index: usize) -> i128 {
        let boxes = &self.paragraph.inline_boxes;
        if boxes.is_empty() {
            return 0;
        }
        let start = self.units[index].bytes.start;
        boxes
            .binary_search_by_key(&start, |object| object.byte)
            .map_or(0, |found| i128::from(boxes[found].gap))
    }

    fn shrink(&self, index: usize, first: usize, squeeze: bool) -> i64 {
        let rule = &self.rules[index];
        let p = self.paragraph;
        if rule.width == Width::Punctuation {
            if !(index == first && p.top_line_punct || squeeze && p.compress) {
                return 0;
            }
        } else if !(squeeze && p.compress_kana) {
            return 0;
        }
        rule.shrink.iter().sum()
    }

    fn amount(&self, index: usize, x: i128, shrink: i64) -> Result<tabs::Advance, LayoutError> {
        let width = match self.rules[index].width {
            Width::Tab => {
                return tabs::Field {
                    text: self.text,
                    units: &self.units[index + 1..],
                    rules: &self.rules[index + 1..],
                }
                .next(x, self.paragraph);
            }
            Width::Zero => 0,
            _ => self.units[index].advance - shrink,
        };
        Ok(tabs::Advance {
            width,
            ..tabs::Advance::default()
        })
    }

    /// Width of the text, width of the spaces in it and their number, without spaces at the end.
    fn content(&self, range: Range<usize>) -> [i128; 3] {
        let (mut x, mut spaces, mut count) = (0, 0, 0);
        let mut found = [0; 3];
        for i in range.clone() {
            let rule = &self.rules[i];
            let advance = i128::from(self.units[i].advance);
            x += advance
                + if i > range.start {
                    i128::from(rule.gap)
                } else {
                    0
                };
            if rule.width == Width::Space {
                spaces += advance;
                count += 1;
            } else if rule.width != Width::Zero {
                found = [x - self.slack(i), spaces, count];
            }
        }
        found
    }

    /// The end of a justified line that takes one more word than fits. Measured in Word: no space gives up
    /// more than a quarter of its width, or more than half of what it would gain without the word.
    fn squeezed(&self, start: usize, end: usize) -> Option<usize> {
        let p = self.paragraph;
        if !p.squeeze_spaces || p.justify != crate::Justification::Justify {
            return None;
        }
        let ends = |&i: &usize| {
            matches!(
                self.rules[i].edge,
                Edge::Allowed | Edge::Hyphen | Edge::Required
            )
        };
        let next = (end..self.units.len()).find(ends)? + 1;
        // What Word does at a paragraph end, with tabs or with East Asian text has not been measured.
        let plain = |i: usize| {
            let text = &self.text[self.units[i].bytes.clone()];
            matches!(
                self.rules[i].width,
                Width::Fixed | Width::Punctuation | Width::Space
            ) && !text.chars().any(spacing::east)
        };
        if next == self.units.len()
            || self.rules[next - 1].edge != Edge::Allowed
            || !(start..next).all(plain)
        {
            return None;
        }
        let limit = i128::from(p.limit);
        let [short, _, few] = self.content(start..end);
        let [long, spaces, many] = self.content(start..next);
        let missing = long - limit;
        let fits = missing > 0 && 4 * missing <= spaces;
        (fits && 2 * missing * few <= (limit - short) * many).then_some(next)
    }

    fn line_end(&self, start: usize) -> Result<usize, LayoutError> {
        let limit = i128::from(self.paragraph.limit);
        let mut preferred = None;
        let mut emergency = None;
        let mut word_end = 0;
        let mut x = 0;
        let mut ink = 0;
        for i in start..self.units.len() {
            let rule = &self.rules[i];
            if i > start {
                x += i128::from(rule.gap);
            }
            let amount = self.amount(i, x, self.shrink(i, start, true))?.width;
            let hangs = rule.hanging && i != start && x <= limit;
            x += i128::from(amount);
            // Ordinary trailing spaces retain their measured caret positions outside the margin.
            if !matches!(rule.width, Width::Space | Width::Zero) {
                ink = if hangs {
                    x.min(limit)
                } else {
                    x - self.slack(i)
                };
            }
            if ink > limit
                && let Some(end) = preferred.or(emergency)
            {
                let more = preferred.and_then(|end| self.squeezed(start, end));
                return Ok(more.unwrap_or(end));
            }
            if rule.edge == Edge::Required {
                return Ok(i + 1);
            }
            if rule.edge == Edge::Locked || x == 0 {
                continue;
            }
            // A discretionary break is never an emergency fallback if its mark cannot fit.
            if rule.edge == Edge::Hyphen
                && ((start == 0 && self.paragraph.no_hyphen_on_first_line)
                    || x + i128::from(self.units[i].hyphen) > limit
                    || (rule.automatic
                        && self
                            .paragraph
                            .hyphenation_zone
                            .is_some_and(|zone| limit - word_end <= i128::from(zone))))
            {
                continue;
            }
            if rule.edge == Edge::Allowed {
                word_end = ink;
            }
            if ink > limit {
                return Ok(i + 1);
            }
            if rule.edge == Edge::Emergency {
                emergency = Some(i + 1);
            } else {
                preferred = Some(i + 1);
            }
        }
        Ok(self.units.len())
    }

    fn measure(&self, range: Range<usize>) -> Result<Line, LayoutError> {
        let p = self.paragraph;
        let limit = i128::from(p.limit);
        let last = range.end - 1;
        let mut line = Line {
            hyphenated: self.rules[last].edge == Edge::Hyphen,
            units: range.clone(),
            advances: Vec::new(),
            leaders: Vec::new(),
            last_tab: TabAlignment::Start,
            hanging: 0,
            insets: Vec::new(),
        };
        line.advances
            .try_reserve_exact(range.len())
            .map_err(|_| LayoutError::ResourceLimit)?;
        line.insets
            .try_reserve_exact(range.len())
            .map_err(|_| LayoutError::ResourceLimit)?;
        for squeeze in [false, true] {
            line.advances.clear();
            line.leaders.clear();
            line.insets.clear();
            let mut x = 0;
            let mut ink = 0;
            let mut hanging = 0;
            for (j, i) in range.clone().enumerate() {
                let rule = &self.rules[i];
                if j > 0 {
                    let previous = &mut line.advances[j - 1];
                    *previous = previous
                        .checked_add(rule.gap)
                        .ok_or(LayoutError::ResourceLimit)?;
                    x += i128::from(rule.gap);
                }
                let shrink = self.shrink(i, range.start, squeeze);
                let tabs::Advance {
                    width: amount,
                    leader,
                    alignment,
                } = self.amount(i, x, shrink)?;
                let amount = if i == last {
                    amount - self.slack(i) as i64
                } else {
                    amount
                };
                if rule.width == Width::Tab {
                    line.last_tab = alignment;
                }
                if leader != TabLeader::None && amount > 0 {
                    line.leaders.push((j, leader));
                }
                line.advances.push(amount);
                line.insets.push(shrink);
                let hangs = rule.hanging && j != 0 && x <= limit;
                x += i128::from(amount);
                if !matches!(rule.width, Width::Space | Width::Zero) {
                    hanging = if hangs { (x - limit).max(0) } else { 0 };
                    ink = x - hanging;
                }
            }
            if line.hyphenated {
                x += i128::from(self.units[last].hyphen);
                ink = x;
                hanging = 0;
            }
            if !squeeze && (p.compress || p.compress_kana) && ink > limit {
                continue;
            }
            if x > i128::from(i64::MAX) {
                return Err(LayoutError::ResourceLimit);
            }
            line.hanging = hanging as i64;
            if line.hyphenated {
                line.advances[range.len() - 1] += self.units[last].hyphen;
            }
            // Restore as much natural space as the selected tab positions and line edge permit.
            let mut spare = (limit - ink).max(0).min(i128::from(i64::MAX) - x) as i64;
            let mut next_tab = None;
            for (j, i) in range.clone().enumerate().rev() {
                let rule = &self.rules[i];
                if rule.width == Width::Tab {
                    spare = (line.advances[j] - 1).max(0);
                    next_tab = Some(j);
                } else if line.insets[j] > 0 {
                    let restore = spare.min(line.insets[j] - self.shrink(i, range.start, false));
                    line.advances[j] += restore;
                    line.insets[j] -= restore;
                    spare -= restore;
                    if let Some(tab) = next_tab {
                        line.advances[tab] -= restore;
                    }
                    let [before, after] = rule.shrink;
                    line.insets[j] = (i128::from(line.insets[j]) * i128::from(before)
                        / i128::from(before + after)) as i64;
                }
            }
            break;
        }
        Ok(line)
    }
}

pub(crate) fn plan(
    text: &str,
    units: &[Unit],
    paragraph: &Paragraph,
    hints: &[Hints],
) -> Result<Vec<Line>, LayoutError> {
    if paragraph.limit < 0 {
        return Err(LayoutError::InvalidMetric);
    }
    tabs::validate(paragraph)?;
    let rules = rules(text, units, paragraph, hints)?;
    let plan = Plan {
        text,
        units,
        rules: &rules,
        paragraph,
    };
    let mut result = Vec::new();
    let mut start = 0;
    while start < units.len() {
        result
            .try_reserve(1)
            .map_err(|_| LayoutError::ResourceLimit)?;
        let end = plan.line_end(start)?;
        result.push(plan.measure(start..end)?);
        start = end;
    }
    if text.is_empty() || text.ends_with(hard) {
        result
            .try_reserve(1)
            .map_err(|_| LayoutError::ResourceLimit)?;
        result.push(Line {
            units: start..start,
            advances: Vec::new(),
            insets: Vec::new(),
            leaders: Vec::new(),
            last_tab: TabAlignment::Start,
            hanging: 0,
            hyphenated: false,
        });
    }
    Ok(result)
}

#[cfg(test)]
fn lines(
    text: &str,
    units: &[Unit],
    limit: i64,
    stops: &[i64],
    tab: i64,
    hyphens: &[usize],
    compress: bool,
) -> Result<Vec<Line>, LayoutError> {
    let mut p = Paragraph::new(limit, 1);
    p.tabs = stops.to_vec();
    p.tab_interval = tab;
    p.hyphens = hyphens.to_vec();
    p.compress = compress;
    plan(text, units, &p, &[])
}
