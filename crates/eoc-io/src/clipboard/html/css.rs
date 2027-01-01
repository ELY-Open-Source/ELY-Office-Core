//! The part of CSS that Office and browsers put on the clipboard: plain selectors, declarations, lengths and colors.

use std::collections::HashMap;

use super::super::lists::Stated;

/// A declaration with a lower-case name. The value keeps its quotes and escapes.
pub(super) type Declaration<'a> = (String, &'a str);

/// The place of a rule in its sheet, and what it declares.
type Rule<'a> = (usize, Vec<Declaration<'a>>);

/// Rules for one element name, one class or both, in the order of the style sheet.
#[derive(Default)]
pub(super) struct Sheet<'a> {
    rules: HashMap<(String, String), Vec<Rule<'a>>>,
    order: usize,
    /// What Word states about a level of a list, for the list alone or for one of its overrides.
    lists: HashMap<(String, u8), Stated>,
}

impl<'a> Sheet<'a> {
    /// Add the rules of one style element. Returns how many selectors were too complex to keep.
    pub(super) fn add(&mut self, source: &'a str) -> usize {
        let mut skipped = 0;
        let mut rest = trim(source);
        while let Some((head, tail)) = cut(rest, '{') {
            let (body, next) = block(tail);
            rest = trim(next);
            let head = head.rsplit([';', '}']).next().unwrap_or_default();
            let head = trim(head);
            if head.starts_with('@') {
                // Definitions of pages and fonts say nothing about elements.
                if let Some(key) = list_level(head) {
                    self.state(key, body);
                }
                continue;
            }
            let list: Vec<_> = declarations(body).collect();
            for selector in head.split(',') {
                let Some(key) = simple(selector.trim()) else {
                    skipped += 1;
                    continue;
                };
                self.order += 1;
                self.rules
                    .entry(key)
                    .or_default()
                    .push((self.order, list.clone()));
            }
        }
        skipped
    }

    fn state(&mut self, key: (String, u8), body: &str) {
        let stated = self.lists.entry(key).or_default();
        for (name, value) in declarations(body) {
            match name.as_str() {
                "mso-level-number-format" => stated.format = Some(value.to_ascii_lowercase()),
                "mso-level-text" => stated.pattern = Some(number_format(value)),
                "mso-level-start-at" => stated.start = value.parse().ok(),
                _ => {}
            }
        }
    }

    /// A level of a list named as `l0.lfo1`, where the second part can change what the first states.
    pub(super) fn list(&self, name: &str, level: u8) -> Option<Stated> {
        let list = name.split('.').next().unwrap_or_default();
        let base = self.lists.get(&(list.to_owned(), level));
        let over = self.lists.get(&(name.to_owned(), level));
        let (base, over) = (base.or(over)?.clone(), over.cloned().unwrap_or_default());
        Some(Stated {
            format: over.format.or(base.format),
            pattern: over.pattern.or(base.pattern),
            start: over.start.or(base.start),
        })
    }

    /// Declarations for an element, from the weakest to the strongest.
    pub(super) fn matching(&self, name: &str, classes: &str) -> Vec<&Declaration<'a>> {
        let name = name.to_ascii_lowercase();
        let mut found = Vec::new();
        let mut look = |weight: u8, name: &str, class: &str| {
            if let Some(rules) = self.rules.get(&(name.to_owned(), class.to_owned())) {
                found.extend(rules.iter().map(|(order, list)| (weight, *order, list)));
            }
        };
        look(0, "", "");
        look(1, &name, "");
        for class in classes.split_ascii_whitespace() {
            look(2, "", class);
            look(3, &name, class);
        }
        found.sort_by_key(|(weight, order, _)| (*weight, *order));
        found.into_iter().flat_map(|(_, _, list)| list).collect()
    }
}

/// The list and the level, counted from zero, in `@list l0:level1` and `@list l0:level1 lfo2`.
fn list_level(head: &str) -> Option<(String, u8)> {
    let head = head.to_ascii_lowercase();
    let mut words = head.strip_prefix("@list")?.split_ascii_whitespace();
    let (list, level) = words.next()?.split_once(":level")?;
    let level: u8 = level.parse().ok().filter(|level| (1..=9).contains(level))?;
    let name = match words.next() {
        Some(over) => format!("{list}.{over}"),
        None => list.to_owned(),
    };
    Some((name, level - 1))
}

/// `name`, `.class`, `name.class` and `*`. Namespaces are written with an escaped colon.
fn simple(selector: &str) -> Option<(String, String)> {
    let plain = |text: &str| {
        text.chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ':'))
    };
    let selector = selector.replace("\\:", "\u{1}");
    if selector.contains(':') {
        return None;
    }
    let selector = selector.replace('\u{1}', ":");
    let (name, class) = selector.split_once('.').unwrap_or((&selector, ""));
    let name = if name == "*" { "" } else { name };
    let known = !selector.is_empty() && !selector.ends_with('.') && plain(name) && plain(class);
    known.then(|| (name.to_ascii_lowercase(), class.to_owned()))
}

/// Without the spaces and the HTML comment marks around old style sheets.
fn trim(text: &str) -> &str {
    let mut text = text.trim();
    loop {
        let next = text
            .strip_prefix("<!--")
            .or_else(|| text.strip_prefix("-->"))
            .or_else(|| {
                let body = text.strip_prefix("/*")?;
                Some(body.split_once("*/").map_or("", |(_, rest)| rest))
            });
        match next {
            Some(next) => text = next.trim_start(),
            None => return text,
        }
    }
}

/// Split at the first `end` outside quotes, parentheses, comments and escapes.
fn cut(text: &str, end: char) -> Option<(&str, &str)> {
    let mut quote = None;
    let mut depth = 0u32;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        match (quote, c) {
            (_, '\\') => drop(chars.next()),
            (Some(open), _) => {
                if c == open {
                    quote = None;
                }
            }
            (None, '"' | '\'') => quote = Some(c),
            (None, '(') => depth += 1,
            (None, ')') => depth = depth.saturating_sub(1),
            (None, _) if c == end && depth == 0 => return Some((&text[..at], &text[at + 1..])),
            _ => {}
        }
    }
    None
}

/// The content of a block whose opening brace is already read, and what follows it.
fn block(text: &str) -> (&str, &str) {
    let mut depth = 1u32;
    let mut quote = None;
    let mut chars = text.char_indices();
    while let Some((at, c)) = chars.next() {
        match (quote, c) {
            (_, '\\') => drop(chars.next()),
            (Some(open), _) => {
                if c == open {
                    quote = None;
                }
            }
            (None, '"' | '\'') => quote = Some(c),
            (None, '{') => depth += 1,
            (None, '}') => {
                depth -= 1;
                if depth == 0 {
                    return (&text[..at], &text[at + 1..]);
                }
            }
            _ => {}
        }
    }
    (text, "")
}

/// The declarations of a style attribute or a rule.
pub(super) fn declarations(text: &str) -> impl Iterator<Item = Declaration<'_>> {
    let mut rest = Some(text);
    std::iter::from_fn(move || {
        loop {
            let text = trim(rest?);
            let (part, tail) = match cut(text, ';') {
                Some((part, tail)) => (part, Some(tail)),
                None => (text, None),
            };
            rest = tail;
            if let Some((name, value)) = part.split_once(':') {
                let value = value.trim();
                let plain = value
                    .rsplit_once('!')
                    .filter(|(_, mark)| mark.trim().eq_ignore_ascii_case("important"))
                    .map_or(value, |(value, _)| value.trim_end());
                return Some((name.trim().to_ascii_lowercase(), plain));
            }
        }
    })
}

/// A value without its quotes and escapes, as font names need it.
pub(super) fn unquote(value: &str) -> String {
    plain(value, 6)
}

/// A number format of Excel, which writes an escape with exactly four digits and no space after it.
pub(super) fn number_format(value: &str) -> String {
    plain(value, 4)
}

fn plain(value: &str, most: usize) -> String {
    let value = value.trim();
    let inner = ['"', '\'']
        .into_iter()
        .find_map(|quote| value.strip_prefix(quote)?.strip_suffix(quote))
        .unwrap_or(value);
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let mut code = 0u32;
        let mut digits = 0;
        while digits < most
            && let Some(digit) = chars.peek().and_then(|c| c.to_digit(16))
        {
            code = code * 16 + digit;
            digits += 1;
            chars.next();
        }
        if digits == 0 {
            out.extend(chars.next());
            continue;
        }
        out.push(
            char::from_u32(code)
                .filter(|c| *c != '\0')
                .unwrap_or('\u{fffd}'),
        );
        if most == 6 && chars.peek().is_some_and(char::is_ascii_whitespace) {
            chars.next();
        }
    }
    out
}

/// Twentieths of a point. `base` is the font size for relative units, `None` refuses them.
pub(super) fn length(value: &str, base: Option<f64>) -> Option<f64> {
    let value = value.trim();
    let end = value
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+')))
        .unwrap_or(value.len());
    let number: f64 = value[..end].parse().ok()?;
    let unit = value[end..].trim().to_ascii_lowercase();
    let scale = match unit.as_str() {
        "pt" => 20.,
        "px" => 15.,
        "in" => 1440.,
        "cm" => 1440. / 2.54,
        "mm" => 144. / 2.54,
        "pc" => 240.,
        "em" => base?,
        "%" => base? / 100.,
        "" if number == 0. => 0.,
        _ => return None,
    };
    Some(number * scale).filter(|twips| twips.is_finite() && twips.abs() <= 31_680. * 20.)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Color {
    /// The color of the system or the surrounding text.
    Automatic,
    Transparent,
    Rgb([u8; 3]),
}

pub(super) fn color(value: &str) -> Option<Color> {
    let value = value.trim().to_ascii_lowercase();
    if let Some(digits) = value.strip_prefix('#') {
        if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let part = |at: usize, width: usize| {
            let byte = u8::from_str_radix(digits.get(at * width..(at + 1) * width)?, 16).ok()?;
            Some(if width == 1 { byte * 17 } else { byte })
        };
        let width = match digits.len() {
            3 | 4 => 1,
            6 | 8 => 2,
            _ => return None,
        };
        if digits.len() == 4 * width && part(3, width)? == 0 {
            return Some(Color::Transparent);
        }
        return Some(Color::Rgb([
            part(0, width)?,
            part(1, width)?,
            part(2, width)?,
        ]));
    }
    if let Some(body) = value
        .strip_prefix("rgba(")
        .or_else(|| value.strip_prefix("rgb("))
    {
        let parts: Vec<_> = body
            .strip_suffix(')')?
            .split([',', ' ', '/'])
            .filter(|part| !part.is_empty())
            .collect();
        let channel = |text: &str| {
            let (number, scale) = match text.strip_suffix('%') {
                Some(number) => (number, 2.55),
                None => (text, 1.),
            };
            let number: f64 = number.parse().ok()?;
            number
                .is_finite()
                .then(|| (number * scale).round().clamp(0., 255.) as u8)
        };
        return match parts.as_slice() {
            [_, _, _, alpha] if alpha.trim_end_matches('%').parse() == Ok(0f64) => {
                Some(Color::Transparent)
            }
            [red, green, blue] | [red, green, blue, _] => {
                Some(Color::Rgb([channel(red)?, channel(green)?, channel(blue)?]))
            }
            _ => None,
        };
    }
    match value.as_str() {
        "windowtext" | "auto" | "currentcolor" | "initial" | "inherit" => Some(Color::Automatic),
        "transparent" | "none" => Some(Color::Transparent),
        // Names of the system palette that Excel writes for its defaults.
        "window" => Some(Color::Rgb([255; 3])),
        name => NAMES
            .binary_search_by_key(&name, |(known, _)| known)
            .ok()
            .map(|at| {
                let [_, red, green, blue] = NAMES[at].1.to_be_bytes();
                Color::Rgb([red, green, blue])
            }),
    }
}

/// The named colors of CSS Color 4, sorted for a binary search.
const NAMES: [(&str, u32); 148] = [
    ("aliceblue", 0xf0f8ff),
    ("antiquewhite", 0xfaebd7),
    ("aqua", 0x00ffff),
    ("aquamarine", 0x7fffd4),
    ("azure", 0xf0ffff),
    ("beige", 0xf5f5dc),
    ("bisque", 0xffe4c4),
    ("black", 0x000000),
    ("blanchedalmond", 0xffebcd),
    ("blue", 0x0000ff),
    ("blueviolet", 0x8a2be2),
    ("brown", 0xa52a2a),
    ("burlywood", 0xdeb887),
    ("cadetblue", 0x5f9ea0),
    ("chartreuse", 0x7fff00),
    ("chocolate", 0xd2691e),
    ("coral", 0xff7f50),
    ("cornflowerblue", 0x6495ed),
    ("cornsilk", 0xfff8dc),
    ("crimson", 0xdc143c),
    ("cyan", 0x00ffff),
    ("darkblue", 0x00008b),
    ("darkcyan", 0x008b8b),
    ("darkgoldenrod", 0xb8860b),
    ("darkgray", 0xa9a9a9),
    ("darkgreen", 0x006400),
    ("darkgrey", 0xa9a9a9),
    ("darkkhaki", 0xbdb76b),
    ("darkmagenta", 0x8b008b),
    ("darkolivegreen", 0x556b2f),
    ("darkorange", 0xff8c00),
    ("darkorchid", 0x9932cc),
    ("darkred", 0x8b0000),
    ("darksalmon", 0xe9967a),
    ("darkseagreen", 0x8fbc8f),
    ("darkslateblue", 0x483d8b),
    ("darkslategray", 0x2f4f4f),
    ("darkslategrey", 0x2f4f4f),
    ("darkturquoise", 0x00ced1),
    ("darkviolet", 0x9400d3),
    ("deeppink", 0xff1493),
    ("deepskyblue", 0x00bfff),
    ("dimgray", 0x696969),
    ("dimgrey", 0x696969),
    ("dodgerblue", 0x1e90ff),
    ("firebrick", 0xb22222),
    ("floralwhite", 0xfffaf0),
    ("forestgreen", 0x228b22),
    ("fuchsia", 0xff00ff),
    ("gainsboro", 0xdcdcdc),
    ("ghostwhite", 0xf8f8ff),
    ("gold", 0xffd700),
    ("goldenrod", 0xdaa520),
    ("gray", 0x808080),
    ("green", 0x008000),
    ("greenyellow", 0xadff2f),
    ("grey", 0x808080),
    ("honeydew", 0xf0fff0),
    ("hotpink", 0xff69b4),
    ("indianred", 0xcd5c5c),
    ("indigo", 0x4b0082),
    ("ivory", 0xfffff0),
    ("khaki", 0xf0e68c),
    ("lavender", 0xe6e6fa),
    ("lavenderblush", 0xfff0f5),
    ("lawngreen", 0x7cfc00),
    ("lemonchiffon", 0xfffacd),
    ("lightblue", 0xadd8e6),
    ("lightcoral", 0xf08080),
    ("lightcyan", 0xe0ffff),
    ("lightgoldenrodyellow", 0xfafad2),
    ("lightgray", 0xd3d3d3),
    ("lightgreen", 0x90ee90),
    ("lightgrey", 0xd3d3d3),
    ("lightpink", 0xffb6c1),
    ("lightsalmon", 0xffa07a),
    ("lightseagreen", 0x20b2aa),
    ("lightskyblue", 0x87cefa),
    ("lightslategray", 0x778899),
    ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xb0c4de),
    ("lightyellow", 0xffffe0),
    ("lime", 0x00ff00),
    ("limegreen", 0x32cd32),
    ("linen", 0xfaf0e6),
    ("magenta", 0xff00ff),
    ("maroon", 0x800000),
    ("mediumaquamarine", 0x66cdaa),
    ("mediumblue", 0x0000cd),
    ("mediumorchid", 0xba55d3),
    ("mediumpurple", 0x9370db),
    ("mediumseagreen", 0x3cb371),
    ("mediumslateblue", 0x7b68ee),
    ("mediumspringgreen", 0x00fa9a),
    ("mediumturquoise", 0x48d1cc),
    ("mediumvioletred", 0xc71585),
    ("midnightblue", 0x191970),
    ("mintcream", 0xf5fffa),
    ("mistyrose", 0xffe4e1),
    ("moccasin", 0xffe4b5),
    ("navajowhite", 0xffdead),
    ("navy", 0x000080),
    ("oldlace", 0xfdf5e6),
    ("olive", 0x808000),
    ("olivedrab", 0x6b8e23),
    ("orange", 0xffa500),
    ("orangered", 0xff4500),
    ("orchid", 0xda70d6),
    ("palegoldenrod", 0xeee8aa),
    ("palegreen", 0x98fb98),
    ("paleturquoise", 0xafeeee),
    ("palevioletred", 0xdb7093),
    ("papayawhip", 0xffefd5),
    ("peachpuff", 0xffdab9),
    ("peru", 0xcd853f),
    ("pink", 0xffc0cb),
    ("plum", 0xdda0dd),
    ("powderblue", 0xb0e0e6),
    ("purple", 0x800080),
    ("rebeccapurple", 0x663399),
    ("red", 0xff0000),
    ("rosybrown", 0xbc8f8f),
    ("royalblue", 0x4169e1),
    ("saddlebrown", 0x8b4513),
    ("salmon", 0xfa8072),
    ("sandybrown", 0xf4a460),
    ("seagreen", 0x2e8b57),
    ("seashell", 0xfff5ee),
    ("sienna", 0xa0522d),
    ("silver", 0xc0c0c0),
    ("skyblue", 0x87ceeb),
    ("slateblue", 0x6a5acd),
    ("slategray", 0x708090),
    ("slategrey", 0x708090),
    ("snow", 0xfffafa),
    ("springgreen", 0x00ff7f),
    ("steelblue", 0x4682b4),
    ("tan", 0xd2b48c),
    ("teal", 0x008080),
    ("thistle", 0xd8bfd8),
    ("tomato", 0xff6347),
    ("turquoise", 0x40e0d0),
    ("violet", 0xee82ee),
    ("wheat", 0xf5deb3),
    ("white", 0xffffff),
    ("whitesmoke", 0xf5f5f5),
    ("yellow", 0xffff00),
    ("yellowgreen", 0x9acd32),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn find(sheet: &Sheet<'_>, name: &str, classes: &str) -> Vec<String> {
        sheet
            .matching(name, classes)
            .into_iter()
            .map(|(name, value)| format!("{name}:{value}"))
            .collect()
    }

    #[test]
    fn rules_of_excel_and_word_apply_by_weight_and_order() {
        let source = r#"<!--table
	{mso-displayed-decimal-separator:"\.";}
@page
	{margin:.75in .7in;}
.xl65
	{mso-style-parent:style0;
	mso-number-format:"\#\,\#\#0\.00\;\[Red\]\0022a\;b\0022";}
@list l0:level1
	{mso-level-text:"}";}
p.MsoNormal, li.MsoNormal, div.MsoNormal > p
	{margin:0cm;color:red;}
/* c } */ P {color:blue; font-family:"A;B"}
.a{color:green !important}
o\:p {display:none}
-->"#;
        let mut sheet = Sheet::default();
        assert_eq!(sheet.add(source), 1);
        let cell = sheet.matching("TD", "xl65");
        assert_eq!(number_format(cell[1].1), r##"#,##0.00;[Red]"a;b""##);
        assert_eq!(unquote(r#""\41 b\000042c""#), "AbBc");
        assert_eq!(
            find(&sheet, "p", "a MsoNormal"),
            [
                "color:blue",
                "font-family:\"A;B\"",
                "color:green",
                "margin:0cm",
                "color:red"
            ]
        );
        assert_eq!(find(&sheet, "o:p", ""), ["display:none"]);
        assert!(find(&sheet, "div", "MsoNormal").is_empty());
        for broken in ["a{b:c", "a{", "{}", "}}a{b:c}", "a{b:'c}", "@x{y{z:1}"] {
            Sheet::default().add(broken);
        }
    }

    #[test]
    fn overrides_of_a_list_change_only_what_they_state() {
        let mut sheet = Sheet::default();
        let skipped = sheet.add(
            "@list l0\n\t{mso-list-id:1;}\n@list l0:level2\n\t{mso-level-number-format:chinese-counting;\n\tmso-level-text:\"\\7B2C%2\\)\";}\n\
             @list l0:level2 lfo3\n\t{mso-level-start-at:8;}\n@list l0:level10{mso-level-start-at:1}\n@list :level1{}\n@list",
        );
        assert_eq!(skipped, 0);
        let mut expected = Stated {
            format: Some("chinese-counting".into()),
            pattern: Some("\u{7b2c}%2)".into()),
            start: None,
        };
        assert_eq!(sheet.list("l0.lfo1", 1), Some(expected.clone()));
        expected.start = Some(8);
        assert_eq!(sheet.list("l0.lfo3", 1), Some(expected));
        assert_eq!(sheet.list("l0.lfo3", 0), None);
    }

    #[test]
    fn lengths_and_colors_cover_every_unit_and_notation_or_nothing() {
        for (value, twips) in [
            ("12pt", Some(240.)),
            ("-.5in", Some(-720.)),
            ("16px", Some(240.)),
            ("2.54cm", Some(1440.)),
            ("1.5em", Some(300.)),
            ("50%", Some(100.)),
            ("0", Some(0.)),
            ("5", None),
            ("1e9pt", None),
            ("99999999pt", None),
            ("pt", None),
        ] {
            assert_eq!(length(value, Some(200.)), twips, "{value}");
        }
        assert_eq!(length("1em", None), None);
        for (value, expected) in [
            ("#F0a", Some(Color::Rgb([255, 0, 170]))),
            ("#0102ff", Some(Color::Rgb([1, 2, 255]))),
            ("#01020300", Some(Color::Transparent)),
            ("rgb(1, 2,300)", Some(Color::Rgb([1, 2, 255]))),
            ("rgba(0,0,0,0)", Some(Color::Transparent)),
            ("rgb(100% 0% 0% / 50%)", Some(Color::Rgb([255, 0, 0]))),
            ("RebeccaPurple", Some(Color::Rgb([102, 51, 153]))),
            ("windowtext", Some(Color::Automatic)),
            ("#12", None),
            ("#\u{e9}a", None),
            ("rgb(1,2)", None),
            ("no color", None),
        ] {
            assert_eq!(color(value), expected, "{value}");
        }
        assert!(NAMES.is_sorted_by(|a, b| a.0 < b.0));
    }
}
