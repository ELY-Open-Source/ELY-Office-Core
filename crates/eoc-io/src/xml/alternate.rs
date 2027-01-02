use roxmltree::Node;

use super::blocks::{self, Blocks, List};
use super::mce::MC;
use super::{Edits, children, escape, parse, selected};
use crate::{Conformance, Error, MAX_EXPANDED_BYTES, Result};

const SPACE: (&str, &str) = ("http://www.w3.org/XML/1998/namespace", "space");
const WRAPPER: (&str, &str) = (MC, "AlternateContent");
const MAX_DEPTH: usize = 64;

fn require(condition: bool) -> Result<()> {
    condition.then_some(()).ok_or(Error::Unrepresentable)
}

fn charge(budget: &mut usize, count: usize) -> Result<()> {
    *budget = budget.checked_sub(count).ok_or(Error::Limit)?;
    Ok(())
}

fn raw<'a>(node: Node<'a, '_>) -> &'a str {
    &node.document().input_text()[node.range()]
}

fn outer<'a, 'i>(root: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    let mut end = 0;
    root.descendants().filter(move |node| {
        if node.has_tag_name(WRAPPER) && node.range().start >= end {
            end = node.range().end;
            true
        } else {
            false
        }
    })
}

/// Alternatives around controls, embedded objects, slicers and timelines of a worksheet, and inside its
/// filters. Only one branch tells their place and state, and their own writer keeps it, so there is no
/// copy to follow.
fn controls(wrapper: Node<'_, '_>) -> bool {
    if !wrapper.has_tag_name(WRAPPER) {
        return false;
    }
    let classes = [Conformance::Transitional, Conformance::Strict];
    let holds = |name: &str, space: fn(Conformance) -> &'static str| {
        let named = |n: Node<'_, '_>| classes.iter().any(|c| n.has_tag_name((space(*c), name)));
        wrapper.descendants().any(named)
    };
    let sheet = |class: Conformance| class.sheet();
    let filled = wrapper
        .children()
        .filter(|branch| branch.children().any(|n| n.is_element()))
        .count();
    let column = |n: Node<'_, '_>| {
        let mut all = classes.iter();
        all.any(|c| n.has_tag_name((c.sheet(), "filterColumn")))
    };
    wrapper.ancestors().any(column)
        || holds("control", sheet)
        || holds("oleObject", sheet)
        || filled == 1 && holds("twoCellAnchor", crate::sheet::drawings::namespace)
        || crate::sheet::shows_slicer(wrapper)
}

fn check_anchor(mut old: Node<'_, '_>, mut new: Node<'_, '_>, budget: &mut usize) -> Result<()> {
    while let Some(parent) = old.parent_element() {
        let other = new.parent_element().ok_or(Error::Unrepresentable)?;
        let start = |node: Node<'_, '_>| {
            node.first_child()
                .map(|child| node.range().start..child.range().start)
                .ok_or(Error::Unrepresentable)
        };
        let header = start(parent)?;
        charge(budget, header.len())?;
        require(
            parent.document().input_text()[header] == other.document().input_text()[start(other)?],
        )?;
        // The parts of a worksheet have a fixed order, and paragraphs with a wrapper keep theirs. Others may come and go between them.
        let loose = [Conformance::Transitional, Conformance::Strict]
            .into_iter()
            .any(|c| {
                parent.has_tag_name((c.sheet(), "worksheet"))
                    || parent.has_tag_name((c.word(), "body"))
            });
        let mut index = |node: Node<'_, '_>| -> Result<usize> {
            let mut count = 0;
            for sibling in node.prev_siblings() {
                charge(budget, 1)?;
                let counts = if loose {
                    sibling.has_tag_name(WRAPPER)
                } else {
                    sibling.is_element()
                };
                count += usize::from(counts && !controls(sibling));
            }
            Ok(count)
        };
        require(index(old)? == index(new)?)?;
        old = parent;
        new = other;
    }
    require(new.parent_element().is_none())
}

fn text_leaf(node: Node<'_, '_>) -> bool {
    [Conformance::Transitional, Conformance::Strict]
        .into_iter()
        .any(|c| {
            node.has_tag_name((c.word(), "t"))
                || node.has_tag_name((c.drawing(), "t"))
                || node.has_tag_name((c.sheet(), "t"))
                || node.has_tag_name((c.sheet(), "v"))
        })
}

fn patch(
    edits: &mut Edits,
    target: Node<'_, '_>,
    source: Node<'_, '_>,
    budget: &mut usize,
) -> Result<()> {
    charge(budget, source.range().len())?;
    let value = source.text().unwrap_or_default();
    let preserve = source.attribute(SPACE) == Some("preserve")
        || (value.trim_ascii() != value
            && source.ancestors().find_map(|n| n.attribute(SPACE)) == Some("preserve"));
    if preserve && target.ancestors().find_map(|n| n.attribute(SPACE)) != Some("preserve") {
        if let Some(space) = target.attribute_node(SPACE) {
            require(space.value() == "default")?;
            edits.replace(space.range(), r#"xml:space="preserve""#.into());
        } else {
            let end = raw(target)
                .find(|c: char| c.is_ascii_whitespace() || matches!(c, '/' | '>'))
                .ok_or(Error::Unrepresentable)?;
            let at = target.range().start + end;
            edits.replace(at..at, r#" xml:space="preserve""#.into());
        }
    }
    edits.set_inner(target, escape(value)?)
}

type Path<'a, 'i> = Vec<(usize, Node<'a, 'i>)>;

fn project<'a, 'i>(node: Node<'a, 'i>, depth: usize, path: &mut Path<'a, 'i>) -> Result<()> {
    if depth > MAX_DEPTH {
        return Err(Error::Limit);
    }
    for child in children(node) {
        if child.is_element() {
            path.push((depth, child));
            if text_leaf(child) {
                require(child.children().all(|n| n.is_text()))?;
            } else {
                project(child, depth + 1, path)?;
            }
        } else if child.is_text() {
            require(child.text().is_none_or(|s| s.trim().is_empty()))?;
        }
    }
    Ok(())
}

fn active<'a, 'i>(wrapper: Node<'a, 'i>, budget: &mut usize) -> Result<Path<'a, 'i>> {
    for branch in wrapper.children().filter(Node::is_element) {
        charge(budget, wrapper.range().len())?;
        if selected(branch) {
            let mut path = Vec::new();
            project(branch, 0, &mut path)?;
            return Ok(path);
        }
    }
    Err(Error::Unrepresentable)
}

fn changed(old: Node<'_, '_>, new: Node<'_, '_>) -> bool {
    old.text().unwrap_or_default() != new.text().unwrap_or_default()
        || old.attribute(SPACE) != new.attribute(SPACE)
}

struct Mirror<'a, 'i> {
    before: Path<'a, 'i>,
    after: Path<'a, 'i>,
    cursor: usize,
}

impl Mirror<'_, '_> {
    fn replay(
        &self,
        wrapper: Node<'_, '_>,
        updated: Node<'_, '_>,
        budget: &mut usize,
    ) -> Result<()> {
        require(self.before.len() == self.after.len())?;
        let mut edits = Edits::default();
        for (&(depth, old), &(level, new)) in self.before.iter().zip(&self.after) {
            require(depth == level && old.tag_name() == new.tag_name())?;
            if text_leaf(old) && changed(old, new) {
                patch(&mut edits, old, new, budget)?;
            }
        }
        require(edits.apply_node(wrapper)? == raw(updated))
    }

    fn visit(
        &mut self,
        node: Node<'_, '_>,
        depth: usize,
        remaining: usize,
        edits: &mut Edits,
        budget: &mut usize,
    ) -> Result<()> {
        if remaining == 0 {
            return Err(Error::Limit);
        }
        if node.has_tag_name(WRAPPER) {
            let start = self.cursor;
            let mut end = None;
            let mut fallback = false;
            for branch in node.children() {
                if !branch.is_element() {
                    require(
                        !branch.is_text() || branch.text().is_none_or(|s| s.trim().is_empty()),
                    )?;
                    continue;
                }
                require(!fallback)?;
                fallback = branch.has_tag_name((MC, "Fallback"));
                if fallback {
                    require(end.is_some() && !branch.has_attribute("Requires"))?;
                } else {
                    require(
                        branch.has_tag_name((MC, "Choice")) && branch.has_attribute("Requires"),
                    )?;
                }
                self.cursor = start;
                self.visit(branch, depth, remaining - 1, edits, budget)?;
                require(end.is_none_or(|index| index == self.cursor))?;
                end = Some(self.cursor);
            }
            return require(end.is_some());
        }
        for child in node.children() {
            if child.has_tag_name(WRAPPER) {
                self.visit(child, depth, remaining - 1, edits, budget)?;
            } else if child.is_element() {
                let &(level, old) = self.before.get(self.cursor).ok_or(Error::Unrepresentable)?;
                let new = self.after[self.cursor].1;
                self.cursor += 1;
                require(level == depth && child.tag_name() == old.tag_name())?;
                for class in [Conformance::Strict, Conformance::Transitional] {
                    if child.has_tag_name((class.sheet(), "c")) {
                        require(
                            child.attribute("r") == old.attribute("r")
                                && child.attribute("t") == old.attribute("t"),
                        )?;
                    }
                    if child.has_tag_name((class.presentation(), "cNvPr")) {
                        require(child.attribute("id") == old.attribute("id"))?;
                    }
                    for key in [(class.word(), "id"), (class.rel(), "id")] {
                        require(child.attribute(key) == old.attribute(key))?;
                    }
                }
                if text_leaf(child) {
                    require(child.children().all(|n| n.is_text()))?;
                    if child != new {
                        require(
                            child.text().unwrap_or_default() == old.text().unwrap_or_default(),
                        )?;
                        charge(budget, new.range().len())?;
                        if changed(old, new) {
                            patch(edits, child, new, budget)?;
                        }
                    }
                } else {
                    self.visit(child, depth + 1, remaining - 1, edits, budget)?;
                }
            } else if child.is_text() {
                require(child.text().is_none_or(|s| s.trim().is_empty()))?;
            }
        }
        Ok(())
    }
}

pub(crate) fn sync(original: &str, updated: &str) -> Result<Option<String>> {
    if original == updated {
        return Ok(None);
    }
    let (old, new) = (
        Blocks::split(original, List::Rows)?,
        Blocks::split(updated, List::Rows)?,
    );
    if [&old, &new]
        .iter()
        .any(|part| part.is_split() && !part.items().contains("AlternateContent"))
    {
        // The rows hold no alternates. A list too short to split stays in its frame.
        let merged = sync_tree(&old.frame(), &new.frame())?;
        return match merged {
            Some(frame) if new.is_split() => blocks::join(&frame, new.items()).map(Some),
            merged => Ok(merged),
        };
    }
    sync_tree(original, updated)
}

fn sync_tree(original: &str, updated: &str) -> Result<Option<String>> {
    let before = parse(original)?;
    let after = parse(updated).map_err(|error| match error {
        Error::InvalidXml | Error::Unsupported => Error::Unrepresentable,
        other => other,
    })?;
    let mut edits = Edits::default();
    let mut budget = MAX_EXPANDED_BYTES;
    let mut wrappers = outer(after.root()).filter(|node| !controls(*node));
    let space = before.root_element().tag_name().namespace();
    let text = [Conformance::Transitional, Conformance::Strict]
        .iter()
        .any(|class| space == Some(class.word()));
    for old in outer(before.root()).filter(|node| !controls(*node)) {
        let new = wrappers.next().ok_or(Error::Unrepresentable)?;
        let same = raw(old) == raw(new);
        // In a text document the place of an unchanged box is compared when the file is read again.
        if !(same && text) {
            check_anchor(old, new, &mut budget)?;
        }
        if same {
            continue;
        }
        let mut mirror = Mirror {
            before: active(old, &mut budget)?,
            after: active(new, &mut budget)?,
            cursor: 0,
        };
        mirror.replay(old, new, &mut budget)?;
        mirror.visit(new, 0, MAX_DEPTH, &mut edits, &mut budget)?;
        require(mirror.cursor == mirror.before.len())?;
    }
    require(wrappers.next().is_none())?;
    if edits.0.is_empty() {
        return Ok(None);
    }
    edits.apply(updated).map(Some)
}

#[cfg(test)]
mod tests;
