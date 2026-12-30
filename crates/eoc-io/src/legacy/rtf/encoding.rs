use std::borrow::Cow;

use crate::{Error, Result};

// MSFT-RTF 1.9.1, Font Table. An explicit cpg overrides fcharset.
pub(super) fn charset(value: u8) -> Option<u16> {
    Some(match value {
        0 => 1252,
        1 => return None,
        2 => 42,
        77 => 10000,
        89 => 10007,
        128 => 932,
        129 => 949,
        134 => 936,
        136 => 950,
        161 => 1253,
        162 => 1254,
        163 => 1258,
        177 => 1255,
        178 => 1256,
        186 => 1257,
        204 => 1251,
        222 => 874,
        238 => 1250,
        254 => 437,
        255 => 850,
        _ => 0,
    })
}

pub(super) fn is_lead(page: u16, b: u8) -> bool {
    match page {
        932 => matches!(b, 0x81..=0x9f | 0xe0..=0xfc),
        936 | 949 | 950 | 54936 => (0x81..=0xfe).contains(&b),
        _ => false,
    }
}

// Return the complete characters before a buffer boundary, including escaped DBCS pairs.
pub(super) fn complete_prefix(page: u16, bytes: &[u8]) -> Result<usize> {
    if page == 65001 {
        return match str::from_utf8(bytes) {
            Ok(_) => Ok(bytes.len()),
            Err(error) if error.error_len().is_none() => Ok(error.valid_up_to()),
            Err(_) => Err(Error::InvalidPackage),
        };
    }
    if !matches!(page, 932 | 936 | 949 | 950 | 54936) {
        return Ok(bytes.len());
    }
    let mut offset = 0;
    while offset < bytes.len() {
        let width = if !is_lead(page, bytes[offset]) {
            1
        } else if page == 54936 && bytes.get(offset + 1).is_some_and(u8::is_ascii_digit) {
            4
        } else {
            2
        };
        if width > bytes.len() - offset {
            break;
        }
        offset += width;
    }
    Ok(offset)
}

fn encoding(page: u16) -> Result<&'static encoding_rs::Encoding> {
    use encoding_rs as enc;
    Ok(match page {
        866 => enc::IBM866,
        874 => enc::WINDOWS_874,
        932 => enc::SHIFT_JIS,
        936 => enc::GBK,
        949 => enc::EUC_KR,
        950 => enc::BIG5,
        1250 => enc::WINDOWS_1250,
        1251 => enc::WINDOWS_1251,
        1252 => enc::WINDOWS_1252,
        1253 => enc::WINDOWS_1253,
        1254 => enc::WINDOWS_1254,
        1255 => enc::WINDOWS_1255,
        1256 => enc::WINDOWS_1256,
        1257 => enc::WINDOWS_1257,
        1258 => enc::WINDOWS_1258,
        10000 => enc::MACINTOSH,
        10007 => enc::X_MAC_CYRILLIC,
        20866 => enc::KOI8_R,
        21866 => enc::KOI8_U,
        28592 => enc::ISO_8859_2,
        28593 => enc::ISO_8859_3,
        28594 => enc::ISO_8859_4,
        28595 => enc::ISO_8859_5,
        28596 => enc::ISO_8859_6,
        28597 => enc::ISO_8859_7,
        28598 => enc::ISO_8859_8,
        28603 => enc::ISO_8859_13,
        28605 => enc::ISO_8859_15,
        54936 => enc::GB18030,
        65001 => enc::UTF_8,
        _ => return Err(Error::Unsupported),
    })
}

pub(super) fn document_page(page: u16) -> Result<u16> {
    if !matches!(page, 437 | 850 | 28591) {
        encoding(page)?;
    }
    Ok(page)
}

pub(super) fn decode(page: u16, data: &[u8]) -> Result<Cow<'_, str>> {
    if matches!(page, 437 | 850 | 28591) {
        let text: String = data
            .iter()
            .map(|&b| match (page, b) {
                (437, 128..) => CP437[usize::from(b - 128)],
                (850, 128..) => CP850[usize::from(b - 128)],
                _ => char::from(b),
            })
            .collect();
        return Ok(Cow::Owned(text));
    }
    encoding(page)?
        .decode_without_bom_handling_and_without_replacement(data)
        .ok_or(Error::InvalidPackage)
}

// Microsoft PC mappings, Unicode Public/MAPPINGS/VENDORS/MICSFT/PC, bytes 0x80..=0xff.
const CP437: [char; 128] = [
    'Ç', 'ü', 'é', 'â', 'ä', 'à', 'å', 'ç', 'ê', 'ë', 'è', 'ï', 'î', 'ì', 'Ä', 'Å', 'É', 'æ', 'Æ',
    'ô', 'ö', 'ò', 'û', 'ù', 'ÿ', 'Ö', 'Ü', '¢', '£', '¥', '₧', 'ƒ', 'á', 'í', 'ó', 'ú', 'ñ', 'Ñ',
    'ª', 'º', '¿', '⌐', '¬', '½', '¼', '¡', '«', '»', '░', '▒', '▓', '│', '┤', '╡', '╢', '╖', '╕',
    '╣', '║', '╗', '╝', '╜', '╛', '┐', '└', '┴', '┬', '├', '─', '┼', '╞', '╟', '╚', '╔', '╩', '╦',
    '╠', '═', '╬', '╧', '╨', '╤', '╥', '╙', '╘', '╒', '╓', '╫', '╪', '┘', '┌', '█', '▄', '▌', '▐',
    '▀', 'α', 'ß', 'Γ', 'π', 'Σ', 'σ', 'µ', 'τ', 'Φ', 'Θ', 'Ω', 'δ', '∞', 'φ', 'ε', '∩', '≡', '±',
    '≥', '≤', '⌠', '⌡', '÷', '≈', '°', '∙', '·', '√', 'ⁿ', '²', '■', '\u{a0}',
];

const CP850: [char; 128] = [
    'Ç', 'ü', 'é', 'â', 'ä', 'à', 'å', 'ç', 'ê', 'ë', 'è', 'ï', 'î', 'ì', 'Ä', 'Å', 'É', 'æ', 'Æ',
    'ô', 'ö', 'ò', 'û', 'ù', 'ÿ', 'Ö', 'Ü', 'ø', '£', 'Ø', '×', 'ƒ', 'á', 'í', 'ó', 'ú', 'ñ', 'Ñ',
    'ª', 'º', '¿', '®', '¬', '½', '¼', '¡', '«', '»', '░', '▒', '▓', '│', '┤', 'Á', 'Â', 'À', '©',
    '╣', '║', '╗', '╝', '¢', '¥', '┐', '└', '┴', '┬', '├', '─', '┼', 'ã', 'Ã', '╚', '╔', '╩', '╦',
    '╠', '═', '╬', '¤', 'ð', 'Ð', 'Ê', 'Ë', 'È', 'ı', 'Í', 'Î', 'Ï', '┘', '┌', '█', '▄', '¦', 'Ì',
    '▀', 'Ó', 'ß', 'Ô', 'Ò', 'õ', 'Õ', 'µ', 'þ', 'Þ', 'Ú', 'Û', 'Ù', 'ý', 'Ý', '¯', '´', '\u{ad}',
    '±', '‗', '¾', '¶', '§', '÷', '¸', '°', '¨', '·', '¹', '³', '²', '■', '\u{a0}',
];
