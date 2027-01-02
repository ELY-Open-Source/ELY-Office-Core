use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;
use unicode_bidi::BidiClass::*;
use unicode_bidi::data_source::BidiMatchedOpeningBracket;
use unicode_bidi::{BidiClass, BidiDataSource, BidiInfo, HardcodedBidiData, Level};
use unicode_script::{Script, ScriptExtension, UnicodeScript};
use unicode_segmentation::UnicodeSegmentation;
use unicode_vo::{Orientation, char_orientation};

use crate::LayoutError;

#[cfg(test)]
mod tests;

/// A letter of a script that runs from right to left.
pub fn is_leftward_letter(c: char) -> bool {
    matches!(HardcodedBidiData.bidi_class(c), R | AL)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Item {
    pub bytes: Range<usize>,
    pub level: u8,
    pub script: [u8; 4],
    pub sideways: bool,
}

/// The mark that encloses a digit in a key.
pub(crate) const KEY: char = '\u{20e3}';

/// A character that is shown as a colourful picture, by itself or through the signs behind it. As in Office
/// a digit needs U+FE0F to become a key, and U+FE0E leaves every sign a letter.
pub(crate) fn emoji(cluster: &str) -> bool {
    !cluster.is_ascii() && !cluster.contains('\u{fe0e}') && EMOJI.is_match(cluster)
}

/// Signs for which Office has fonts of their own, as ISO 15924 names them: emoji, other signs that
/// can become emoji, and letters of formulas.
pub(crate) fn sign(text: &str) -> Option<[u8; 4]> {
    let first = text.chars().next()?;
    // The sign of a key is a digit with two marks behind it.
    if emoji(text) {
        Some(*b"Zsye")
    } else if first.is_ascii() {
        None
    } else if PICTOGRAPH.is_match(text) {
        Some(*b"Zsym")
    } else {
        matches!(first, '\u{1d400}'..='\u{1d7ff}').then_some(*b"Zmth")
    }
}

pub(crate) struct Analysis<'a> {
    pub items: Vec<Item>,
    bidi: BidiInfo<'a>,
    /// Ends of the stretches whose runs state one direction. Empty where UAX #9 orders the whole paragraph.
    stretches: Vec<usize>,
}

/// UAX #9 as Word 16.0.20625 applies it to runs of one stated direction, measured in 222 paragraphs.
struct Stated {
    rtl: bool,
}

impl BidiDataSource for Stated {
    fn bidi_class(&self, c: char) -> BidiClass {
        match c {
            // A slash divides numbers in right-to-left runs, so that the first one stands at the right.
            '/' if self.rtl => ON,
            _ => HardcodedBidiData.bidi_class(c),
        }
    }

    fn bidi_matched_opening_bracket(&self, _: char) -> Option<BidiMatchedOpeningBracket> {
        None
    }
}

/// Word reads numbers before the first letter of a right-to-left stretch as if they followed an Arabic letter.
/// Signs beside such numbers then stand on the other side: "5%" is drawn as "%5".
fn leveled(text: &str, rtl: bool) -> Vec<Level> {
    const ARABIC_LETTER_MARK: &str = "\u{61c}";
    if !rtl {
        return BidiInfo::new_with_data_source(&Stated { rtl }, text, Some(Level::ltr())).levels;
    }
    let text = [ARABIC_LETTER_MARK, text].concat();
    let mut levels =
        BidiInfo::new_with_data_source(&Stated { rtl }, &text, Some(Level::rtl())).levels;
    levels.drain(..ARABIC_LETTER_MARK.len());
    levels
}

/// Levels of a stretch. Both brackets of a pair go with the side of it that has the direction of what stands
/// inside, and only without such a side with the direction of the run.
fn stated_levels(text: &str, rtl: bool) -> Vec<Level> {
    let mut levels = leveled(text, rtl);
    let mut open: Vec<(char, Range<usize>)> = Vec::new();
    for (at, c) in text.char_indices() {
        let Some(pair) = HardcodedBidiData.bidi_matched_opening_bracket(c) else {
            continue;
        };
        let here = at..at + c.len_utf8();
        if pair.is_open {
            open.push((pair.opening, here));
            continue;
        }
        let found = open
            .iter()
            .rev()
            .take(63)
            .position(|(opening, _)| *opening == pair.opening);
        let Some(distance) = found else { continue };
        open.truncate(open.len() - distance);
        let Some((_, opening)) = open.pop() else {
            continue;
        };
        let (first, last) = (levels[opening.start], levels[here.start]);
        if first.is_rtl() != last.is_rtl() {
            let level = if first.is_rtl() == rtl { last } else { first };
            levels[opening].fill(level);
            levels[here].fill(level);
        }
    }
    levels
}

impl<'a> Analysis<'a> {
    /// `stated` gives the direction of runs in order. What it leaves out runs from left to right.
    pub(crate) fn new(
        text: &'a str,
        rtl: Option<bool>,
        vertical: bool,
        stated: &[(Range<usize>, bool)],
    ) -> Self {
        let base = rtl.map(|rtl| if rtl { Level::rtl() } else { Level::ltr() });
        let mut bidi = BidiInfo::new(text, base);
        let mut stretches = Vec::new();
        if !stated.is_empty() && (bidi.has_rtl() || stated.iter().any(|(_, rtl)| *rtl)) {
            let mut parts: Vec<(Range<usize>, bool)> = Vec::new();
            let mut add = |bytes: Range<usize>, rtl: bool| match parts.last_mut() {
                _ if bytes.is_empty() => {}
                Some(last) if last.1 == rtl => last.0.end = bytes.end,
                _ => parts.push((bytes, rtl)),
            };
            let mut at = 0;
            for (bytes, rtl) in stated {
                add(at..bytes.start.max(at), false);
                add(bytes.start.max(at)..bytes.end.max(at), *rtl);
                at = at.max(bytes.end);
            }
            add(at..text.len(), false);
            for (bytes, rtl) in parts {
                let levels = stated_levels(&text[bytes.clone()], rtl);
                bidi.levels[bytes.clone()].copy_from_slice(&levels);
                stretches.push(bytes.end);
            }
        }
        let mut items = Vec::new();
        let mut context = Context::default();
        let mut isolates = Vec::new();
        let mut pending = 0;
        for (start, cluster) in text.grapheme_indices(true) {
            let first = cluster.chars().next().unwrap();
            let class = bidi.original_classes[start];
            let emoji = emoji(cluster);
            let script = if emoji {
                Script::Common
            } else {
                cluster_script(cluster)
            };
            let boundary = matches!(class, B | S | FSI | LRI | RLI | PDI);
            if script != Script::Common || emoji || boundary {
                context.resolve(text, &mut items[pending..], script);
                pending = items.len() + 1;
                match class {
                    B => {
                        context = Context::default();
                        isolates.clear();
                    }
                    FSI | LRI | RLI => isolates.push(std::mem::take(&mut context)),
                    PDI => context = isolates.pop().unwrap_or_default(),
                    _ => context.previous = script,
                }
            }
            items.push(Item {
                bytes: start..start + cluster.len(),
                level: bidi.levels[start].number(),
                script: script.as_iso15924_tag().to_be_bytes(),
                sideways: vertical && !emoji && rotated(first, cluster),
            });
        }
        context.resolve(text, &mut items[pending..], Script::Common);
        Self {
            items,
            bidi,
            stretches,
        }
    }

    /// Word 16.0.20625 shapes a space, a digit or a mark together with the Latin or Greek letters beside it in
    /// the same style, also where East Asian text stands on the other side. `starts` are the offsets of the styles.
    pub(crate) fn join_latin(&mut self, text: &str, starts: &[usize]) {
        join(text, self.items.iter_mut(), starts, |bytes| bytes.start);
        join(text, self.items.iter_mut().rev(), starts, |bytes| bytes.end);
    }

    // A line can start inside a paragraph. CRLF spans two bidi separators but one grapheme.
    fn check_line(&self, units: &[Range<usize>], line: Range<usize>) -> Result<Level, LayoutError> {
        let mut pos = line.start;
        let index = self.items.partition_point(|item| item.bytes.start < pos);
        let mut items = self.items[index..].iter();
        for unit in units {
            if unit.start != pos || unit.is_empty() || unit.end > line.end {
                return Err(LayoutError::InvalidRange);
            }
            while pos < unit.end {
                let item = items.next().ok_or(LayoutError::InvalidRange)?;
                if item.bytes.start != pos
                    || item.bytes.end > unit.end
                    || (self.bidi.original_classes[pos] == B && item.bytes.end != line.end)
                {
                    return Err(LayoutError::InvalidRange);
                }
                pos = item.bytes.end;
            }
        }
        let paragraphs = &self.bidi.paragraphs;
        let index = paragraphs.partition_point(|para| para.range.end <= line.start);
        Ok(paragraphs[index].level)
    }

    // UAX #9 L1 runs on the original characters. L2 moves whole shaped units.
    pub(crate) fn visual_order(&self, units: &[Range<usize>]) -> Result<Vec<usize>, LayoutError> {
        let (Some(first), Some(last)) = (units.first(), units.last()) else {
            return Ok(Vec::new());
        };
        let base = self.check_line(units, first.start..last.end)?;
        let mut levels = Vec::new();
        levels
            .try_reserve_exact(units.len())
            .map_err(|_| LayoutError::ResourceLimit)?;
        let mut previous = base;
        let mut trailing = 0;
        for unit in units {
            for (offset, _) in self.bidi.text[unit.clone()].char_indices() {
                let byte = unit.start + offset;
                let class = self.bidi.original_classes[byte];
                let level = match class {
                    S | B => base,
                    LRE | RLE | LRO | RLO | PDF | BN => previous,
                    _ => self.bidi.levels[byte],
                };
                if offset == 0 {
                    levels.push(level);
                }
                match class {
                    S | B => {
                        levels[trailing..].fill(base);
                        trailing = levels.len();
                    }
                    WS | FSI | LRI | RLI | PDI | LRE | RLE | LRO | RLO | PDF | BN => {}
                    _ => trailing = levels.len(),
                }
                previous = level;
            }
        }
        levels[trailing..].fill(base);
        if self.stretches.is_empty() {
            return Ok(BidiInfo::reorder_visual(&levels));
        }
        // The stretches follow each other in the direction of the paragraph. So do tabs and the spaces at the end.
        let apart_from = self.stretches.len();
        let mut groups: Vec<Range<usize>> = Vec::new();
        let mut last = None;
        for (index, unit) in units.iter().enumerate() {
            let apart =
                index >= trailing || matches!(self.bidi.original_classes[unit.start], S | B);
            let stretch = self.stretches.partition_point(|&end| end <= unit.start);
            let key = if apart { apart_from + index } else { stretch };
            match groups.last_mut() {
                Some(group) if last == Some(key) => group.end = index + 1,
                _ => groups.push(index..index + 1),
            }
            last = Some(key);
        }
        if base.is_rtl() {
            groups.reverse();
        }
        let mut order = Vec::with_capacity(units.len());
        for group in groups {
            let inside = BidiInfo::reorder_visual(&levels[group.clone()]);
            order.extend(inside.into_iter().map(|index| group.start + index));
        }
        Ok(order)
    }
}

static EMOJI: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A(?:\p{Emoji_Presentation}|\p{Emoji}\u{fe0f})").unwrap());
static PICTOGRAPH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\A\p{Emoji}").unwrap());
static ENCLOSING_MARK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\p{Me}").unwrap());

// UAX #50 uses the first character's fallback orientation, except for enclosing marks.
fn rotated(first: char, cluster: &str) -> bool {
    matches!(
        char_orientation(first),
        Orientation::Rotated | Orientation::TransformedOrRotated
    ) && (cluster.is_ascii() || !ENCLOSING_MARK.is_match(cluster))
}

fn cluster_script(cluster: &str) -> Script {
    for c in cluster.chars() {
        let script = c.script();
        if !matches!(script, Script::Common | Script::Inherited) {
            return script;
        }
    }
    match Script::try_from(ScriptExtension::for_str(cluster)) {
        Ok(Script::Inherited | Script::Unknown) | Err(_) => Script::Common,
        Ok(script) => script,
    }
}

/// Hands the script of Latin and Greek letters on in the order of `items`. `edge` is the side of an item that
/// touches the one before it in this order.
fn join<'i>(
    text: &str,
    items: impl Iterator<Item = &'i mut Item>,
    starts: &[usize],
    edge: fn(&Range<usize>) -> usize,
) {
    let mut beside = None;
    for item in items {
        if starts.binary_search(&edge(&item.bytes)).is_ok() {
            beside = None;
        }
        let mut chars = text[item.bytes.clone()].chars();
        let plain = matches!(
            (chars.next(), chars.next()),
            (Some(' '..='~' | '\u{a0}' | '\u{2010}'..='\u{2026}'), None)
        );
        match (&item.script, beside) {
            (b"Latn" | b"Grek", _) => beside = Some(item.script),
            (b"Hani" | b"Hira" | b"Kana" | b"Hang" | b"Bopo", Some(script)) if plain => {
                item.script = script;
            }
            _ => beside = None,
        }
    }
}

#[derive(Default)]
struct Context {
    previous: Script,
    pairs: Vec<(char, Script)>,
}

impl Context {
    // Resolve common characters once both sides of the run are known.
    fn resolve(&mut self, text: &str, pending: &mut [Item], next: Script) {
        for item in pending {
            let cluster = &text[item.bytes.clone()];
            let extensions = ScriptExtension::for_str(cluster);
            let mut script = [self.previous, next]
                .into_iter()
                .find(|&s| s != Script::Common && extensions.contains_script(s))
                .unwrap_or(Script::Common);
            let first = cluster.chars().next().unwrap();
            if let Some((opening, is_open)) = bracket(first) {
                if is_open {
                    self.pairs.push((opening, script));
                } else if let Some(distance) = self
                    .pairs
                    .iter()
                    .rev()
                    // Bound searches for unmatched closers to the UAX #9 BD16 stack depth.
                    .take(63)
                    .position(|&(c, _)| c == opening)
                {
                    let index = self.pairs.len() - 1 - distance;
                    script = self.pairs[index].1;
                    self.pairs.truncate(index);
                }
            }
            item.script = script.as_iso15924_tag().to_be_bytes();
            self.previous = script;
        }
    }
}

fn bracket(c: char) -> Option<(char, bool)> {
    match c {
        '‘' | '’' => Some(('‘', c == '‘')),
        '“' | '”' => Some(('“', c == '“')),
        '«' | '»' => Some(('«', c == '«')),
        '‹' | '›' => Some(('‹', c == '‹')),
        ' ' | '0'..='9' => None,
        _ => HardcodedBidiData
            .bidi_matched_opening_bracket(c)
            .map(|pair| (pair.opening, pair.is_open)),
    }
}
