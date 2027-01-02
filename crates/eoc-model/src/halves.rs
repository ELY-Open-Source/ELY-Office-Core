//! Halves of characters that take two UTF-16 units. Workbooks that count units can cut such a character, and Excel keeps
//! the half. Text here is UTF-8, which has no halves, so two noncharacters stand for one. Unicode reserves those for
//! internal use, so no character of a real text is taken for a half. A half never leaves a workbook in this form.
use std::borrow::Cow;

const ROW: std::ops::RangeInclusive<char> = '\u{fdd0}'..='\u{fdef}';
/// The first byte of every character in the row.
const LEAD: u8 = 0xef;

/// One of 64 noncharacters: the row, then the last two code points of the planes 1 to 16.
fn mark(at: u32) -> Option<char> {
    char::from_u32(match at {
        0..32 => 0xfdd0 + at,
        _ => ((at - 32) / 2 + 1) * 0x1_0000 + 0xfffe + at % 2,
    })
}

/// The place of a noncharacter that stands in a half, from 0 to 63.
pub(crate) fn place(c: char) -> Option<u16> {
    let code = u32::from(c);
    match code {
        0xfdd0..=0xfdef => Some((code - 0xfdd0) as u16),
        0x1_fffe.. if code & 0xfffe == 0xfffe => {
            Some((32 + ((code >> 16) - 1) * 2 + (code & 1)) as u16)
        }
        _ => None,
    }
}

fn push_half(text: &mut String, unit: u16) {
    let at = u32::from(unit - 0xd800);
    text.extend([mark(at >> 6), mark(at & 63)].into_iter().flatten());
}

pub fn has_halves(text: &str) -> bool {
    text.as_bytes().contains(&LEAD) && text.contains(|c: char| ROW.contains(&c))
}

/// The UTF-16 units of a text, each half as its own.
pub fn units(text: &str) -> impl Iterator<Item = u16> + '_ {
    let mut rest = text.chars();
    let mut second = None;
    std::iter::from_fn(move || {
        if second.is_some() {
            return second.take();
        }
        let c = rest.next()?;
        if ROW.contains(&c)
            && let Some(high) = place(c)
            && let Some(low) = rest.clone().next().and_then(place)
        {
            rest.next();
            return Some(0xd800 + (high << 6) + low);
        }
        let mut room = [0; 2];
        let units = c.encode_utf16(&mut room);
        second = units.get(1).copied();
        units.first().copied()
    })
}

/// The text of UTF-16 units. Halves that fit together become one character.
pub fn from_units(units: impl IntoIterator<Item = u16>) -> String {
    let mut text = String::new();
    for c in char::decode_utf16(units) {
        match c {
            Ok(c) => text.push(c),
            Err(half) => push_half(&mut text, half.unpaired_surrogate()),
        }
    }
    text
}

/// The text with halves that fit together as one character. Call it after texts were put together.
pub fn join(text: String) -> String {
    if has_halves(&text) {
        from_units(units(&text))
    } else {
        text
    }
}

/// The code points of a text, or its UTF-16 units. A half is its surrogate, which is no code point of a character.
pub fn letters(text: &str, whole: bool) -> Vec<u32> {
    if !whole {
        return units(text).map(u32::from).collect();
    }
    if !has_halves(text) {
        return text.chars().map(u32::from).collect();
    }
    char::decode_utf16(units(text))
        .map(|c| c.map_or_else(|half| half.unpaired_surrogate().into(), u32::from))
        .collect()
}

pub fn from_letters(letters: &[u32]) -> String {
    from_units(letters.iter().flat_map(|&letter| {
        let mut room = [0; 2];
        let count = match char::from_u32(letter) {
            Some(c) => c.encode_utf16(&mut room).len(),
            None => {
                room[0] = letter as u16;
                1
            }
        };
        room.into_iter().take(count)
    }))
}

/// How many characters a text has, or how many UTF-16 units.
pub fn count(text: &str, whole: bool) -> usize {
    if has_halves(text) {
        letters(text, whole).len()
    } else if whole {
        text.chars().count()
    } else {
        text.encode_utf16().count()
    }
}

fn replaced<'a>(text: &'a str, stand_in: &str) -> Cow<'a, str> {
    if !has_halves(text) {
        return Cow::Borrowed(text);
    }
    let mut result = String::with_capacity(text.len());
    for c in char::decode_utf16(units(text)) {
        match c {
            Ok(c) => result.push(c),
            Err(_) => result.push_str(stand_in),
        }
    }
    Cow::Owned(result)
}

/// The text outside a workbook: each half is the replacement character, as in the PDF and CSV files of Excel.
pub fn visible(text: &str) -> Cow<'_, str> {
    replaced(text, "\u{fffd}")
}

/// The text without its halves, as in the ODS files of Excel.
pub fn without(text: &str) -> Cow<'_, str> {
    replaced(text, "")
}

/// Every half with the UTF-16 unit it stands for, and the text between them.
pub fn pieces(text: &str) -> Vec<Result<String, u16>> {
    let mut found: Vec<Result<String, u16>> = Vec::new();
    for c in char::decode_utf16(units(text)) {
        match (c, found.last_mut()) {
            (Ok(c), Some(Ok(part))) => part.push(c),
            (Ok(c), _) => found.push(Ok(c.into())),
            (Err(half), _) => found.push(Err(half.unpaired_surrogate())),
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_half_is_one_unit_and_joins_only_in_its_order() {
        for unit in 0xd800..=0xdfff_u16 {
            let half = from_units([unit]);
            assert_eq!(units(&half).collect::<Vec<_>>(), [unit]);
            assert_eq!((count(&half, true), count(&half, false)), (1, 1));
            assert_eq!(letters(&half, true), [u32::from(unit)]);
            assert_eq!(from_letters(&[unit.into()]), half);
            assert_eq!((&*visible(&half), &*without(&half)), ("\u{fffd}", ""));
        }
        let (high, low) = (from_units([0xd83d]), from_units([0xde00]));
        assert_eq!(join(format!("a{high}{low}b")), "a😀b");
        let backwards = format!("{low}{high}");
        assert_eq!(join(backwards.clone()), backwards);
        assert_eq!(
            pieces(&format!("a{high}b")),
            [Ok("a".into()), Err(0xd83d), Ok("b".into())]
        );
    }

    #[test]
    fn no_character_of_a_text_is_taken_for_a_half() {
        let plain = (1..0x11_0000).filter_map(char::from_u32);
        for c in plain.filter(|c| place(*c).is_none()) {
            let text = format!("{c}{c}");
            assert!(!has_halves(&text), "{c:?}");
            assert_eq!(from_letters(&letters(&text, false)), text);
            assert_eq!(from_letters(&letters(&text, true)), text);
        }
        assert_eq!(
            (count("r\u{10f000}s", false), count("r\u{10f000}s", true)),
            (4, 3)
        );
        // Two private characters, a single noncharacter and Arabic letters beside the row stay what they are.
        for text in [
            "\u{10f000}\u{10f7ff}",
            "\u{1fffe}x",
            "\u{fdcf}\u{fdf0}",
            "。，",
        ] {
            assert_eq!(
                (join(text.into()), &*visible(text)),
                (text.to_owned(), text)
            );
        }
    }
}
