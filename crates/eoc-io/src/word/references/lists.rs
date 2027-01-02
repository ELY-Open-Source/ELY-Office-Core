//! A table of contents whose complex field runs from its first entry paragraph to its last one.
use super::*;
use crate::word::{blocks, runs};
use eoc_model::FieldCode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    /// The paragraph where the field and its instruction start.
    First,
    Middle,
    /// The last entry, which also closes the field.
    Last,
    /// An empty paragraph after the last entry that closes the field instead.
    Close,
}

#[derive(Default)]
pub(crate) struct Lists {
    roles: BTreeMap<usize, Role>,
    /// Each list from the start of its first paragraph to the end of its last one.
    ranges: Vec<Range<usize>>,
}

fn contents(p: Node<'_, '_>, w: &str, start: usize) -> bool {
    let mut code = String::new();
    for node in p
        .descendants()
        .filter(|n| n.range().start > start && n.tag_name().namespace() == Some(w))
    {
        match node.tag_name().name() {
            "instrText" => code.extend(node.children().filter_map(|n| n.text())),
            "fldChar" => {
                let body = BodyField {
                    instruction: code,
                    locked: false,
                    dirty: false,
                };
                return node.attribute((w, "fldCharType")) == Some("separate")
                    && matches!(body.code(), Some(FieldCode::TableOfContents { .. }));
            }
            _ => {}
        }
    }
    false
}

impl Lists {
    pub(crate) fn new(body: Node<'_, '_>, w: &'static str) -> Result<Self> {
        let mut result = Self::default();
        let spans = runs::fields(body, w);
        if spans.is_empty() {
            return Ok(result);
        }
        let nodes: Vec<_> = blocks(body, w)
            .filter(|n| n.has_tag_name((w, "p")) || n.has_tag_name((w, "tbl")))
            .collect();
        for span in spans {
            let first = nodes.partition_point(|n| n.range().end <= span.start);
            let last = nodes.partition_point(|n| n.range().end < span.end);
            let Some(rows) = nodes.get(first..=last).filter(|rows| !rows.is_empty()) else {
                continue;
            };
            let parent = rows[0].parent_element();
            let paragraph = |n: &Node<'_, '_>| n.has_tag_name((w, "p"));
            // A table may stand between two entries.
            if !paragraph(&rows[0])
                || !paragraph(&rows[rows.len() - 1])
                || rows.iter().any(|n| n.parent_element() != parent)
                || !rows[0].range().contains(&span.start)
                || !rows[rows.len() - 1].range().contains(&(span.end - 1))
                || !contents(rows[0], w, span.start)
            {
                continue;
            }
            result
                .ranges
                .push(rows[0].range().start..rows[rows.len() - 1].range().end);
            if rows.len() == 1 {
                continue;
            }
            let closing = collect(rows[rows.len() - 1], w)?;
            // Text behind the end of the field belongs to the list only when an entry stands before it.
            let text = || closing.segments.iter().filter(|s| !s.bytes.is_empty());
            let separate = !text().any(|s| s.node.range().start < span.end);
            if !separate && text().any(|s| s.node.range().start > span.end) {
                continue;
            }
            let count = rows.iter().filter(|n| paragraph(n)).count() - usize::from(separate);
            for (index, row) in rows.iter().filter(|n| paragraph(n)).enumerate() {
                let role = match index {
                    0 => Role::First,
                    _ if index == count => Role::Close,
                    _ if index + 1 == count && !separate => Role::Last,
                    _ => Role::Middle,
                };
                result.roles.insert(row.range().start, role);
            }
        }
        Ok(result)
    }

    pub(in crate::word) fn role(&self, p: Node<'_, '_>) -> Option<Role> {
        self.roles.get(&p.range().start).copied()
    }

    pub(crate) fn ranges(&self) -> &[Range<usize>] {
        &self.ranges
    }
}

/// What a missing or moved list end needs, in a paragraph that declares its own prefix.
pub(in crate::word) fn closing(w: &str) -> String {
    format!(r#"<w:r xmlns:w="{w}"><w:fldChar w:fldCharType="end"/></w:r>"#)
}

pub(super) fn head(model: &Model, id: ObjectId) -> Result<Option<usize>> {
    let end = model_text(model, id)?.len();
    Ok(model
        .paragraph_properties(id)?
        .references
        .iter()
        .position(|r| {
            r.bytes.end == end
                && matches!(&r.kind, ReferenceKind::Field(body)
                    if matches!(body.code(), Some(FieldCode::TableOfContents { .. })))
        }))
}

/// The roles the paragraphs of every list should have in the written document.
pub(super) fn wanted(model: &Model) -> Result<BTreeMap<ObjectId, Role>> {
    let mut result = BTreeMap::new();
    for id in model.walk_text() {
        if !matches!(model.object(id)?, eoc_model::Object::Paragraph(_))
            || model.paragraph_properties(id)?.references.is_empty()
            || head(model, id)?.is_none()
        {
            continue;
        }
        let rows = model.contents_paragraphs(id)?;
        for (index, &row) in rows.iter().enumerate().take_while(|_| rows.len() > 1) {
            result.insert(
                row,
                match index {
                    0 => Role::First,
                    _ if index + 1 == rows.len() => Role::Last,
                    _ => Role::Middle,
                },
            );
        }
    }
    Ok(result)
}

/// Whether text and references alone describe this entry, so that it can be dropped.
pub(in crate::word) fn removable(p: Node<'_, '_>, w: &str) -> bool {
    emit::ordinary(p, w, None)
        && !p.descendants().any(|n| {
            n.tag_name().namespace() == Some(w)
                && (n.tag_name().name().starts_with("comment")
                    || matches!(
                        n.tag_name().name(),
                        "footnoteReference" | "endnoteReference" | "bookmarkStart" | "sectPr"
                    ))
        })
}
