use super::{
    Analysis, FontId, FontIssueKind, Fonts, LayoutError, Paragraph, Range, StyledRange, TextStyle,
    special,
};
use crate::itemize::Item;
use crate::shape::Request;
use unicode_segmentation::UnicodeSegmentation;
use unicode_vo::{Orientation, char_orientation};

#[derive(Debug)]
pub(super) struct Run<'a> {
    pub bytes: Range<usize>,
    pub items: Range<usize>,
    pub style: &'a TextStyle,
    pub font: FontId,
    pub level: u8,
    pub script: [u8; 4],
    pub sideways: bool,
    pub control: bool,
    pub issue: Option<FontIssueKind>,
}

fn ignored(c: char) -> bool {
    matches!(c,'\u{034f}'|'\u{061c}'|'\u{180b}'..='\u{180f}'|'\u{200b}'..='\u{200f}'
        |'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{fe00}'..='\u{fe0f}'|'\u{feff}'|'\u{e0000}'..='\u{e0fff}')
}

fn matches(fonts: &Fonts, id: FontId, span: &str) -> Result<bool, LayoutError> {
    for c in span.chars() {
        if !ignored(c) && !special(c) && !fonts.covers(id, c)? {
            return Ok(false);
        }
    }
    Ok(true)
}

struct Choice {
    candidates: Vec<(FontId, Option<usize>)>,
    named: bool,
}

impl Choice {
    fn select(
        &self,
        fonts: &Fonts,
        text: &str,
    ) -> Result<Option<(FontId, Option<FontIssueKind>)>, LayoutError> {
        for &(id, name) in &self.candidates {
            if matches(fonts, id, text)? {
                let issue = if !self.named || name == Some(0) {
                    None
                } else if self.candidates[0].1 == Some(0) {
                    Some(FontIssueKind::MissingGlyph)
                } else {
                    Some(FontIssueKind::MissingFont)
                };
                return Ok(Some((id, issue)));
            }
        }
        Ok(None)
    }
}

fn spans<'a>(
    items: &[Item],
    ranges: impl Iterator<Item = &'a Range<usize>>,
) -> Result<(), LayoutError> {
    let mut last = 0;
    let stop = |at: usize| at == 0 || items.binary_search_by_key(&at, |i| i.bytes.end).is_ok();
    for bytes in ranges {
        if bytes.start < last || bytes.is_empty() || !stop(bytes.start) || !stop(bytes.end) {
            return Err(LayoutError::InvalidRange);
        }
        last = bytes.end;
    }
    Ok(())
}

fn sideways(
    fonts: &mut Fonts,
    text: &str,
    item: &Item,
    run: &Run<'_>,
) -> Result<bool, LayoutError> {
    if !item.sideways {
        return Ok(false);
    }
    let part = &text[item.bytes.clone()];
    if !part.starts_with(|c| matches!(char_orientation(c), Orientation::TransformedOrRotated)) {
        return Ok(true);
    }
    let mut shape = |upright| {
        fonts.shape(Request {
            text: part,
            before: &text[..item.bytes.start],
            after: &text[item.bytes.end..],
            font: run.font,
            style: run.style,
            script: run.script,
            rtl: run.level % 2 == 1,
            upright,
        })
    };
    let horizontal = shape(false)?;
    let vertical = shape(true)?;
    Ok(horizontal
        .iter()
        .flat_map(|s| &s.glyphs)
        .map(|g| g.id)
        .eq(vertical.iter().flat_map(|s| &s.glyphs).map(|g| g.id)))
}

pub(super) fn resolve<'a>(
    fonts: &mut Fonts,
    text: &str,
    analysis: &Analysis<'_>,
    base: &'a TextStyle,
    ranges: &'a [StyledRange],
    paragraph: &Paragraph,
) -> Result<Vec<Run<'a>>, LayoutError> {
    let items = &analysis.items;
    spans(items, ranges.iter().map(|r| &r.bytes))?;
    spans(items, paragraph.ruby.iter().map(|r| &r.bytes))?;
    for range in ranges {
        range.style.validate()?;
    }
    for ruby in &paragraph.ruby {
        if ruby.text.is_empty()
            || ruby.text.contains(special)
            || text[ruby.bytes.clone()].contains(special)
        {
            return Err(LayoutError::InvalidRange);
        }
    }
    let mut boundaries = paragraph
        .ruby
        .iter()
        .flat_map(|r| [r.bytes.start, r.bytes.end])
        .peekable();
    let mut styles: Vec<(usize, &'a TextStyle)> = Vec::new();
    let mut push_style = |start: usize, style: &'a TextStyle| {
        if styles.last().is_none_or(|s| s.1 != style) {
            styles.push((start, style));
        }
    };
    let mut position = 0;
    for range in ranges {
        if position < range.bytes.start {
            push_style(position, base);
        }
        push_style(range.bytes.start, &range.style);
        position = range.bytes.end;
    }
    if position < text.len() {
        push_style(position, base);
    }
    let mut styles = styles.into_iter().peekable();
    let mut words = text
        .split_word_bound_indices()
        .map(|(start, s)| start + s.len())
        .peekable();
    let mut runs: Vec<Run<'a>> = Vec::new();
    let mut index = 0;
    let mut choice = Choice {
        candidates: Vec::new(),
        named: false,
    };
    let mut active = None;
    while index < items.len() {
        let first = &items[index];
        let start = first.bytes.start;
        if let Some((_, style)) = styles.next_if(|&(at, _)| at == start) {
            choice = Choice {
                candidates: fonts.candidates(&style.families, style.style),
                named: !style.families.is_empty(),
            };
            active = Some(style);
        }
        let style = active.ok_or(LayoutError::InvalidRange)?;
        let stop = styles.peek().map_or(text.len(), |s| s.0);
        let &(primary, _) = choice.candidates.first().ok_or(LayoutError::MissingFont)?;
        while words.next_if(|&end| end <= start).is_some() {}
        let word_end = words.peek().copied().ok_or(LayoutError::InvalidRange)?;
        let control = text[first.bytes.clone()].starts_with(special);
        let script = style.script.unwrap_or(first.script);
        let mut end = index + 1;
        while !control && end < items.len() {
            let part = &items[end];
            if part.bytes.start >= stop.min(word_end)
                || first.level != part.level
                || script != style.script.unwrap_or(part.script)
                || text[part.bytes.clone()].starts_with(special)
            {
                break;
            }
            end += 1;
        }
        let group = &text[start..items[end - 1].bytes.end];
        let shared = choice.select(fonts, group)?;
        for (at, item) in items.iter().enumerate().take(end).skip(index) {
            let (font, issue) = match shared {
                Some(pair) => pair,
                None => choice
                    .select(fonts, &text[item.bytes.clone()])?
                    .unwrap_or((primary, Some(FontIssueKind::MissingGlyph))),
            };
            let mut run = Run {
                bytes: item.bytes.clone(),
                items: at..at + 1,
                style,
                font,
                level: item.level,
                script,
                sideways: false,
                control,
                issue: if control { None } else { issue },
            };
            if &text[run.bytes.clone()] == "\u{ad}"
                && let Some(previous) = runs.last()
                && !previous.control
                && previous.style == style
            {
                run.font = previous.font;
                run.script = previous.script;
                run.sideways = previous.sideways;
                run.level = previous.level;
            } else {
                run.sideways = sideways(fonts, text, item, &run)?;
            }
            let mut boundary = false;
            while boundaries.next_if_eq(&item.bytes.start).is_some() {
                boundary = true;
            }
            if !boundary
                && !control
                && let Some(prev) = runs.last_mut()
                && !prev.control
                && run.font == prev.font
                && run.level == prev.level
                && run.script == prev.script
                && run.sideways == prev.sideways
                && run.style == prev.style
                && run.issue == prev.issue
            {
                prev.bytes.end = run.bytes.end;
                prev.items.end = run.items.end;
            } else {
                runs.push(run);
            }
        }
        index = end;
    }
    Ok(runs)
}
