//! Nodes of a document that an XPath expression selects.
use super::super::{EvalError, Result};
use super::path::{Axis, Expression, Operator, Start, Step, Test};
use roxmltree::{Document, NS_XML_URI, NodeType};
use std::sync::atomic::{AtomicBool, Ordering};

type Element<'a> = roxmltree::Node<'a, 'a>;

const SPACE: [char; 4] = [' ', '\t', '\r', '\n'];

/// An attribute or a namespace is known by its element and its place there.
#[derive(Clone, Copy)]
pub(super) enum Node<'a> {
    Tree(Element<'a>),
    Namespace(Element<'a>, usize),
    Attribute(Element<'a>, usize),
}

/// The namespaces of an element, where `xml` is always the first.
fn namespaces<'a>(element: Element<'a>) -> impl Iterator<Item = (&'a str, &'a str)> {
    let declared = element
        .namespaces()
        .map(|found| (found.name().unwrap_or(""), found.uri()))
        .filter(|(_, uri)| !uri.is_empty());
    std::iter::once(("xml", NS_XML_URI)).chain(declared)
}

/// White space between elements is no node, unless it is written as a reference or the document asks to
/// keep it. The text of an element still has it.
fn kept(node: Element<'_>) -> bool {
    let blank = |text: &str| text.trim_matches(SPACE).is_empty();
    !node.is_text()
        || !blank(node.text().unwrap_or(""))
        || !blank(&node.document().input_text()[node.range()])
        || preserves(node)
}

fn preserves(node: Element<'_>) -> bool {
    let asked = node
        .ancestors()
        .find_map(|parent| parent.attribute((NS_XML_URI, "space")));
    asked == Some("preserve")
}

/// The text of one node as a cell shows it: each part without the white space around it, and each CDATA
/// section as it is. The tree joins them, so their lengths come from the source.
fn trimmed(node: Element<'_>) -> String {
    const SECTION: &str = "<![CDATA[";
    let text = node.text().unwrap_or("");
    let mut rest = &node.document().input_text()[node.range().start..];
    if preserves(node) {
        return text.to_owned();
    }
    let mut chars = text.chars();
    let mut out = String::new();
    loop {
        let (part, section) = match rest.strip_prefix(SECTION) {
            Some(section) => (section.split_once("]]>").map_or("", |(part, _)| part), true),
            None => (&rest[..rest.find('<').unwrap_or(rest.len())], false),
        };
        if part.is_empty() && !section {
            return out;
        }
        rest = &rest[part.len() + if section { SECTION.len() + 3 } else { 0 }..];
        let (mut count, mut source) = (0, part.chars());
        while let Some(c) = source.next() {
            count += 1;
            if c == '&' && !section {
                source.find(|c| *c == ';');
            } else if c == '\r' && source.as_str().starts_with('\n') {
                source.next();
            }
        }
        let read: String = chars.by_ref().take(count).collect();
        out.push_str(if section {
            &read
        } else {
            read.trim_matches(SPACE)
        });
    }
}

fn texts<'a>(nodes: impl Iterator<Item = Element<'a>>) -> String {
    nodes
        .filter(roxmltree::Node::is_text)
        .filter_map(|node| node.text())
        .collect()
}

impl<'a> Node<'a> {
    fn key(self) -> (u32, u8, usize) {
        match self {
            Self::Tree(node) => (node.id().get(), 0, 0),
            Self::Namespace(node, index) => (node.id().get(), 1, index),
            Self::Attribute(node, index) => (node.id().get(), 2, index),
        }
    }

    fn element(self) -> Element<'a> {
        match self {
            Self::Tree(node) | Self::Namespace(node, _) | Self::Attribute(node, _) => node,
        }
    }

    fn text(self) -> String {
        match self {
            Self::Tree(node) => match node.node_type() {
                NodeType::Root | NodeType::Element => texts(node.descendants()),
                NodeType::PI => node
                    .pi()
                    .and_then(|found| found.value)
                    .unwrap_or("")
                    .to_owned(),
                NodeType::Comment | NodeType::Text => node.text().unwrap_or("").to_owned(),
            },
            Self::Namespace(node, index) => namespaces(node)
                .nth(index)
                .map_or_else(String::new, |(_, uri)| uri.to_owned()),
            Self::Attribute(node, index) => node
                .attributes()
                .nth(index)
                .map_or_else(String::new, |found| found.value().to_owned()),
        }
    }

    /// What a cell shows of the node. The text of inner elements does not belong to it.
    pub fn shown(self) -> String {
        match self {
            Self::Tree(node) if node.is_element() => node
                .children()
                .filter(Element::is_text)
                .map(trimmed)
                .collect(),
            Self::Tree(_) => String::new(),
            _ => self.text(),
        }
    }

    /// The namespace and the local name.
    fn name(self) -> (&'a str, &'a str) {
        match self {
            Self::Tree(node) => match node.pi() {
                Some(found) => ("", found.target),
                None => (
                    node.tag_name().namespace().unwrap_or(""),
                    node.tag_name().name(),
                ),
            },
            Self::Namespace(node, index) => {
                ("", namespaces(node).nth(index).map_or("", |(name, _)| name))
            }
            Self::Attribute(node, index) => node
                .attributes()
                .nth(index)
                .map_or(("", ""), |a| (a.namespace().unwrap_or(""), a.name())),
        }
    }

    fn written_name(self) -> String {
        let name = match self {
            Self::Tree(node) if node.is_element() => {
                let tag = &node.document().input_text()[node.range().start + 1..];
                let end = tag.find(|c| SPACE.contains(&c) || matches!(c, '/' | '>'));
                &tag[..end.unwrap_or(tag.len())]
            }
            Self::Attribute(node, index) => node.attributes().nth(index).map_or("", |found| {
                &node.document().input_text()[found.range_qname()]
            }),
            _ => self.name().1,
        };
        name.to_owned()
    }

    fn matches(self, axis: Axis, test: &Test) -> bool {
        let Test::Name { namespace, local } = test else {
            let Self::Tree(node) = self else {
                return matches!(test, Test::Any);
            };
            return match test {
                Test::Text => node.is_text(),
                Test::Comment => node.is_comment(),
                Test::Instruction(target) => node.pi().is_some_and(|found| {
                    target.as_ref().is_none_or(|target| target == found.target)
                }),
                _ => true,
            };
        };
        let principal = match self {
            Self::Tree(node) => {
                node.is_element() && !matches!(axis, Axis::Attribute | Axis::Namespace)
            }
            Self::Namespace(..) => axis == Axis::Namespace,
            Self::Attribute(..) => axis == Axis::Attribute,
        };
        let (found, name) = self.name();
        principal
            && namespace.as_ref().is_none_or(|wanted| wanted == found)
            && local.as_ref().is_none_or(|wanted| wanted == name)
    }
}

pub(super) enum Found<'a> {
    Nodes(Vec<Node<'a>>),
    Number(f64),
    Text(String),
    Boolean(bool),
}

fn number(text: &str) -> f64 {
    let text = text.trim_matches(SPACE);
    let (digits, sign) = match text.strip_prefix('-') {
        Some(digits) => (digits.trim_start_matches(SPACE), -1.0),
        None => (text, 1.0),
    };
    if digits.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        sign * digits.parse().unwrap_or(f64::NAN)
    } else {
        f64::NAN
    }
}

impl Found<'_> {
    fn number(&self) -> f64 {
        match self {
            Self::Number(number) => *number,
            Self::Boolean(value) => f64::from(u8::from(*value)),
            Self::Nodes(_) | Self::Text(_) => number(&self.text()),
        }
    }

    fn text(&self) -> String {
        match self {
            Self::Nodes(nodes) => nodes.first().map_or_else(String::new, |node| node.text()),
            Self::Number(number) if number.is_nan() => "NaN".into(),
            Self::Number(number) if number.is_infinite() => if *number > 0.0 {
                "Infinity"
            } else {
                "-Infinity"
            }
            .into(),
            Self::Number(number) if *number == 0.0 => "0".into(),
            Self::Number(number) => number.to_string(),
            Self::Text(text) => text.clone(),
            Self::Boolean(value) => value.to_string(),
        }
    }

    fn truth(&self) -> bool {
        match self {
            Self::Nodes(nodes) => !nodes.is_empty(),
            Self::Number(number) => *number != 0.0 && !number.is_nan(),
            Self::Text(text) => !text.is_empty(),
            Self::Boolean(value) => *value,
        }
    }

    /// The values that take part in a comparison, one for each node.
    fn compared(self, whole: bool) -> Vec<Self> {
        match self {
            Self::Nodes(nodes) if !whole => nodes
                .into_iter()
                .map(|node| Self::Text(node.text()))
                .collect(),
            Self::Nodes(nodes) => vec![Self::Boolean(!nodes.is_empty())],
            other => vec![other],
        }
    }
}

fn holds(operator: Operator, left: &Found<'_>, right: &Found<'_>) -> bool {
    let equal = || match (left, right) {
        (Found::Boolean(_), _) | (_, Found::Boolean(_)) => left.truth() == right.truth(),
        (Found::Number(_), _) | (_, Found::Number(_)) => left.number() == right.number(),
        _ => left.text() == right.text(),
    };
    match operator {
        Operator::Equal => equal(),
        Operator::Unequal => !equal(),
        Operator::Less => left.number() < right.number(),
        Operator::LessOrEqual => left.number() <= right.number(),
        Operator::Greater => left.number() > right.number(),
        _ => left.number() >= right.number(),
    }
}

/// Positions count UTF-16 units, as in Excel, although the length of a text counts characters. Excel finds
/// nothing from an infinite position on.
fn substring(text: &str, start: f64, length: Option<f64>) -> String {
    if start.is_infinite() {
        return String::new();
    }
    let start = round(start);
    let end = length.map_or(f64::INFINITY, |length| start + round(length));
    let units: Vec<u16> = text
        .encode_utf16()
        .zip(1_u32..)
        .filter(|(_, place)| f64::from(*place) >= start && f64::from(*place) < end)
        .map(|(unit, _)| unit)
        .collect();
    String::from_utf16_lossy(&units)
}

fn round(number: f64) -> f64 {
    (number + 0.5).floor()
}

fn in_order(nodes: &mut Vec<Node<'_>>) {
    nodes.sort_unstable_by_key(|node| node.key());
    nodes.dedup_by_key(|node| node.key());
}

#[derive(Clone, Copy)]
struct Context<'a> {
    node: Node<'a>,
    position: usize,
    size: usize,
}

/// How many nodes may still be visited, and a flag that ends the evaluation early.
pub(super) struct Room<'f> {
    pub left: usize,
    pub cancel: Option<&'f AtomicBool>,
}

pub(super) struct Selector<'a, 'c, 'f> {
    pub document: &'a Document<'a>,
    /// How many nodes the document has.
    pub size: usize,
    pub room: &'c mut Room<'f>,
}

impl<'a> Selector<'a, '_, '_> {
    fn charge(&mut self, visits: usize) -> Result<()> {
        const BATCH: usize = 1 << 14;
        let left = self.room.left.checked_sub(visits).ok_or(EvalError::Limit)?;
        let cancelled = || {
            self.room
                .cancel
                .is_some_and(|flag| flag.load(Ordering::Relaxed))
        };
        if left / BATCH != self.room.left / BATCH && cancelled() {
            return Err(EvalError::Limit);
        }
        self.room.left = left;
        Ok(())
    }

    pub fn select(&mut self, expression: &Expression) -> Result<Vec<Node<'a>>> {
        let node = Node::Tree(self.document.root());
        let context = Context {
            node,
            position: 1,
            size: 1,
        };
        self.nodes(expression, context)
    }

    fn nodes(&mut self, expression: &Expression, context: Context<'a>) -> Result<Vec<Node<'a>>> {
        Ok(match self.value(expression, context)? {
            Found::Nodes(nodes) => nodes,
            _ => Vec::new(),
        })
    }

    fn axis(&mut self, node: Node<'a>, axis: Axis) -> Result<Vec<Node<'a>>> {
        let element = node.element();
        let tree = match node {
            Node::Tree(node) => Some(node),
            _ => None,
        };
        let root = self.document.root();
        let found: Vec<Node<'a>> = match axis {
            Axis::Itself => vec![node],
            Axis::Parent => match tree {
                Some(node) => node.parent().map(Node::Tree).into_iter().collect(),
                None => vec![Node::Tree(element)],
            },
            Axis::Ancestor | Axis::AncestorOrSelf => {
                let above = element.ancestors().skip(usize::from(tree.is_some()));
                let itself = (axis == Axis::AncestorOrSelf).then_some(node);
                itself.into_iter().chain(above.map(Node::Tree)).collect()
            }
            Axis::Attribute => match tree {
                Some(node) => (0..node.attributes().len())
                    .map(|index| Node::Attribute(node, index))
                    .collect(),
                None => Vec::new(),
            },
            Axis::Namespace => match tree.filter(Element::is_element) {
                Some(node) => (0..namespaces(node).count())
                    .map(|index| Node::Namespace(node, index))
                    .collect(),
                None => Vec::new(),
            },
            Axis::Child => match tree {
                Some(node) => node.children().map(Node::Tree).collect(),
                None => Vec::new(),
            },
            Axis::Descendant | Axis::DescendantOrSelf => match tree {
                Some(node) => node
                    .descendants()
                    .skip(usize::from(axis == Axis::Descendant))
                    .map(Node::Tree)
                    .collect(),
                None if axis == Axis::DescendantOrSelf => vec![node],
                None => Vec::new(),
            },
            Axis::FollowingSibling => match tree {
                Some(node) => node.next_siblings().skip(1).map(Node::Tree).collect(),
                None => Vec::new(),
            },
            Axis::PrecedingSibling => match tree {
                Some(node) => node.prev_siblings().skip(1).map(Node::Tree).collect(),
                None => Vec::new(),
            },
            Axis::Following => {
                let last = match tree {
                    Some(node) => node.descendants().next_back().unwrap_or(node).id(),
                    None => element.id(),
                };
                let all = root
                    .descendants()
                    .filter(|other| other.id().get() > last.get());
                all.map(Node::Tree).collect()
            }
            Axis::Preceding => {
                let above: Vec<_> = element.ancestors().map(|parent| parent.id()).collect();
                let mut before: Vec<_> = root
                    .descendants()
                    .take_while(|other| other.id().get() < element.id().get())
                    .filter(|other| !above.contains(&other.id()))
                    .map(Node::Tree)
                    .collect();
                before.reverse();
                before
            }
        };
        let whole = matches!(axis, Axis::Following | Axis::Preceding);
        self.charge(if whole { self.size } else { found.len() + 1 })?;
        Ok(found)
    }

    fn step(&mut self, from: Vec<Node<'a>>, step: &Step) -> Result<Vec<Node<'a>>> {
        const ROOM: usize = 4096;
        let (mut found, mut room) = (Vec::new(), ROOM);
        for node in from {
            let mut nodes = self.axis(node, step.axis)?;
            nodes.retain(|node| {
                node.matches(step.axis, &step.test)
                    && !matches!(node, Node::Tree(node) if !kept(*node))
            });
            for predicate in &step.predicates {
                nodes = self.filtered(nodes, predicate)?;
            }
            found.append(&mut nodes);
            if found.len() > room {
                in_order(&mut found);
                room = ROOM + 2 * found.len();
            }
        }
        in_order(&mut found);
        Ok(found)
    }

    fn filtered(&mut self, nodes: Vec<Node<'a>>, predicate: &Expression) -> Result<Vec<Node<'a>>> {
        let size = nodes.len();
        let mut found = Vec::new();
        for (index, node) in nodes.into_iter().enumerate() {
            let position = index + 1;
            let context = Context {
                node,
                position,
                size,
            };
            let keeps = match self.value(predicate, context)? {
                Found::Number(number) => number == position as f64,
                other => other.truth(),
            };
            if keeps {
                found.push(node);
            }
        }
        Ok(found)
    }

    fn value(&mut self, expression: &Expression, context: Context<'a>) -> Result<Found<'a>> {
        self.charge(1)?;
        Ok(match expression {
            Expression::Number(number) => Found::Number(*number),
            Expression::Text(text) => Found::Text(text.clone()),
            Expression::Negative(value) => Found::Number(-self.operand(value, context)?.number()),
            Expression::Path(start, steps) => {
                let mut nodes = match start {
                    Start::Context => vec![context.node],
                    Start::Root => vec![Node::Tree(self.document.root())],
                    Start::Of(from, predicates) => {
                        let mut nodes = self.nodes(from, context)?;
                        for predicate in predicates {
                            nodes = self.filtered(nodes, predicate)?;
                        }
                        nodes
                    }
                };
                for step in steps {
                    nodes = self.step(nodes, step)?;
                }
                Found::Nodes(nodes)
            }
            Expression::Union(parts) => {
                let mut nodes = Vec::new();
                for part in parts {
                    nodes.append(&mut self.nodes(part, context)?);
                }
                in_order(&mut nodes);
                Found::Nodes(nodes)
            }
            Expression::Binary(operator, left, right) => {
                let left = self.operand(left, context)?;
                match operator {
                    Operator::And if !left.truth() => return Ok(Found::Boolean(false)),
                    Operator::Or if left.truth() => return Ok(Found::Boolean(true)),
                    _ => {}
                }
                let right = self.operand(right, context)?;
                match operator {
                    Operator::And | Operator::Or => Found::Boolean(right.truth()),
                    Operator::Add => Found::Number(left.number() + right.number()),
                    Operator::Subtract => Found::Number(left.number() - right.number()),
                    Operator::Multiply => Found::Number(left.number() * right.number()),
                    Operator::Divide => Found::Number(left.number() / right.number()),
                    Operator::Remainder => Found::Number(left.number() % right.number()),
                    _ => Found::Boolean(self.compare(*operator, left, right)?),
                }
            }
            Expression::Call(name, arguments) => self.call(name, arguments, context)?,
        })
    }

    /// A value whose text will be read. The work is the size of that text.
    fn operand(&mut self, expression: &Expression, context: Context<'a>) -> Result<Found<'a>> {
        let value = self.value(expression, context)?;
        if let Found::Nodes(nodes) = &value {
            let size: usize = nodes
                .iter()
                .map(|node| match node {
                    Node::Tree(node) => 1 + node.range().len() / 16,
                    _ => 1,
                })
                .sum();
            self.charge(size)?;
        }
        Ok(value)
    }

    fn compare(&mut self, operator: Operator, left: Found<'a>, right: Found<'a>) -> Result<bool> {
        let whole = matches!(left, Found::Boolean(_)) || matches!(right, Found::Boolean(_));
        let (left, right) = (left.compared(whole), right.compared(whole));
        self.charge(left.len().saturating_mul(right.len()))?;
        Ok(left
            .iter()
            .any(|left| right.iter().any(|right| holds(operator, left, right))))
    }

    fn call(
        &mut self,
        name: &str,
        arguments: &[Expression],
        context: Context<'a>,
    ) -> Result<Found<'a>> {
        let mut values = Vec::with_capacity(arguments.len());
        for argument in arguments {
            values.push(self.operand(argument, context)?);
        }
        let itself = || Found::Nodes(vec![context.node]);
        let first = values.first();
        // Without an argument, these functions read the context node.
        let text = |index: usize| match values.get(index) {
            Some(value) => value.text(),
            None => itself().text(),
        };
        let number = |index: usize| match values.get(index) {
            Some(value) => value.number(),
            None => itself().number(),
        };
        let node = || match first {
            Some(Found::Nodes(nodes)) => nodes.first().copied(),
            _ => Some(context.node),
        };
        Ok(match name {
            "boolean" => Found::Boolean(first.is_some_and(Found::truth)),
            "not" => Found::Boolean(!first.is_some_and(Found::truth)),
            "true" => Found::Boolean(true),
            "false" => Found::Boolean(false),
            "contains" => Found::Boolean(text(0).contains(&text(1))),
            "starts-with" => Found::Boolean(text(0).starts_with(&text(1))),
            "lang" => {
                let wanted = text(0);
                let found = context
                    .node
                    .element()
                    .ancestors()
                    .find_map(|parent| parent.attribute((NS_XML_URI, "lang")));
                Found::Boolean(found.is_some_and(|found| {
                    found.get(..wanted.len()).is_some_and(|start| {
                        start.eq_ignore_ascii_case(&wanted)
                            && matches!(found.as_bytes().get(wanted.len()), None | Some(b'-'))
                    })
                }))
            }
            "last" => Found::Number(context.size as f64),
            "position" => Found::Number(context.position as f64),
            "count" => match first {
                Some(Found::Nodes(nodes)) => Found::Number(nodes.len() as f64),
                _ => Found::Number(0.0),
            },
            "sum" => match first {
                Some(Found::Nodes(nodes)) => {
                    let numbers = nodes.iter().map(|node| self::number(&node.text()));
                    Found::Number(numbers.fold(0.0, |sum, number| sum + number))
                }
                _ => Found::Number(0.0),
            },
            "number" => Found::Number(number(0)),
            "floor" => Found::Number(number(0).floor()),
            "ceiling" => Found::Number(number(0).ceil()),
            "round" => Found::Number(round(number(0))),
            "string-length" => Found::Number(text(0).chars().count() as f64),
            // Only a document type declares identifiers, and Excel refuses such documents.
            "id" => Found::Nodes(Vec::new()),
            "local-name" => Found::Text(node().map_or("", |node| node.name().1).to_owned()),
            "name" => Found::Text(node().map_or_else(String::new, Node::written_name)),
            "namespace-uri" => Found::Text(node().map_or("", |node| node.name().0).to_owned()),
            "concat" => Found::Text(values.iter().map(Found::text).collect()),
            "normalize-space" => {
                let text = text(0);
                let words: Vec<_> = text.split(SPACE).filter(|word| !word.is_empty()).collect();
                Found::Text(words.join(" "))
            }
            "substring" => {
                let length = values.get(2).map(Found::number);
                Found::Text(substring(&text(0), number(1), length))
            }
            "substring-after" => Found::Text(
                text(0)
                    .split_once(&text(1))
                    .map_or("", |(_, after)| after)
                    .to_owned(),
            ),
            "substring-before" => Found::Text(
                text(0)
                    .split_once(&text(1))
                    .map_or("", |(before, _)| before)
                    .to_owned(),
            ),
            "translate" => {
                let (from, to) = (text(1), text(2));
                let to: Vec<char> = to.chars().collect();
                let changed = text(0)
                    .chars()
                    .filter_map(|c| match from.chars().position(|other| other == c) {
                        Some(place) => to.get(place).copied(),
                        None => Some(c),
                    })
                    .collect();
                Found::Text(changed)
            }
            _ => Found::Text(text(0)),
        })
    }
}
