//! ENCODEURL and FILTERXML. Neither of them reaches a network.
use super::{
    Engine, EvalError, Grid, Operand, Result, Shape, Value,
    scalar::{Scalar, error, number, parse_in, text},
    signature::Signature,
};
use crate::format::Culture;
use crate::formula::Parameter::*;
use eoc_model::halves;
use path::Kind;
use roxmltree::{Document, NS_XML_URI};
use select::{Node, Room, Selector};
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt::Write;

mod path;
mod select;
mod source;

pub(super) const SIGNATURES: &[Signature] = &[
    Signature::new("ENCODEURL", &[Text], 1).lifting(0b1),
    Signature::new("FILTERXML", &[Xml, XPath], 2)
        .lifting(0b11)
        .array(),
];

const SECONDS_IN_A_DAY: u32 = 86_400;
/// Excel cuts a time with more than three decimal places down to a multiple of this in the last place.
const COARSE: u128 = 675;
/// More decimal places than these cannot change a number.
const MOST_PLACES: usize = 18;
const LONGEST_URL: usize = 32_766;
/// In UTF-16 units.
const LONGEST_PATH: usize = 1024;
const DEEPEST_ELEMENT: usize = 256;
/// Deeper documents and paths are read on a stack of their own, because both readers recurse.
const SHALLOW: usize = 16;
const STACK: usize = 8 << 20;
/// A path may look at every pair of a few thousand nodes, each of them quickly.
const VISITS_IN_A_STEP: usize = 64;
/// The prefix that Excel gives to names in the namespace of the root element.
const DEFAULT: &str = "xldefault";

fn encoded(source: &str) -> Scalar<String> {
    if halves::has_halves(source) {
        return Err(error("#VALUE!"));
    }
    let mut out = String::with_capacity(source.len());
    for byte in source.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_') {
            out.push(char::from(byte));
        } else {
            // Writing to a string cannot fail.
            let _ = write!(out, "%{byte:02X}");
        }
    }
    if out.len() > LONGEST_URL {
        return Err(error("#VALUE!"));
    }
    Ok(out)
}

/// How deep elements lie in each other, up to one level more than Excel reads.
fn depth(source: &str) -> usize {
    let (mut rest, mut depth, mut deepest) = (source, 0_usize, 0);
    while let Some((_, tag)) = rest.split_once('<') {
        let mark = [("!--", "-->"), ("![CDATA[", "]]>"), ("?", "?>")]
            .into_iter()
            .find(|(start, _)| tag.starts_with(start));
        if let Some((_, end)) = mark {
            rest = tag.split_once(end).map_or("", |(_, after)| after);
            continue;
        }
        if tag.starts_with('/') {
            depth = depth.saturating_sub(1);
            rest = tag;
            continue;
        }
        deepest = deepest.max(depth + 1);
        if deepest > DEEPEST_ELEMENT {
            break;
        }
        let mut quote = None;
        let end = tag.find(|c| match quote {
            Some(open) => {
                if c == open {
                    quote = None;
                }
                false
            }
            None => {
                if matches!(c, '"' | '\'') {
                    quote = Some(c);
                }
                c == '>'
            }
        });
        let Some(end) = end else {
            break;
        };
        depth += usize::from(!tag[..end].ends_with('/'));
        rest = &tag[end..];
    }
    deepest
}

/// The namespace of every prefix in the document. Excel refuses one with two meanings.
fn prefixes(document: &Document<'_>) -> Option<HashMap<String, String>> {
    let mut found = HashMap::new();
    let mut declare = |name: &str, uri: &str| match found.entry(name.to_owned()) {
        Entry::Vacant(free) => {
            free.insert(uri.to_owned());
            true
        }
        Entry::Occupied(known) => known.get() == uri,
    };
    for element in document.descendants().filter(roxmltree::Node::is_element) {
        if element.tag_name().namespace() == Some(NS_XML_URI) {
            return None;
        }
        for namespace in element.namespaces() {
            if !declare(namespace.name().unwrap_or(""), namespace.uri()) {
                return None;
            }
        }
    }
    let root = document.root_element().default_namespace();
    if let Some(uri) = root.filter(|uri| !uri.is_empty())
        && !declare(DEFAULT, uri)
    {
        return None;
    }
    // Excel writes the names into a list in single quotes, without any escape.
    let list = found
        .iter()
        .fold(String::from("<a"), |mut list, (name, uri)| {
            let colon = if name.is_empty() { "" } else { ":" };
            let _ = write!(list, " xmlns{colon}{name}='{uri}'");
            list
        })
        + "/>";
    let list = Document::parse(&list).ok()?;
    let read = list.root_element().namespaces();
    let mut found: HashMap<_, _> = read
        .filter_map(|namespace| Some((namespace.name()?.to_owned(), namespace.uri().to_owned())))
        .collect();
    found.insert("xml".into(), NS_XML_URI.into());
    Some(found)
}

/// Excel changes the text of the path: a part between slashes gets the prefix in front, unless it
/// holds a bracket or a colon, or begins with one of a few signs. That also happens in literals.
fn prefixed(path: &str) -> String {
    let parts: Vec<String> = path
        .split('/')
        .map(|part| {
            let free = part.is_empty()
                || part.contains(['(', ':'])
                || part.starts_with(['@', '*', '.', '[', '\'']);
            if free {
                part.to_owned()
            } else {
                format!("{DEFAULT}:{part}")
            }
        })
        .collect();
    parts.join("/")
}

/// A moment as XML writes it: a date, the letter T with hours, minutes and seconds, and the letter Z.
fn moment(source: &str, culture: Culture) -> Option<f64> {
    let (date, rest) = source.split_at_checked(10)?;
    let shaped = |text: &str, shape: &str| {
        text.len() == shape.len()
            && text
                .bytes()
                .zip(shape.bytes())
                .all(|(byte, sign)| match sign {
                    b'0' => byte.is_ascii_digit(),
                    sign => byte == sign,
                })
    };
    if rest.is_empty() || !shaped(date, "0000-00-00") || date < "1900" || date.contains("-00") {
        return None;
    }
    let day = parse_in(date, culture).ok()?;
    let time = rest.strip_suffix('Z').unwrap_or(rest);
    let time = match time.strip_prefix('T') {
        Some(time) => time,
        None if time.is_empty() => "",
        None => return None,
    };
    let (clock, places) = match time.split_once(['.', ',']) {
        Some((clock, places)) if clock.len() == 8 && !places.is_empty() => (clock, places),
        Some(_) => return None,
        None => (time, ""),
    };
    if !["", "00", "00:00", "00:00:00"]
        .iter()
        .any(|shape| shaped(clock, shape))
        || !places.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let mut parts = clock.split(':').map(|part| part.parse().unwrap_or(0_u32));
    let [hours, minutes, seconds] = [(); 3].map(|()| parts.next().unwrap_or(0));
    let seconds = (hours * 60 + minutes) * 60 + seconds;
    if clock.get(3..5).is_some_and(|text| text >= "60")
        || clock.get(6..).is_some_and(|text| text >= "60")
    {
        return None;
    }
    if hours >= 24 {
        let whole = seconds == SECONDS_IN_A_DAY && places.is_empty();
        // The day after the last one is nothing in Excel.
        return whole.then_some(if date == "9999-12-31" { 0.0 } else { day + 1.0 });
    }
    let places = &places[..places.len().min(MOST_PLACES)];
    let scale = 10_u128.pow(u32::try_from(places.len()).ok()?);
    let mut units = u128::from(seconds) * scale + places.parse().unwrap_or(0);
    if places.len() > 3 {
        units -= units % COARSE;
    }
    Some(day + units as f64 / (f64::from(SECONDS_IN_A_DAY) * scale as f64))
}

/// A text as if it were typed into a cell, except that it is never an error or a formula.
fn typed(source: &str, culture: Culture) -> Value {
    let source = source.trim_matches([' ', '\t', '\r', '\n']);
    if source.is_empty() {
        error("#VALUE!")
    } else if source.eq_ignore_ascii_case("TRUE") {
        Value::Boolean(true)
    } else if source.eq_ignore_ascii_case("FALSE") {
        Value::Boolean(false)
    } else {
        moment(source, culture)
            .or_else(|| parse_in(source, culture).ok())
            .map_or_else(|| Value::Text(source.to_owned()), number)
    }
}

/// The cells of the nodes, or nothing where the document or the path is wrong.
fn selected(
    source: &str,
    path: &str,
    culture: Culture,
    room: &mut Room<'_>,
) -> Result<Option<Vec<Value>>> {
    let Ok(document) = Document::parse(source) else {
        return Ok(None);
    };
    let Some(prefixes) = prefixes(&document) else {
        return Ok(None);
    };
    let changed = match document.root_element().default_namespace() {
        Some(_) => prefixed(path),
        None => path.to_owned(),
    };
    let expression = path::parse(&changed, &prefixes).filter(|found| found.kind() == Kind::Nodes);
    let Some(expression) = expression else {
        return Ok(None);
    };
    let mut selector = Selector {
        document: &document,
        size: document.descendants().count(),
        room,
    };
    let nodes = selector.select(&expression)?;
    let values = nodes.iter().map(|node| typed(&node.shown(), culture));
    Ok(Some(values.collect()))
}

fn filtered(engine: &mut Engine<'_>, source: &str, path: &str) -> Result<Option<Vec<Value>>> {
    engine.charge(source.len() * size_of::<Node<'_>>() + path.len())?;
    engine.steps(source.len() + path.len())?;
    let Some(prepared) = source::prepared(source) else {
        return Ok(None);
    };
    let source = prepared.as_str();
    let elements = depth(source);
    if path.encode_utf16().count() > LONGEST_PATH || elements > DEEPEST_ELEMENT {
        return Ok(None);
    }
    let culture = engine.culture;
    let all = engine.work.saturating_mul(VISITS_IN_A_STEP);
    let mut room = Room {
        left: all,
        cancel: engine.cancel,
    };
    let brackets = path.matches(['(', '[']).count();
    let values = if elements.max(brackets) <= SHALLOW {
        selected(source, path, culture, &mut room)
    } else {
        let run = || selected(source, path, culture, &mut room);
        std::thread::scope(|scope| {
            let task = std::thread::Builder::new()
                .stack_size(STACK)
                .spawn_scoped(scope, run)
                .map_err(|_| EvalError::Limit)?;
            task.join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        })
    }?;
    engine.steps((all - room.left) / VISITS_IN_A_STEP)?;
    Ok(values)
}

pub(super) fn evaluate(
    engine: &mut Engine<'_>,
    name: &str,
    args: Vec<Operand>,
    _: u64,
) -> Result<Operand> {
    let mut texts = Vec::with_capacity(args.len());
    for arg in args {
        let value = match arg {
            Operand::Missing => Value::Blank,
            other => engine.scalar(other)?,
        };
        match text(&value, engine.culture) {
            Ok(text) => texts.push(text),
            Err(error) => return Ok(Operand::Scalar(error)),
        }
    }
    if name == "ENCODEURL" {
        engine.charge(3 * texts[0].len())?;
        let value = encoded(&texts[0]).map_or_else(|error| error, Value::Text);
        return Ok(Operand::Scalar(value));
    }
    let values = filtered(engine, &texts[0], &texts[1])?.unwrap_or_default();
    if values.is_empty() {
        return Ok(Operand::Scalar(error("#VALUE!")));
    }
    let shape = Shape {
        rows: u32::try_from(values.len()).map_err(|_| EvalError::Limit)?,
        columns: 1,
    };
    let mut out: Grid = engine.grid(shape)?;
    out.values.extend(values);
    Ok(out.result())
}
