use std::collections::BTreeMap;

use eoc_model::{Model, Object, ObjectId, ParagraphFlow};
use eoc_text::Paragraph;
use unicode_segmentation::UnicodeSegmentation;

use super::{PaginationError, PrintOptions, Result, emu, runs::Content};

pub(super) fn validate(model: &Model, all: &BTreeMap<ObjectId, Vec<usize>>) -> Result<()> {
    for (&object, stops) in all {
        let Object::Paragraph(text) = model.object(object)? else {
            return Err(PaginationError::InvalidHyphen {
                object,
                byte: stops.first().copied().unwrap_or(0),
            });
        };
        let mut boundaries = text
            .grapheme_indices(true)
            .skip(1)
            .map(|(at, _)| at)
            .peekable();
        for &byte in stops {
            while boundaries.next_if(|&at| at < byte).is_some() {}
            if boundaries.next() != Some(byte)
                || text[..byte].ends_with(char::is_whitespace)
                || text[byte..].starts_with(char::is_whitespace)
            {
                return Err(PaginationError::InvalidHyphen { object, byte });
            }
        }
    }
    Ok(())
}

impl Content {
    pub(super) fn hyphenate(
        &mut self,
        model: &Model,
        options: &PrintOptions,
        flow: &ParagraphFlow,
    ) {
        let enabled = model.word_settings().auto_hyphenation;
        if self.pieces.is_empty()
            || enabled == Some(false)
            || flow.suppress_auto_hyphens == Some(true)
        {
            return;
        }
        let Some(stops) = options.hyphens.get(&self.object) else {
            self.hyphens_missing = enabled == Some(true);
            return;
        };
        let mut boundaries = self
            .text
            .grapheme_indices(true)
            .map(|(at, _)| at)
            .peekable();
        for (i, piece) in self.pieces.iter().enumerate() {
            let Some(start) = piece.source else { continue };
            let end = start + piece.display.len();
            let continuous = self.pieces.get(i + 1).is_some_and(|next| {
                next.source == Some(end) && next.display.start == piece.display.end
            });
            let first = stops.partition_point(|&byte| byte <= start);
            for &byte in stops[first..]
                .iter()
                .take_while(|&&byte| byte < end || byte == end && continuous)
            {
                let display = piece.display.start + (byte - start);
                while boundaries.next_if(|&at| at < display).is_some() {}
                if boundaries.peek() == Some(&display) {
                    self.hyphens.push(display);
                }
            }
        }
    }

    pub(super) fn hyphens_from(&self, model: &Model, from: usize, p: &mut Paragraph) {
        let first = self.hyphens.partition_point(|&byte| byte <= from);
        p.hyphens
            .extend(self.hyphens[first..].iter().map(|&byte| byte - from));
        if model.has_word_settings() && !p.hyphens.is_empty() {
            p.hyphenation_zone = Some(emu(model.word_settings().hyphenation_zone.unwrap_or(360)));
        }
    }
}
