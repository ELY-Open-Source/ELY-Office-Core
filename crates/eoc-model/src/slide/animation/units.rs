use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

use super::{AnimationBuild, AnimationSplit, Result, SlideAnimation};
use crate::{Model, ResolvedBox};

/// Words keep their punctuation and the spaces after them, and never end inside a grapheme cluster.
fn words(value: &str) -> Vec<Range<usize>> {
    let mut result: Vec<Range<usize>> = Vec::new();
    let mut stops = value.grapheme_indices(true).map(|(at, _)| at).peekable();
    let (mut lettered, mut spaced, mut blank) = (false, false, true);
    for (at, word) in value.split_word_bound_indices() {
        while stops.next_if(|stop| *stop < at).is_some() {}
        let inside = stops.peek() != Some(&at);
        let space = word.trim().is_empty();
        let letters = word.chars().any(char::is_alphanumeric);
        let joins = inside || space || blank || !spaced && !(lettered && letters);
        match result.last_mut() {
            Some(last) if joins => last.end = at + word.len(),
            _ => {
                result.push(at..at + word.len());
                lettered = false;
                blank = true;
            }
        }
        lettered |= letters;
        blank &= space;
        spaced = space;
    }
    if blank {
        result.clear();
    }
    result
}

fn split(content: &ResolvedBox, range: &Range<usize>, how: AnimationSplit) -> Vec<Range<usize>> {
    let mut result = Vec::new();
    for line in &content.paragraphs {
        let start = line.bytes.start.max(range.start);
        let end = line.bytes.end.min(range.end);
        if start >= end {
            continue;
        }
        let value = &content.text()[start..end];
        let shift = |r: Range<usize>| start + r.start..start + r.end;
        if how == AnimationSplit::Words {
            result.extend(words(value).into_iter().map(shift));
        } else {
            result.extend(
                value
                    .grapheme_indices(true)
                    .map(|(at, text)| shift(at..at + text.len())),
            );
        }
    }
    result
}

fn one(range: Range<usize>) -> Vec<Range<usize>> {
    std::iter::once(range).collect()
}

impl Model {
    /// Byte ranges of the text that an effect plays one by one, in the order they start.
    /// Effects on whole objects, backgrounds and chart parts have none.
    pub fn animation_text(&self, item: &SlideAnimation) -> Result<Vec<Range<usize>>> {
        use AnimationBuild::*;
        let content = match item.build {
            Whole | Background | ChartFrame | Series(_) | Category(_) | Missing => {
                return Ok(Vec::new());
            }
            _ => self.presented_box(item.target)?,
        };
        let (blocks, how) = match item.build {
            Words => (one(0..content.text().len()), AnimationSplit::Words),
            Characters => (one(0..content.text().len()), AnimationSplit::Characters),
            TextRange { start, end } => (one(start as usize..end as usize), item.split),
            _ => {
                let blocks = self
                    .animation_paragraphs(item.target)?
                    .enumerate()
                    .filter(|(at, (_, level))| match item.build {
                        Paragraph(only) => only as usize == *at,
                        ParagraphRange { first, last } => {
                            (first as usize..=last as usize).contains(at)
                        }
                        ListLevel(wanted) => wanted == *level,
                        _ => true,
                    })
                    .map(|(_, (bytes, _))| bytes)
                    .collect();
                (blocks, item.split)
            }
        };
        let mut result = if how == AnimationSplit::None {
            blocks
        } else {
            blocks
                .iter()
                .flat_map(|block| split(&content, block, how))
                .collect()
        };
        if item.backwards {
            result.reverse();
        }
        Ok(result)
    }

    /// How many units one effect plays with its interval between them.
    pub fn animation_units(&self, item: &SlideAnimation) -> Result<usize> {
        use AnimationBuild::*;
        match item.build {
            Whole | Background | ChartFrame | Series(_) | Category(_) | Missing => Ok(1),
            _ => Ok(self.animation_text(item)?.len()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pieces(value: &str) -> Vec<&str> {
        words(value)
            .into_iter()
            .map(|range| &value[range])
            .collect()
    }

    #[test]
    fn words_keep_punctuation_spaces_and_whole_clusters() {
        assert_eq!(
            pieces("Hello, (big) world!"),
            ["Hello, ", "(big) ", "world!"]
        );
        assert_eq!(pieces("  one -- two "), ["  one ", "-- ", "two "]);
        assert_eq!(pieces("你好，世界"), ["你", "好，", "世", "界"]);
        assert_eq!(pieces("\u{0600}界 a"), ["\u{0600}界 ", "a"]);
        assert_eq!(pieces("e\u{301}t 👩‍🚀 x"), ["e\u{301}t ", "👩‍🚀 ", "x"]);
        assert!(pieces(" \t").is_empty() && pieces("").is_empty());
    }
}
