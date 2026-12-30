use std::num::NonZeroU32;

use eoc_model::{Format, ParagraphFlow, ParagraphFormat};

use super::Losses;
use super::binary::{byte, slice, unicode, word};
use super::fib::{FONTS, Fib, STYLES};
use super::format::Properties;
use crate::{Error, Result};

const NO_BASE: u16 = 0x0fff;

#[derive(Clone, Copy)]
struct Style {
    kind: u16,
    base: u16,
    properties: Properties,
}

pub(super) struct Styles {
    entries: Vec<Option<Style>>,
    fonts: Vec<String>,
    defaults: Properties,
}

fn font_names(bytes: &[u8]) -> Result<Vec<String>> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let count = usize::from(word(bytes, 0)?);
    if count > 0x7ff0 || word(bytes, 2)? != 0 {
        return Err(Error::InvalidPackage);
    }
    let mut fonts = Vec::with_capacity(count);
    let mut offset = 4;
    for _ in 0..count {
        let size = usize::from(byte(bytes, offset)?);
        let record = slice(bytes, offset + 1, size)?;
        offset += size + 1;
        // FFN has a 39-byte fixed prefix followed by one or two UTF-16 strings.
        let names = unicode(record.get(39..).ok_or(Error::InvalidPackage)?)?;
        let names = names.strip_suffix('\0').ok_or(Error::InvalidPackage)?;
        let (primary, alternative) = names
            .split_once('\0')
            .map_or((names, None), |(a, b)| (a, Some(b)));
        let alt_index = usize::from(record[4]);
        if primary.trim().is_empty()
            || alternative.is_some_and(|s| s.is_empty() || s.contains('\0'))
            || (alt_index == 0) != alternative.is_none()
            || (alt_index != 0 && alt_index != primary.encode_utf16().count() + 1)
        {
            return Err(Error::InvalidPackage);
        }
        fonts.push(primary.to_owned());
    }
    if offset != bytes.len() {
        return Err(Error::InvalidPackage);
    }
    Ok(fonts)
}

fn style(
    bytes: &[u8],
    header: usize,
    index: usize,
    part: &str,
    offset: usize,
    losses: &mut Losses,
) -> Result<Style> {
    let descriptor = word(bytes, 2)?;
    let kind = descriptor & 15;
    let base = descriptor >> 4;
    let groups = word(bytes, 4)? & 15;
    let name_size = usize::from(word(bytes, header)?) * 2;
    let name = unicode(slice(bytes, header + 2, name_size)?)?;
    let mut at = header + 2 + name_size;
    if name.is_empty() || name.contains('\0') || word(bytes, at)? != 0 {
        return Err(Error::InvalidPackage);
    }
    at += 2;
    let count = match (kind, groups) {
        (1, 2 | 3) => 2,
        (2, 1 | 2) => 1,
        (3, 3) | (4, 1) => 0,
        _ => return Err(Error::InvalidPackage),
    };
    let mut properties = Properties::default();
    for group in 0..count {
        let len = usize::from(word(bytes, at)?);
        at += 2;
        let data = slice(bytes, at, len)?;
        let skip = if kind == 1 && group == 0 {
            if usize::from(word(data, 0)?) != index {
                return Err(Error::InvalidPackage);
            }
            2
        } else {
            0
        };
        let direct = Properties::read(&data[skip..], part, offset + at + skip, losses)?;
        properties = direct.overlay(properties);
        at += len.next_multiple_of(2);
        if at > bytes.len() {
            return Err(Error::InvalidPackage);
        }
    }
    Ok(Style {
        kind,
        base,
        properties,
    })
}

// Resolve the inheritance graph without recursing on the untrusted istdBase chain.
fn resolve(styles: &mut [Option<Style>]) -> Result<()> {
    let mut state = vec![0; styles.len()];
    let mut path = Vec::new();
    for index in 0..styles.len() {
        let Some(item) = styles[index] else { continue };
        let mut current = index;
        loop {
            let entry = styles
                .get(current)
                .copied()
                .flatten()
                .ok_or(Error::InvalidPackage)?;
            if entry.kind != item.kind || state[current] == 1 {
                return Err(Error::InvalidPackage);
            }
            if state[current] == 2 {
                break;
            }
            state[current] = 1;
            path.push(current);
            if entry.base == NO_BASE {
                break;
            }
            current = usize::from(entry.base);
        }
        while let Some(node) = path.pop() {
            let mut entry = styles[node].ok_or(Error::InvalidPackage)?;
            if entry.base != NO_BASE {
                let parent = styles[usize::from(entry.base)].ok_or(Error::InvalidPackage)?;
                entry.properties = entry.properties.on(parent.properties);
            }
            styles[node] = Some(entry);
            state[node] = 2;
        }
    }
    Ok(())
}

impl Styles {
    pub fn read(fib: &Fib, table: &[u8], losses: &mut Losses) -> Result<Self> {
        let fonts = font_names(&table[fib.range(FONTS)])?;
        let range = fib.range(STYLES);
        let offset = range.start;
        let bytes = &table[range];
        let size = usize::from(word(bytes, 0)?);
        let info = slice(bytes, 2, size)?;
        let count = usize::from(word(info, 0)?);
        let header = usize::from(word(info, 2)?);
        if !(15..0xffe).contains(&count) || !matches!(header, 10 | 18) || size < 18 {
            return Err(Error::InvalidPackage);
        }
        let defaults = Properties {
            half_points: Some(20),
            fonts: [
                Some(word(info, 12)?),
                Some(word(info, 14)?),
                Some(word(info, 16)?),
            ],
            ..Properties::default()
        };
        let mut entries = Vec::with_capacity(count);
        let mut at = size + 2;
        for index in 0..count {
            let len = usize::from(word(bytes, at)?);
            at += 2;
            if len > i16::MAX as usize {
                return Err(Error::InvalidPackage);
            }
            let entry = if len == 0 {
                None
            } else {
                Some(style(
                    slice(bytes, at, len)?,
                    header,
                    index,
                    fib.table,
                    offset + at,
                    losses,
                )?)
            };
            entries.push(entry);
            at += len.next_multiple_of(2);
        }
        if at != bytes.len() {
            return Err(Error::InvalidPackage);
        }
        resolve(&mut entries)?;
        Ok(Self {
            entries,
            fonts,
            defaults,
        })
    }

    fn get(&self, index: u16, expected: u16) -> Result<Properties> {
        match self.entries.get(usize::from(index)) {
            Some(Some(style)) if style.kind == expected => Ok(style.properties),
            Some(None) if matches!((index, expected), (0, 1) | (10, 2)) => {
                Ok(Properties::default())
            }
            _ => Err(Error::InvalidPackage),
        }
    }

    pub fn paragraph(
        &self,
        direct: Properties,
    ) -> Result<(ParagraphFormat, ParagraphFlow, Properties)> {
        let index = direct.paragraph.unwrap_or_default();
        let style = self.get(index, 1)?.on(self.defaults);
        let para = direct.overlay(style);
        let heading_level = match index {
            1..=9 => NonZeroU32::new(u32::from(index)),
            _ => para
                .outline
                .filter(|level| *level < 9)
                .and_then(|level| NonZeroU32::new(u32::from(level) + 1)),
        };
        Ok((
            ParagraphFormat {
                alignment: para.align,
                heading_level,
            },
            para.flow.model(),
            style,
        ))
    }

    pub fn character(&self, direct: Properties, paragraph: Properties) -> Result<Properties> {
        let base = if let Some(index) = direct.character {
            self.get(index, 2)?.on(paragraph)
        } else {
            paragraph
        };
        let effective = direct.on(base);
        for font in effective.fonts.into_iter().flatten() {
            self.font(font)?;
        }
        if let Some((font, _)) = effective.symbol {
            self.font(font)?;
        }
        Ok(effective)
    }

    fn font(&self, index: u16) -> Result<Option<&str>> {
        if self.fonts.is_empty() && index == 0 {
            return Ok(None);
        }
        self.fonts
            .get(usize::from(index))
            .map(|s| Some(s.as_str()))
            .ok_or(Error::InvalidPackage)
    }

    pub fn format(&self, properties: Properties, font: u16) -> Result<Format> {
        Ok(Format {
            bold: properties.bold.map(|b| b == 1),
            italic: properties.italic.map(|b| b == 1),
            font_family: self.font(font)?.map(str::to_owned),
            font_size_hundredths_pt: properties
                .half_points
                .and_then(|n| NonZeroU32::new(u32::from(n) * 50)),
            color_rgb: properties.color.flatten(),
            highlight_rgb: properties.highlight.flatten(),
            script: properties.script,
            ..Format::default()
        })
    }
}

pub(super) fn font_index(props: Properties, c: char) -> u16 {
    let group = match u32::from(c) {
        0x20..=0x7f => 0,
        0x1100..=0x11ff
        | 0x2e80..=0xa4cf
        | 0xac00..=0xd7af
        | 0xf900..=0xfaff
        | 0xfe30..=0xfe4f
        | 0xff00..=0xffef
        | 0x20000..=0x323af => 1,
        _ => 2,
    };
    props.fonts[group].unwrap_or_default()
}
