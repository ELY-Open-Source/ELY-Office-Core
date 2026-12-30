use super::*;
use eoc_table::format::Locale;

fn locale(node: Node<'_, '_>) -> Option<Option<Locale>> {
    let by_tag = node
        .attribute((NS, "rfc-language-tag"))
        .map(Locale::from_tag)
        .transpose()
        .ok()?;
    let language = node.attribute((NS, "language"));
    let country = node.attribute((NS, "country"));
    let by_pair = match (language, country) {
        (None, None) => None,
        (Some(lang), Some(region)) => Some(Locale::from_tag(&format!("{lang}-{region}")).ok()?),
        _ if by_tag.is_some() => None,
        _ => return None,
    };
    if let (Some(region), Some(tag)) = (by_pair, by_tag)
        && region != tag
    {
        return None;
    }
    Some(by_pair.or(by_tag))
}

fn known_attributes(n: Node<'_, '_>) -> bool {
    let keys: &[&str] = match n.tag_name().name() {
        "number" => &[
            "decimal-places",
            "decimal-replacement",
            "display-factor",
            "grouping",
            "min-decimal-places",
            "min-integer-digits",
        ],
        "scientific-number" => &[
            "decimal-places",
            "exponent-interval",
            "forced-exponent-sign",
            "grouping",
            "min-decimal-places",
            "min-exponent-digits",
            "min-integer-digits",
        ],
        "fraction" => &[
            "denominator-value",
            "grouping",
            "max-denominator-value",
            "min-denominator-digits",
            "min-integer-digits",
            "min-numerator-digits",
        ],
        "currency-symbol" => &["language", "country", "rfc-language-tag"],
        "year" | "day" | "day-of-week" => &["calendar", "style"],
        "month" => &["calendar", "style", "textual"],
        "seconds" => &["style", "decimal-places"],
        "hours" | "minutes" => &["style"],
        _ => &[],
    };
    n.attributes()
        .all(|attr| attr.namespace() == Some(NS) && keys.contains(&attr.name()))
}

fn flag(n: Node<'_, '_>, key: &str, default: bool) -> Option<bool> {
    match n.attribute((NS, key)) {
        None => Some(default),
        Some("true" | "1") => Some(true),
        Some("false" | "0") => Some(false),
        _ => None,
    }
}

fn count(n: Node<'_, '_>, key: &str, default: usize) -> Option<usize> {
    let value = n
        .attribute((NS, key))
        .map_or(Some(default), |s| s.parse::<usize>().ok())?;
    (value <= 254).then_some(value)
}

fn literal(text: &str, percentage: bool, out: &mut String) -> Option<()> {
    if text.contains(['"', '\r', '\n', '\t']) {
        return None;
    }
    if percentage && text.contains('%') {
        let (a, b) = text.split_once('%')?;
        if b.contains('%') {
            return None;
        }
        literal(a, false, out)?;
        out.push('%');
        return literal(b, false, out);
    }
    let quote = text.chars().any(|c| {
        c.is_ascii_alphanumeric()
            || matches!(
                c,
                '#' | '?' | '@' | '%' | '[' | ']' | '*' | '_' | ';' | '\\'
            )
    });
    if quote {
        out.push('"');
    }
    out.push_str(text);
    if quote {
        out.push('"');
    }
    Some(())
}

fn integer(n: Node<'_, '_>, default: usize, width: usize, out: &mut String) -> Option<()> {
    let min = count(n, "min-integer-digits", default)?;
    if flag(n, "grouping", false)? {
        out.push_str("#,##");
    }
    out.push_str(&"#".repeat(width.saturating_sub(min)));
    out.push_str(&"0".repeat(min));
    Some(())
}

fn fraction(n: Node<'_, '_>, out: &mut String) -> Option<()> {
    if n.has_attribute((NS, "min-integer-digits")) {
        integer(n, 0, 1, out)?;
        out.push(' ');
    }
    let num = count(n, "min-numerator-digits", 1)?;
    if num == 0 {
        return None;
    }
    out.push_str(&"?".repeat(num));
    out.push('/');
    let min = count(n, "min-denominator-digits", 1)?;
    if let Some(value) = n.attribute((NS, "denominator-value")) {
        let fixed = value.parse::<u32>().ok()?;
        if fixed == 0 || min > value.len() || value != fixed.to_string() {
            return None;
        }
        out.push_str(value);
    } else {
        let max = n.attribute((NS, "max-denominator-value"))?;
        if !(1..=9).contains(&max.len()) || !max.bytes().all(|b| b == b'9') || min > max.len() {
            return None;
        }
        out.push_str(&"?".repeat(max.len()));
    }
    Some(())
}

fn numeric(n: Node<'_, '_>, out: &mut String) -> Option<()> {
    if n.has_tag_name((NS, "fraction")) {
        return fraction(n, out);
    }
    let scientific = n.has_tag_name((NS, "scientific-number"));
    let width = count(n, "exponent-interval", 1)?;
    if width == 0 || scientific && count(n, "min-integer-digits", 1)? > width {
        return None;
    }
    let replacement = match n.attribute((NS, "decimal-replacement")) {
        Some("") => true,
        None => false,
        _ => return None,
    };
    let places = count(n, "decimal-places", 0)?;
    let min = count(
        n,
        "min-decimal-places",
        if replacement { 0 } else { places },
    )?;
    if min > places || replacement && min != 0 {
        return None;
    }
    integer(n, 1, width, out)?;
    if places > 0 {
        out.push('.');
        out.push_str(&"0".repeat(min));
        out.push_str(&"#".repeat(places - min));
    }
    if scientific {
        let digits = count(n, "min-exponent-digits", 1)?;
        if digits == 0 {
            return None;
        }
        out.push_str(if flag(n, "forced-exponent-sign", true)? {
            "E+"
        } else {
            "E-"
        });
        out.push_str(&"0".repeat(digits));
    } else if let Some(factor) = n.attribute((NS, "display-factor")) {
        let zeros = factor.strip_prefix('1')?;
        if !zeros.len().is_multiple_of(3) || !zeros.bytes().all(|b| b == b'0') {
            return None;
        }
        out.push_str(&",".repeat(zeros.len() / 3));
    }
    Some(())
}

fn date(n: Node<'_, '_>, elapsed: Option<&str>, out: &mut String) -> Option<()> {
    if n.attribute((NS, "calendar"))
        .is_some_and(|s| s != "gregorian")
    {
        return None;
    }
    let long = match n.attribute((NS, "style")) {
        None | Some("short") => false,
        Some("long") => true,
        _ => return None,
    };
    let field = n.tag_name().name();
    let (short, full) = match field {
        "year" => ("yy", "yyyy"),
        "month" if flag(n, "textual", false)? => ("mmm", "mmmm"),
        "month" => ("m", "mm"),
        "day" => ("d", "dd"),
        "day-of-week" => ("ddd", "dddd"),
        "hours" => ("h", "hh"),
        "minutes" => ("m", "mm"),
        "seconds" => ("s", "ss"),
        "am-pm" => ("AM/PM", "AM/PM"),
        _ => return None,
    };
    if elapsed == Some(field) {
        out.push('[');
    }
    out.push_str(if long { full } else { short });
    if elapsed == Some(field) {
        out.push(']');
    }
    if field == "seconds" {
        let count = count(n, "decimal-places", 0)?;
        if count > 0 {
            out.push('.');
            out.push_str(&"0".repeat(count));
        }
    }
    Some(())
}

fn canonical(node: Node<'_, '_>) -> Option<String> {
    if node.attributes().any(|a| match a.namespace() {
        Some(NS) => !matches!(
            a.name(),
            "title"
                | "language"
                | "country"
                | "rfc-language-tag"
                | "format-source"
                | "truncate-on-overflow"
                | "automatic-order"
        ),
        Some(STYLE) => !matches!(a.name(), "name" | "display-name" | "volatile"),
        _ => true,
    }) || flag(node, "automatic-order", false)?
        || node
            .attribute((NS, "format-source"))
            .is_some_and(|v| v != "fixed")
    {
        return None;
    }
    let kind = node.tag_name().name();
    let region = locale(node)?;
    let calendar = matches!(kind, "date-style" | "time-style");
    let percent = kind == "percentage-style";
    let elapsed = if kind == "time-style" && !flag(node, "truncate-on-overflow", true)? {
        Some(
            ["hours", "minutes", "seconds"]
                .into_iter()
                .find(|&key| node.children().any(|n| n.has_tag_name((NS, key))))?,
        )
    } else {
        None
    };
    let mut out = String::new();
    let mut value = false;
    let mut symbol = false;
    let mut general = false;
    let mut months = 0;
    let mut after_color = 0;
    for n in node.children().filter(Node::is_element) {
        if n.first_element_child().is_some() {
            return None;
        }
        if n.has_tag_name((STYLE, "text-properties")) && out.is_empty() && n.attributes().len() == 1
        {
            let color = n.attribute((FO, "color"))?;
            let (_, name) = COLORS
                .into_iter()
                .find(|&(c, _)| rgb(c).is_some_and(|v| v.eq_ignore_ascii_case(color)))?;
            out.push_str(&format!("[{name}]"));
            after_color = out.len();
            continue;
        }
        if n.tag_name().namespace() != Some(NS) || !known_attributes(n) {
            return None;
        }
        match n.tag_name().name() {
            "text" => literal(n.text().unwrap_or_default(), percent, &mut out)?,
            "fill-character" => {
                let text = n.text()?;
                if text.chars().count() != 1 {
                    return None;
                }
                out.push('*');
                out.push_str(text);
            }
            "text-content" if kind == "text-style" && !value => {
                value = true;
                out.push('@');
            }
            "currency-symbol" if kind == "currency-style" && !symbol => {
                let text = match n.text().filter(|s| !s.trim().is_empty()) {
                    Some(text) => text,
                    None => locale(n)?.or(region)?.currency(),
                };
                literal(text, false, &mut out)?;
                symbol = true;
            }
            "number" | "fraction" | "scientific-number"
                if !value
                    && matches!(kind, "number-style" | "currency-style" | "percentage-style") =>
            {
                value = true;
                general = kind == "number-style"
                    && n.has_tag_name((NS, "number"))
                    && !n.has_attribute((NS, "decimal-places"))
                    && !n.has_attribute((NS, "display-factor"))
                    && !flag(n, "grouping", false)?
                    && count(n, "min-integer-digits", 1)? == 1;
                numeric(n, &mut out)?;
            }
            "minutes" | "hours" | "seconds" | "month" | "day" | "year" | "day-of-week"
            | "am-pm"
                if calendar =>
            {
                value = true;
                if n.has_tag_name((NS, "month")) {
                    months += 1;
                }
                date(n, elapsed, &mut out)?;
            }
            _ => return None,
        }
        if out.len() > 1016 {
            return None;
        }
    }
    if !value || general && out != "0" || out.encode_utf16().count() > 254 {
        return None;
    }
    if general {
        return Some(
            region
                .map(|s| format!("[$-{}]General", s.tag()))
                .unwrap_or_default(),
        );
    }
    if let Some(locale) = region {
        out.insert_str(after_color, &format!("[$-{}]", locale.tag()));
        if out.encode_utf16().count() > 254 {
            return None;
        }
    }
    let parsed = NumberFormat::parse(&out).ok()?;
    let tokens = parsed.tokens(0)?;
    if percent && tokens.iter().filter(|t| **t == Token::Percent).count() != 1
        || calendar
            && tokens
                .iter()
                .filter(|t| matches!(t, Token::Date('M', _)))
                .count()
                != months
    {
        return None;
    }
    Some(out)
}

pub(in crate::odf::sheet::grid) fn decode(node: Node<'_, '_>) -> Option<String> {
    if node.range().len() > 65536 {
        return None;
    }
    let code = canonical(node)?;
    // An optional format title can preserve quoting and case only if it regenerates this exact style.
    if let (Some(title), Some(name)) = (
        node.attribute((NS, "title")),
        node.attribute((STYLE, "name")),
    ) && !title.is_empty()
        && title.encode_utf16().take(255).count() < 255
        && let Ok(regenerated) = encode(title, name, true)
        && regenerated == node.document().input_text()[node.range()]
    {
        return Some(title.to_owned());
    }
    Some(code)
}
