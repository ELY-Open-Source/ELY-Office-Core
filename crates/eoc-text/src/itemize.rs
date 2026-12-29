use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;
use unicode_bidi::BidiClass::*;
use unicode_bidi::{BidiDataSource, BidiInfo, HardcodedBidiData, Level};
use unicode_script::{Script, ScriptExtension, UnicodeScript};
use unicode_segmentation::UnicodeSegmentation;
use unicode_vo::{Orientation, char_orientation};

use crate::LayoutError;

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Item {
    pub bytes: Range<usize>,
    pub level: u8,
    pub script: [u8; 4],
    pub sideways: bool,
}

pub(crate) struct Analysis<'a> {
    pub items: Vec<Item>,
    bidi: BidiInfo<'a>,
}

impl<'a> Analysis<'a> {
    pub(crate) fn new(text: &'a str, rtl: Option<bool>, vertical: bool) -> Self {
        let base = rtl.map(|rtl| if rtl { Level::rtl() } else { Level::ltr() });
        let bidi = BidiInfo::new(text, base);
        let mut items = Vec::new();
        let mut context = Context::default();
        let mut isolates = Vec::new();
        let mut pending = 0;
        for (start, cluster) in text.grapheme_indices(true) {
            let first = cluster.chars().next().unwrap();
            let class = bidi.original_classes[start];
            let emoji = !cluster.is_ascii() && EMOJI.is_match(cluster);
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
        Self { items, bidi }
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
        Ok(BidiInfo::reorder_visual(&levels))
    }
}

static EMOJI: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A(?:\p{Emoji_Presentation}|\p{Emoji}\u{fe0f}|[#*0-9]\u{20e3})").unwrap()
});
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
