//! What Excel's reader of XML does with a document before its elements count.

/// Whether an XML declaration without its brackets is one that Excel reads. The encoding may be any text.
fn is_declaration(source: &str) -> bool {
    let mut rest = source;
    let mut names = ["version", "encoding", "standalone"].into_iter();
    let mut first = true;
    loop {
        let trimmed = rest.trim_start_matches([' ', '\t', '\r', '\n']);
        if trimmed.is_empty() {
            return !first;
        }
        let spaced = trimmed.len() < rest.len();
        let Some((name, after)) = trimmed.split_once('=') else {
            return false;
        };
        let name = name.trim_ascii_end();
        let after = after.trim_ascii_start();
        let Some(quote) = after.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
            return false;
        };
        let Some((value, next)) = after[1..].split_once(quote) else {
            return false;
        };
        let right = match name {
            "version" => value == "1.0",
            "standalone" => matches!(value, "yes" | "no"),
            _ => true,
        };
        if !spaced || !right || first != (name == "version") || !names.any(|known| known == name) {
            return false;
        }
        first = false;
        rest = next;
    }
}

/// The length of a reference to a character by its number, and the character.
fn reference(source: &str) -> Option<(usize, char)> {
    let number = source.strip_prefix("&#")?;
    let end = number.find(';')?;
    let (digits, base) = match number[..end].strip_prefix('x') {
        Some(digits) => (digits, 16),
        None => (&number[..end], 10),
    };
    if !digits.chars().all(|c| c.is_digit(base)) {
        return None;
    }
    let found = char::from_u32(u32::from_str_radix(digits, base).ok()?)?;
    let allowed = matches!(found, '\t' | '\n' | '\r' | ' '..='\u{fffd}' | '\u{10000}'..);
    allowed.then_some((end + 3, found))
}

/// The document with the line ends and the white space that Excel keeps. None where Excel refuses it although it
/// is well formed for others.
pub(super) fn prepared(source: &str) -> Option<String> {
    let mut rest = source;
    if let Some(after) = source.strip_prefix("<?xml")
        && after.starts_with([' ', '\t', '\r', '\n', '?'])
    {
        let (declaration, after) = after.split_once("?>")?;
        if !is_declaration(declaration) {
            return None;
        }
        rest = after;
    } else if source.starts_with('\u{feff}') {
        return None;
    }
    let mut out = String::with_capacity(rest.len());
    let (mut tag, mut quote) = (false, None);
    while let Some(c) = rest.chars().next() {
        let plain = [("<!--", "-->"), ("<![CDATA[", "]]>"), ("<?", "?>")]
            .into_iter()
            .find(|(start, _)| !tag && rest.starts_with(start));
        if let Some((start, end)) = plain {
            let inner = &rest[start.len()..];
            let name = inner.split([' ', '\t', '\r', '\n', '?']).next();
            if start == "<?" && name.is_some_and(|name| name.eq_ignore_ascii_case("xml")) {
                return None;
            }
            let length = start.len() + inner.find(end)? + end.len();
            out.push_str(&rest[..length]);
            rest = &rest[length..];
            continue;
        }
        let mut length = c.len_utf8();
        match c {
            '&' if rest.starts_with("&#") => {
                let (size, found) = reference(rest)?;
                length = size;
                if found != '\r' {
                    out.push_str(&rest[..size]);
                } else if !reference(&rest[size..]).is_some_and(|(_, next)| next == '\n') {
                    out.push_str("&#10;");
                }
            }
            '\t' if quote.is_some() => out.push_str("&#9;"),
            '\r' if quote.is_some() && rest[1..].starts_with('\n') => {}
            '\r' | '\n' if quote.is_some() => out.push_str("&#10;"),
            _ => {
                match c {
                    '<' => tag = true,
                    '>' if quote.is_none() => tag = false,
                    '"' | '\'' if tag && quote.is_none() => quote = Some(c),
                    _ if quote == Some(c) => quote = None,
                    _ => {}
                }
                out.push(c);
            }
        }
        rest = &rest[length..];
    }
    Some(out)
}
