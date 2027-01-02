use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use roxmltree::Node;

use super::{DRAW, OFFICE, STYLE, SVG, TABLE, TEXT, XLINK};
use crate::xml::{Edits, escape};
use crate::{Error, MAX_EXPANDED_BYTES, Result};

#[derive(Default)]
struct Inline {
    value: String,
    space: bool,
    limit: usize,
}

impl Inline {
    fn push(&mut self, c: char, count: usize) -> Result<()> {
        let need = c.len_utf8().checked_mul(count).ok_or(Error::Limit)?;
        if need > self.limit - self.value.len() {
            return Err(Error::Limit);
        }
        self.value.try_reserve(need).map_err(|_| Error::Limit)?;
        self.value.extend(std::iter::repeat_n(c, count));
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        if self.space {
            self.push(' ', 1)?;
            self.space = false;
        }
        Ok(())
    }

    fn collect<'a, 'i>(
        &mut self,
        parent: Node<'a, 'i>,
        depth: usize,
        emit: &mut impl FnMut(Node<'a, 'i>, usize, &str, Range<usize>) -> Result<()>,
    ) -> Result<()> {
        if depth > 128 {
            return Err(Error::Limit);
        }
        for node in parent.children() {
            let start = self.value.len();
            // The first whitespace node owns a folded space unless it ends the paragraph.
            let from = start + usize::from(self.space);
            if node.is_text() {
                for c in node.text().ok_or(Error::InvalidXml)?.chars() {
                    if whitespace(c) {
                        self.space = !self.value.is_empty();
                    } else {
                        self.flush()?;
                        self.push(c, 1)?;
                    }
                }
            } else if node.tag_name().namespace() == Some(TEXT) {
                match node.tag_name().name() {
                    "s" => {
                        let count = node
                            .attribute((TEXT, "c"))
                            .unwrap_or("1")
                            .parse::<usize>()
                            .map_err(|_| Error::InvalidXml)?;
                        if count == 0 {
                            return Err(Error::InvalidXml);
                        }
                        self.flush()?;
                        self.push(' ', count)?;
                    }
                    "tab" | "line-break" => {
                        self.flush()?;
                        self.push(
                            if node.has_tag_name((TEXT, "tab")) {
                                '\t'
                            } else {
                                '\n'
                            },
                            1,
                        )?;
                    }
                    "note" | "ruby-text" => continue,
                    _ => {
                        self.collect(node, depth + 1, emit)?;
                        continue;
                    }
                }
            } else {
                continue;
            }
            let to = self.value.len() + usize::from(self.space);
            emit(node, start, &self.value[start..], from..to)?;
        }
        Ok(())
    }
}

pub(super) fn whitespace(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

pub(super) fn decode<'a, 'i>(
    p: Node<'a, 'i>,
    limit: usize,
    mut emit: impl FnMut(Node<'a, 'i>, usize, &str, Range<usize>) -> Result<()>,
) -> Result<String> {
    let mut result = Inline {
        limit: limit.min(MAX_EXPANDED_BYTES),
        ..Inline::default()
    };
    result.collect(p, 0, &mut emit)?;
    Ok(result.value)
}

pub(crate) fn read(p: Node<'_, '_>, limit: usize) -> Result<String> {
    decode(p, limit, |_, _, _, _| Ok(()))
}

/// Maps a position in the source XML to the number of text bytes decoded before it.
pub(super) struct Offsets(Vec<(usize, usize)>);

impl Offsets {
    pub(super) fn new(p: Node<'_, '_>, value: &str) -> Result<Self> {
        let mut leaves = Vec::new();
        let decoded = decode(p, value.len(), |node, _, _, bytes| {
            if !bytes.is_empty() {
                if leaves.len() >= MAX_EXPANDED_BYTES / size_of::<(usize, usize)>() {
                    return Err(Error::Limit);
                }
                leaves.try_reserve(1).map_err(|_| Error::Limit)?;
                leaves.push((node.range().start, bytes.end.min(value.len())));
            }
            Ok(())
        })?;
        if decoded != value {
            return Err(Error::Unsupported);
        }
        Ok(Self(leaves))
    }

    pub(super) fn byte(&self, position: usize) -> usize {
        let index = self.0.partition_point(|(at, _)| *at < position);
        if index == 0 { 0 } else { self.0[index - 1].1 }
    }
}

pub(super) fn internal_targets<'a>(body: Node<'a, '_>) -> BTreeSet<&'a str> {
    let mut targets = BTreeSet::new();
    for n in body.descendants().filter(Node::is_element) {
        if n.tag_name().namespace() == Some(TEXT)
            && matches!(
                n.tag_name().name(),
                "bookmark"
                    | "bookmark-start"
                    | "section"
                    | "reference-mark"
                    | "reference-mark-start"
            )
            && let Some(name) = n.attribute((TEXT, "name"))
        {
            targets.insert(name);
        }
        for attr in [
            ("http://www.w3.org/XML/1998/namespace", "id"),
            (DRAW, "id"),
            (DRAW, "name"),
        ] {
            if let Some(name) = n.attribute(attr) {
                targets.insert(name);
            }
        }
    }
    targets
}

pub(super) fn broken_link(node: Node<'_, '_>, targets: &BTreeSet<&str>) -> bool {
    let Some(href) = node
        .attribute((XLINK, "href"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return true;
    };
    let Some(fragment) = href.strip_prefix('#') else {
        return false;
    };
    crate::xml::broken_fragment(fragment, targets)
}

pub(crate) const FO: &str = "urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0";

pub(crate) fn script(c: char) -> Option<usize> {
    match c as u32 {
        0x21..=0x9f
        | 0xa1..=0x4ff
        | 0x530..=0x58f
        | 0x10a0..=0x10ff
        | 0x13a0..=0x16ff
        | 0x1e00..=0x1fff
        | 0x2c60..=0x2ce3
        | 0xa720..=0xa7ff => Some(0),
        0x1100..=0x11ff
        | 0x2e80..=0x31ef
        | 0x3200..=0x4dbf
        | 0x4e00..=0xa4cf
        | 0xac00..=0xd7af
        | 0xf900..=0xfaff
        | 0xfe30..=0xfe4f
        | 0xff00..=0xffef
        | 0x20000..=0x2a6df
        | 0x2f800..=0x2fa1f => Some(1),
        0x590..=0x74f
        | 0x780..=0x7bf
        | 0x900..=0x109f
        | 0x1200..=0x137f
        | 0x1780..=0x18af
        | 0xfb50..=0xfdff
        | 0xfe70..=0xfeff => Some(2),
        _ => None,
    }
}

pub(super) fn family(raw: &str) -> Option<&str> {
    let name = raw.trim();
    if name.is_empty() || name.contains([',', '\\']) {
        return None;
    }
    for quote in ['"', '\''] {
        if let Some(quoted) = name.strip_prefix(quote) {
            return quoted
                .strip_suffix(quote)
                .filter(|s| !s.is_empty() && !s.contains(quote));
        }
    }
    match name {
        "serif" | "sans-serif" | "monospace" | "cursive" | "fantasy" | "inherit" => None,
        _ => Some(name),
    }
}

pub(super) struct Fonts<'a, 'i> {
    styles: BTreeMap<(&'a str, &'a str), Node<'a, 'i>>,
    common: BTreeMap<(&'a str, &'a str), Node<'a, 'i>>,
    faces: BTreeMap<&'a str, &'a str>,
    paragraph: Option<Node<'a, 'i>>,
}

const FAMILIES: [(&str, (&str, &str)); 3] = [
    ("font-name", (FO, "font-family")),
    ("font-name-asian", (STYLE, "font-family-asian")),
    ("font-name-complex", (STYLE, "font-family-complex")),
];

impl<'a, 'i> Fonts<'a, 'i> {
    pub(super) fn new(root: Node<'a, 'i>, styles: Option<Node<'a, 'i>>) -> Self {
        let mut index = Self {
            styles: BTreeMap::new(),
            common: BTreeMap::new(),
            faces: BTreeMap::new(),
            paragraph: None,
        };
        for doc in styles.into_iter().chain([root]) {
            for container in doc.children() {
                if container.has_tag_name((OFFICE, "font-face-decls")) {
                    for face in container
                        .children()
                        .filter(|n| n.has_tag_name((STYLE, "font-face")))
                    {
                        if let Some(name) = face.attribute((STYLE, "name"))
                            && let Some(value) =
                                face.attribute((SVG, "font-family")).and_then(family)
                        {
                            index.faces.insert(name, value);
                        }
                    }
                } else if container.has_tag_name((OFFICE, "styles"))
                    || container.has_tag_name((OFFICE, "automatic-styles"))
                {
                    index.paragraph = index.paragraph.or_else(|| {
                        container.children().find(|n| {
                            n.has_tag_name((STYLE, "default-style"))
                                && n.attribute((STYLE, "family")) == Some("paragraph")
                        })
                    });
                    for style in container
                        .children()
                        .filter(|n| n.has_tag_name((STYLE, "style")))
                    {
                        if let Some(kind @ ("paragraph" | "text" | "table-cell")) =
                            style.attribute((STYLE, "family"))
                            && let Some(name) = style.attribute((STYLE, "name"))
                        {
                            index.styles.insert((kind, name), style);
                            if container.has_tag_name((OFFICE, "styles")) {
                                index.common.insert((kind, name), style);
                            }
                        }
                    }
                }
            }
        }
        index
    }

    pub(super) fn face(&self, name: &str) -> Option<&'a str> {
        self.faces.get(name).copied()
    }

    /// The font that these properties name for each script.
    pub(super) fn named(&self, props: Node<'a, '_>) -> [Option<&'a str>; 3] {
        FAMILIES.map(|(key, raw)| {
            let face = props.attribute((STYLE, key));
            face.and_then(|face| self.face(face))
                .or_else(|| props.attribute(raw).and_then(family))
        })
    }

    pub(super) fn uniform(&self, props: Node<'a, '_>) -> Option<&'a str> {
        let mut result = None;
        for (i, (key, raw)) in FAMILIES.into_iter().enumerate() {
            let declared = if let Some(face) = props.attribute((STYLE, key)) {
                self.face(face)?
            } else if let Some(value) = props.attribute(raw) {
                family(value)?
            } else if i == 0 {
                return None;
            } else {
                continue;
            };
            if declared.trim().is_empty() || result.is_some_and(|name| name != declared) {
                return None;
            }
            result = Some(declared);
        }
        result
    }

    pub(super) fn by_script(&self, node: Node<'_, '_>) -> Result<[Option<&'a str>; 3]> {
        Ok(self
            .lookup(node, false)?
            .map(|item| item.map(|(name, _)| name)))
    }

    fn lookup(
        &self,
        node: Node<'_, '_>,
        word_source: bool,
    ) -> Result<[Option<(&'a str, bool)>; 3]> {
        let mut names = [None; 3];
        let mut specified = [false; 3];
        let mut overridden = [false; 3];
        for element in node.ancestors() {
            let tag = element.tag_name();
            let (namespace, kind) = match (tag.namespace(), tag.name()) {
                (Some(TEXT), "p" | "h") => (TEXT, "paragraph"),
                (Some(TEXT), "span" | "a") => (TEXT, "text"),
                (Some(TABLE), "table-cell") => (TABLE, "table-cell"),
                _ => continue,
            };
            let mut style = element
                .attribute((namespace, "style-name"))
                .and_then(|name| self.styles.get(&(kind, name)));
            let mut depth = 0;
            while let Some(current) = style {
                depth += 1;
                if depth > self.styles.len() {
                    return Err(Error::InvalidXml);
                }
                if let Some(props) = current
                    .children()
                    .find(|n| n.has_tag_name((STYLE, "text-properties")))
                {
                    let mixed = self.uniform(props).is_none();
                    let automatic = current
                        .parent_element()
                        .is_some_and(|p| p.has_tag_name((OFFICE, "automatic-styles")));
                    for (i, (name, raw)) in FAMILIES.into_iter().enumerate() {
                        if specified[i] {
                            continue;
                        }
                        let declared = if let Some(face) = props.attribute((STYLE, name)) {
                            self.face(face)
                        } else if let Some(value) = props.attribute(raw) {
                            family(value)
                        } else {
                            continue;
                        };
                        // Preserve script-specific faces below a removable direct override.
                        if word_source && automatic && !mixed && !element.has_tag_name((TEXT, "a"))
                        {
                            overridden[i] = true;
                            continue;
                        }
                        specified[i] = true;
                        let specific = mixed && (automatic || i != 0);
                        if !overridden[i] || specific {
                            names[i] = declared.map(|family| (family, specific));
                        }
                    }
                }
                style = current
                    .attribute((STYLE, "parent-style-name"))
                    .and_then(|name| {
                        self.common
                            .get(&(kind, name))
                            .or_else(|| self.styles.get(&(kind, name)))
                    });
            }
            if kind == "table-cell" || specified.into_iter().all(|v| v) {
                break;
            }
        }
        if word_source
            && let Some(props) = self.paragraph.and_then(|style| {
                style
                    .children()
                    .find(|n| n.has_tag_name((STYLE, "text-properties")))
            })
        {
            let mixed = self.uniform(props).is_none();
            for (i, (name, raw)) in FAMILIES.into_iter().enumerate() {
                let specific = mixed && i != 0;
                if specified[i] || overridden[i] && !specific {
                    continue;
                }
                let declared = match (props.attribute((STYLE, name)), props.attribute(raw)) {
                    (Some(face), _) => self.face(face),
                    (None, value) => value.and_then(family),
                };
                names[i] = declared.map(|family| (family, specific));
            }
        }
        Ok(names)
    }

    pub(super) fn collect(
        &self,
        parent: Node<'_, '_>,
        start: usize,
        text: &str,
        ranges: &mut FontRanges<'a>,
    ) -> Result<()> {
        let names = self.by_script(parent)?;
        collect_ranges(names, start, text, ranges)
    }
}

fn collect_ranges<T: Copy + Eq>(
    names: [Option<T>; 3],
    start: usize,
    text: &str,
    ranges: &mut Vec<(Range<usize>, T)>,
) -> Result<()> {
    if names.iter().all(Option::is_none) {
        return Ok(());
    }
    for (offset, c) in text.char_indices() {
        let Some(name) = script(c).and_then(|i| names[i]) else {
            continue;
        };
        let at = start + offset;
        if let Some((last, previous)) = ranges.last_mut()
            && *previous == name
            && last.end == at
        {
            last.end += c.len_utf8();
        } else {
            if ranges.len() >= MAX_EXPANDED_BYTES / size_of::<(Range<usize>, T)>() {
                return Err(Error::Limit);
            }
            ranges.try_reserve(1).map_err(|_| Error::Limit)?;
            ranges.push((at..at + c.len_utf8(), name));
        }
    }
    Ok(())
}

pub(super) type FontRanges<'a> = Vec<(Range<usize>, &'a str)>;
pub(super) type WordFontRanges<'a> = Vec<(Range<usize>, (&'a str, bool))>;

pub(super) fn read_with_ranges<'a>(
    p: Node<'_, '_>,
    limit: usize,
    fonts: &Fonts<'a, '_>,
) -> Result<(String, FontRanges<'a>)> {
    let mut ranges = FontRanges::new();
    let text = decode(p, limit, |node, start, text, _| {
        if node.is_text() && !text.is_empty() {
            fonts.collect(node, start, text, &mut ranges)?;
        }
        Ok(())
    })?;
    Ok((text, ranges))
}

pub(super) fn read_with_nodes<'a>(
    p: Node<'_, '_>,
    limit: usize,
    fonts: &Fonts<'a, '_>,
    mut record: impl FnMut(Range<usize>) -> Result<()>,
) -> Result<(String, WordFontRanges<'a>)> {
    let mut ranges = WordFontRanges::new();
    let text = decode(p, limit, |node, start, text, bytes| {
        if node.is_text() && !text.is_empty() {
            collect_ranges(fonts.lookup(node, true)?, start, text, &mut ranges)?;
        }
        record(bytes)
    })?;
    Ok((text, ranges))
}

pub(super) fn content(value: &str, declare: bool) -> Result<String> {
    let ns = if declare {
        format!(r#" xmlns:text="{TEXT}""#)
    } else {
        String::new()
    };
    let mut xml = String::new();
    let value = eoc_model::halves::without(value);
    let mut remaining = &*value;
    while !remaining.is_empty() {
        if let Some(after) = remaining.strip_prefix('\t') {
            xml.push_str(&format!("<text:tab{ns}/>"));
            remaining = after;
        } else if let Some(after) = remaining.strip_prefix('\n') {
            xml.push_str(&format!("<text:line-break{ns}/>"));
            remaining = after;
        } else if remaining.starts_with(' ') {
            let after = remaining.trim_start_matches(' ');
            let count = remaining.len() - after.len();
            xml.push_str(&format!(r#"<text:s{ns} text:c="{count}"/>"#));
            remaining = after;
        } else if remaining.starts_with('\r') {
            return Err(Error::Unrepresentable);
        } else {
            let end = remaining
                .find([' ', '\t', '\n', '\r'])
                .unwrap_or(remaining.len());
            xml.push_str(&escape(&remaining[..end])?);
            remaining = &remaining[end..];
        }
        if xml.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
    }
    Ok(xml)
}

pub(crate) fn paragraph(text: &str) -> Result<String> {
    Ok(format!(
        r#"<text:p xmlns:text="{TEXT}">{}</text:p>"#,
        content(text, false)?
    ))
}

pub(super) fn plain(node: Node<'_, '_>) -> bool {
    node.is_text()
        || (node.tag_name().namespace() == Some(TEXT)
            && !node.has_children()
            && match node.tag_name().name() {
                "s" => node
                    .attributes()
                    .all(|a| a.namespace() == Some(TEXT) && a.name() == "c"),
                "line-break" | "tab" => node.attributes().len() == 0,
                _ => false,
            })
}

fn editable_container<'a, 'i>(mut p: Node<'a, 'i>) -> Option<Node<'a, 'i>> {
    while let Some(child) = p.first_child()
        && child.has_tag_name((TEXT, "span"))
        && child.next_sibling().is_none()
    {
        p = child;
    }
    p.children().all(plain).then_some(p)
}

pub(super) fn editable(p: Node<'_, '_>) -> bool {
    editable_container(p).is_some()
}

pub(crate) fn set(p: Node<'_, '_>, text: &str, edits: &mut Edits) -> Result<()> {
    let p = editable_container(p).ok_or(Error::Unrepresentable)?;
    edits.set_inner(
        p,
        content(text, p.lookup_namespace_uri(Some("text")) != Some(TEXT))?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::parse;

    #[test]
    fn spaces_tabs_and_breaks_survive_without_assuming_a_prefix() -> Result<()> {
        let source = format!(
            r#"<t:p xmlns:t="{TEXT}"><t:span t:style-name="a"> 初版   往返校验文本 </t:span></t:p>"#
        );
        let tree = parse(&source)?;
        assert_eq!(
            read(tree.root_element(), MAX_EXPANDED_BYTES)?,
            "初版 往返校验文本"
        );
        let mut edits = Edits::default();
        let value = "  修订后 \t往返\n校验文本  &  ";
        set(tree.root_element(), value, &mut edits)?;
        let result = edits.apply(&source)?;
        assert!(result.contains(r#"t:style-name="a""#));
        assert_eq!(
            read(parse(&result)?.root_element(), MAX_EXPANDED_BYTES)?,
            value
        );
        Ok(())
    }

    #[test]
    fn named_styles_preserve_nested_font_ranges_after_space_folding() -> Result<()> {
        let source = format!(
            r#"<o:document-content xmlns:o="{OFFICE}" xmlns:t="{TEXT}" xmlns:s="{STYLE}">
            <o:automatic-styles><s:style s:family="text" s:name="C" s:parent-style-name="B">
            <s:text-properties s:font-family-asian="X"/></s:style></o:automatic-styles>
            <o:body><o:text><t:p>0   <t:span t:style-name="C">A初<t:tab/>A</t:span>1</t:p></o:text></o:body>
            </o:document-content>"#
        );
        let styles = format!(
            r#"<o:document-styles xmlns:o="{OFFICE}" xmlns:s="{STYLE}" xmlns:f="{FO}">
            <o:styles><s:style s:family="text" s:name="B"><s:text-properties f:font-family="Y"/>
            </s:style></o:styles></o:document-styles>"#
        );
        let content = parse(&source)?;
        let sheet = parse(&styles)?;
        let fonts = Fonts::new(content.root_element(), Some(sheet.root_element()));
        let p = content
            .descendants()
            .find(|n| n.has_tag_name((TEXT, "p")))
            .unwrap();
        let (value, ranges) = read_with_ranges(p, 9, &fonts)?;
        assert_eq!(value, "0 A初\tA1");
        assert_eq!(ranges, [(2..3, "Y"), (3..6, "X"), (7..8, "Y")]);
        assert_eq!(read_with_ranges(p, 8, &fonts), Err(Error::Limit));
        assert!(!editable(p));
        Ok(())
    }

    #[test]
    fn unresolved_face_names_and_generic_families_are_not_concrete_fonts() -> Result<()> {
        let source = format!(
            r#"<o:document-content xmlns:o="{OFFICE}" xmlns:t="{TEXT}" xmlns:s="{STYLE}" xmlns:f="{FO}">
            <o:automatic-styles>
            <s:style s:family="text" s:name="A"><s:text-properties s:font-name="X"/></s:style>
            <s:style s:family="text" s:name="B"><s:text-properties f:font-family="serif"/></s:style>
            </o:automatic-styles><o:body><o:text><t:p><t:span t:style-name="A">1</t:span><t:span t:style-name="B">2</t:span></t:p></o:text></o:body>
            </o:document-content>"#
        );
        let doc = parse(&source)?;
        let p = doc
            .descendants()
            .find(|n| n.has_tag_name((TEXT, "p")))
            .unwrap();
        let fonts = Fonts::new(doc.root_element(), None);
        assert_eq!(read_with_ranges(p, 2, &fonts)?, ("12".into(), Vec::new()));
        Ok(())
    }

    #[test]
    fn invalid_repetition_and_unknown_anchors_are_not_discarded() -> Result<()> {
        let source = format!(r#"<p xmlns:t="{TEXT}"><t:s t:c="300000000"/></p>"#);
        assert_eq!(
            read(parse(&source)?.root_element(), MAX_EXPANDED_BYTES),
            Err(Error::Limit)
        );
        let tree = parse("<p><x/></p>")?;
        assert_eq!(
            set(tree.root_element(), "", &mut Edits::default()),
            Err(Error::Unrepresentable)
        );
        Ok(())
    }
}
