//! The paragraphs of headers and footers in an ODT, for a file of another format.
use eoc_model::{Alignment, HeaderRun};
use roxmltree::Node;

use super::child;
use super::headers::{TAGS, paragraphs, slot};
use crate::odf::word::{flow::twips, properties};
use crate::odf::{DRAW, OFFICE, STYLE, STYLES, SVG, TEXT};
use crate::word::{RunningLine, RunningText};
use crate::{MAX_EXPANDED_BYTES, Parts, Result, xml};

const FAMILY: (&str, &str) = (STYLE, "family");
/// How far below its paragraph Word's frame around a page number may stand, in twips.
const NEAR: i64 = 15;

struct Styles<'a, 'i>(Node<'a, 'i>);

impl<'a, 'i> Styles<'a, 'i> {
    fn find(&self, group: &str, family: &str, name: &str) -> Option<Node<'a, 'i>> {
        let mut styles = self
            .0
            .children()
            .filter(|n| n.has_tag_name((OFFICE, group)))
            .flat_map(|n| n.children());
        styles.find(|n| {
            n.has_tag_name((STYLE, "style"))
                && n.attribute(FAMILY) == Some(family)
                && n.attribute((STYLE, "name")) == Some(name)
        })
    }

    /// Whether this text looks different from the rest of its paragraph.
    fn formats(&self, span: Node<'_, '_>) -> bool {
        let Some(name) = span.attribute((TEXT, "style-name")) else {
            return false;
        };
        let style = ["automatic-styles", "styles"];
        let style = style
            .iter()
            .find_map(|group| self.find(group, "text", name));
        style.is_some_and(|style| {
            states(style)
                || style.has_attribute((STYLE, "parent-style-name")) && {
                    let parent = style.attribute((STYLE, "parent-style-name"));
                    let parent = parent.and_then(|name| self.find("styles", "text", name));
                    parent.is_some_and(states)
                }
        })
    }

    /// The side of the page at which a frame without anything beside it stands.
    fn place(&self, p: Node<'_, '_>) -> Option<Option<Alignment>> {
        let around = p.ancestors().find(|n| n.has_tag_name((DRAW, "frame")))?;
        let name = around.attribute((DRAW, "style-name")).unwrap_or_default();
        let style = self.find("automatic-styles", "graphic", name);
        let properties = style.and_then(|n| child(n, STYLE, "graphic-properties").ok().flatten());
        let value = |key| properties.and_then(|n| n.attribute((STYLE, key)));
        let inside = matches!(
            value("horizontal-rel"),
            None | Some("page-content" | "paragraph" | "paragraph-content")
        );
        let near = around
            .attribute((SVG, "y"))
            .is_none_or(|y| twips(y).is_ok_and(|y| y.abs() <= NEAR));
        Some(match value("horizontal-pos") {
            _ if !inside || !near => None,
            Some("center") => Some(Alignment::Center),
            Some("right") => Some(Alignment::End),
            None | Some("left") => Some(Alignment::Start),
            _ => None,
        })
    }

    fn line(&self, p: Node<'_, '_>) -> (RunningLine, bool) {
        let name = p.attribute((TEXT, "style-name"));
        let own = name.and_then(|name| self.find("automatic-styles", "paragraph", name));
        let mut lost = p
            .descendants()
            .any(|n| n.has_tag_name((TEXT, "span")) && self.formats(n));
        let mut line = RunningLine {
            style: name.map(str::to_owned),
            alignment: None,
        };
        if let Some(own) = own {
            let parent = own.attribute((STYLE, "parent-style-name"));
            line.style = parent.map(str::to_owned);
            let properties = own.children().filter(Node::is_element);
            for node in properties {
                line.alignment = line.alignment.or_else(|| properties::alignment(node));
                lost |= node.children().any(|n| n.is_element())
                    || node.attributes().any(|a| {
                        let known = [
                            "text-align",
                            "justify-single-word",
                            "rsid",
                            "paragraph-rsid",
                        ];
                        !known.contains(&a.name())
                    });
            }
        }
        if let Some(place) = self.place(p) {
            lost |= place.is_none();
            line.alignment = place.or(line.alignment);
        }
        (line, lost)
    }
}

/// Whether the style itself changes the look of text.
fn states(style: Node<'_, '_>) -> bool {
    let mut all = style.children().filter(Node::is_element);
    all.any(|n| n.attributes().any(|a| a.name() != "rsid"))
}

pub(crate) fn texts(parts: &Parts) -> Result<Vec<RunningText>> {
    let mut texts = Vec::new();
    if !parts.contains(STYLES) {
        return Ok(texts);
    }
    let tree = xml::parse(parts.text(STYLES)?)?;
    let styles = Styles(tree.root_element());
    let mut remaining = MAX_EXPANDED_BYTES;
    for master in tree
        .descendants()
        .filter(|n| n.has_tag_name((STYLE, "master-page")))
    {
        for tag in TAGS {
            let (Some(runs), Some(holder)) = (
                slot(master, tag, &mut remaining)?,
                child(master, STYLE, tag)?,
            ) else {
                continue;
            };
            let mut text = RunningText {
                footer: tag.starts_with("footer"),
                runs,
                lines: Vec::new(),
                lost: false,
            };
            for p in paragraphs(holder) {
                let (line, lost) = styles.line(p);
                text.lines.push(line);
                text.lost |= lost;
            }
            // A line break that stands alone cannot be told from the end of a paragraph.
            let ends = text.runs.iter();
            let ends = ends.filter(|run| matches!(run, HeaderRun::Text(value) if value == "\n"));
            if ends.count() + 1 != text.lines.len() {
                text.lines.clear();
                text.lost = true;
            }
            texts.push(text);
        }
    }
    Ok(texts)
}
