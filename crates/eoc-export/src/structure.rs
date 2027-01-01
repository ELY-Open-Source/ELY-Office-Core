//! Logical content of the printed pages. PDF tags and text output read the same tree.
pub(crate) mod document;
mod equation;

use std::sync::Arc;

use eoc_model::{ListLevel, Marker, ModelError, NumberFormat};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeError {
    Cancelled,
    Limit,
    Model(ModelError),
}

impl From<ModelError> for TreeError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

pub(crate) type Result<T> = std::result::Result<T, TreeError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Node(pub usize);

/// Siblings are read in key order. Equal keys keep their insertion order.
pub(crate) type Key = (usize, usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    Document,
    Section,
    Paragraph,
    Heading(u8),
    List(&'static str),
    Item,
    Label,
    Body,
    Table,
    Row,
    Header,
    RowHeader,
    Cell,
    Note,
    Reference,
    Link,
    Figure,
    Formula,
}

#[derive(Debug)]
pub(crate) struct Element {
    pub role: Role,
    pub parent: Node,
    pub key: Key,
    pub language: Option<Arc<str>>,
    pub alt: Option<String>,
    /// Rows and columns covered by a table cell.
    pub spans: [u32; 2],
}

/// Parents always precede their children.
#[derive(Debug)]
pub(crate) struct Tree(Vec<Element>);

impl Tree {
    pub const ROOT: Node = Node(0);

    pub fn new() -> Self {
        Self(vec![Element {
            role: Role::Document,
            parent: Self::ROOT,
            key: (0, 0),
            language: None,
            alt: None,
            spans: [1, 1],
        }])
    }

    pub fn add(&mut self, parent: Node, role: Role, key: Key) -> Result<Node> {
        self.0.try_reserve(1).map_err(|_| TreeError::Limit)?;
        let node = Node(self.0.len());
        self.0.push(Element {
            role,
            parent,
            key,
            language: None,
            alt: None,
            spans: [1, 1],
        });
        Ok(node)
    }

    pub fn elements(&self) -> &[Element] {
        &self.0
    }

    pub fn get(&self, node: Node) -> &Element {
        &self.0[node.0]
    }

    pub fn get_mut(&mut self, node: Node) -> &mut Element {
        &mut self.0[node.0]
    }
}

/// BCP 47 tags only. Placeholders for unknown languages are not a declaration.
pub(crate) fn language(tag: &str) -> Option<Arc<str>> {
    let tag = tag.trim();
    let valid = tag.split('-').all(|part| {
        (1..=8).contains(&part.len()) && part.bytes().all(|c| c.is_ascii_alphanumeric())
    });
    let unknown = ["und", "zxx", "none", "x-none"]
        .iter()
        .any(|name| tag.eq_ignore_ascii_case(name));
    (valid && !unknown).then(|| tag.into())
}

/// ISO 32000-1 Table 347, ListNumbering.
pub(crate) fn numbering(level: &ListLevel) -> &'static str {
    match level.marker {
        Marker::Number(NumberFormat::Decimal) => "Decimal",
        Marker::Number(NumberFormat::UpperRoman) => "UpperRoman",
        Marker::Number(NumberFormat::LowerRoman) => "LowerRoman",
        Marker::Number(NumberFormat::UpperLetter) => "UpperAlpha",
        Marker::Number(NumberFormat::LowerLetter) => "LowerAlpha",
        // The other formats have no name in PDF. The label itself is in the text.
        Marker::Number(_) => "None",
        Marker::Bullet => match level.pattern.as_str() {
            "o" | "○" | "◦" => "Circle",
            "■" | "▪" | "□" | "\u{f0a7}" => "Square",
            _ => "Disc",
        },
    }
}
