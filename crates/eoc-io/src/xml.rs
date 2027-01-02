mod alternate;
pub(crate) mod blocks;
mod mce;

pub(crate) use alternate::sync;
pub(crate) use mce::{MC, children, parent, selected};

use std::collections::BTreeSet;
use std::ops::Range;

use eoc_model::memory;
use eoc_model::quota::{self, Quota};
use roxmltree::{Document, Node, ParsingOptions};

use crate::{Error, MAX_EXPANDED_BYTES, MAX_PACKAGE_BYTES, Result, stream};
use eoc_render::simd::{Kernels, digits};

pub const MAX_DEPTH: usize = Quota::XmlDepth.platform_default() as usize;
pub(crate) const MAX_NODES: usize = 2_000_000;

const SPACE: (&str, &str) = ("http://www.w3.org/XML/1998/namespace", "space");

pub(crate) fn is_space(attr: &roxmltree::Attribute<'_, '_>) -> bool {
    (attr.namespace(), attr.name()) == (Some(SPACE.0), SPACE.1)
}

/// The attribute without which Office drops the spaces at both ends of a text.
pub(crate) fn space(text: &str) -> &'static str {
    if text.trim() == text {
        ""
    } else {
        r#" xml:space="preserve""#
    }
}

/// The same for an element that stays and gets this text.
pub(crate) fn keep_space(node: Node<'_, '_>, text: &str, edits: &mut Edits) -> Result<()> {
    let kept = node.ancestors().find_map(|n| n.attribute(SPACE)) == Some("preserve");
    if kept || space(text).is_empty() {
        return Ok(());
    }
    if let Some(attr) = node.attribute_node(SPACE) {
        edits.replace(attr.range_value(), "preserve".into());
        return Ok(());
    }
    let range = node.range();
    let source = &node.document().input_text()[range.clone()];
    let end = source
        .find([' ', '\t', '\r', '\n', '/', '>'])
        .ok_or(Error::InvalidXml)?;
    let at = range.start + end;
    edits.replace(at..at, space(text).into());
    Ok(())
}

pub(crate) fn unqualified<'a, 'i>(
    node: Node<'a, 'i>,
    name: &str,
) -> Option<roxmltree::Attribute<'a, 'i>> {
    node.attributes()
        .find(|attr| attr.namespace().is_none() && attr.name() == name)
}

pub(super) fn check_depth(text: &str) -> Result<usize> {
    scan(text, |_, _, _| {})
}

/// Returns the deepest nesting. Visit receives each tag's depth, with zero for the root, and its bytes.
pub(crate) fn scan(
    text: &str,
    mut visit: impl FnMut(usize, Range<usize>, &quick_xml::events::Event<'_>),
) -> Result<usize> {
    use quick_xml::{Reader, events::Event};

    let mut reader = Reader::from_str(text);
    let mut depth = 0usize;
    let mut peak = 0usize;
    let limit = quota::limit(Quota::XmlDepth) as usize;
    let mut next = stream::BLOCK as u64;
    // The reader drops a leading byte order mark without counting it.
    let mark = if text.starts_with('\u{feff}') { 3 } else { 0 };
    loop {
        let start = reader.buffer_position() as usize + mark;
        let event = reader.read_event().map_err(|_| {
            eprintln!("stage=xml_scan offset={}", reader.error_position());
            Error::InvalidXml
        })?;
        let end = reader.buffer_position();
        if end >= next {
            stream::decoded(0)?;
            next = end + stream::BLOCK as u64;
        }
        let tag = start..end as usize + mark;
        match event {
            Event::Start(_) | Event::Empty(_) if depth >= limit => {
                eprintln!(
                    "stage=xml_depth offset={} limit={limit}",
                    reader.buffer_position()
                );
                quota::admit(Quota::XmlDepth, depth as u64 + 1)?;
                return Err(Error::Limit);
            }
            Event::Start(_) => {
                visit(depth, tag, &event);
                depth += 1;
                peak = peak.max(depth);
            }
            Event::Empty(_) => {
                visit(depth, tag, &event);
                peak = peak.max(depth + 1);
            }
            Event::End(_) => {
                depth = depth.checked_sub(1).ok_or(Error::InvalidXml)?;
                visit(depth, tag, &event);
            }
            Event::DocType(_) => return Err(Error::InvalidXml),
            Event::Eof => {
                quota::admit(Quota::XmlDepth, peak as u64)?;
                return if depth == 0 {
                    Ok(peak)
                } else {
                    Err(Error::InvalidXml)
                };
            }
            _ => {}
        }
    }
}

pub(crate) fn finite_number(text: &str) -> Result<f64> {
    let text = text.trim();
    // Converting the exact integer rounds once, to the value the decimal parser gives.
    if let Some(whole) = digits(text.as_bytes()) {
        return Ok(whole as f64);
    }
    let number = text.parse::<f64>().map_err(|_| Error::InvalidXml)?;
    if !number.is_finite() {
        return Err(Error::InvalidXml);
    }
    Ok(number)
}

/// Excel refuses a whole workbook for one number with more characters.
pub(crate) const LONGEST_NUMBER: usize = 254;

/// The shortest plain digits of a number, or its scientific form when Excel could not read them.
pub(crate) fn number(value: f64) -> String {
    let plain = value.to_string();
    if plain.len() > LONGEST_NUMBER {
        format!("{value:E}")
    } else {
        plain
    }
}

// Upper bounds from the markup, at the approximate size of one roxmltree 0.21.1 record each.
fn tree_bytes(text: &str) -> u64 {
    if memory::current().is_none() {
        return 0;
    }
    let (nodes, attributes) = text
        .bytes()
        .fold((0u64, 0u64), |(nodes, attributes), byte| {
            (
                nodes + u64::from(byte == b'<'),
                attributes + u64::from(byte == b'='),
            )
        });
    (nodes * 2 + 1) * 72 + attributes * 56
}

#[cfg(test)]
thread_local! {
    /// Lengths of the texts parsed on this thread.
    pub(crate) static PARSED: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Whether an edit can still grow a part that is rewritten as one tree.
pub(crate) fn leaves_room(text: &str, nodes: usize) -> bool {
    nodes <= MAX_NODES / 2 && text.len() <= MAX_EXPANDED_BYTES / 2
}

pub(crate) fn parse(text: &str) -> Result<Document<'_>> {
    #[cfg(test)]
    PARSED.with_borrow_mut(|list| list.push(text.len()));
    if text.len() > MAX_EXPANDED_BYTES {
        return Err(Error::Limit);
    }
    stream::pause()?;
    let depth = check_depth(text)?;
    tree(text, depth)
}

/// Builds the tree of text whose tags were already scanned to this depth.
pub(crate) fn tree(text: &str, depth: usize) -> Result<Document<'_>> {
    stream::decoded(0)?;
    // The tree is checked here and is not charged afterwards.
    let _room = memory::reserve(memory::Category::Scratch, tree_bytes(text))?;
    let parse = || {
        Document::parse_with_options(
            text,
            ParsingOptions {
                allow_dtd: false,
                nodes_limit: MAX_NODES as u32,
                ..ParsingOptions::default()
            },
        )
    };
    // roxmltree recurses on each open element; deep matrices use a bounded parse stack.
    let parsed = if depth <= 64 {
        parse()
    } else {
        std::thread::scope(|scope| -> Result<_> {
            let task = std::thread::Builder::new()
                .stack_size(8 * 1024 * 1024)
                .spawn_scoped(scope, parse)
                .map_err(|error| {
                    eprintln!("stage=xml_parser_start depth={depth} error={error}");
                    Error::Io(error.kind())
                })?;
            match task.join() {
                Ok(doc) => Ok(doc),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        })?
    };
    let doc = parsed.map_err(|error| {
        use roxmltree::Error::*;
        let pos = error.pos();
        eprintln!("stage=xml row={} column={}", pos.row, pos.col);
        match error {
            NodesLimitReached | AttributesLimitReached | NamespacesLimitReached => Error::Limit,
            _ => Error::InvalidXml,
        }
    })?;
    if text.len() >= stream::BLOCK {
        stream::decoded(0)?;
    }
    if text.contains("AlternateContent")
        || text.contains("MustUnderstand")
        || text.contains("Choice")
        || text.contains("Fallback")
    {
        mce::validate(&doc)?;
    }
    Ok(doc)
}

pub(crate) fn decode_uri(value: &str, out: &mut Vec<u8>) -> Result<()> {
    let mut bytes = value.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let mut hex = || {
                bytes
                    .next()
                    .and_then(|b| char::from(b).to_digit(16))
                    .ok_or(Error::InvalidPackage)
            };
            out.push((hex()? * 16 + hex()?) as u8);
        } else {
            out.push(byte);
        }
    }
    Ok(())
}

pub(crate) fn broken_fragment(fragment: &str, targets: &BTreeSet<&str>) -> bool {
    if !fragment.contains('%') {
        return fragment.is_empty() || !targets.contains(fragment);
    }
    let mut decoded = Vec::with_capacity(fragment.len());
    decode_uri(fragment, &mut decoded).is_err()
        || !std::str::from_utf8(&decoded).is_ok_and(|name| targets.contains(name))
}

pub(crate) fn escape(s: &str) -> Result<String> {
    // Half a character has no form of its own in most files. Those that have one write it before.
    let s = &*eoc_model::halves::visible(s);
    let mut out = String::new();
    out.try_reserve(s.len()).map_err(|_| Error::Limit)?;
    let mut next = stream::BLOCK;
    let kernels = Kernels::active();
    let mut rest = s;
    while !rest.is_empty() {
        // A run ends at the character that reaches the next checkpoint or passes the limit.
        let end = next.min(MAX_EXPANDED_BYTES + 1) - out.len();
        let window = &rest[..rest.ceil_char_boundary(end)];
        let run = &window[..kernels.xml_run(window)];
        out.push_str(run);
        rest = &rest[run.len()..];
        let special = if run.len() < window.len() {
            rest.chars().next()
        } else {
            None
        };
        rest = &rest[special.map_or(0, char::len_utf8)..];
        match special {
            None => {}
            Some(c) => match c {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                '\'' => out.push_str("&apos;"),
                '\r' => out.push_str("&#13;"),
                '\t' | '\n' | ' '..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'.. => {
                    out.push(c)
                }
                _ => return Err(Error::Unrepresentable),
            },
        }
        if out.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        if out.len() >= next {
            stream::checkpoint()?;
            next = out.len() + stream::BLOCK;
        }
    }
    Ok(out)
}

#[derive(Default)]
pub(crate) struct Edits(Vec<(Range<usize>, String)>);

fn copy_xml(out: &mut String, mut source: &str) -> Result<()> {
    if source.len() >= stream::BLOCK && stream::active() {
        while source.len() >= stream::BLOCK {
            let (block, tail) = source.split_at(source.floor_char_boundary(stream::BLOCK));
            out.push_str(block);
            stream::checkpoint()?;
            source = tail;
        }
    }
    out.push_str(source);
    Ok(())
}

impl Edits {
    pub(crate) fn replace(&mut self, range: Range<usize>, replacement: String) {
        self.0.push((range, replacement));
    }

    pub(crate) fn extend(&mut self, other: Self) {
        self.0.extend(other.0);
    }

    pub(crate) fn set_inner(&mut self, node: Node<'_, '_>, value: String) -> Result<()> {
        self.content(node, value, false)
    }

    pub(crate) fn append(&mut self, node: Node<'_, '_>, value: String) -> Result<()> {
        self.content(node, value, true)
    }

    fn content(&mut self, node: Node<'_, '_>, value: String, append: bool) -> Result<()> {
        if !node.is_element() {
            return Err(Error::InvalidXml);
        }
        let range = node.range();
        let source = &node.document().input_text()[range.clone()];
        if source.ends_with("/>") {
            let name = source[1..]
                .split([' ', '\t', '\r', '\n', '/'])
                .next()
                .ok_or(Error::InvalidXml)?;
            self.replace(range.end - 2..range.end, format!(">{value}</{name}>"));
            return Ok(());
        }
        let end = range.start + source.rfind("</").ok_or(Error::InvalidXml)?;
        let start = if append {
            end
        } else {
            let mut quote = None;
            let index = source
                .bytes()
                .position(|byte| {
                    match quote {
                        Some(mark) if byte == mark => quote = None,
                        None if byte == b'\'' || byte == b'"' => quote = Some(byte),
                        None if byte == b'>' => return true,
                        _ => {}
                    }
                    false
                })
                .ok_or(Error::InvalidXml)?;
            range.start + index + 1
        };
        self.replace(start..end, value);
        Ok(())
    }

    pub(crate) fn apply_node(mut self, node: Node<'_, '_>) -> Result<String> {
        let range = node.range();
        for (span, _) in &mut self.0 {
            span.start = span
                .start
                .checked_sub(range.start)
                .ok_or(Error::Unrepresentable)?;
            span.end = span
                .end
                .checked_sub(range.start)
                .ok_or(Error::Unrepresentable)?;
        }
        self.apply(&node.document().input_text()[range])
    }

    pub(crate) fn apply(mut self, source: &str) -> Result<String> {
        if self.0.len() >= 1024 {
            stream::checkpoint()?;
        }
        self.0.sort_by_key(|(span, _)| (span.start, span.end));
        let mut cursor = 0;
        let mut len = source.len();
        for (i, (span, value)) in self.0.iter().enumerate() {
            if (i + 1).is_multiple_of(1024) {
                stream::checkpoint()?;
            }
            if cursor > span.start || source.get(span.clone()).is_none() {
                return Err(Error::Unrepresentable);
            }
            len = (len - span.len())
                .checked_add(value.len())
                .ok_or(Error::Limit)?;
            cursor = span.end;
        }
        if len > MAX_PACKAGE_BYTES {
            return Err(Error::Limit);
        }
        let mut out = String::new();
        out.try_reserve_exact(len).map_err(|_| Error::Limit)?;
        cursor = 0;
        let mut next = stream::BLOCK;
        for (span, value) in self.0 {
            copy_xml(&mut out, &source[cursor..span.start])?;
            copy_xml(&mut out, &value)?;
            if out.len() >= next {
                stream::checkpoint()?;
                next = out.len() + stream::BLOCK;
            }
            cursor = span.end;
        }
        copy_xml(&mut out, &source[cursor..])?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_keep_their_bits_within_the_length_that_excel_reads() {
        for value in [
            0.1,
            -0.,
            1e253,
            1e254,
            1e300,
            f64::MAX,
            -1e-300,
            f64::MIN_POSITIVE,
        ] {
            let text = number(value);
            assert!(text.len() <= LONGEST_NUMBER, "{text}");
            assert_eq!(finite_number(&text).unwrap().to_bits(), value.to_bits());
        }
        assert_eq!(number(1e253).len(), LONGEST_NUMBER);
        assert_eq!(number(1e254), "1E254");
        assert_eq!(number(-1e-300), "-1E-300");
    }

    #[test]
    fn depth_is_checked_on_elements_before_the_recursive_dom_pass() -> Result<()> {
        let xml = |n: usize| {
            format!(
                "{}<b x='&amp;>'><![CDATA[<a>]]><!-- </a> --></b>{}",
                "<a>".repeat(n),
                "</a>".repeat(n)
            )
        };
        let boundary = xml(MAX_DEPTH - 1);
        assert_eq!(
            parse(&boundary)?
                .descendants()
                .filter(Node::is_element)
                .count(),
            MAX_DEPTH
        );
        assert!(matches!(parse(&xml(MAX_DEPTH)), Err(Error::Limit)));
        assert!(matches!(
            parse(&"<a>".repeat(MAX_DEPTH + 1)),
            Err(Error::Limit)
        ));
        assert!(matches!(parse("<!DOCTYPE x><x/>"), Err(Error::InvalidXml)));
        Ok(())
    }

    #[test]
    fn patch_keeps_qualified_names_quotes_and_unrelated_bytes() -> Result<()> {
        let input = r#"<z xmlns:q="x"><q:p a=">"/><t c='x>y'><![CDATA[>]]></t><!--x--></z>"#;
        let tree = parse(input)?;
        let root = tree.root_element();
        let mut patches = Edits::default();
        patches.set_inner(root.last_element_child().unwrap(), escape("<&\r")?)?;
        patches.append(root.first_element_child().unwrap(), "<q:s/>".into())?;
        let output = patches.apply(input)?;
        assert_eq!(
            output,
            r#"<z xmlns:q="x"><q:p a=">"><q:s/></q:p><t c='x>y'>&lt;&amp;&#13;</t><!--x--></z>"#
        );
        assert_eq!(
            parse(&output)?
                .root_element()
                .last_element_child()
                .unwrap()
                .text(),
            Some("<&\r")
        );
        Ok(())
    }

    #[test]
    fn escaping_keeps_each_character_and_the_first_error() -> Result<()> {
        let expected = |text: &str| -> Option<String> {
            text.chars()
                .map(|c| match c {
                    '&' => Some("&amp;".to_owned()),
                    '<' => Some("&lt;".to_owned()),
                    '>' => Some("&gt;".to_owned()),
                    '"' => Some("&quot;".to_owned()),
                    '\'' => Some("&apos;".to_owned()),
                    '\r' => Some("&#13;".to_owned()),
                    '\0'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' => None,
                    '\u{fffe}' | '\u{ffff}' => None,
                    c => Some(c.to_string()),
                })
                .collect()
        };
        let plain = "x\u{4ef7}".repeat(20);
        for c in (0..0x11_0000).filter_map(char::from_u32) {
            if c > '\u{3000}'
                && !(c as u32).is_multiple_of(13)
                && !(0xef00..0x1_0100).contains(&(c as u32))
            {
                continue;
            }
            let text = format!("{plain}{c}tail");
            assert_eq!(escape(&text).ok(), expected(&text), "{c:?}");
        }
        let long = format!("{}&\u{ff0c}", "\u{4ef7}a".repeat(stream::BLOCK / 4 - 1)).repeat(5);
        assert_eq!(Some(escape(&long)?), expected(&long));
        let full = "a".repeat(MAX_EXPANDED_BYTES);
        assert_eq!(escape(&full)?.len(), MAX_EXPANDED_BYTES);
        assert_eq!(escape(&(full + "a\0")), Err(Error::Limit));
        Ok(())
    }

    #[test]
    fn one_tree_holds_its_node_limit_and_refuses_one_more() {
        // The document itself and its root element are nodes too.
        for (nodes, accepted) in [
            (MAX_NODES - 1, true),
            (MAX_NODES, true),
            (MAX_NODES + 1, false),
        ] {
            let text = format!("<a>{}</a>", "<b/>".repeat(nodes - 2));
            assert_eq!(parse(&text).is_ok(), accepted, "{nodes}");
        }
    }

    #[test]
    fn one_tree_holds_its_byte_limit_and_an_editable_one_half_of_each() {
        for (bytes, accepted) in [
            (MAX_EXPANDED_BYTES - 1, true),
            (MAX_EXPANDED_BYTES, true),
            (MAX_EXPANDED_BYTES + 1, false),
        ] {
            let text = format!("<a>{}</a>", "b".repeat(bytes - "<a></a>".len()));
            assert_eq!(parse(&text).is_ok(), accepted, "{bytes}");
        }
        let half = "b".repeat(MAX_EXPANDED_BYTES / 2 + 1);
        assert!(leaves_room(&half[1..], MAX_NODES / 2));
        assert!(!leaves_room(&half[1..], MAX_NODES / 2 + 1));
        assert!(!leaves_room(&half, MAX_NODES / 2));
    }

    #[test]
    fn numbers_keep_every_bit_of_the_decimal_parser() {
        for text in [
            "0",
            "00",
            "7",
            "0042",
            "9007199254740993",
            "9999999999999999",
            "0000000000000001",
            "12345678901234567",
            "-0",
            "-12",
            "+3",
            "1.5",
            "1e3",
            ".5",
            "5.",
            " 42\n",
        ] {
            let expected = text.trim().parse::<f64>().unwrap();
            assert_eq!(
                finite_number(text).unwrap().to_bits(),
                expected.to_bits(),
                "{text}"
            );
        }
        for text in [
            "", " ", "1 2", "12a", "1/2", "1:2", "\u{ff11}", "inf", "NaN", "1e999",
        ] {
            assert_eq!(finite_number(text), Err(Error::InvalidXml), "{text}");
        }
    }

    #[test]
    fn refuse_ambiguous_replacements_and_illegal_xml() {
        let mut edits = Edits::default();
        edits.replace(0..2, String::new());
        edits.replace(1..3, String::new());
        assert_eq!(edits.apply("abc"), Err(Error::Unrepresentable));
        assert_eq!(escape("\0"), Err(Error::Unrepresentable));
        assert!(matches!(parse("<!DOCTYPE a><a/>"), Err(Error::InvalidXml)));
    }
}
