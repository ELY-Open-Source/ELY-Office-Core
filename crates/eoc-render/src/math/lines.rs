//! Dividing an equation that is wider than its column, as Word 16 does.
use super::letters::Class;
use super::{MathLayout, Node};
use std::ops::Range;

/// An operator, or what stands between two of them, in the text of a node.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Token {
    pub class: Class,
    pub start: i64,
    pub end: i64,
    pub ascent: i64,
    pub descent: i64,
    /// Where its ink ends in that of the node.
    pub ink: usize,
}

/// The same for the whole equation, whose structures are never divided.
struct Piece {
    child: Option<usize>,
    token: Option<usize>,
    class: Class,
    start: i64,
    end: i64,
}

fn tokens(node: &Node, child: Option<usize>) -> impl Iterator<Item = Piece> {
    let left = child.map_or(0, |_| node.x);
    let all = node.tokens.iter().enumerate();
    all.map(move |(index, token)| Piece {
        child,
        token: Some(index),
        class: token.class,
        start: left + token.start,
        end: left + token.end,
    })
}

impl Node {
    fn cut(&self, range: Range<usize>) -> Node {
        let kept = &self.tokens[range.clone()];
        let left = kept.first().map_or(0, |token| token.start);
        let ink = match range.start {
            0 => 0,
            start => self.tokens[start - 1].ink,
        }..kept.last().map_or(0, |token| token.ink);
        let mut ink = self.ink[ink].to_vec();
        for mark in &mut ink {
            mark.x -= left as f64;
        }
        let ascent = kept.iter().map(|token| token.ascent).max().unwrap_or(0);
        Node {
            x: self.x + left,
            width: kept.last().map_or(0, |token| token.end) - left,
            ascent,
            descent: kept.iter().map(|token| token.descent).max().unwrap_or(0),
            head: ascent + self.head - self.ascent,
            ink,
            ..Node::default()
        }
    }
}

impl MathLayout {
    fn pieces(&self) -> Vec<Piece> {
        if !self.row {
            return tokens(&self.root, None).collect();
        }
        let mut pieces = Vec::new();
        for (index, child) in self.root.children.iter().enumerate() {
            if child.tokens.is_empty() {
                pieces.push(Piece {
                    child: Some(index),
                    token: None,
                    class: Class::Other,
                    start: child.x,
                    end: child.x + child.width,
                });
            } else {
                pieces.extend(tokens(child, Some(index)));
            }
        }
        pieces
    }

    /// The lines of an equation for a first line and for others. Each begins with an operator, with
    /// the last relation that fits before any other one. What stands before a relation has to be
    /// wider than `indent`. Nothing when it fits or cannot be divided.
    pub fn divided(&self, first: i64, others: i64, indent: i64) -> Vec<MathLayout> {
        let pieces = self.pieces();
        let mut lines = Vec::new();
        let mut start = 0;
        while start < pieces.len() {
            let room = if start == 0 { first } else { others };
            let width = |end: usize| pieces[end - 1].end - pieces[start].start;
            let is = |at: usize, class: Class| pieces[at].class == class;
            let signs = (start + 1..pieces.len())
                .filter(|&at| is(at, Class::Binary) || is(at, Class::Relation));
            let fitting = || signs.clone().take_while(|&at| width(at) <= room);
            let end = if width(pieces.len()) <= room {
                pieces.len()
            } else {
                fitting()
                    .filter(|&at| is(at, Class::Relation) && width(at) > indent)
                    .last()
                    .or_else(|| fitting().last())
                    .or_else(|| signs.clone().next())
                    .unwrap_or(pieces.len())
            };
            lines.push(start..end);
            start = end;
        }
        if lines.len() < 2 {
            return Vec::new();
        }
        let lines = lines.into_iter();
        lines.map(|line| self.part(&pieces[line])).collect()
    }

    /// The parts of an equation in a line of text, which ends behind an operator, with the room that
    /// follows each of them. Nothing when it has only one.
    pub fn segments(&self) -> Vec<(MathLayout, i64)> {
        let pieces = self.pieces();
        let sign = |at: usize| matches!(pieces[at].class, Class::Binary | Class::Relation);
        let mut ends: Vec<_> = (1..pieces.len()).filter(|&at| sign(at - 1)).collect();
        if ends.is_empty() {
            return Vec::new();
        }
        ends.push(pieces.len());
        let mut start = 0;
        let parts = ends.into_iter().map(|end| {
            let part = self.part(&pieces[start..end]);
            let next = pieces.get(end).map_or(0, |next| next.start);
            start = end;
            (part, (next - pieces[end - 1].end).max(0))
        });
        parts.collect()
    }

    /// The children keep their places, so that paths mean the same as in the whole equation.
    fn part(&self, pieces: &[Piece]) -> MathLayout {
        let left = pieces.first().map_or(0, |piece| piece.start);
        let right = pieces.last().map_or(0, |piece| piece.end);
        let of = |child: Option<usize>| {
            let mut all = pieces.iter().filter(|piece| piece.child == child);
            let first = all.next()?;
            Some((first.token, all.next_back().unwrap_or(first).token))
        };
        let cut = |node: &Node, child| match of(child) {
            Some((Some(from), Some(to))) => node.cut(from..to + 1),
            Some(_) => node.clone(),
            None => Node::default(),
        };
        let mut root = if self.row {
            let mut root = Node {
                head: self.root.head,
                ..Node::default()
            };
            for (index, child) in self.root.children.iter().enumerate() {
                let mut child = cut(child, Some(index));
                if child.width > 0 {
                    child.x -= left;
                }
                root.ascent = root.ascent.max(child.ascent - child.y);
                root.descent = root.descent.max(child.descent + child.y);
                root.children.push(child);
            }
            root
        } else {
            let mut root = cut(&self.root, None);
            root.x = 0;
            root
        };
        root.width = right - left;
        MathLayout {
            root,
            // The first line names them for all.
            issues: if left == 0 {
                self.issues.clone()
            } else {
                Vec::new()
            },
            size: self.size,
            row: self.row,
        }
    }
}
