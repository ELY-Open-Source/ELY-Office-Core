use eoc_text::{FontId, FontStyle, Fonts, LayoutError};
use resvg::usvg::{self, Font, FontData, FontFamily, FontKey, FontResolver, FontStretch};
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use super::ImageError;

pub(super) struct Resolver<'a> {
    fonts: &'a Fonts,
    ids: Vec<FontId>,
    keys: BTreeMap<FontId, FontKey>,
    failure: &'a OnceLock<ImageError>,
}

impl<'a> Resolver<'a> {
    pub(super) fn new(fonts: &'a Fonts, failure: &'a OnceLock<ImageError>) -> Self {
        let ids: Vec<_> = fonts.faces().map(|(id, _)| id).collect();
        let keys = ids
            .iter()
            .enumerate()
            .map(|(i, &id)| (id, FontKey(i as u64)))
            .collect();
        Self {
            fonts,
            ids,
            keys,
            failure,
        }
    }

    fn select(
        &self,
        font: &Font,
        ch: Option<char>,
        used: &[FontKey],
    ) -> Result<FontKey, LayoutError> {
        let families = font
            .families()
            .iter()
            .map(|family| match family {
                FontFamily::Named(name) => name.clone(),
                _ => family.to_string(),
            })
            .collect::<Vec<_>>();
        let width = match font.stretch() {
            FontStretch::UltraCondensed => 50,
            FontStretch::ExtraCondensed => 63,
            FontStretch::Condensed => 75,
            FontStretch::SemiCondensed => 88,
            FontStretch::Normal => 100,
            FontStretch::SemiExpanded => 113,
            FontStretch::Expanded => 125,
            FontStretch::ExtraExpanded => 150,
            FontStretch::UltraExpanded => 200,
        };
        let style = FontStyle {
            weight: font.weight(),
            width,
            italic: font.style() != usvg::FontStyle::Normal,
        };
        for (id, _) in self.fonts.candidates(&families, style) {
            let key = self.keys[&id];
            if used.contains(&key) {
                continue;
            }
            if let Some(c) = ch
                && !self.fonts.covers(id, c)?
            {
                continue;
            }
            return Ok(key);
        }
        Err(LayoutError::MissingFont)
    }

    fn record<T>(&self, result: Result<T, LayoutError>) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(error) => {
                self.failure.get_or_init(|| ImageError::Font(error));
                None
            }
        }
    }
}

impl FontResolver for Resolver<'_> {
    fn select_font(&self, font: &Font) -> Option<FontKey> {
        self.record(self.select(font, None, &[]))
    }

    fn select_fallback(&self, c: char, font: &Font, used: &[FontKey]) -> Option<FontKey> {
        self.record(self.select(font, Some(c), used))
    }

    fn load(&self, key: FontKey) -> Option<FontData> {
        let &id = self.record(self.ids.get(key.0 as usize).ok_or(LayoutError::InvalidFont))?;
        let bytes = self.record(self.fonts.shared_bytes(id))?;
        Some(FontData {
            data: Arc::new(bytes),
            index: id.index,
        })
    }
}
