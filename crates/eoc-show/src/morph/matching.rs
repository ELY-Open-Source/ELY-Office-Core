use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{ObjectId, PictureData, VectorPath};
use unicode_segmentation::UnicodeSegmentation;

use super::{Issue, Reason};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    Shape,
    Picture,
    Connector,
    Group,
    Table,
    Chart,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Content {
    Plain,
    Rectangle,
    Ellipse,
    Path(VectorPath),
    Text(String),
    Picture(PictureData),
}

pub(super) struct Node {
    pub id: ObjectId,
    /// The object that this one was first copied from.
    pub origin: ObjectId,
    pub name: String,
    /// Enclosing groups by node index, outermost first.
    pub ancestors: Vec<usize>,
    pub kind: Kind,
    pub content: Content,
    pub drawn: bool,
}

impl Node {
    fn forced(&self) -> bool {
        self.name.starts_with("!!")
    }

    fn resembles(&self, other: &Self) -> bool {
        match (&self.content, &other.content) {
            (Content::Text(a), Content::Text(b)) => {
                let words: BTreeSet<_> = a.unicode_words().collect();
                a == b || b.unicode_words().any(|word| words.contains(word))
            }
            (a, b) => a == b,
        }
    }
}

struct Matcher<'a> {
    sides: [&'a [&'a Node]; 2],
    partner: [Vec<Option<usize>>; 2],
    /// Pair number of the enclosing forced group, or None when nothing may match by default.
    scope: [Vec<Option<usize>>; 2],
    pairs: Vec<(usize, usize)>,
}

impl<'a> Matcher<'a> {
    fn link(&mut self, a: usize, b: usize) {
        self.partner[0][a] = Some(b);
        self.partner[1][b] = Some(a);
        self.pairs.push((a, b));
    }

    fn forced(&mut self, issues: &mut Vec<Issue>) {
        let mut names = BTreeMap::<&str, [Vec<usize>; 2]>::new();
        for (side, nodes) in self.sides.into_iter().enumerate() {
            for (index, node) in nodes.iter().enumerate().filter(|(_, n)| n.forced()) {
                names.entry(node.name.as_str()).or_default()[side].push(index);
            }
        }
        for found in names.into_values() {
            let reason = match [found[0].as_slice(), found[1].as_slice()] {
                [&[a], &[b]] if self.sides[0][a].kind == self.sides[1][b].kind => {
                    if self.sides[0][a].drawn == self.sides[1][b].drawn {
                        self.link(a, b);
                        continue;
                    }
                    Reason::GroupEffect
                }
                [&[_], &[_]] => Reason::TypeMismatch,
                [&[_], &[]] | [&[], &[_]] => Reason::MissingTarget,
                _ => Reason::DuplicateName,
            };
            for (side, indices) in found.iter().enumerate() {
                issues.extend(indices.iter().map(|&i| Issue {
                    object: self.sides[side][i].id,
                    other: None,
                    reason,
                }));
            }
        }
    }

    fn scopes(&mut self) {
        for side in 0..2 {
            let nodes = self.sides[side];
            self.scope[side] = nodes
                .iter()
                .map(|node| {
                    if node.forced() {
                        return None;
                    }
                    let Some(&owner) = node.ancestors.iter().rev().find(|&&i| nodes[i].forced())
                    else {
                        return Some(0);
                    };
                    let other = self.partner[side][owner]?;
                    // The same number on both sides identifies the same pair of groups.
                    Some(1 + if side == 0 { owner } else { other })
                })
                .collect();
        }
    }

    /// Pairs objects whose key is unique within its scope and type on both slides.
    fn unique<K: Ord>(
        &mut self,
        key: impl Fn(&'a Node) -> Option<K>,
        accept: impl Fn(&Node, &Node) -> bool,
        mut ambiguous: impl FnMut(usize, usize),
    ) {
        let mut found = BTreeMap::<(usize, Kind, K), [Vec<usize>; 2]>::new();
        for side in 0..2 {
            for (index, &node) in self.sides[side].iter().enumerate() {
                if node.drawn
                    && self.partner[side][index].is_none()
                    && let Some(scope) = self.scope[side][index]
                    && let Some(value) = key(node)
                {
                    found.entry((scope, node.kind, value)).or_default()[side].push(index);
                }
            }
        }
        for indices in found.into_values() {
            if let [&[a], &[b]] = [indices[0].as_slice(), indices[1].as_slice()] {
                if accept(self.sides[0][a], self.sides[1][b]) {
                    self.link(a, b);
                }
            } else if indices.iter().all(|side| !side.is_empty()) {
                for (side, list) in indices.iter().enumerate() {
                    list.iter().for_each(|&i| ambiguous(side, i));
                }
            }
        }
    }
}

/// Explicit names first, then copies, then equal names with related content, then equal content.
pub(super) fn pair(from: &[&Node], to: &[&Node], issues: &mut Vec<Issue>) -> Vec<(usize, usize)> {
    let mut matcher = Matcher {
        sides: [from, to],
        partner: [vec![None; from.len()], vec![None; to.len()]],
        scope: Default::default(),
        pairs: Vec::new(),
    };
    matcher.forced(issues);
    matcher.scopes();
    let mut unclear = Vec::new();
    matcher.unique(
        |node| Some(node.origin),
        |_, _| true,
        |side, index| unclear.push((side, index)),
    );
    matcher.unique(
        |node| (!node.name.is_empty()).then_some(node.name.as_str()),
        Node::resembles,
        |_, _| {},
    );
    matcher.unique(
        |node| match &node.content {
            Content::Text(text) if !text.trim().is_empty() => Some(text.as_bytes()),
            Content::Picture(data) => Some(data.bytes()),
            _ => None,
        },
        |_, _| true,
        |_, _| {},
    );
    for (side, index) in unclear {
        if matcher.partner[side][index].is_none() {
            issues.push(Issue {
                object: matcher.sides[side][index].id,
                other: None,
                reason: Reason::AmbiguousCopy,
            });
        }
    }
    matcher.pairs
}
