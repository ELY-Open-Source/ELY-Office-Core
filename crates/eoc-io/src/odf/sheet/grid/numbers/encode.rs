use super::*;
use Error::Unrepresentable as Unsupported;

pub(in crate::odf::sheet::grid) fn encode(
    code: &str,
    name: &str,
    since_13: bool,
) -> Result<String> {
    let format = NumberFormat::parse(code).map_err(|_| Unsupported)?;
    if format.has_conditions()
        || format.regional()
        || format.tokens(1).is_some()
        || code.contains(['\n', '\t', '\r'])
    {
        return Err(Unsupported);
    }
    let mut body = String::new();
    if let Some(color) = format.color(0) {
        if !COLORS.iter().any(|&(c, _)| c == color) {
            return Err(Unsupported);
        }
        let rgb = rgb(color).ok_or(Unsupported)?;
        body.push_str(&format!(
            r#"<style:text-properties xmlns:fo="{FO}" fo:color="{rgb}"/>"#
        ));
    }
    let tokens = format.tokens(0).ok_or(Unsupported)?;
    let (kind, extra) = if tokens
        .iter()
        .any(|t| matches!(t, Token::Date(..) | Token::Elapsed(..)))
    {
        date(tokens, &mut body, since_13)?
    } else if tokens.contains(&Token::Text) {
        for t in tokens {
            if *t == Token::Text {
                body.push_str("<number:text-content/>");
            } else {
                literal(t, false, since_13, &mut body)?;
            }
        }
        ("text", "")
    } else if tokens == [Token::General] && format.color(0).is_none() {
        body.push_str(r#"<number:number number:min-integer-digits="1"/>"#);
        ("number", "")
    } else {
        (numeric(tokens, &mut body, since_13)?, "")
    };
    let locale = if let Some(locale) = format.locale(0) {
        let (language, country) = locale.tag().split_once('-').ok_or(Unsupported)?;
        format!(r#" number:language="{language}" number:country="{country}""#)
    } else {
        String::new()
    };
    let title = if code.is_empty() {
        String::new()
    } else {
        format!(r#" number:title="{}""#, escape(code)?)
    };
    Ok(format!(
        r#"<number:{kind}-style xmlns:number="{NS}" xmlns:style="{STYLE}" style:name="{}"{title}{locale}{extra}>{body}</number:{kind}-style>"#,
        escape(name)?
    ))
}

fn currency(token: &Token) -> bool {
    matches!(token, Token::Literal(s) if matches!(s.as_str(), "$" | "€" | "£" | "¥" | "￥" | "₹" | "₩"))
}

fn literal(token: &Token, money: bool, since_13: bool, out: &mut String) -> Result<()> {
    let label = if money && currency(token) {
        "currency-symbol"
    } else if since_13 && matches!(token, Token::Fill(_)) {
        "fill-character"
    } else {
        "text"
    };
    let text = match token {
        Token::Literal(v) => escape(v)?,
        Token::Percent => "%".to_owned(),
        Token::Point => ".".to_owned(),
        Token::Comma => ",".to_owned(),
        Token::Slash => "/".to_owned(),
        Token::Fill(c) if since_13 => escape(&c.to_string())?,
        _ => return Err(Unsupported),
    };
    out.push_str(&format!("<number:{label}>{text}</number:{label}>"));
    Ok(())
}

fn date(
    tokens: &[Token],
    out: &mut String,
    since_13: bool,
) -> Result<(&'static str, &'static str)> {
    let calendar = tokens
        .iter()
        .any(|t| matches!(t, Token::Date('y' | 'M' | 'd', _)));
    let duration = tokens.iter().find_map(|t| match t {
        Token::Elapsed(c, _) => Some(*c),
        _ => None,
    });
    if let Some(unit) = duration
        && tokens
            .iter()
            .any(|t| matches!(t, Token::Date(c, _) if *c < unit))
    {
        return Err(Unsupported);
    }
    let mut i = 0;
    while let Some(token) = tokens.get(i) {
        i += 1;
        let (field, long, mut attrs) = match *token {
            Token::Date('y', n) => ("year", n > 2, String::new()),
            Token::Date('M', n @ 1..=4) => {
                let attr = if n > 2 {
                    r#" number:textual="true""#
                } else {
                    ""
                };
                ("month", n % 2 == 0, attr.to_owned())
            }
            Token::Date('d', n) => (
                if n > 2 { "day-of-week" } else { "day" },
                n == 2 || n > 3,
                String::new(),
            ),
            Token::Date('h', n) | Token::Elapsed('h', n) => ("hours", n > 1, String::new()),
            Token::Date('m', n) | Token::Elapsed('m', n) => ("minutes", n > 1, String::new()),
            Token::Date('s', n) | Token::Elapsed('s', n) => {
                let mut attrs = String::new();
                if matches!(
                    tokens.get(i..i + 2),
                    Some([Token::Point, Token::Digit('0')])
                ) {
                    let count = tokens[i + 1..]
                        .iter()
                        .take_while(|&t| *t == Token::Digit('0'))
                        .count();
                    attrs = format!(r#" number:decimal-places="{count}""#);
                    i += count + 1;
                }
                ("seconds", n > 1, attrs)
            }
            Token::Period {
                lower: false,
                short: false,
            } => {
                out.push_str("<number:am-pm/>");
                continue;
            }
            _ => {
                literal(token, false, since_13, out)?;
                continue;
            }
        };
        if long {
            attrs.push_str(r#" number:style="long""#);
        }
        out.push_str(&format!("<number:{field}{attrs}/>"));
    }
    let attr = if duration.is_some() {
        r#" number:truncate-on-overflow="false""#
    } else {
        ""
    };
    Ok((if calendar { "date" } else { "time" }, attr))
}

fn numeric(tokens: &[Token], out: &mut String, since_13: bool) -> Result<&'static str> {
    let percent = tokens.iter().filter(|t| **t == Token::Percent).count();
    let money = tokens.iter().filter(|t| currency(t)).count();
    if percent + money > 1 {
        return Err(Unsupported);
    }
    let first = tokens
        .iter()
        .position(|t| t.digit() || *t == Token::Point)
        .ok_or(Unsupported)?;
    let end = tokens
        .iter()
        .rposition(|t| t.digit() || matches!(t, Token::Fixed(_)))
        .ok_or(Unsupported)?
        + 1;
    let mut scaled = 0;
    while tokens.get(end + scaled) == Some(&Token::Comma) {
        scaled += 1;
    }
    for t in &tokens[..first] {
        literal(t, money > 0, since_13, out)?;
    }
    let digits = &tokens[first..end];
    if let Some(slash) = digits.iter().position(|t| *t == Token::Slash) {
        if percent + money + scaled != 0 {
            return Err(Unsupported);
        }
        fraction(&digits[..slash], &digits[slash + 1..], since_13, out)?;
    } else {
        let scientific = digits.iter().position(|t| matches!(t, Token::Exponent(_)));
        let mut order = String::new();
        let mantissa = if let Some(pos) = scientific {
            if percent + money + scaled != 0
                || !digits[pos + 1..].iter().all(|t| *t == Token::Digit('0'))
            {
                return Err(Unsupported);
            }
            if digits[pos] == Token::Exponent(false) {
                if !since_13 {
                    return Err(Unsupported);
                }
                order.push_str(r#" number:forced-exponent-sign="false""#);
            }
            let count = digits.len() - pos - 1;
            order.push_str(&format!(r#" number:min-exponent-digits="{count}""#));
            let integer = digits[..pos]
                .iter()
                .take_while(|&t| *t != Token::Point)
                .filter(|t| t.digit())
                .count();
            if integer != 1 {
                if !since_13 {
                    return Err(Unsupported);
                }
                order.push_str(&format!(r#" number:exponent-interval="{integer}""#));
            }
            &digits[..pos]
        } else {
            digits
        };
        let kind = if scientific.is_some() {
            "scientific-number"
        } else {
            "number"
        };
        let point = mantissa.iter().position(|t| *t == Token::Point);
        let whole = &mantissa[..point.unwrap_or(mantissa.len())];
        let decimal = point.map_or(&[][..], |p| &mantissa[p + 1..]);
        if point.is_some() && decimal.is_empty() {
            return Err(Unsupported);
        }
        let mut attrs = integer(whole)?;
        let places = decimal.len();
        let required = decimal
            .iter()
            .take_while(|t| **t == Token::Digit('0'))
            .count();
        if !decimal[required..].iter().all(|t| *t == Token::Digit('#')) {
            return Err(Unsupported);
        }
        attrs.push_str(&format!(r#" number:decimal-places="{places}""#));
        if required < places {
            if !since_13 {
                return Err(Unsupported);
            }
            attrs.push_str(&format!(r#" number:min-decimal-places="{required}""#));
        }
        if scaled > 0 {
            if scaled > 102 {
                return Err(Unsupported);
            }
            attrs.push_str(&format!(
                r#" number:display-factor="1{}""#,
                "000".repeat(scaled)
            ));
        }
        out.push_str(&format!("<number:{kind}{attrs}{order}/>"));
    }
    for t in &tokens[end + scaled..] {
        if matches!(t, Token::Point | Token::Comma) {
            return Err(Unsupported);
        }
        literal(t, money > 0, since_13, out)?;
    }
    Ok(if percent > 0 {
        "percentage"
    } else if money > 0 {
        "currency"
    } else {
        "number"
    })
}

fn integer(tokens: &[Token]) -> Result<String> {
    let mut minimum = 0;
    let mut grouped = false;
    for t in tokens {
        match t {
            Token::Digit('0') => minimum += 1,
            Token::Digit('#') if minimum == 0 => {}
            Token::Comma => grouped = true,
            _ => return Err(Unsupported),
        }
    }
    let mut attrs = format!(r#" number:min-integer-digits="{minimum}""#);
    if grouped {
        attrs.push_str(r#" number:grouping="true""#);
    }
    Ok(attrs)
}

fn fraction(left: &[Token], right: &[Token], since_13: bool, out: &mut String) -> Result<()> {
    let mut attrs = String::new();
    let n = left
        .iter()
        .rev()
        .take_while(|t| **t == Token::Digit('?'))
        .count();
    if n == 0 {
        return Err(Unsupported);
    }
    if n != left.len() {
        let split = left.len() - n - 1;
        if !matches!(&left[split], Token::Literal(s) if s==" ") {
            return Err(Unsupported);
        }
        attrs = integer(&left[..split])?;
    }
    attrs.push_str(&format!(r#" number:min-numerator-digits="{n}""#));
    if let [Token::Fixed(d)] = right {
        attrs.push_str(&format!(
            r#" number:min-denominator-digits="{}" number:denominator-value="{d}""#,
            d.len()
        ));
    } else if since_13 && right.iter().all(|t| *t == Token::Digit('?')) {
        attrs.push_str(&format!(
            r#" number:min-denominator-digits="{}" number:max-denominator-value="{}""#,
            right.len(),
            "9".repeat(right.len())
        ));
    } else {
        return Err(Unsupported);
    }
    out.push_str(&format!("<number:fraction{attrs}/>"));
    Ok(())
}
