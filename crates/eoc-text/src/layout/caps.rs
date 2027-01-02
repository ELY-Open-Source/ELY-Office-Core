//! Capitals that are drawn for small letters while positions stay in the original text.
use std::borrow::Cow;
use std::sync::Arc;

use unicode_segmentation::UnicodeSegmentation;

use super::{Caps, TextStyle};
use crate::shape::Shaped;

fn capital(text: &str, language: &str) -> String {
    let primary = language.split('-').next().unwrap_or_default();
    let dotted = ["tr", "az"].iter().any(|t| primary.eq_ignore_ascii_case(t));
    let mut result = String::with_capacity(text.len());
    for ch in text.chars() {
        if dotted && ch == 'i' {
            result.push('\u{130}');
        } else {
            result.extend(ch.to_uppercase());
        }
    }
    result
}

pub(super) fn shown<'a>(text: &'a str, style: &TextStyle) -> Cow<'a, str> {
    if style.caps == Caps::Plain {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(capital(text, &style.language))
    }
}

/// Whether a character becomes smaller. Word 16.0.20625 does that to spaces too, PowerPoint does not.
pub(super) fn small(text: &str, style: &TextStyle, word: bool) -> bool {
    style.caps == Caps::Small && (word && text == " " || capital(text, &style.language) != text)
}

/// Gives clusters shaped from the capitals of `text` their place in `text` itself.
pub(super) fn restore(
    text: &str,
    style: &TextStyle,
    shaped: Arc<[Shaped]>,
    rtl: bool,
) -> Arc<[Shaped]> {
    let mut starts = Vec::new();
    let mut length = 0;
    for (at, grapheme) in text.grapheme_indices(true) {
        starts.push((length, at));
        length += capital(grapheme, &style.language).len();
    }
    let mut result: Vec<Shaped> = Vec::with_capacity(shaped.len());
    for part in shaped.iter() {
        let index = starts.partition_point(|&(shown, _)| shown <= part.bytes.start);
        let at = starts[index.saturating_sub(1)].1;
        // Two capitals can stand for one letter.
        if let Some(last) = result.last_mut()
            && last.bytes.start == at
        {
            if rtl {
                last.glyphs.prepend(part.glyphs.clone());
            } else {
                last.glyphs.extend(part.glyphs.iter().cloned());
            }
            last.advance += part.advance;
            continue;
        }
        let mut own = part.clone();
        own.bytes.start = at;
        result.push(own);
    }
    let mut end = text.len();
    for part in result.iter_mut().rev() {
        part.bytes.end = end;
        end = part.bytes.start;
    }
    result.into()
}
