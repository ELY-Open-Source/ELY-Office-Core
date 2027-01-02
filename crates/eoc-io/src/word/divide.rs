//! Divides paragraphs of the source where Enter divided them, so that both halves keep their markup.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{Division, Model};
use roxmltree::Node;

use super::{Segment, collect, flow, model_text, numbered, properties, whitespace};
use crate::opc::Opc;
use crate::xml::{self, Edits};
use crate::{Error, Parts, Result};

/// The source with its model and the present model, as if the file had been like that.
pub(crate) fn divide_source(
    parts: &Parts,
    before: &Model,
    after: &Model,
) -> Result<Option<(Parts, Model, Model)>> {
    if !before.has_divided(after) {
        return Ok(None);
    }
    let book = Opc::open(parts)?;
    let w = book.class.word();
    let source = parts.text(book.main)?;
    let doc = xml::parse(source)?;
    let body = super::body(doc.root_element(), book.class)?;
    let places = super::paragraph_places(body, book.class, before)?;
    let places: BTreeMap<_, _> = places.into_iter().map(|(p, id)| (id, p)).collect();
    let mut edits = Edits::default();
    let mut ids = Ids::new(doc.root_element(), w);
    let mut lost = false;
    let models = before.divided_since(after, |id, parts| {
        let Some(&p) = places.get(&id) else {
            lost = true;
            return false;
        };
        let parsed = collect(p, w).ok();
        let parsed = parsed.filter(|p| model_text(before, id).is_ok_and(|text| text == p.text));
        let xml = parts.zip(parsed).and_then(|(parts, parsed)| {
            (Cutter { p, w }).divide(&parsed.segments, parts, &mut ids)
        });
        match xml {
            Some(xml) => {
                edits.replace(p.range(), xml);
                true
            }
            None => {
                // The rear half would be written from the model, which does not hold everything.
                lost |= !held(p, w);
                false
            }
        }
    })?;
    if lost {
        eprintln!("stage=divide code=Unrepresentable");
        return Err(Error::Unrepresentable);
    }
    let Some((before, after)) = models else {
        return Ok(None);
    };
    let text = edits.apply(source)?;
    let mut out = parts.clone();
    out.set(book.main, text)?;
    Ok(Some((out, before, after)))
}

/// Whether the model has all properties of a paragraph and of its runs.
fn held(p: Node<'_, '_>, w: &str) -> bool {
    let elements = |n: Node<'_, '_>| -> Vec<String> {
        let all = n.children().filter(Node::is_element);
        all.map(|n| n.tag_name().name().to_owned()).collect()
    };
    let run = |pr: Node<'_, '_>| -> Option<bool> {
        let format = properties::read_format(pr, w).ok()?;
        let xml = properties::render_format(p, w, &format).ok()?;
        let xml = format!(r#"<w:rPr xmlns:w="{w}">{xml}</w:rPr>"#);
        let doc = xml::parse(&xml).ok()?;
        let written = elements(doc.root_element());
        // A style is held on its own, changes are decided on their own, and the rest shows nothing.
        let apart = ["rStyle", "noProof", "webHidden", "rPrChange", "ins", "del"];
        let known = |name: &String| written.contains(name) || apart.contains(&name.as_str());
        let plain = pr.children().filter(Node::is_element);
        let plain = plain
            .into_iter()
            .all(|n| n.tag_name().namespace() == Some(w));
        Some(plain && elements(pr).iter().all(known))
    };
    let paragraph = |n: Node<'_, '_>| {
        let own = [
            "pStyle",
            "jc",
            "outlineLvl",
            "numPr",
            "rPr",
            "sectPr",
            "pPrChange",
        ];
        flow::repeatable(n, w)
            || n.tag_name().namespace() == Some(w) && own.contains(&n.tag_name().name())
    };
    p.descendants().filter(Node::is_element).all(|n| {
        if n.has_tag_name((w, "rPr")) {
            run(n).unwrap_or(false)
        } else if n.has_tag_name((w, "pPr")) {
            n.children().filter(Node::is_element).all(paragraph)
        } else {
            true
        }
    })
}

/// Numbers for the copies of elements that need one of their own.
struct Ids(i64);

impl Ids {
    fn new(root: Node<'_, '_>, w: &str) -> Self {
        let numbers = root
            .descendants()
            .filter_map(|n| n.attribute((w, "id"))?.trim().parse::<i64>().ok());
        Self(numbers.max().unwrap_or(0))
    }
}

struct Cutter<'a, 'i, 'w> {
    p: Node<'a, 'i>,
    w: &'w str,
}

/// A place between two nodes, with the elements that are open there.
struct Edge<'a, 'i> {
    at: usize,
    around: Vec<Node<'a, 'i>>,
}

/// One part of the paragraph: a range of the source with what has to come before and behind it.
#[derive(Default)]
struct Slice {
    head: String,
    open: String,
    bytes: Range<usize>,
    close: String,
    tail: String,
    /// Text of a run that was cut, with the part of it that stands here.
    texts: Vec<(Range<usize>, String)>,
}

impl<'a, 'i> Cutter<'a, 'i, '_> {
    fn is(&self, node: Node<'_, '_>, names: &[&str]) -> bool {
        node.tag_name().namespace() == Some(self.w) && names.contains(&node.tag_name().name())
    }

    fn raw(&self, range: Range<usize>) -> &'a str {
        &self.p.document().input_text()[range]
    }

    /// The elements from the paragraph down to this node, which is the last one.
    fn chain(&self, node: Node<'a, 'i>) -> Vec<Node<'a, 'i>> {
        let mut chain: Vec<_> = node.ancestors().take_while(|n| *n != self.p).collect();
        chain.reverse();
        chain
    }

    /// The outermost place before or behind a node with nothing else between.
    fn edge(&self, node: Node<'a, 'i>, behind: bool) -> Option<Edge<'a, 'i>> {
        let mut chain = self.chain(node);
        // The properties of an element around runs are no content of it.
        let own = ["rPr", "sdtPr", "sdtEndPr", "smartTagPr", "customXmlPr"];
        let blank = |n: Node<'_, '_>| whitespace(n) || self.is(n, &own);
        while let Some(last) = chain.last()
            && chain.len() > 1
            && if behind {
                last.next_siblings().skip(1).all(blank)
            } else {
                last.prev_siblings().skip(1).all(blank)
            }
        {
            chain.pop();
        }
        let range = chain.pop()?.range();
        let known = [
            "r",
            "hyperlink",
            "smartTag",
            "customXml",
            "ins",
            "del",
            "dir",
            "bdo",
        ];
        chain.iter().all(|n| self.is(*n, &known)).then_some(Edge {
            at: if behind { range.end } else { range.start },
            around: chain,
        })
    }

    /// Start tags that open the elements around a place again.
    fn opening(&self, edge: &Edge<'a, 'i>, ids: &mut Ids) -> Option<String> {
        let mut xml = String::new();
        for node in &edge.around {
            let start = node.range().start;
            let tag = self.raw(start..node.first_child()?.range().start);
            match node.attribute_node((self.w, "id")) {
                Some(id) if self.is(*node, &["ins", "del"]) => {
                    ids.0 = ids.0.checked_add(1)?;
                    let value = id.range_value();
                    xml.push_str(&tag[..value.start - start]);
                    xml.push_str(&ids.0.to_string());
                    xml.push_str(&tag[value.end - start..]);
                }
                _ => xml.push_str(tag),
            }
            if let Some(pr) = node.children().find(|n| self.is(*n, &["rPr"])) {
                xml.push_str(self.raw(pr.range()));
            }
        }
        Some(xml)
    }

    fn closing(&self, edge: &Edge<'a, 'i>) -> Option<String> {
        let mut xml = String::new();
        for node in edge.around.iter().rev() {
            xml.push_str(self.raw(node.last_child()?.range().end..node.range().end));
        }
        Some(xml)
    }

    /// The node that text starts with: the first sign of a field that opens right before it, or itself.
    fn start_of(&self, segments: &[&Segment<'a, 'i>], segment: &Segment<'a, 'i>) -> Node<'a, 'i> {
        let node = segment.node;
        let end = node.range().start;
        let before = segments.iter().map(|other| other.node.range().end);
        let start = before.take_while(|at| *at <= end).last().unwrap_or(0);
        let signs = self.p.descendants().filter(|n| self.is(*n, &["fldChar"]));
        let mut open = Vec::new();
        for sign in signs.filter(|n| (start..end).contains(&n.range().start)) {
            match sign.attribute((self.w, "fldCharType")) {
                Some("begin") => open.push(sign),
                Some("end") => {
                    open.pop();
                }
                _ => {}
            }
        }
        open.first().copied().unwrap_or(node)
    }

    fn divide(
        &self,
        segments: &[Segment<'a, 'i>],
        parts: &[Division],
        ids: &mut Ids,
    ) -> Option<String> {
        let (first, last) = (self.p.first_child()?, self.p.last_child()?);
        let pr = self.p.children().find(|n| self.is(*n, &["pPr"]));
        let segments: Vec<_> = segments.iter().filter(|s| !s.bytes.is_empty()).collect();
        let holds = |at: usize| segments.iter().find(|s| s.bytes.contains(&at));
        let mut slices = Vec::new();
        let mut cuts = Vec::new();
        for (index, part) in parts.iter().enumerate() {
            let mut slice = Slice::default();
            slice.bytes.start = pr.map_or(first.range().start, |pr| pr.range().end);
            slice.bytes.end = last.range().end;
            if index > 0 {
                let segment = holds(part.bytes.start)?;
                let node = segment.node;
                let inside = part.bytes.start - segment.bytes.start;
                let start = match inside {
                    0 => self.start_of(&segments, segment),
                    _ => node,
                };
                let edge = self.edge(start, false)?;
                slice.bytes.start = edge.at;
                slice.open = self.opening(&edge, ids)?;
                if inside > 0 {
                    let text = self.part_of(segment, inside, true)?;
                    slice.texts.push((node.range(), text));
                }
                // Marks before a run that was cut stay with its front part.
                let whole = inside == 0 && parts[index - 1].bytes.end <= part.bytes.start;
                cuts.push((start.range().start, whole));
            }
            if let Some(next) = parts.get(index + 1) {
                let last = holds(part.bytes.end.checked_sub(1)?)?;
                let edge = if last.bytes.end > next.bytes.start {
                    let inside = part.bytes.end - last.bytes.start;
                    if part.bytes.end < last.bytes.end {
                        let text = self.part_of(last, inside, false)?;
                        let node = last.node.range();
                        // A run can be cut twice, and then its middle stands here.
                        match slice.texts.iter_mut().find(|(range, _)| *range == node) {
                            Some((_, own)) => {
                                let from = part.bytes.start - last.bytes.start;
                                *own = self.text_of(last, from..inside)?;
                            }
                            None => slice.texts.push((node, text)),
                        }
                    }
                    self.edge(last.node, true)?
                } else {
                    self.edge(self.start_of(&segments, holds(next.bytes.start)?), false)?
                };
                slice.bytes.end = edge.at;
                slice.close = self.closing(&edge)?;
            }
            slices.push(slice);
        }
        let texts: Vec<_> = segments.iter().map(|s| s.node.range().start).collect();
        let gone = self.carry(&cuts, &texts, &mut slices)?;
        let tag = |index: usize| {
            let start = self.p.range().start;
            let mut tag = self.raw(start..first.range().start).to_owned();
            let attributes: Vec<_> = self.p.attributes().filter(numbered).collect();
            for attribute in attributes.iter().rev().filter(|_| index > 0) {
                let range = attribute.range();
                tag.replace_range(range.start - start..range.end - start, "");
            }
            tag
        };
        let mut xml = String::new();
        for (index, slice) in slices.iter().enumerate() {
            xml.push_str(&tag(index));
            if let Some(pr) = pr {
                if index + 1 < slices.len() {
                    xml.push_str(&self.front_properties(pr)?);
                } else {
                    xml.push_str(self.raw(pr.range()));
                }
            }
            xml.push_str(&slice.head);
            xml.push_str(&slice.open);
            let mut at = slice.bytes.start;
            let gone = gone.iter().map(|range| (range.clone(), ""));
            let texts = slice.texts.iter();
            let mut changes: Vec<_> = gone
                .chain(texts.map(|(range, text)| (range.clone(), text.as_str())))
                .collect();
            changes.sort_by_key(|(range, _)| range.start);
            for (range, text) in changes {
                if slice.bytes.start <= range.start && range.end <= slice.bytes.end {
                    xml.push_str(self.raw(at..range.start));
                    xml.push_str(text);
                    at = range.end;
                }
            }
            xml.push_str(self.raw(at..slice.bytes.end));
            xml.push_str(&slice.close);
            xml.push_str(&slice.tail);
            xml.push_str(self.raw(last.range().end..self.p.range().end));
        }
        Some(xml)
    }

    /// The text element of a run with the text before or behind a byte.
    fn part_of(&self, segment: &Segment<'a, 'i>, at: usize, behind: bool) -> Option<String> {
        let len = segment.bytes.len();
        self.text_of(segment, if behind { at..len } else { 0..at })
    }

    fn text_of(&self, segment: &Segment<'a, 'i>, bytes: Range<usize>) -> Option<String> {
        let node = segment.node;
        if !self.is(node, &["t"]) {
            return None;
        }
        let all: String = node.children().filter_map(|n| n.text()).collect();
        let all = if super::preserves_space(node).ok()? {
            all.as_str()
        } else {
            all.trim_matches(super::xml_space)
        };
        let text = xml::escape(all.get(bytes)?).ok()?;
        let start = node.range().start;
        let mut tag = self
            .raw(start..node.first_child()?.range().start)
            .to_owned();
        let space = node.attribute_node(("http://www.w3.org/XML/1998/namespace", "space"));
        match space {
            Some(space) => {
                let value = space.range_value();
                tag.replace_range(value.start - start..value.end - start, "preserve");
            }
            None => tag.insert_str(tag.len() - 1, r#" xml:space="preserve""#),
        }
        let end = self.raw(node.last_child()?.range().end..node.range().end);
        Some([tag.as_str(), &*text, end].concat())
    }

    /// Everything of the properties that does not belong to the end of the paragraph.
    fn front_properties(&self, pr: Node<'a, 'i>) -> Option<String> {
        let mut edits = Edits::default();
        for node in pr.children() {
            if self.is(node, &["sectPr", "pPrChange"]) {
                edits.replace(node.range(), String::new());
            } else if self.is(node, &["rPr"]) {
                let marks = ["ins", "del", "moveFrom", "moveTo", "rPrChange"];
                for mark in node.children().filter(|n| self.is(*n, &marks)) {
                    edits.replace(mark.range(), String::new());
                }
            }
        }
        edits.apply_node(pr).ok()
    }

    /// Puts both edges of each bookmark and comment into one part: into the one where its text starts.
    /// Returns what has to go from its old place.
    fn carry(
        &self,
        cuts: &[(usize, bool)],
        texts: &[usize],
        slices: &mut [Slice],
    ) -> Option<Vec<Range<usize>>> {
        let part = |at: usize| cuts.partition_point(|(cut, _)| *cut <= at);
        let mut gone = BTreeSet::new();
        let kinds = [
            ("bookmarkStart", "bookmarkEnd"),
            ("commentRangeStart", "commentRangeEnd"),
        ];
        for (start, end) in kinds {
            for from in self.p.descendants().filter(|n| self.is(*n, &[start])) {
                let id = from.attribute((self.w, "id"))?;
                let same = |n: &Node<'_, '_>| n.attribute((self.w, "id")) == Some(id);
                let mut all = self.p.descendants();
                let Some(to) = all.find(|n| self.is(*n, &[end]) && same(n)) else {
                    continue;
                };
                let (mut first, last) = (part(from.range().start), part(to.range().start));
                let opened = first;
                let text = |index: usize| {
                    let at = from.range().start;
                    let mut texts = texts.iter();
                    cuts.get(index).is_some_and(|&(cut, whole)| {
                        texts.any(|&text| at < text && (text < cut || text == cut && !whole))
                    })
                };
                while first < last && !text(first) {
                    first += 1;
                }
                if first != opened {
                    let range = from.range();
                    slices
                        .get_mut(first)?
                        .head
                        .push_str(self.raw(range.clone()));
                    gone.insert((range.start, range.end));
                }
                let mut behind = vec![to];
                if start.starts_with("comment") {
                    let holds = |run: &Node<'a, 'i>| {
                        let mut all = run.children();
                        all.any(|n| self.is(n, &["commentReference"]) && same(&n))
                    };
                    let mut runs = self.p.descendants().filter(|n| self.is(*n, &["r"]));
                    behind.extend(runs.find(holds));
                }
                for node in behind {
                    if part(node.range().start) == first {
                        continue;
                    }
                    let alone = node
                        .children()
                        .all(|n| whitespace(n) || self.is(n, &["rPr", "commentReference"]));
                    if !alone {
                        return None;
                    }
                    let range = node.range();
                    slices
                        .get_mut(first)?
                        .tail
                        .push_str(self.raw(range.clone()));
                    gone.insert((range.start, range.end));
                }
            }
        }
        Some(gone.into_iter().map(|(start, end)| start..end).collect())
    }
}

#[cfg(test)]
mod tests;
