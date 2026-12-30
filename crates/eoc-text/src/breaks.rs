use std::ops::Range;

use unicode_linebreak::{BreakClass, break_property, linebreaks};
use unicode_segmentation::UnicodeSegmentation;

use crate::LayoutError;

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
}

fn class(ch: char) -> BreakClass {
    break_property(ch as u32)
}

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
    } else if hard(ch) || ch == '\u{ad}' || matches!(property, WordJoiner | ZeroWidthSpace) {
        Width::Zero
    } else if property == Space {
        Width::Space
    } else if matches!(ch, '\u{3000}'..='\u{303f}' | '\u{fe10}'..='\u{fe48}' | '\u{ff01}'..='\u{ff60}')
        && matches!(property, OpenPunctuation | ClosePunctuation)
    {
        Width::Punctuation
    } else {
        Width::Fixed
    }
}

fn edge(cluster: &str, ch: char, next: Option<char>, allowed: bool, hyphen: bool) -> Edge {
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
        || matches!(left, WordJoiner | NonBreakingGlue | OpenPunctuation)
        || matches!(ch, '‘' | '“')
        || cluster.ends_with('\u{200d}')
        || matches!(
            right,
            WordJoiner
                | NonBreakingGlue
                | ClosePunctuation
                | CloseParenthesis
                | Exclamation
                | NonStarter
                | ConditionalJapaneseStarter
                | Inseparable
                | InfixSeparator
                | Hyphen
                | Space
                | ZeroWidthSpace
        )
        || matches!(next, '’' | '”')
        || (right == After && next != '\t')
        || (left == BeforeAndAfter && right == BeforeAndAfter)
    {
        Edge::Locked
    } else if ch == '\u{ad}' {
        Edge::Hyphen
    } else if allowed {
        Edge::Allowed
    } else if hyphen && !ch.is_whitespace() && !next.is_whitespace() {
        Edge::Hyphen
    } else {
        Edge::Emergency
    }
}

fn rules(text: &str, units: &[Unit], hyphens: &[usize]) -> Result<Vec<Rule>, LayoutError> {
    let mut unicode = linebreaks(text).peekable();
    let mut points = hyphens.iter().copied().peekable();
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
        rules.push(Rule {
            width: if single && !unit.ruby {
                width(ch)
            } else {
                Width::Fixed
            },
            edge: edge(cluster, ch, text[end..].chars().next(), allowed, hyphen),
        });
        start = end;
    }
    if rules.len() != units.len() || points.next().is_some() {
        return Err(LayoutError::InvalidRange);
    }
    Ok(rules)
}

fn advance(width: Width, measured: i64, x: i128, stops: &[i64], tab: i64, compress: bool) -> i64 {
    match width {
        Width::Zero => 0,
        Width::Tab => {
            let index = stops.partition_point(|&stop| i128::from(stop) <= x);
            if let Some(&stop) = stops.get(index) {
                stop - x as i64
            } else {
                tab - (x % i128::from(tab)) as i64
            }
        }
        Width::Punctuation if compress => measured - measured / 2,
        _ => measured,
    }
}

fn line_end(
    start: usize,
    units: &[Unit],
    rules: &[Rule],
    limit: i128,
    stops: &[i64],
    tab: i64,
    compress: bool,
) -> usize {
    let mut preferred = None;
    let mut emergency = None;
    let mut first = None;
    let mut x = 0;
    let mut ink = 0;
    for i in start..units.len() {
        let rule = &rules[i];
        let unit = &units[i];
        x += i128::from(advance(rule.width, unit.advance, x, stops, tab, compress));
        // Ordinary trailing spaces retain their measured caret positions outside the margin.
        if !matches!(rule.width, Width::Space | Width::Zero) {
            ink = x;
        }
        if ink > limit
            && let Some(end) = preferred.or(emergency).or(first)
        {
            return end;
        }
        if rule.edge == Edge::Required {
            return i + 1;
        }
        if rule.edge == Edge::Locked || x == 0 {
            continue;
        }
        // An oversized indivisible group consumes at least one unit, even at a zero margin.
        if ink > limit {
            return i + 1;
        }
        first.get_or_insert(i + 1);
        match rule.edge {
            Edge::Emergency => emergency = Some(i + 1),
            Edge::Hyphen if x + i128::from(unit.hyphen) > limit => {}
            _ => preferred = Some(i + 1),
        }
    }
    units.len()
}

fn measure(
    units: &[Unit],
    rules: &[Rule],
    limit: i128,
    stops: &[i64],
    tab: i64,
    compress: bool,
    hyphenated: bool,
) -> Result<Vec<i64>, LayoutError> {
    let mut advances = Vec::new();
    advances
        .try_reserve_exact(units.len())
        .map_err(|_| LayoutError::ResourceLimit)?;
    for squeeze in [false, true] {
        advances.clear();
        let mut x = 0;
        let mut ink = 0;
        for (unit, rule) in units.iter().zip(rules) {
            let amount = advance(rule.width, unit.advance, x, stops, tab, squeeze);
            advances.push(amount);
            x += i128::from(amount);
            if !matches!(rule.width, Width::Space | Width::Zero) {
                ink = x;
            }
        }
        if hyphenated {
            let cost = units[units.len() - 1].hyphen;
            x += i128::from(cost);
            ink = x;
        }
        if !squeeze && compress && ink > limit {
            continue;
        }
        if x > i128::from(i64::MAX) {
            return Err(LayoutError::ResourceLimit);
        }
        if hyphenated {
            let last = units.len() - 1;
            advances[last] += units[last].hyphen;
        }
        if !squeeze {
            break;
        }
        // Restore as much natural spacing as possible without shifting a selected tab stop.
        let mut spare = (limit - ink).max(0).min(i128::from(i64::MAX) - x) as i64;
        let mut next_tab = None;
        for i in (0..units.len()).rev() {
            if rules[i].width == Width::Tab {
                spare = advances[i] - 1;
                next_tab = Some(i);
            } else if rules[i].width == Width::Punctuation {
                let restore = spare.min(units[i].advance / 2);
                advances[i] += restore;
                spare -= restore;
                if let Some(tab_index) = next_tab {
                    advances[tab_index] -= restore;
                }
            }
        }
        break;
    }
    Ok(advances)
}

pub(crate) fn lines(
    text: &str,
    units: &[Unit],
    limit: i64,
    stops: &[i64],
    tab: i64,
    hyphens: &[usize],
    compress: bool,
) -> Result<Vec<Line>, LayoutError> {
    if limit < 0
        || tab <= 0
        || stops.first().is_some_and(|&stop| stop <= 0)
        || stops.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err(LayoutError::InvalidMetric);
    }
    let rules = rules(text, units, hyphens)?;
    let limit = i128::from(limit);
    let mut result = Vec::new();
    let mut start = 0;
    while start < units.len() {
        result
            .try_reserve(1)
            .map_err(|_| LayoutError::ResourceLimit)?;
        let end = line_end(start, units, &rules, limit, stops, tab, compress);
        let hyphenated = rules[end - 1].edge == Edge::Hyphen;
        let advances = measure(
            &units[start..end],
            &rules[start..end],
            limit,
            stops,
            tab,
            compress,
            hyphenated,
        )?;
        result.push(Line {
            units: start..end,
            advances,
            hyphenated,
        });
        start = end;
    }
    if text.is_empty() || text.chars().next_back().is_some_and(hard) {
        result
            .try_reserve(1)
            .map_err(|_| LayoutError::ResourceLimit)?;
        result.push(Line {
            units: start..start,
            advances: Vec::new(),
            hyphenated: false,
        });
    }
    Ok(result)
}
