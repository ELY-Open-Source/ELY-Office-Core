//! What Excel, LibreOffice Calc and Google Sheets state about the cells of their tables.

use std::collections::HashMap;

use super::super::cells::{SheetCell, Stated};
use super::css::unquote;
use super::scan::Attributes;
use super::style::Own;

/// Where the programs name themselves, before the first cells.
const HEAD: usize = 64 * 1024;

pub(super) fn is_origin(source: &str) -> bool {
    let head = &source[..source.floor_char_boundary(HEAD)];
    [
        "urn:schemas-microsoft-com:office:excel",
        "Excel.Sheet",
        "google-sheets-html-origin",
        "data-sheets-root",
        " sdval=",
        " sdnum=",
        "body,div,table,thead,tbody,tfoot,tr,th,td,p",
    ]
    .iter()
    .any(|mark| head.contains(mark))
}

/// The separators of decimals and groups, which Excel states for its tables.
pub(super) fn separators<'a>(
    rules: impl Iterator<Item = (&'a str, &'a str)>,
) -> Option<(char, char)> {
    let (mut decimal, mut group) = (None, None);
    for (name, value) in rules {
        match name {
            "mso-displayed-decimal-separator" => decimal = unquote(value).chars().next(),
            "mso-displayed-thousand-separator" => group = unquote(value).chars().next(),
            _ => {}
        }
    }
    let (decimal, group) = (decimal?, group?);
    (decimal != group && !decimal.is_ascii_alphanumeric() && !group.is_ascii_alphanumeric())
        .then_some((decimal, group))
}

fn finite(text: &str) -> Option<f64> {
    text.trim().parse().ok().filter(|n: &f64| n.is_finite())
}

/// The cell, and whether it had a formula, of which only the result is taken.
pub(super) fn cell(attributes: Attributes<'_>, own: &Own) -> (SheetCell, bool) {
    let mut cell = SheetCell {
        value: Stated::Shown,
        format: own.number_format.clone(),
        wrap: own.wrap,
        unmerged: own.unmerged,
        rotation: own.rotation.unwrap_or(0),
    };
    if own.general {
        // Excel states the kind of a value by the side on which it stands.
        cell.value = match attributes.get("align").as_deref() {
            // Turned text has no side, whatever its value.
            None if cell.rotation == 0 => Stated::Text,
            Some("center") => Stated::Mark,
            _ => Stated::Shown,
        };
    }
    let mut formula = false;
    for (name, value) in attributes {
        let value = || super::scan::decode(value, true);
        match name.to_ascii_lowercase().as_str() {
            "x:num" => {
                if let Some(number) = finite(&value()) {
                    cell.value = Stated::Number(number);
                }
            }
            "x:str" => cell.value = Stated::Text,
            "x:bool" => cell.value = Stated::Boolean(value().trim().eq_ignore_ascii_case("true")),
            "x:err" => cell.value = Stated::Mark,
            "x:fmla" | "data-sheets-formula" => formula = true,
            "sdval" => {
                if let Some(number) = finite(&value()) {
                    cell.value = match cell.value {
                        Stated::Boolean(_) => Stated::Boolean(number != 0.),
                        _ => Stated::Number(number),
                    };
                }
            }
            // The languages of the document and of the format stand before the code.
            "sdnum" => {
                let value = value();
                match value.splitn(3, ';').nth(2).unwrap_or_default() {
                    "BOOLEAN" => {
                        cell.value = match cell.value {
                            Stated::Number(number) => Stated::Boolean(number != 0.),
                            _ => Stated::Boolean(false),
                        }
                    }
                    code => cell.format = Some(code.to_owned()).filter(|code| !code.is_empty()),
                }
            }
            "data-sheets-value" => {
                let members = members(&value()).unwrap_or_default();
                let number = |key: &str| match members.get(key) {
                    Some(Member::Number(number)) => Some(*number),
                    _ => None,
                };
                cell.value = match number("1").unwrap_or_default() as u32 {
                    2 => Stated::Text,
                    3 => number("3").map_or(Stated::Shown, Stated::Number),
                    4 => Stated::Boolean(number("4") == Some(1.)),
                    5 => Stated::Mark,
                    _ => Stated::Shown,
                };
            }
            "data-sheets-numberformat" => {
                if let Some(Member::Text(code)) =
                    members(&value()).and_then(|mut members| members.remove("2"))
                {
                    cell.format = Some(code);
                }
            }
            _ => {}
        }
    }
    (cell, formula)
}

enum Member {
    Text(String),
    Number(f64),
}

/// The members of a flat JSON object, which is all that Google Sheets writes about a value.
fn members(source: &str) -> Option<HashMap<String, Member>> {
    let mut rest = source.trim().strip_prefix('{')?.strip_suffix('}')?.trim();
    let mut found = HashMap::new();
    while !rest.is_empty() {
        let (key, next) = string(rest)?;
        let next = next.trim_start().strip_prefix(':')?.trim_start();
        let (member, next) = if next.starts_with('"') {
            let (text, next) = string(next)?;
            (Some(Member::Text(text)), next)
        } else {
            let end = next.find(',').unwrap_or(next.len());
            let member = match next[..end].trim() {
                "null" | "true" | "false" => None,
                number => Some(Member::Number(finite(number)?)),
            };
            (member, &next[end..])
        };
        if let Some(member) = member {
            found.insert(key, member);
        }
        rest = match next.trim_start() {
            "" => "",
            next => next.strip_prefix(',')?.trim_start(),
        };
    }
    Some(found)
}

/// A JSON string at the start of the text, and what follows it.
fn string(source: &str) -> Option<(String, &str)> {
    let body = source.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = body.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => return Some((out, &body[at + 1..])),
            '\\' => match chars.next()?.1 {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' | 'b' | 'f' => {}
                'u' => {
                    let code = body.get(chars.next()?.0..)?.get(..4)?;
                    chars.nth(2)?;
                    let c = u32::from_str_radix(code, 16).ok().and_then(char::from_u32);
                    out.push(c.unwrap_or('\u{fffd}'));
                }
                c => out.push(c),
            },
            c => out.push(c),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn members_of_flat_objects_are_read_and_others_refused() {
        let found =
            members(r##"{"1":2, "2" : "#,##0\u20ac \"x\"\n","3":-1.5e3,"4":null}"##).unwrap();
        assert!(matches!(&found["2"], Member::Text(text) if text == "#,##0\u{20ac} \"x\"\n"));
        assert!(matches!(found["3"], Member::Number(number) if number == -1500.));
        assert!(!found.contains_key("4"));
        assert!(members("{}").unwrap().is_empty());
        for broken in [
            "",
            "{",
            "[1]",
            r#"{"1"}"#,
            r#"{"1":"a}"#,
            r#"{"1":1 "2":2}"#,
            r#"{"\u12"}"#,
            r#"{"\"#,
            r#"{"1":"\u00e"}"#,
            "{\"1\":\"\\u0\u{e9}\u{e9}\"}",
            "{1:2}",
        ] {
            assert!(members(broken).is_none(), "{broken}");
        }
    }
}
