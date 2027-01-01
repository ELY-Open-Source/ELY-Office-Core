//! Move comment marks around existing runs, which keeps notes, links and fields in the paragraph.
use super::comments::Anchor;
use super::*;
use crate::word::{SPACE, prefix, preserves_space, runs, xml_space};

fn wraps_runs(node: Node<'_, '_>, w: &str) -> bool {
    node.tag_name().namespace() == Some(w)
        && matches!(
            node.tag_name().name(),
            "ins" | "moveTo" | "hyperlink" | "fldSimple"
        )
}

/// Marks may stand wherever runs do.
pub(super) fn visible(node: Node<'_, '_>, p: Node<'_, '_>, w: &str) -> bool {
    node.ancestors()
        .skip(1)
        .take_while(|parent| *parent != p)
        .all(|parent| wraps_runs(parent, w))
}

pub(super) fn start(ns: &str, key: i64) -> String {
    format!(r#"<w:commentRangeStart{ns} w:id="{key}"/>"#)
}

pub(super) fn end(ns: &str, key: i64) -> String {
    format!(
        r#"<w:commentRangeEnd{ns} w:id="{key}"/><w:r{ns}><w:commentReference w:id="{key}"/></w:r>"#
    )
}

#[derive(Default)]
struct Marks {
    before: String,
    after: String,
}

#[derive(Default)]
struct Points {
    ends: String,
    starts: String,
    split: Option<Marks>,
}

struct Placer<'a, 'i, 's> {
    p: Node<'a, 'i>,
    w: &'static str,
    segments: &'s [Segment<'a, 'i>],
    points: BTreeMap<usize, Points>,
    /// Text elements whose first part now ends with a space that has to be kept.
    spaced: BTreeMap<usize, Node<'a, 'i>>,
}

impl<'a, 'i> Placer<'a, 'i, '_> {
    fn run(&self, node: Node<'a, 'i>) -> Result<Node<'a, 'i>> {
        node.parent_element()
            .filter(|run| run.has_tag_name((self.w, "r")) && visible(*run, self.p, self.w))
            .ok_or(Error::Unrepresentable)
    }

    /// A second run continues the properties of the one that is cut.
    fn cut(&self, run: Node<'a, 'i>) -> Result<Marks> {
        let name = prefix(run, self.w)?;
        let properties = run
            .children()
            .find(|n| n.has_tag_name((self.w, "rPr")))
            .map(|n| &n.document().input_text()[n.range()])
            .unwrap_or_default();
        Ok(Marks {
            before: format!("</{name}r>"),
            after: format!("<{name}r>{properties}"),
        })
    }

    fn beside(&mut self, node: Node<'a, 'i>, following: bool) -> Result<usize> {
        let run = self.run(node)?;
        let blank = |n: Node<'_, '_>| whitespace(n) || n.has_tag_name((self.w, "rPr"));
        let edge = if following {
            node.next_siblings().skip(1).all(blank)
        } else {
            node.prev_siblings().skip(1).all(blank)
        };
        if edge {
            let range = run.range();
            return Ok(if following { range.end } else { range.start });
        }
        let at = if following {
            node.range().end
        } else {
            node.range().start
        };
        let marks = self.cut(run)?;
        self.points
            .entry(at)
            .or_default()
            .split
            .get_or_insert(marks);
        Ok(at)
    }

    fn inside(&mut self, segment: &Segment<'a, 'i>, byte: usize) -> Result<usize> {
        let node = segment.node;
        let text = node
            .first_child()
            .filter(|n| n.is_text() && node.last_child() == Some(*n))
            .ok_or(Error::Unrepresentable)?;
        let source = node.document().input_text();
        let raw = &source[text.range()];
        let decoded = text.text().ok_or(Error::InvalidXml)?;
        let preserved = preserves_space(node)?;
        // Discarded margins would become visible once the text is divided.
        if !node.has_tag_name((self.w, "t"))
            || raw.contains('<')
            || decoded.len() != segment.bytes.len()
        {
            return Err(Error::Unrepresentable);
        }
        let head = decoded.get(..byte).ok_or(Error::Unrepresentable)?;
        if !preserved && head.ends_with(xml_space) {
            self.spaced.insert(node.range().start, node);
        }
        let at = text.range().start
            + runs::raw_offset(raw, decoded, byte).ok_or(Error::Unrepresentable)?;
        let run = self.run(node)?;
        let name = prefix(run, self.w)?;
        let marks = self.cut(run)?;
        self.points
            .entry(at)
            .or_default()
            .split
            .get_or_insert(Marks {
                before: format!("</{name}t>{}", marks.before),
                after: format!(r#"{}<{name}t xml:space="preserve">"#, marks.after),
            });
        Ok(at)
    }

    fn point(&mut self, byte: usize, closing: bool) -> Result<usize> {
        let segments = self.segments;
        let index = if closing {
            segments.partition_point(|s| s.bytes.end < byte)
        } else {
            segments.partition_point(|s| s.bytes.end <= byte)
        };
        let segment = segments.get(index).ok_or(Error::Unrepresentable)?;
        if closing && segment.bytes.end == byte {
            return self.beside(segment.node, true);
        }
        if !closing && segment.bytes.start == byte {
            return self.beside(segment.node, false);
        }
        self.inside(segment, byte - segment.bytes.start)
    }
}

fn remove(p: Node<'_, '_>, w: &str, key: i64, edits: &mut Edits) -> Result<()> {
    for node in p
        .descendants()
        .filter(|n| super::comments::mark(*n, w) && number(*n, w) == Ok(key))
    {
        if node.attributes().len() != 1 || !node.children().all(whitespace) {
            return Err(Error::Unrepresentable);
        }
        let alone = node.parent_element().filter(|run| {
            node.has_tag_name((w, "commentReference"))
                && run
                    .children()
                    .all(|n| n == node || whitespace(n) || n.has_tag_name((w, "rPr")))
        });
        edits.replace(alone.unwrap_or(node).range(), String::new());
    }
    Ok(())
}

/// Edit only the marks that differ. The paragraph already holds its final text.
pub(super) fn anchors<'a, 'i>(
    p: Node<'a, 'i>,
    w: &'static str,
    segments: &[Segment<'a, 'i>],
    found: &[Anchor],
    next: &[Anchor],
    edits: &mut Edits,
) -> Result<()> {
    if p.ancestors().any(crate::word::wrapper) || p.descendants().any(crate::word::wrapper) {
        return Err(Error::Unrepresentable);
    }
    let ns = if p.lookup_namespace_uri(Some("w")) == Some(w) {
        String::new()
    } else {
        format!(r#" xmlns:w="{w}""#)
    };
    let mut placer = Placer {
        p,
        w,
        segments,
        points: BTreeMap::new(),
        spaced: BTreeMap::new(),
    };
    for anchor in found.iter().filter(|anchor| !next.contains(anchor)) {
        remove(p, w, anchor.key, edits)?;
    }
    for anchor in next.iter().filter(|anchor| !found.contains(anchor)) {
        let at = placer.point(anchor.bytes.start, false)?;
        let point = placer.points.entry(at).or_default();
        point.starts.push_str(&start(&ns, anchor.key));
        let at = placer.point(anchor.bytes.end, true)?;
        let point = placer.points.entry(at).or_default();
        point.ends.insert_str(0, &end(&ns, anchor.key));
    }
    for node in placer.spaced.into_values() {
        if let Some(space) = node.attribute_node(SPACE) {
            edits.replace(space.range_value(), "preserve".to_owned());
            continue;
        }
        let raw = &p.document().input_text()[node.range()];
        let name = raw
            .find(|c| xml_space(c) || c == '>')
            .ok_or(Error::InvalidXml)?;
        let at = node.range().start + name;
        edits.replace(at..at, r#" xml:space="preserve""#.to_owned());
    }
    for (at, point) in placer.points {
        let split = point.split.unwrap_or_default();
        edits.replace(
            at..at,
            [split.before, point.ends, point.starts, split.after].concat(),
        );
    }
    Ok(())
}

/// The comment marks a rebuilt paragraph has to carry, at their places in its new text.
pub(in crate::word) fn carried(
    before: &Model,
    after: &Model,
    id: ObjectId,
    p: Node<'_, '_>,
    w: &str,
) -> Result<Vec<(Range<usize>, i64)>> {
    if !p.descendants().any(|n| super::comments::mark(n, w)) {
        return Ok(Vec::new());
    }
    let parsed = collect(p, w)?;
    let found =
        super::comments::anchors(p, w, &parsed.segments).map_err(|_| Error::Unrepresentable)?;
    let known: Vec<_> = before
        .comments()
        .filter(|(_, comment)| {
            matches!(comment.target, CommentTarget::Text { paragraph, .. } if paragraph == id)
        })
        .collect();
    if known.len() != found.len() {
        return Err(Error::Unrepresentable);
    }
    known
        .into_iter()
        .zip(found)
        .map(|((key, _), anchor)| match &after.comment(key)?.target {
            CommentTarget::Text { paragraph, bytes } if *paragraph == id => {
                Ok((bytes.clone(), anchor.key))
            }
            _ => Err(Error::Unrepresentable),
        })
        .collect()
}
