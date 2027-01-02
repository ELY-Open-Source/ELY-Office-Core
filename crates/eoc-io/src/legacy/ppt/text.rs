//! MS-PPT §2.9. TextBytes stores the low byte of each UTF-16 code unit.
use std::num::NonZeroU32;
use std::ops::Range;

use eoc_model::{Alignment, BoxDesign, BoxFont, BoxParagraph, BoxThemeRun, Format, TextFormat};

use super::deck::Palette;
use super::records::{Record, u16_at, u32_at, unicode};
use super::{ConversionEffect, Error, Result, Work, unique};
use Error::InvalidPackage as Invalid;

pub(super) struct Face {
    name: String,
    charset: u8,
}

impl Face {
    /// The font that PowerPoint gives to the East Asian letters of a run that names none for them.
    fn east_asian(&self, language: u16) -> Option<&str> {
        let (charset, other) = match language {
            0x0804 | 0x1004 => (134, "SimSun"),
            0x0404 | 0x0c04 | 0x1404 => (136, "PMingLiU"),
            0x0411 => (128, "MS PGothic"),
            0x0412 => (129, "Gulim"),
            _ => return None,
        };
        Some(if self.charset == charset {
            &self.name
        } else {
            other
        })
    }
}

/// The languages of a text with the byte at which each ends (TextSIRun, §2.9).
fn languages(mut record: &[u8], text: &str) -> Vec<(usize, u16)> {
    let mut result = Vec::new();
    let (mut chars, mut end) = (text.chars(), 0);
    while let Some((units, language, size)) = language(record) {
        let mut left = units as usize;
        while left != 0 {
            let Some(c) = chars.next() else {
                result.push((text.len(), language));
                return result;
            };
            left = left.saturating_sub(c.len_utf16());
            end += c.len_utf8();
        }
        result.push((end, language));
        record = &record[size..];
    }
    result
}

/// Length, language and size of the first run. Zero stands for no language.
fn language(record: &[u8]) -> Option<(u32, u16, usize)> {
    let units = u32_at(record, 0).ok().filter(|&units| units != 0)?;
    let mask = u32_at(record, 4).ok()?;
    let mut size = 8 + 2 * (mask & 0x47).count_ones() as usize;
    if mask & 0x20 != 0 {
        size += 4;
    }
    if mask & 0x200 != 0 {
        let tags = u32_at(record, size).ok()? as usize;
        size = tags.checked_mul(4)?.checked_add(size + 4)?;
    }
    if size > record.len() {
        return None;
    }
    let language = if mask & 2 != 0 {
        u16_at(record, 8 + 2 * (mask & 1) as usize).ok()?
    } else {
        0
    };
    Some((units, language, size))
}

/// Joins equal neighbours, as the formats of today do.
fn name(runs: &mut Vec<BoxThemeRun>, bytes: Range<usize>, family: &str) {
    let font = BoxFont::Named(family.to_owned());
    if let Some(last) = runs.last_mut()
        && last.bytes.end == bytes.start
        && last.east_asian.as_ref() == Some(&font)
    {
        last.bytes.end = bytes.end;
        return;
    }
    runs.push(BoxThemeRun {
        bytes,
        font: None,
        east_asian: Some(font),
        complex: None,
        color: None,
    });
}

pub(super) fn fonts(environment: Option<Record<'_>>, work: &mut Work) -> Result<Vec<Face>> {
    let mut result = Vec::new();
    let Some(environment) = environment else {
        return Ok(result);
    };
    environment.header(15, 0)?;
    let mut collection = None;
    for child in environment.children() {
        work.count()?;
        let child = child?;
        if child.kind == 0x7d5 {
            unique(&mut collection, child)?;
        } else {
            work.discard(child)?;
        }
    }
    let Some(collection) = collection else {
        return Ok(result);
    };
    collection.header(15, 0)?;
    for entry in collection.children() {
        work.count()?;
        let entry = entry?;
        if entry.kind != 0xfb7 {
            work.discard(entry)?;
            continue;
        }
        if entry.version != 0 || entry.instance > 128 || entry.body.len() != 68 {
            return Err(Invalid);
        }
        let field = &entry.body[..64];
        let end = field
            .as_chunks::<2>()
            .0
            .iter()
            .position(|bytes| *bytes == [0, 0])
            .ok_or(Invalid)?;
        let name = unicode(&field[..end * 2])?;
        if name.trim().is_empty() {
            return Err(Invalid);
        }
        result.push(Face {
            name,
            charset: entry.body[64],
        });
    }
    work.mark(collection, ConversionEffect::Rewrite)?;
    Ok(result)
}

pub(super) struct Body<'a> {
    header: Record<'a>,
    chars: Option<Record<'a>>,
    style: Option<Record<'a>>,
    languages: &'a [u8],
    used: bool,
}

impl<'a> Body<'a> {
    pub fn new(header: Record<'a>) -> Result<Self> {
        if header.version != 0 || header.instance > 5 || header.body.len() != 4 {
            return Err(Invalid);
        }
        Ok(Self {
            header,
            chars: None,
            style: None,
            languages: &[],
            used: false,
        })
    }

    pub fn add(&mut self, record: Record<'a>, work: &mut Work) -> Result<()> {
        match record.kind {
            0xfa0 | 0xfa8 => {
                record.header(0, 0)?;
                if self.style.is_some() {
                    return Err(Invalid);
                }
                unique(&mut self.chars, record)
            }
            0xfa1 => {
                record.header(0, 0)?;
                unique(&mut self.style, record)
            }
            0xf9e | 0xf9f => Err(Invalid),
            0xfaa => {
                self.languages = record.body;
                work.discard(record)
            }
            _ => work.discard(record),
        }
    }

    fn string(&self, work: &mut Work) -> Result<String> {
        let Some(record) = self.chars else {
            return Ok(String::new());
        };
        work.charge(record.body.len().saturating_mul(2))?;
        let source = if record.kind == 0xfa0 {
            unicode(record.body)?
        } else {
            if record.body.contains(&0) {
                return Err(Invalid);
            }
            record.body.iter().copied().map(char::from).collect()
        };
        if source.contains(['\r', '\u{b}']) {
            work.mark(record, ConversionEffect::Rewrite)?;
            Ok(source.replace(['\r', '\u{b}'], "\n"))
        } else {
            Ok(source)
        }
    }

    fn read(&mut self, fonts: &[Face], palette: Option<&Palette>, work: &mut Work) -> Result<Text> {
        let value = self.string(work)?;
        let mut text = Text {
            value,
            formats: Vec::new(),
            design: BoxDesign::default(),
        };
        if let Some(style) = self.style {
            work.charge(style.body.len())?;
            let mut runs = Runs {
                bytes: style.body,
                partial: false,
            };
            runs.parse(&mut text, self.languages, fonts, palette, work)?;
            if runs.partial {
                work.mark(style, ConversionEffect::Flatten)?;
            }
        }
        self.used = true;
        Ok(text)
    }

    pub fn finish(self, work: &mut Work) -> Result<()> {
        if !self.used {
            self.string(work)?;
            for record in [Some(self.header), self.chars, self.style]
                .into_iter()
                .flatten()
            {
                work.discard(record)?;
            }
        }
        Ok(())
    }
}

pub(super) struct Text {
    pub value: String,
    pub formats: Vec<TextFormat>,
    pub design: BoxDesign,
}

pub(super) fn textbox(
    record: Record<'_>,
    outlines: &mut [Body<'_>],
    fonts: &[Face],
    palette: Option<&Palette>,
    work: &mut Work,
) -> Result<Text> {
    record.header(15, 0)?;
    let mut children = record.children();
    let first = children.next().ok_or(Invalid)??;
    match first.kind {
        0xf9e => {
            first.fixed(0, 4)?;
            let index = u32_at(first.body, 0)? as usize;
            for extra in children {
                work.count()?;
                let extra = extra?;
                if matches!(extra.kind, 0xf9e..=0xfa1 | 0xfa8) {
                    return Err(Invalid);
                }
                work.discard(extra)?;
            }
            outlines
                .get_mut(index)
                .ok_or(Invalid)?
                .read(fonts, palette, work)
        }
        0xf9f => {
            first.header(0, 0)?;
            let mut body = Body::new(first)?;
            for child in children {
                work.count()?;
                body.add(child?, work)?;
            }
            body.read(fonts, palette, work)
        }
        _ => Err(Invalid),
    }
}

/// What a run states, with the numbers of its fonts for all letters and for the East Asian ones.
#[derive(Default)]
struct Look {
    format: Format,
    font: Option<usize>,
    east_asian: Option<usize>,
}

struct Runs<'a> {
    bytes: &'a [u8],
    partial: bool,
}

impl Runs<'_> {
    fn word(&mut self) -> Result<u16> {
        let n = u16_at(self.bytes, 0)?;
        self.bytes = &self.bytes[2..];
        Ok(n)
    }

    fn dword(&mut self) -> Result<u32> {
        let n = u32_at(self.bytes, 0)?;
        self.bytes = &self.bytes[4..];
        Ok(n)
    }

    fn count(&mut self, remaining: &mut usize) -> Result<usize> {
        let n = self.dword()? as usize;
        if n == 0 {
            return Err(Invalid);
        }
        *remaining = remaining.checked_sub(n).ok_or(Invalid)?;
        Ok(n)
    }

    fn paragraph(&mut self) -> Result<BoxParagraph> {
        let level = self.word()?;
        let mask = self.dword()?;
        self.partial |= mask & !0x800 != 0;
        if mask & 0x0380_0000 != 0 || level > 8 {
            return Err(Invalid);
        }
        let mut paragraph = BoxParagraph {
            level: Some(level as u8),
            ..Default::default()
        };
        // TextPFException fields are serialized in field order, not in mask bit order.
        for flag in [
            15, 0x80, 0x10, 0x40, 0x20, 0x800, 0x1000, 0x2000, 0x4000, 0x100, 0x400, 0x8000,
            0x100000, 0x10000, 0xe0000, 0x200000,
        ] {
            if mask & flag == 0 {
                continue;
            }
            match flag {
                0x20 => {
                    self.dword()?;
                }
                0x800 => {
                    paragraph.alignment = match self.word()? {
                        0 => Some(Alignment::Start),
                        1 => Some(Alignment::Center),
                        2 => Some(Alignment::End),
                        3 => Some(Alignment::Justify),
                        4 => Some(Alignment::Distribute),
                        _ => {
                            self.partial = true;
                            None
                        }
                    };
                }
                0x100000 => {
                    let count = usize::from(self.word()?);
                    self.bytes = self.bytes.get(count * 4..).ok_or(Invalid)?;
                }
                _ => {
                    self.word()?;
                }
            }
        }
        Ok(paragraph)
    }

    fn character(&mut self, fonts: &[Face], palette: Option<&Palette>) -> Result<Look> {
        let mask = self.dword()?;
        if mask & 0x0710_0000 != 0 {
            return Err(Invalid);
        }
        let mut look = Look::default();
        let format = &mut look.format;
        self.partial |= mask & !0x0027_0003 != 0;
        if mask & 0x3eb7 != 0 {
            let style = self.word()?;
            format.bold = (mask & 1 != 0).then_some(style & 1 != 0);
            format.italic = (mask & 2 != 0).then_some(style & 2 != 0);
        }
        if mask & 0x10000 != 0 {
            let index = usize::from(self.word()?);
            format.font_family = fonts.get(index).map(|face| face.name.clone());
            self.partial |= format.font_family.is_none();
            look.font = Some(index);
        }
        if mask & 0x200000 != 0 {
            look.east_asian = Some(usize::from(self.word()?));
        }
        for flag in [0x400000, 0x800000] {
            if mask & flag != 0 {
                self.word()?;
            }
        }
        if mask & 0x20000 != 0 {
            let points = self.word()?;
            if !(1..=4000).contains(&points) {
                return Err(Invalid);
            }
            format.font_size_hundredths_pt = NonZeroU32::new(u32::from(points) * 100);
        }
        if mask & 0x40000 != 0 {
            let [r, g, b, index] = self.dword()?.to_le_bytes();
            format.color_rgb = match index {
                0xfe => Some([r, g, b]),
                0xff => None,
                0..=7 => palette.map(|colors| colors[usize::from(index)]),
                _ => return Err(Invalid),
            };
            self.partial |= format.color_rgb.is_none();
        }
        if mask & 0x80000 != 0 {
            // Position is a percentage of line height, not an absolute baseline shift.
            let position = self.word()? as i16;
            if !(-100..=100).contains(&position) {
                return Err(Invalid);
            }
            if position == 0 {
                format.position = Some(0);
            }
        }
        Ok(look)
    }

    fn parse(
        &mut self,
        output: &mut Text,
        languages: &[u8],
        fonts: &[Face],
        palette: Option<&Palette>,
        work: &mut Work,
    ) -> Result<()> {
        // MS-PPT TextHeaderAtom includes an implicit final CR in both run counts.
        let text = output.value.as_str();
        let units = text.encode_utf16().count() + 1;
        let mut left = units;
        let mut paragraphs = text.chars().chain(std::iter::once('\n'));
        let mut index = 0;
        while left != 0 {
            work.count()?;
            let mut count = self.count(&mut left)?;
            let paragraph = self.paragraph()?;
            while count != 0 {
                let c = paragraphs.next().ok_or(Invalid)?;
                count = count.checked_sub(c.len_utf16()).ok_or(Invalid)?;
                if c == '\n' {
                    work.charge(std::mem::size_of::<BoxParagraph>())?;
                    output.design.paragraphs.insert(index, paragraph.clone());
                    index += 1;
                } else if count == 0 {
                    self.partial = true;
                }
            }
        }
        let languages = self::languages(languages, text);
        left = units;
        let mut chars = text.chars().chain(std::iter::once('\r'));
        let mut end = 0usize;
        while left != 0 {
            work.count()?;
            let start = end;
            let mut count = self.count(&mut left)?;
            let look = self.character(fonts, palette)?;
            while count != 0 {
                let c = chars.next().ok_or(Invalid)?;
                count = count.checked_sub(c.len_utf16()).ok_or(Invalid)?;
                end = (end + c.len_utf8()).min(text.len());
            }
            let face = |index: Option<usize>| fonts.get(index?);
            let scripts = &mut output.design.theme_runs;
            if start < end {
                let charge = std::mem::size_of::<BoxThemeRun>() + 128;
                if let Some(named) = face(look.east_asian) {
                    work.charge(charge)?;
                    name(scripts, start..end, &named.name);
                } else if let Some(shown) = face(look.font) {
                    let mut from = start;
                    for &(stop, language) in languages.iter().filter(|part| part.0 > start) {
                        let to = stop.min(end);
                        if let Some(family) = shown.east_asian(language).filter(|_| from < to) {
                            work.charge(charge)?;
                            name(scripts, from..to, family);
                        }
                        from = to;
                    }
                }
            }
            let format = look.format;
            if start < end && format != Format::default() {
                work.charge(
                    std::mem::size_of::<TextFormat>()
                        + format.font_family.as_ref().map_or(0, String::len),
                )?;
                output.formats.push(TextFormat {
                    bytes: start..end,
                    format,
                });
            }
        }
        if !self.bytes.is_empty() {
            return Err(Invalid);
        }
        Ok(())
    }
}
