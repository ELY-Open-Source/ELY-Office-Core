use std::collections::BTreeMap;

use super::{encoding, number};
use crate::{Error, Result};

#[derive(Default)]
struct Font {
    name: String,
    charset_page: Option<u16>,
    explicit_page: Option<u16>,
}

impl Font {
    fn page(&self) -> Option<u16> {
        self.explicit_page.or(self.charset_page)
    }
}

#[derive(Default)]
pub(crate) struct Tables {
    fonts: BTreeMap<u16, Font>,
    colors: Vec<Option<[u8; 3]>>,
    font: Option<(u16, Font)>,
    color: Option<[u8; 3]>,
}

impl Tables {
    pub(crate) fn family(&self, id: Option<u16>) -> Option<&str> {
        self.fonts.get(&id?).map(|font| font.name.as_str())
    }

    pub(crate) fn page(&self, id: Option<u16>) -> Option<u16> {
        self.fonts.get(&id?).and_then(Font::page)
    }

    pub(crate) fn name_page(&self) -> Option<u16> {
        self.font.as_ref()?.1.page()
    }

    pub(crate) fn color(&self, index: u16) -> Result<Option<[u8; 3]>> {
        if index == 0 && self.colors.is_empty() {
            return Ok(None);
        }
        self.colors
            .get(usize::from(index))
            .copied()
            .ok_or(Error::InvalidPackage)
    }

    pub(crate) fn font_control(&mut self, word: &str, value: Option<i32>) -> Result<bool> {
        match word {
            "f" => {
                let id = number(value)?;
                if self.font.is_some() || self.fonts.contains_key(&id) {
                    return Err(Error::InvalidPackage);
                }
                self.font = Some((id, Font::default()));
            }
            "fcharset" => {
                let (_, font) = self.font.as_mut().ok_or(Error::InvalidPackage)?;
                font.charset_page = encoding::charset(number(value)?);
            }
            "cpg" => {
                let (_, font) = self.font.as_mut().ok_or(Error::InvalidPackage)?;
                font.explicit_page = Some(number(value)?);
            }
            "fnil" => {}
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(crate) fn font_text(
        &mut self,
        text: &str,
        spend: impl FnOnce(usize) -> Result<()>,
    ) -> Result<()> {
        let Some((_, font)) = &mut self.font else {
            return if text.trim().is_empty() {
                Ok(())
            } else {
                Err(Error::InvalidPackage)
            };
        };
        let (name, end) = match text.split_once(';') {
            Some((name, tail)) if tail.trim().is_empty() => (name, true),
            Some(_) => return Err(Error::InvalidPackage),
            None => (text, false),
        };
        if font.name.len() + name.len() > 4096 {
            return Err(Error::Limit);
        }
        font.name.push_str(name);
        if end {
            let (index, mut font) = self.font.take().ok_or(Error::InvalidPackage)?;
            let trimmed = font.name.trim();
            if trimmed.is_empty() {
                return Err(Error::InvalidPackage);
            }
            spend(size_of::<Font>() + trimmed.len())?;
            font.name = trimmed.to_owned();
            self.fonts.insert(index, font);
        }
        Ok(())
    }

    pub(crate) fn component(&mut self, word: &str, value: Option<i32>) -> Result<bool> {
        let index = match word {
            "red" => 0,
            "green" => 1,
            "blue" => 2,
            _ => return Ok(false),
        };
        self.color.get_or_insert([0; 3])[index] = number(value)?;
        Ok(true)
    }

    pub(crate) fn color_text(&mut self, text: &str) -> Result<()> {
        for c in text.chars() {
            if c == ';' {
                if self.colors.len() > usize::from(u16::MAX) {
                    return Err(Error::Limit);
                }
                self.colors.push(self.color.take());
            } else if !c.is_ascii_whitespace() {
                return Err(Error::InvalidPackage);
            }
        }
        Ok(())
    }

    /// Forget an entry that never ended.
    pub(crate) fn abandon(&mut self) {
        (self.font, self.color) = (None, None);
    }

    pub(crate) fn check_closed(&self) -> Result<()> {
        if self.color.is_some() || self.font.is_some() {
            return Err(Error::InvalidPackage);
        }
        Ok(())
    }
}
