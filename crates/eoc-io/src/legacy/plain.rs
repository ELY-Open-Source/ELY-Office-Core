use std::ops::Range;

use eoc_model::{Model, Object};
use eoc_render::simd::Kernels;

use crate::{Error, MAX_EXPANDED_BYTES, Result};

pub(super) fn read(data: &[u8], range: Range<usize>) -> Result<(Model, usize)> {
    match data {
        [0xff, 0xfe, rest @ ..] => utf16(rest, range, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => utf16(rest, range, u16::from_be_bytes),
        _ => {
            let bytes = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
            let text = Kernels::active().utf8(bytes).map_err(|error| {
                eprintln!(
                    "stage=txt_decode encoding=utf8 offset={}",
                    error.valid_up_to
                );
                Error::InvalidPackage
            })?;
            paragraphs(text.chars().map(Ok), range)
        }
    }
}

fn utf16(data: &[u8], range: Range<usize>, word: fn([u8; 2]) -> u16) -> Result<(Model, usize)> {
    let (units, remainder) = data.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(Error::InvalidPackage);
    }
    let decoded = char::decode_utf16(units.iter().copied().map(word))
        .map(|scalar| scalar.map_err(|_| Error::InvalidPackage));
    paragraphs(decoded, range)
}

fn paragraphs(
    chars: impl Iterator<Item = Result<char>>,
    range: Range<usize>,
) -> Result<(Model, usize)> {
    let mut model = Model::default();
    let mut index = 0;
    let mut cr = false;
    let mut remaining = MAX_EXPANDED_BYTES - size_of::<Object>();
    let mut text = String::new();
    for ch in chars {
        let ch = ch?;
        if ch == '\n' && cr {
            cr = false;
            continue;
        }
        cr = ch == '\r';
        if matches!(ch, '\n' | '\r' | '\u{2029}') {
            remaining = remaining
                .checked_sub(size_of::<Object>())
                .ok_or(Error::Limit)?;
            if range.contains(&index) {
                model.insert(Object::Paragraph(std::mem::take(&mut text)))?;
            }
            index += 1;
            continue;
        }
        if (ch.is_control() && ch != '\t') || matches!(ch, '\u{fffe}' | '\u{ffff}') {
            return Err(Error::InvalidPackage);
        }
        remaining = remaining.checked_sub(ch.len_utf8()).ok_or(Error::Limit)?;
        if range.contains(&index) {
            text.try_reserve(ch.len_utf8()).map_err(|_| Error::Limit)?;
            text.push(ch);
        }
    }
    if range.contains(&index) {
        model.insert(Object::Paragraph(text))?;
    }
    Ok((model, index + 1))
}
