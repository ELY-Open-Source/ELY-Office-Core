//! Finds text in the groups that the reader skips.

use std::ops::Range;

use eoc_model::{Model, UnreadKind};

use super::destinations::discard;
use crate::legacy::lost::{form, text};
use crate::{ConversionDifference, ConversionSubject, Result};

/// The next control word at a backslash, its number and the bytes up to the text behind it.
fn control(bytes: &[u8]) -> (&str, Option<i64>, usize) {
    let letters = bytes[1..].iter().take_while(|b| b.is_ascii_alphabetic());
    let end = 1 + letters.count();
    let word = std::str::from_utf8(&bytes[1..end]).unwrap_or_default();
    let sign = usize::from(bytes.get(end) == Some(&b'-'));
    let digits = bytes[end + sign..]
        .iter()
        .take_while(|b| b.is_ascii_digit());
    let count = digits.count();
    let stop = if count > 0 { end + sign + count } else { end };
    let value = std::str::from_utf8(&bytes[end..stop])
        .ok()
        .and_then(|number| number.parse().ok());
    (
        word,
        value,
        stop + usize::from(bytes.get(stop) == Some(&b' ')),
    )
}

/// Whether a group shows a character. Groups inside it that Word does not print do not count.
fn shows(bytes: &[u8]) -> bool {
    let (mut at, mut depth, mut hidden) = (0, 0usize, None);
    let mut first = false;
    let mut outer = true;
    while let Some(&byte) = bytes.get(at) {
        let printed = hidden.is_none();
        let mut length = 1;
        match byte {
            b'{' => {
                depth += 1;
                first = true;
                at += 1;
                continue;
            }
            b'}' => {
                if hidden == Some(depth) {
                    hidden = None;
                }
                depth = depth.saturating_sub(1);
            }
            b'\\' if bytes.get(at + 1).is_some_and(u8::is_ascii_alphabetic) => {
                let (word, value, size) = control(&bytes[at..]);
                length = size;
                if word == "bin" {
                    length += value.and_then(|n| usize::try_from(n).ok()).unwrap_or(0);
                }
                // The group in question is skipped itself, so only those inside it are looked up.
                if printed && first && !outer && discard(word) && word != "fldrslt" {
                    hidden = Some(depth);
                } else if printed {
                    let shown = match word {
                        "u" => value.is_some_and(|n| !(0..=32).contains(&n)),
                        "chpgn" | "chdate" | "chtime" | "sectnum" => true,
                        _ => false,
                    };
                    if shown {
                        return true;
                    }
                }
                outer = false;
            }
            b'\\' => {
                length = 2;
                match bytes.get(at + 1) {
                    Some(b'*') if printed && first && !outer => hidden = Some(depth),
                    Some(b'*') => {
                        at += length;
                        continue;
                    }
                    Some(b'\'') => {
                        length = 4;
                        let code = bytes.get(at + 2..at + 4);
                        let code = code.and_then(|hex| std::str::from_utf8(hex).ok());
                        let code = code.and_then(|hex| u8::from_str_radix(hex, 16).ok());
                        if printed && code.is_some_and(|code| code > b' ') {
                            return true;
                        }
                    }
                    Some(b'{' | b'}' | b'\\') if printed => return true,
                    _ => {}
                }
            }
            b if printed && b > b' ' => return true,
            _ => {}
        }
        first = false;
        at += length;
    }
    false
}

/// The text of a shape, in the form of Word 97 or the older one.
fn boxed(bytes: &[u8]) -> bool {
    [&b"\\shptxt"[..], b"\\dptxbxtext"].iter().any(|name| {
        let found = bytes.windows(name.len()).position(|part| part == *name);
        found.is_some_and(|at| {
            let mut depth = 0i32;
            let end = bytes[at..].iter().position(|byte| {
                depth += match byte {
                    b'{' => 1,
                    b'}' => -1,
                    _ => 0,
                };
                depth < 0
            });
            shows(&bytes[at..end.map_or(bytes.len(), |end| at + end)])
        })
    })
}

pub(super) fn tell(model: &mut Model, bytes: &[u8], losses: &[ConversionDifference]) -> Result<()> {
    for loss in losses {
        let ConversionSubject::Markup {
            part,
            bytes: range,
            name,
        } = &loss.subject
        else {
            continue;
        };
        let range: Range<usize> = range.clone();
        let Some(group) = bytes.get(range.clone()).filter(|group| !group.is_empty()) else {
            continue;
        };
        let kind = match name.as_str() {
            "header" | "headerl" | "headerr" | "headerf" | "footer" | "footerl" | "footerr"
            | "footerf" => Some(UnreadKind::Block),
            "footnote" => Some(UnreadKind::Note),
            "mmath" | "mmathPict" => Some(UnreadKind::Equation),
            "shp" | "shpgrp" | "do" => {
                if !boxed(group) {
                    form(model, part, range)?;
                    continue;
                }
                text(model, part, range, UnreadKind::TextBox, None)?;
                continue;
            }
            "annotation" | "pict" | "shppict" | "row" | "nestrow" => None,
            _ => continue,
        };
        match kind {
            Some(kind) if shows(group) => text(model, part, range, kind, None)?,
            Some(_) => {}
            None => form(model, part, range)?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{boxed, shows};

    #[test]
    fn only_groups_with_visible_characters_count_as_text() {
        for (group, expected) in [
            (
                r"{\headerr \ltrpar\pard\plain \f0 {\rtlch\fcs1 Title}\par }",
                true,
            ),
            (r"{\headerr \ltrpar\pard\plain \f0\fs24 \par }", false),
            (
                r"{\footerr \pard {\field{\*\fldinst  PAGE }{\fldrslt 1}}\par}",
                true,
            ),
            (r"{\footerr \pard \chpgn \par}", true),
            (r"{\footerr \pard \u39029\'d2\par}", true),
            (
                r"{\headerl \pard {\*\bkmkstart a}{\pict\pngblip 89504e47}\par}",
                false,
            ),
            (r"{\footnote \chftn {\*\footnote}\par}", false),
        ] {
            assert_eq!(shows(group.as_bytes()), expected, "{group}");
        }
        let shape = |text: &str| {
            format!(r"{{\shp{{\*\shpinst{{\sp{{\sn x}}{{\sv 1}}}}{{\shptxt \pard {text}\par}}}}}}")
        };
        assert!(boxed(shape("inside").as_bytes()));
        assert!(!boxed(shape("").as_bytes()));
        assert!(!boxed(
            br"{\shp{\*\shpinst{\sp{\sn x}{\sv 1}}}} text behind"
        ));
    }
}
