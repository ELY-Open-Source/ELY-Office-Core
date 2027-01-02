use super::{
    Analysis, FontId, FontIssueKind, Fonts, InlineBox, LayoutError, Paragraph, Range, StyledRange,
    TextStyle, caps, special,
};
use crate::FontStyle;
use crate::itemize::{Item, KEY, emoji, sign};
use crate::shape::{Candidates, Request};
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
    pub inline_box: Option<&'a InlineBox>,
    pub issue: Option<FontIssueKind>,
    pub small: bool,
}

fn ignored(c: char) -> bool {
    matches!(c,'\u{034f}'|'\u{061c}'|'\u{180b}'..='\u{180f}'|'\u{200b}'..='\u{200f}'
        |'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{fe00}'..='\u{fe0f}'|'\u{feff}'|'\u{e0000}'..='\u{e0fff}')
}

fn private(c: char) -> bool {
    matches!(c, '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..='\u{ffffd}' | '\u{100000}'..='\u{10fffd}')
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
    candidates: Candidates,
    named: bool,
    style: FontStyle,
    drawing: bool,
}

impl Choice {
    /// Without a named face that covers the text, `previous` goes on if it does.
    /// After that come the faces that Office takes for the script. Office replaces only the
    /// characters that are missing, so a `word` that no named face covers gets no common face.
    fn select(
        &self,
        fonts: &Fonts,
        text: &str,
        script: [u8; 4],
        word: bool,
        mut previous: Option<FontId>,
    ) -> Result<Option<(FontId, Option<FontIssueKind>)>, LayoutError> {
        let office = fonts.follows_office();
        let mut helpers = None;
        let mut family = None;
        for &(mut id, name) in &*self.candidates {
            // Office does not look for a missing character in another weight of the same family.
            if office && name.is_some() && family.replace(name) == Some(name) {
                continue;
            }
            // Nor does it look into other fonts for a character that each font defines by itself.
            let alone = text.starts_with(private) || text.ends_with(KEY) && !emoji(text);
            if office && name.is_none() && (word || alone) {
                return Ok(None);
            }
            let kept = previous.take_if(|_| name.is_none());
            if let Some(font) = kept
                && matches(fonts, font, text)?
            {
                id = font;
            } else if name.is_none()
                && helpers.is_none()
                && let Some(font) = helpers.insert(self.helper(fonts, text, script)?)
            {
                id = *font;
            } else if !matches(fonts, id, text)? {
                continue;
            }
            let issue = if !self.named || name == Some(0) {
                None
            } else if self.candidates[0].1 == Some(0) {
                Some(FontIssueKind::MissingGlyph)
            } else {
                Some(FontIssueKind::MissingFont)
            };
            return Ok(Some((id, issue)));
        }
        Ok(None)
    }

    /// The face that Office takes for characters that no named face has.
    fn helper(
        &self,
        fonts: &Fonts,
        text: &str,
        script: [u8; 4],
    ) -> Result<Option<FontId>, LayoutError> {
        let Some(&(primary, Some(_))) = self.candidates.first() else {
            return Ok(None);
        };
        let Some(first) = text.chars().next() else {
            return Ok(None);
        };
        let wanted = (sign(text).unwrap_or(script), first);
        for id in fonts.helpers(primary, wanted, self.style, self.drawing) {
            if matches(fonts, id, text)? {
                return Ok(Some(id));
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

fn inline_boxes(items: &[Item], text: &str, p: &Paragraph) -> Result<(), LayoutError> {
    let mut previous = 0;
    for object in &p.inline_boxes {
        let i = items
            .binary_search_by_key(&object.byte, |item| item.bytes.start)
            .map_err(|_| LayoutError::InvalidRange)?;
        let bytes = &items[i].bytes;
        let next = p.ruby.partition_point(|r| r.bytes.end <= bytes.start);
        if bytes.start < previous
            || &text[bytes.clone()] != "\u{fffc}"
            || p.ruby.get(next).is_some_and(|r| r.bytes.start < bytes.end)
        {
            return Err(LayoutError::InvalidRange);
        }
        if object.advance <= 0
            || !(0..object.advance).contains(&object.gap)
            || object.ascent < 0
            || object.descent < 0
            || object
                .ascent
                .checked_add(object.descent)
                .is_none_or(|h| h == 0)
        {
            return Err(LayoutError::InvalidMetric);
        }
        previous = bytes.end;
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
    analysis: &mut Analysis<'_>,
    base: &'a TextStyle,
    ranges: &'a [StyledRange],
    paragraph: &'a Paragraph,
) -> Result<Vec<Run<'a>>, LayoutError> {
    let items = &analysis.items;
    spans(items, ranges.iter().map(|r| &r.bytes))?;
    spans(items, paragraph.ruby.iter().map(|r| &r.bytes))?;
    inline_boxes(items, text, paragraph)?;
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
    if paragraph.word_metrics {
        let starts: Vec<_> = styles.iter().map(|style| style.0).collect();
        analysis.join_latin(text, &starts);
    }
    let items = &analysis.items;
    let mut styles = styles.into_iter().peekable();
    let mut words = text
        .split_word_bound_indices()
        .map(|(start, s)| start + s.len())
        .peekable();
    let mut runs: Vec<Run<'a>> = Vec::new();
    let mut objects = paragraph.inline_boxes.iter().peekable();
    let mut index = 0;
    let mut choice = Choice {
        candidates: Candidates::default(),
        named: false,
        style: FontStyle::default(),
        drawing: false,
    };
    let mut active = None;
    while index < items.len() {
        let first = &items[index];
        let start = first.bytes.start;
        if let Some((_, style)) = styles.next_if(|&(at, _)| at == start) {
            choice = Choice {
                candidates: fonts.ranked(&style.families, style.style, style.drawing),
                named: !style.families.is_empty(),
                style: style.style,
                drawing: style.drawing,
            };
            active = Some(style);
        }
        let style = active.ok_or(LayoutError::InvalidRange)?;
        let inline_box = objects.next_if(|b| b.byte == start);
        let stop = styles
            .peek()
            .map_or(text.len(), |s| s.0)
            .min(objects.peek().map_or(text.len(), |b| b.byte));
        let &(primary, _) = choice.candidates.first().ok_or(LayoutError::MissingFont)?;
        while words.next_if(|&end| end <= start).is_some() {}
        let word_end = words.peek().copied().ok_or(LayoutError::InvalidRange)?;
        let control = inline_box.is_some() || text[first.bytes.clone()].starts_with(special);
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
        let pictograph = sign(group) == Some(*b"Zsym");
        let previous = runs
            .last()
            .filter(|run| !run.control && run.style == style)
            .filter(|run| {
                if pictograph {
                    // Word and Excel go on with emoji for a sign right behind one, PowerPoint does not.
                    !paragraph.slide && sign(&text[run.bytes.clone()]) == Some(*b"Zsye")
                } else {
                    paragraph.slide && run.script == script
                }
            })
            .map(|run| run.font);
        let shared = if inline_box.is_some() {
            Some((primary, None))
        } else {
            choice.select(
                fonts,
                &caps::shown(group, style),
                script,
                end - index > 1,
                previous,
            )?
        };
        for (at, item) in items.iter().enumerate().take(end).skip(index) {
            let (font, issue) = match shared {
                Some(pair) => pair,
                None => choice
                    .select(
                        fonts,
                        &caps::shown(&text[item.bytes.clone()], style),
                        script,
                        false,
                        previous,
                    )?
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
                inline_box,
                issue: if control { None } else { issue },
                small: !control
                    && caps::small(&text[item.bytes.clone()], style, paragraph.word_metrics),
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
            } else if inline_box.is_none() && !paragraph.upright {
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
                && run.small == prev.small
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
