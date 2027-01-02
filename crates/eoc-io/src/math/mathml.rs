//! ODF 1.2 Part 1 §14.5 and ODF 1.3/1.4 Part 3 §14.6, MathML 2.0 §§2.4, 3, 5.
use eoc_model::{Equation, MathOperator, MathStyle, ModelError};
use roxmltree::Node;

use crate::xml::{escape, parse};
use crate::{Error, Result};

#[cfg(test)]
mod tests;

pub(crate) const MATH: &str = "http://www.w3.org/1998/Math/MathML";
const XML_LIMIT: usize = 8 * 1024 * 1024;
const MAX_DEPTH: usize = 64;
const MAX_ELEMENTS: usize = 3 * 65_536 + 1;

fn validate(eq: &Equation, invalid: Error) -> Result<()> {
    eq.validate().map_err(|err| match err {
        ModelError::ResourceLimit => Error::Limit,
        ModelError::InvalidEquation => invalid,
        other => Error::Model(other),
    })
}

/// Read a standalone MathML expression or the content.xml of an ODF formula object.
pub fn read_mathml(xml: &str) -> Result<Equation> {
    if xml.len() > XML_LIMIT {
        return Err(Error::Limit);
    }
    let tree = parse(xml)?;
    if tree.root().children().any(|n| n.is_pi()) {
        return Err(Error::Unsupported);
    }
    read_mathml_node(tree.root_element())
}

pub(crate) fn read_mathml_node(root: Node<'_, '_>) -> Result<Equation> {
    if root.range().len() > XML_LIMIT {
        return Err(Error::Limit);
    }
    if !root.has_tag_name((MATH, "math")) {
        return Err(Error::Unsupported);
    }
    let mut remaining = MAX_ELEMENTS;
    for node in root.descendants() {
        if node.is_pi() {
            return Err(Error::Unsupported);
        }
        if node.is_element() {
            remaining = remaining.checked_sub(1).ok_or(Error::Limit)?;
            if node.tag_name().namespace() != Some(MATH) {
                return Err(Error::Unsupported);
            }
        }
    }
    attributes(root, |key, value| {
        matches!((key, value), ("display", "inline" | "block"))
    })?;
    let children = elements(root)?;
    if children.is_empty() {
        return Err(Error::Unsupported);
    }
    let result = expression(children)?;
    validate(&result, Error::Unsupported)?;
    Ok(result)
}

fn attributes(node: Node<'_, '_>, allowed: impl Fn(&str, &str) -> bool) -> Result<()> {
    for attr in node.attributes() {
        if attr.namespace().is_some() || !allowed(attr.name(), attr.value()) {
            return Err(Error::Unsupported);
        }
    }
    Ok(())
}

fn plain(node: Node<'_, '_>) -> Result<()> {
    attributes(node, |_, _| false)
}

fn space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

fn elements<'a, 'i>(node: Node<'a, 'i>) -> Result<Vec<Node<'a, 'i>>> {
    let mut result = Vec::new();
    for child in node.children() {
        if child.is_element() {
            result.try_reserve(1).map_err(|_| Error::Limit)?;
            result.push(child);
        } else if child.is_text() && !child.text().unwrap_or_default().chars().all(space) {
            return Err(Error::Unsupported);
        }
    }
    Ok(result)
}

// MathML 2.0 §2.4.6 collapses XML whitespace only, preserving nonbreaking spaces.
fn collapse(chars: impl Iterator<Item = char>) -> String {
    let mut text = String::new();
    let mut pending = false;
    for c in chars {
        if space(c) {
            pending = !text.is_empty();
        } else {
            if pending {
                text.push(' ');
                pending = false;
            }
            text.push(c);
        }
    }
    text
}

fn token(node: Node<'_, '_>) -> Result<String> {
    if node.first_element_child().is_some() {
        return Err(Error::Unsupported);
    }
    Ok(collapse(
        node.children()
            .filter(Node::is_text)
            .filter_map(|n| n.text())
            .flat_map(str::chars),
    ))
}

fn atom(node: Node<'_, '_>) -> Result<Equation> {
    let text = token(node)?;
    let name = node.tag_name().name();
    let single = text.chars().count() == 1;
    attributes(node, |key, value| match (name, key, value) {
        ("mi", "mathvariant", "italic" | "normal" | "bold" | "bold-italic") => true,
        ("mn" | "mtext", "mathvariant", "normal") => true,
        ("mo", "stretchy" | "fence" | "largeop", "false") => true,
        ("mo", "separator", "true") => matches!(text.as_str(), "," | ";" | "،"),
        _ => false,
    })?;
    // MathML 2.0 §3.2.3 sets names of more than one letter upright.
    let style = match node.attribute("mathvariant").filter(|_| name == "mi") {
        Some("italic") => None,
        Some("bold") => Some(MathStyle::Bold),
        Some("bold-italic") => Some(MathStyle::BoldItalic),
        Some(_) => Some(MathStyle::Upright),
        None if name == "mi" && !single => Some(MathStyle::Upright),
        None => None,
    };
    Ok(match style {
        Some(style) => Equation::Styled { style, text },
        None => Equation::Atom(text),
    })
}

// Use an explicit stack so the XML depth limit holds on small worker stacks in debug builds.
enum Task<'a, 'i> {
    Element(Node<'a, 'i>, usize),
    Row(Vec<Node<'a, 'i>>, usize, bool),
    Separator(char),
    Finish(Join),
}

enum Join {
    Row(usize),
    Fraction,
    Radical(bool),
    Subscript,
    Power,
    Scripts,
    Matrix(usize, usize),
    Nary(MathOperator, bool, bool),
    Delimiter(String, String),
    Annotation(String),
}

fn take(values: &mut Vec<Equation>, count: usize) -> Result<Vec<Equation>> {
    let at = values.len().checked_sub(count).ok_or(Error::Unsupported)?;
    Ok(values.split_off(at))
}

fn pop(values: &mut Vec<Equation>) -> Result<Box<Equation>> {
    values.pop().map(Box::new).ok_or(Error::Unsupported)
}

impl Join {
    fn finish(self, values: &mut Vec<Equation>) -> Result<Equation> {
        Ok(match self {
            Self::Row(count) => Equation::Row(take(values, count)?),
            Self::Fraction => Equation::Fraction {
                denominator: pop(values)?,
                numerator: pop(values)?,
            },
            Self::Radical(index) => Equation::Radical {
                degree: index.then(|| pop(values)).transpose()?,
                radicand: pop(values)?,
            },
            Self::Subscript => Equation::Subscript {
                subscript: pop(values)?,
                base: pop(values)?,
            },
            Self::Power => Equation::Power {
                exponent: pop(values)?,
                base: pop(values)?,
            },
            Self::Scripts => Equation::Scripts {
                superscript: pop(values)?,
                subscript: pop(values)?,
                base: pop(values)?,
            },
            Self::Matrix(height, width) => {
                let mut cells = take(values, height * width)?.into_iter();
                let rows = (0..height)
                    .map(|_| cells.by_ref().take(width).collect())
                    .collect();
                Equation::Matrix(rows)
            }
            Self::Nary(operator, lower, upper) => Equation::Nary {
                operator,
                body: pop(values)?,
                upper: upper.then(|| pop(values)).transpose()?,
                lower: lower.then(|| pop(values)).transpose()?,
            },
            Self::Delimiter(open, close) => Equation::Delimiter {
                open,
                close,
                body: pop(values)?,
            },
            Self::Annotation(text) => {
                let eq = values.pop().ok_or(Error::Unsupported)?;
                validate(&eq, Error::Unsupported)?;
                let mut check = StarMath(&text);
                if !check.matches(&eq) || !check.0.trim_matches(space).is_empty() {
                    return Err(Error::Unsupported);
                }
                eq
            }
        })
    }
}

fn expression(children: Vec<Node<'_, '_>>) -> Result<Equation> {
    let mut tasks = vec![Task::Row(children, 1, false)];
    let mut values = Vec::new();
    while let Some(task) = tasks.pop() {
        let start = tasks.len();
        match task {
            Task::Element(_, depth) | Task::Row(_, depth, _) if depth > MAX_DEPTH => {
                return Err(Error::Limit);
            }
            Task::Element(node, depth) => match node.tag_name().name() {
                "mi" | "mo" | "mn" | "mtext" => values.push(atom(node)?),
                "mfenced" => fenced(node, depth, &mut tasks)?,
                "mtable" => matrix(node, depth, &mut tasks)?,
                "semantics" => semantics(node, depth, &mut tasks)?,
                _ => group(node, depth, &mut tasks)?,
            },
            Task::Row(terms, depth, explicit) => row(&terms, depth, explicit, &mut tasks)?,
            Task::Separator(c) => values.push(Equation::Atom(c.to_string())),
            Task::Finish(join) => {
                let value = join.finish(&mut values)?;
                values.push(value);
            }
        }
        // Schedule children in document order, followed by their parent.
        tasks[start..].reverse();
    }
    if values.len() != 1 {
        return Err(Error::Unsupported);
    }
    values.pop().ok_or(Error::Unsupported)
}

fn group<'a, 'i>(node: Node<'a, 'i>, depth: usize, tasks: &mut Vec<Task<'a, 'i>>) -> Result<()> {
    let name = node.tag_name().name();
    match name {
        "mstyle" => attributes(node, |key, value| {
            matches!((key, value), ("displaystyle", "true" | "false"))
        })?,
        "mfrac" => attributes(node, |key, value| {
            matches!(
                (key, value),
                ("linethickness", "medium")
                    | ("numalign" | "denomalign", "center")
                    | ("bevelled", "false")
            )
        })?,
        "mrow" | "msqrt" | "mroot" | "msub" | "msup" | "msubsup" => plain(node)?,
        _ => return Err(Error::Unsupported),
    }
    let children = elements(node)?;
    let join = match (name, children.len()) {
        ("mrow" | "mstyle" | "msqrt", _) => {
            let explicit = name == "mrow";
            tasks.push(Task::Row(
                children,
                depth + usize::from(!explicit),
                explicit,
            ));
            if name == "msqrt" {
                tasks.push(Task::Finish(Join::Radical(false)));
            }
            return Ok(());
        }
        ("mfrac", 2) => Join::Fraction,
        ("mroot", 2) => Join::Radical(true),
        ("msub", 2) => Join::Subscript,
        ("msup", 2) => Join::Power,
        ("msubsup", 3) => Join::Scripts,
        _ => return Err(Error::Unsupported),
    };
    tasks.extend(
        children
            .into_iter()
            .map(|node| Task::Element(node, depth + 1)),
    );
    tasks.push(Task::Finish(join));
    Ok(())
}

fn matrix<'a, 'i>(node: Node<'a, 'i>, depth: usize, tasks: &mut Vec<Task<'a, 'i>>) -> Result<()> {
    let centered = |key: &str, value: &str| {
        key == "columnalign"
            && !value.trim_ascii().is_empty()
            && value.split_ascii_whitespace().all(|v| v == "center")
    };
    attributes(node, centered)?;
    let mut width = 0;
    let rows = elements(node)?;
    for &tr in &rows {
        if !tr.has_tag_name((MATH, "mtr")) {
            return Err(Error::Unsupported);
        }
        attributes(tr, centered)?;
        let cells = elements(tr)?;
        if cells.is_empty() || (width != 0 && width != cells.len()) {
            return Err(Error::Unsupported);
        }
        width = cells.len();
        for td in cells {
            if !td.has_tag_name((MATH, "mtd")) {
                return Err(Error::Unsupported);
            }
            attributes(td, |key, value| {
                centered(key, value) || matches!((key, value), ("columnspan" | "rowspan", "1"))
            })?;
            tasks.push(Task::Row(elements(td)?, depth + 1, false));
        }
    }
    tasks.push(Task::Finish(Join::Matrix(rows.len(), width)));
    Ok(())
}

fn fenced<'a, 'i>(node: Node<'a, 'i>, depth: usize, tasks: &mut Vec<Task<'a, 'i>>) -> Result<()> {
    attributes(node, |key, _| {
        matches!(key, "open" | "close" | "separators")
    })?;
    let open = collapse(node.attribute("open").unwrap_or("(").chars());
    let close = collapse(node.attribute("close").unwrap_or(")").chars());
    let terms = elements(node)?;
    if let [only] = terms.as_slice() {
        tasks.push(Task::Element(*only, depth + 1));
    } else {
        let mut separators = node
            .attribute("separators")
            .unwrap_or(",")
            .chars()
            .filter(|&c| !space(c));
        let mut last = None;
        let start = tasks.len();
        for (index, term) in terms.into_iter().enumerate() {
            if index > 0 {
                last = separators.next().or(last);
                if let Some(separator) = last {
                    if !matches!(separator, ',' | ';' | '،') {
                        return Err(Error::Unsupported);
                    }
                    tasks.push(Task::Separator(separator));
                }
            }
            tasks.push(Task::Element(term, depth + 2));
        }
        tasks.push(Task::Finish(Join::Row(tasks.len() - start)));
    }
    tasks.push(Task::Finish(Join::Delimiter(open, close)));
    Ok(())
}

fn paired(terms: &[Node<'_, '_>]) -> Result<Option<(String, String)>> {
    let [left, inner @ .., right] = terms else {
        return Ok(None);
    };
    if [left, right].iter().any(|node| {
        !node.has_tag_name((MATH, "mo"))
            || node.attribute("fence") == Some("false")
            || node.attribute("stretchy") == Some("false")
    }) {
        return Ok(None);
    }
    let open = token(*left)?;
    let close = token(*right)?;
    let explicit =
        left.attribute("fence") == Some("true") && right.attribute("fence") == Some("true");
    if !explicit
        && !matches!(
            (open.as_str(), close.as_str()),
            ("(", ")")
                | ("[", "]")
                | ("{", "}")
                | ("|", "|")
                | ("‖", "‖")
                | ("⟨", "⟩")
                | ("⌈", "⌉")
                | ("⌊", "⌋")
        )
    {
        return Ok(None);
    }
    // Only group a pair that encloses the whole row, never the outside of (a)+(b).
    let mut nested = 0usize;
    for node in inner.iter().filter(|n| n.has_tag_name((MATH, "mo"))) {
        let value = token(*node)?;
        if value == close {
            let Some(level) = nested.checked_sub(1) else {
                return Ok(None);
            };
            nested = level;
        } else if value == open {
            nested += 1;
        }
    }
    if nested != 0 {
        return Ok(None);
    }
    for (node, form) in [(left, "prefix"), (right, "postfix")] {
        attributes(*node, |key, value| {
            matches!((key, value), ("fence" | "stretchy", "true"))
                || (key == "form" && value == form)
        })?;
    }
    Ok(Some((open, close)))
}

struct Operator<'a, 'i> {
    operator: MathOperator,
    lower: Option<Node<'a, 'i>>,
    upper: Option<Node<'a, 'i>>,
    end: usize,
}

fn nary<'a, 'i>(terms: &[Node<'a, 'i>]) -> Result<Option<Operator<'a, 'i>>> {
    let [head, _, ..] = terms else {
        return Ok(None);
    };
    let name = head.tag_name().name();
    let symbol = match name {
        "mo" => *head,
        "msub" | "msup" | "msubsup" | "munder" | "mover" | "munderover" => {
            let Some(node) = head
                .first_element_child()
                .filter(|n| n.has_tag_name((MATH, "mo")))
            else {
                return Ok(None);
            };
            node
        }
        _ => return Ok(None),
    };
    if symbol.attribute("largeop") == Some("false") {
        return Ok(None);
    }
    let operator = match token(symbol)?.as_str() {
        "∫" => MathOperator::Integral,
        "∑" => MathOperator::Sum,
        _ => return Ok(None),
    };
    attributes(symbol, |key, value| {
        matches!(
            (key, value),
            ("largeop", "true")
                | ("form", "prefix")
                | ("stretchy" | "movablelimits", "true" | "false")
        )
    })?;
    let (lower, upper) = if name == "mo" {
        (None, None)
    } else {
        attributes(*head, |key, value| {
            value == "false"
                && matches!(
                    (name, key),
                    ("mover" | "munderover", "accent") | ("munder" | "munderover", "accentunder")
                )
        })?;
        match (name, elements(*head)?.as_slice()) {
            ("msub" | "munder", [_, sub]) => (Some(*sub), None),
            ("msup" | "mover", [_, sup]) => (None, Some(*sup)),
            ("msubsup" | "munderover", [_, sub, sup]) => (Some(*sub), Some(*sup)),
            _ => return Err(Error::Unsupported),
        }
    };
    // A following operator belongs to the outer row. Keep adjacent factors such as x d x together.
    let mut end = 2;
    while let Some(term) = terms.get(end)
        && matches!(term.tag_name().name(), "mi" | "mn" | "mtext")
    {
        end += 1;
    }
    Ok(Some(Operator {
        operator,
        lower,
        upper,
        end,
    }))
}

fn row<'a, 'i>(
    terms: &[Node<'a, 'i>],
    depth: usize,
    explicit: bool,
    tasks: &mut Vec<Task<'a, 'i>>,
) -> Result<()> {
    if !explicit && let [only] = terms {
        tasks.push(Task::Element(*only, depth));
        return Ok(());
    }
    if let Some((open, close)) = paired(terms)? {
        tasks.push(Task::Row(
            terms[1..terms.len() - 1].to_vec(),
            depth + 1,
            false,
        ));
        tasks.push(Task::Finish(Join::Delimiter(open, close)));
        return Ok(());
    }
    let mut count = 0;
    let mut rest = terms;
    while let Some(&node) = rest.first() {
        if let Some(Operator {
            operator,
            lower,
            upper,
            end,
        }) = nary(rest)?
        {
            for bound in lower.into_iter().chain(upper) {
                tasks.push(Task::Element(bound, depth + 1));
            }
            tasks.push(Task::Row(rest[1..end].to_vec(), depth + 1, false));
            tasks.push(Task::Finish(Join::Nary(
                operator,
                lower.is_some(),
                upper.is_some(),
            )));
            if end == terms.len() {
                return Ok(());
            }
            rest = &rest[end..];
        } else {
            tasks.push(Task::Element(node, depth + 1));
            rest = &rest[1..];
        }
        count += 1;
    }
    tasks.push(Task::Finish(Join::Row(count)));
    Ok(())
}

fn semantics<'a, 'i>(
    node: Node<'a, 'i>,
    depth: usize,
    tasks: &mut Vec<Task<'a, 'i>>,
) -> Result<()> {
    plain(node)?;
    let children = elements(node)?;
    let [primary, rest @ ..] = children.as_slice() else {
        return Err(Error::Unsupported);
    };
    tasks.push(Task::Element(*primary, depth + 1));
    if rest.is_empty() {
        return Ok(());
    }
    let [annotation] = rest else {
        return Err(Error::Unsupported);
    };
    if !annotation.has_tag_name((MATH, "annotation"))
        || annotation.attributes().len() != 1
        || annotation.attribute("encoding") != Some("StarMath 5.0")
    {
        return Err(Error::Unsupported);
    }
    tasks.push(Task::Finish(Join::Annotation(token(*annotation)?)));
    Ok(())
}

// Check a redundant annotation against the primary tree, without interpreting arbitrary commands.
struct StarMath<'a>(&'a str);

impl StarMath<'_> {
    fn take(&mut self, expected: &str) -> bool {
        let Some(rest) = self.0.trim_start_matches(space).strip_prefix(expected) else {
            return false;
        };
        let word = |c: char| c.is_alphanumeric();
        if expected.ends_with(word) && rest.starts_with(word) {
            return false;
        }
        self.0 = rest;
        true
    }

    fn argument(&mut self, eq: &Equation) -> bool {
        if self.take("{") {
            self.matches(eq) && self.take("}")
        } else {
            matches!(eq, Equation::Atom(_)) && self.matches(eq)
        }
    }

    fn sequence(&mut self, terms: &[Equation]) -> bool {
        if terms.len().is_multiple_of(2) {
            return false;
        }
        for (index, item) in terms.iter().enumerate() {
            if index % 2 == 0 {
                if matches!(item, Equation::Row(_)) {
                    if !self.argument(item) {
                        return false;
                    }
                } else if !self.matches(item) {
                    return false;
                }
            } else {
                let Equation::Atom(op) = item else {
                    return false;
                };
                let literal = match op.as_str() {
                    "+" | "-" | "=" | "<" | ">" => op.as_str(),
                    "−" => "-",
                    "×" => "times",
                    "⋅" => "cdot",
                    _ => return false,
                };
                if !self.take(literal) {
                    return false;
                }
            }
        }
        true
    }

    fn matches(&mut self, eq: &Equation) -> bool {
        match eq {
            Equation::Styled { .. } => false,
            Equation::Atom(value) => {
                let variable = value.len() == 1 && value.as_bytes()[0].is_ascii_alphabetic();
                let number = !value.is_empty() && value.bytes().all(|c| c.is_ascii_digit());
                (variable || number) && self.take(value)
            }
            Equation::Row(items) => self.sequence(items),
            Equation::Fraction {
                numerator,
                denominator,
            } => self.argument(numerator) && self.take("over") && self.argument(denominator),
            Equation::Power { base, exponent } => {
                self.argument(base) && self.take("^") && self.argument(exponent)
            }
            Equation::Subscript { base, subscript } => {
                self.argument(base) && self.take("_") && self.argument(subscript)
            }
            Equation::Scripts {
                base,
                subscript,
                superscript,
            } => {
                self.argument(base)
                    && self.take("_")
                    && self.argument(subscript)
                    && self.take("^")
                    && self.argument(superscript)
            }
            Equation::Radical { degree, radicand } => {
                let command = match degree {
                    Some(index) => self.take("nroot") && self.argument(index),
                    None => self.take("sqrt"),
                };
                command && self.argument(radicand)
            }
            Equation::Delimiter { open, close, body } => {
                matches!((open.as_str(), close.as_str()), ("(", ")") | ("[", "]"))
                    && self.take("left")
                    && self.take(open)
                    && self.matches(body)
                    && self.take("right")
                    && self.take(close)
            }
            Equation::Nary {
                operator,
                lower,
                upper,
                body,
            } => {
                let op = match operator {
                    MathOperator::Integral => "int",
                    MathOperator::Sum => "sum",
                };
                self.take(op)
                    && lower
                        .as_ref()
                        .is_none_or(|l| self.take("from") && self.argument(l))
                    && upper
                        .as_ref()
                        .is_none_or(|u| self.take("to") && self.argument(u))
                    && self.argument(body)
            }
            Equation::Matrix(rows) => {
                self.take("matrix")
                    && self.take("{")
                    && rows.iter().enumerate().all(|(i, row)| {
                        (i == 0 || self.take("##"))
                            && row
                                .iter()
                                .enumerate()
                                .all(|(j, cell)| (j == 0 || self.take("#")) && self.matches(cell))
                    })
                    && self.take("}")
            }
        }
    }
}

fn escaped(value: &str) -> Result<String> {
    if value.len() > XML_LIMIT {
        return Err(Error::Limit);
    }
    if collapse(value.chars()) != value {
        return Err(Error::Unrepresentable);
    }
    escape(value)
}

fn token_kind(value: &str) -> &'static str {
    if value.is_empty() || value.contains(' ') {
        return "mtext";
    }
    let digits = |s: &str| !s.is_empty() && s.chars().all(char::is_numeric);
    if digits(value)
        || value
            .split_once('.')
            .is_some_and(|(a, b)| digits(a) && digits(b))
    {
        "mn"
    } else if value.chars().all(char::is_alphanumeric) {
        "mi"
    } else if value.chars().any(char::is_alphanumeric) {
        "mtext"
    } else {
        "mo"
    }
}

enum Emit<'a> {
    Expression(&'a Equation),
    Raw(&'static str),
    Open(&'static str),
    Close(&'static str),
}

impl<'a> Emit<'a> {
    fn limits(
        tasks: &mut Vec<Self>,
        operator: MathOperator,
        lower: Option<&'a Equation>,
        upper: Option<&'a Equation>,
    ) {
        let symbol = match operator {
            MathOperator::Sum => r#"<math:mo largeop="true">∑</math:mo>"#,
            MathOperator::Integral => r#"<math:mo largeop="true">∫</math:mo>"#,
        };
        let tag = match (operator, lower.is_some(), upper.is_some()) {
            (_, false, false) => return tasks.push(Self::Raw(symbol)),
            (MathOperator::Sum, true, true) => "munderover",
            (MathOperator::Sum, true, false) => "munder",
            (MathOperator::Sum, false, true) => "mover",
            (MathOperator::Integral, true, true) => "msubsup",
            (MathOperator::Integral, true, false) => "msub",
            (MathOperator::Integral, false, true) => "msup",
        };
        tasks.push(Self::Open(tag));
        tasks.push(Self::Raw(symbol));
        tasks.extend(lower.into_iter().chain(upper).map(Self::Expression));
        tasks.push(Self::Close(tag));
    }

    fn group<const N: usize>(
        tasks: &mut Vec<Self>,
        tag: &'static str,
        children: [&'a Equation; N],
    ) {
        tasks.push(Self::Open(tag));
        tasks.extend(children.into_iter().map(Self::Expression));
        tasks.push(Self::Close(tag));
    }

    fn schedule(tasks: &mut Vec<Self>, eq: &'a Equation, out: &mut Writer) -> Result<()> {
        match eq {
            Equation::Atom(value) => out.atom(value)?,
            Equation::Styled { style, text } => out.name(text, Some(*style))?,
            Equation::Row(items) => {
                tasks.push(Self::Open("mrow"));
                tasks.extend(items.iter().map(Self::Expression));
                tasks.push(Self::Close("mrow"));
            }
            Equation::Fraction {
                numerator,
                denominator,
            } => {
                Self::group(tasks, "mfrac", [numerator, denominator]);
            }
            Equation::Power { base, exponent } => Self::group(tasks, "msup", [base, exponent]),
            Equation::Radical {
                degree: None,
                radicand,
            } => Self::group(tasks, "msqrt", [radicand]),
            Equation::Radical {
                degree: Some(index),
                radicand,
            } => {
                Self::group(tasks, "mroot", [radicand, index]);
            }
            Equation::Subscript { base, subscript } => {
                Self::group(tasks, "msub", [base, subscript])
            }
            Equation::Scripts {
                base,
                subscript,
                superscript,
            } => {
                Self::group(tasks, "msubsup", [base, subscript, superscript]);
            }
            Equation::Matrix(rows) => {
                tasks.push(Self::Open("mtable"));
                for row in rows {
                    tasks.push(Self::Open("mtr"));
                    for cell in row {
                        Self::group(tasks, "mtd", [cell]);
                    }
                    tasks.push(Self::Close("mtr"));
                }
                tasks.push(Self::Close("mtable"));
            }
            Equation::Nary {
                operator,
                lower,
                upper,
                body,
            } => {
                tasks.push(Self::Open("mrow"));
                Self::limits(tasks, *operator, lower.as_deref(), upper.as_deref());
                tasks.push(Self::Expression(body));
                tasks.push(Self::Close("mrow"));
            }
            Equation::Delimiter { open, close, body } => {
                out.push(r#"<math:mfenced open=""#)?;
                out.push(&escaped(open)?)?;
                out.push(r#"" close=""#)?;
                out.push(&escaped(close)?)?;
                out.push(r#"" separators="">"#)?;
                tasks.push(Self::Expression(body));
                tasks.push(Self::Close("mfenced"));
            }
        }
        Ok(())
    }
}

struct Writer(String);

impl Writer {
    fn push(&mut self, text: &str) -> Result<()> {
        if text.len() > XML_LIMIT - self.0.len() {
            return Err(Error::Limit);
        }
        self.0.try_reserve(text.len()).map_err(|_| Error::Limit)?;
        self.0.push_str(text);
        Ok(())
    }

    fn group(&mut self, tag: &str, body: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        self.push("<math:")?;
        self.push(tag)?;
        self.push(">")?;
        body(self)?;
        self.push("</math:")?;
        self.push(tag)?;
        self.push(">")
    }

    fn atom(&mut self, value: &str) -> Result<()> {
        let text = escaped(value)?;
        // An ordinary glyph in a row must not absorb other terms as a delimiter or a summand.
        match value {
            "∑" | "∫" => self.push(r#"<math:mo largeop="false">"#)?,
            "(" | ")" | "[" | "]" | "{" | "}" | "|" | "‖" | "⟨" | "⟩" | "⌈" | "⌉" | "⌊" | "⌋" => {
                self.push(r#"<math:mo fence="false" stretchy="false">"#)?
            }
            _ => match token_kind(value) {
                "mi" => return self.name(value, None),
                kind => return self.group(kind, |w| w.push(&text)),
            },
        }
        self.push(&text)?;
        self.push("</math:mo>")
    }

    /// Letters with their style, which goes without saying for one slanted and several upright ones.
    fn name(&mut self, value: &str, style: Option<MathStyle>) -> Result<()> {
        let single = value.chars().count() == 1;
        let variant = match style {
            None if single => "",
            None => r#" mathvariant="italic""#,
            Some(MathStyle::Upright) if single => r#" mathvariant="normal""#,
            Some(MathStyle::Upright) => "",
            Some(MathStyle::Bold) => r#" mathvariant="bold""#,
            Some(MathStyle::BoldItalic) => r#" mathvariant="bold-italic""#,
        };
        let text = escaped(value)?;
        self.push("<math:mi")?;
        self.push(variant)?;
        self.push(">")?;
        self.push(&text)?;
        self.push("</math:mi>")
    }

    fn expression(&mut self, eq: &Equation) -> Result<()> {
        let mut tasks = vec![Emit::Expression(eq)];
        while let Some(task) = tasks.pop() {
            match task {
                Emit::Expression(value) => {
                    let start = tasks.len();
                    Emit::schedule(&mut tasks, value, self)?;
                    tasks[start..].reverse();
                }
                Emit::Raw(xml) => self.push(xml)?,
                Emit::Open(tag) => {
                    self.push("<math:")?;
                    self.push(tag)?;
                    self.push(">")?;
                }
                Emit::Close(tag) => {
                    self.push("</math:")?;
                    self.push(tag)?;
                    self.push(">")?;
                }
            }
        }
        Ok(())
    }
}

/// Encode the editable tree as MathML 2.0 for ODF 1.2, 1.3 and 1.4.
pub fn write_mathml(eq: &Equation) -> Result<String> {
    validate(eq, Error::Unrepresentable)?;
    let mut out = Writer(format!(r#"<math:math xmlns:math="{MATH}">"#));
    out.expression(eq)?;
    out.push("</math:math>")?;
    crate::xml::check_depth(&out.0)?;
    Ok(out.0)
}
