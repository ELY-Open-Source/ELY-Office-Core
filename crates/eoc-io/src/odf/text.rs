use roxmltree::Node;

use super::TEXT;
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

    fn collect(&mut self, parent: Node<'_, '_>, depth: usize) -> Result<()> {
        if depth > 128 {
            return Err(Error::Limit);
        }
        for node in parent.children() {
            if node.is_text() {
                for c in node.text().ok_or(Error::InvalidXml)?.chars() {
                    if matches!(c, ' ' | '\t' | '\n' | '\r') {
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
                    "note" | "ruby-text" => {}
                    _ => self.collect(node, depth + 1)?,
                }
            }
        }
        Ok(())
    }
}

pub(super) fn read(p: Node<'_, '_>, limit: usize) -> Result<String> {
    let mut result = Inline {
        limit: limit.min(MAX_EXPANDED_BYTES),
        ..Inline::default()
    };
    result.collect(p, 0)?;
    Ok(result.value)
}

fn content(value: &str, declare: bool) -> Result<String> {
    let ns = if declare {
        format!(r#" xmlns:text="{TEXT}""#)
    } else {
        String::new()
    };
    let mut xml = String::new();
    let mut remaining = value;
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

pub(super) fn paragraph(text: &str) -> Result<String> {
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

pub(super) fn set(mut p: Node<'_, '_>, text: &str, edits: &mut Edits) -> Result<()> {
    while let Some(child) = p.first_child()
        && child.has_tag_name((TEXT, "span"))
        && child.next_sibling().is_none()
    {
        p = child;
    }
    if !p.children().all(plain) {
        return Err(Error::Unrepresentable);
    }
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
