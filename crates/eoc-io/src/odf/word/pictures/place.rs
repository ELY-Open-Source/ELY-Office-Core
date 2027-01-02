//! Puts the pictures of a new document into the paragraphs that hold them.
use super::*;

/// A picture that the writer gave a paragraph of its own, by the places of both in the body.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Held {
    pub(crate) picture: usize,
    pub(crate) paragraph: usize,
    pub(crate) byte: usize,
}

/// The place in the source before this byte of the text.
fn position(p: Node<'_, '_>, byte: usize) -> Result<Option<usize>> {
    let mut found = None;
    let mut end = None;
    text::decode(p, crate::MAX_EXPANDED_BYTES, |node, _, _, bytes| {
        if found.is_some() || bytes.is_empty() {
            return Ok(());
        }
        end = Some(node.range().end);
        if byte == bytes.start {
            found = Some(node.range().start);
        } else if bytes.contains(&byte) {
            found = Some(if node.is_text() {
                inside(node, byte - bytes.start)?
            } else {
                node.range().end
            });
        }
        Ok(())
    })?;
    Ok(found.or(end))
}

/// The place in a text node after so many bytes of its decoded text.
fn inside(node: Node<'_, '_>, mut count: usize) -> Result<usize> {
    let source = &node.document().input_text()[node.range()];
    let mut rest = source;
    for c in node.text().unwrap_or_default().chars() {
        if count == 0 {
            break;
        }
        rest = if rest.starts_with('&') {
            rest.split_once(';').ok_or(Error::InvalidXml)?.1
        } else {
            rest.strip_prefix(c).ok_or(Error::Unrepresentable)?
        };
        count = count.saturating_sub(c.len_utf8());
    }
    Ok(node.range().start + source.len() - rest.len())
}

pub(crate) fn write(parts: &mut Parts, count: usize, all: &[Held]) -> Result<()> {
    if all.is_empty() {
        return Ok(());
    }
    let source = parts.text(CONTENT)?;
    let tree = crate::xml::parse(source)?;
    let body = odf::body(tree.root_element(), crate::DocumentApp::Doc)?;
    let units: Vec<_> = body_units(body).collect();
    if units.len() != count {
        return Err(Error::Unrepresentable);
    }
    let mut places = BTreeMap::<usize, String>::new();
    let mut edits = Edits::default();
    for held in all {
        let (Some(own), Some(p)) = (units.get(held.picture), units.get(held.paragraph)) else {
            return Err(Error::Unrepresentable);
        };
        let frame = own
            .children()
            .find(|n| is_frame(*n))
            .ok_or(Error::Unrepresentable)?;
        // Another kind of anchor belongs to the paragraph as a whole.
        let placed = matches!(
            frame.attribute((TEXT, "anchor-type")),
            Some("as-char" | "char")
        );
        let at = position(*p, if placed { held.byte } else { 0 })?;
        let (at, mut markup) = match at {
            Some(at) => (at, String::new()),
            None => {
                let raw = &source[p.range()];
                // A frame alone in its paragraph would be read without the paragraph.
                let span = format!(r#"<text:span xmlns:text="{TEXT}"/>"#);
                let Some(end) = raw.rfind("</") else {
                    return Err(Error::Unrepresentable);
                };
                (p.range().start + end, span)
            }
        };
        markup.push_str(&source[frame.range()]);
        places.entry(at).or_default().push_str(&markup);
        edits.replace(own.range(), String::new());
    }
    for (at, markup) in places {
        edits.replace(at..at, markup);
    }
    let content = edits.apply(source)?;
    parts.set(CONTENT, content)
}
