use std::cell::RefCell;
use std::ops::Range;

use roxmltree::Node;

use crate::chart::ooxml::{namespace, order};
use crate::{Conformance, Error, Result};

const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

/// Markup of a chart part that has no place in the model and stays in the file.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Note {
    pub bytes: Range<usize>,
    /// Office draws something for it.
    pub visible: bool,
}

/// What the reader left out, the markup that stopped it and the axes in physical order.
#[derive(Default)]
pub(crate) struct Found {
    pub notes: Vec<Note>,
    pub refused: Option<Range<usize>>,
    pub ids: [Option<[u32; 2]>; 2],
    /// The style part asks for something that is not drawn.
    pub styled: bool,
}

#[derive(Default)]
pub(crate) struct Notes(RefCell<Found>);

impl Notes {
    /// A place that is drawn without some of its settings.
    pub fn add(&self, bytes: Range<usize>) {
        let note = Note {
            bytes,
            visible: true,
        };
        self.0.borrow_mut().notes.push(note);
    }

    /// The place of a refusal that named none of its own.
    pub fn refuse(&self, bytes: Range<usize>) {
        self.0.borrow_mut().refused.get_or_insert(bytes);
    }

    /// Places that are drawn without.
    pub fn visible(&self) -> Vec<Range<usize>> {
        let found = self.0.borrow();
        let notes = found.notes.iter().filter(|note| note.visible);
        notes.map(|note| note.bytes.clone()).collect()
    }

    /// Something is drawn in another way than the file asks for.
    pub fn partial(&self) -> bool {
        self.0.borrow().styled || !self.visible().is_empty()
    }

    pub fn into_inner(self) -> Found {
        self.0.into_inner()
    }
}

#[derive(Clone, Copy)]
pub(super) struct Scope<'n> {
    pub class: Conformance,
    notes: &'n Notes,
}

impl<'n> Scope<'n> {
    pub fn new(class: Conformance, notes: &'n Notes) -> Self {
        Self { class, notes }
    }

    pub fn note(self, node: Node<'_, '_>, visible: bool) {
        self.notes.0.borrow_mut().notes.push(Note {
            bytes: node.range(),
            visible,
        });
    }

    pub fn styled(self) {
        self.notes.0.borrow_mut().styled = true;
    }

    pub fn axes(self, ids: [Option<[u32; 2]>; 2]) {
        self.notes.0.borrow_mut().ids = ids;
    }

    /// The first refused place is the reason that the chart stays a preserved object.
    pub fn refuse(self, node: Node<'_, '_>) -> Error {
        self.notes
            .0
            .borrow_mut()
            .refused
            .get_or_insert(node.range());
        Error::Unsupported
    }

    pub fn support(self, node: Node<'_, '_>, condition: bool) -> Result<()> {
        if condition {
            Ok(())
        } else {
            Err(self.refuse(node))
        }
    }

    /// The children of a chart element. Attributes that no schema gives it are left in the file.
    pub fn chart<'a, 'i>(self, parent: Node<'a, 'i>) -> Fields<'n, 'a, 'i> {
        if parent.attributes().any(|a| a.namespace() != Some(MC)) {
            self.note(parent, true);
        }
        self.data(parent)
    }

    /// The children of a DrawingML element. The caller looks at the attributes.
    pub fn drawing<'a, 'i>(self, parent: Node<'a, 'i>) -> Fields<'n, 'a, 'i> {
        Fields {
            ns: self.class.drawing(),
            ..self.data(parent)
        }
    }

    /// The children of an element whose attributes the caller has checked.
    pub fn data<'a, 'i>(self, parent: Node<'a, 'i>) -> Fields<'n, 'a, 'i> {
        Fields {
            scope: self,
            ns: namespace(self.class),
            parent: parent.tag_name().name(),
            next: parent.first_element_child(),
        }
    }

    pub fn val<'a>(self, node: Node<'a, '_>, default: Option<&'a str>) -> Result<&'a str> {
        let others = node.attributes().len() - usize::from(node.has_attribute("val"));
        if others > 0 || node.first_element_child().is_some() {
            self.note(node, true);
        }
        node.attribute("val").or(default).ok_or(Error::InvalidXml)
    }

    pub fn text(self, node: Node<'_, '_>) -> Result<String> {
        self.support(node, node.first_element_child().is_none())?;
        Ok(content(node))
    }
}

pub(super) fn content(node: Node<'_, '_>) -> String {
    node.children()
        .filter(Node::is_text)
        .filter_map(|n| n.text())
        .collect()
}

pub(super) fn boolean(value: &str) -> Result<bool> {
    match value {
        "1" | "true" => Ok(true),
        "0" | "false" => Ok(false),
        _ => Err(Error::InvalidXml),
    }
}

/// Direct children in schema order. A child that no schema knows stays in the file and is noted.
/// A known child that nobody asked for refuses the chart.
pub(super) struct Fields<'n, 'a, 'i> {
    pub scope: Scope<'n>,
    ns: &'static str,
    parent: &'a str,
    next: Option<Node<'a, 'i>>,
}

impl<'n, 'a, 'i> Fields<'n, 'a, 'i> {
    fn skip_unknown(&mut self) {
        while let Some(node) = self.next
            && !(node.tag_name().namespace() == Some(self.ns)
                && order::known(self.parent, node.tag_name().name()))
        {
            // `fallback` has read this one.
            let silent = self.repeated(node, "style").is_some();
            self.scope.note(node, !silent);
            self.advance();
        }
    }

    pub fn peek(&mut self) -> Option<Node<'a, 'i>> {
        self.skip_unknown();
        self.next
    }

    pub fn advance(&mut self) {
        self.next = self.next.and_then(|n| n.next_sibling_element());
    }

    pub fn take(&mut self, tag: &str) -> Option<Node<'a, 'i>> {
        let node = self.peek().filter(|n| n.has_tag_name((self.ns, tag)))?;
        self.advance();
        Some(node)
    }

    fn repeated(&self, node: Node<'a, 'i>, tag: &str) -> Option<Node<'a, 'i>> {
        node.children()
            .find(|n| {
                n.has_tag_name((MC, "Fallback")) && node.has_tag_name((MC, "AlternateContent"))
            })?
            .first_element_child()
            .filter(|n| n.has_tag_name((self.ns, tag)))
    }

    /// An element that alternate content among the children repeats for older programs.
    pub fn fallback(&self, tag: &str) -> Option<Node<'a, 'i>> {
        self.next?
            .next_siblings()
            .find_map(|node| self.repeated(node, tag))
    }

    pub fn require(&mut self, tag: &str) -> Result<Node<'a, 'i>> {
        self.take(tag).ok_or_else(|| match self.next {
            Some(node) => self.scope.refuse(node),
            None => Error::InvalidXml,
        })
    }

    pub fn end(mut self) -> Result<()> {
        match self.peek() {
            Some(node) => Err(self.scope.refuse(node)),
            None => Ok(()),
        }
    }

    /// Leave every child of one name in the file.
    pub fn leave(&mut self, tag: &str, visible: bool) {
        while let Some(node) = self.take(tag) {
            self.scope.note(node, visible);
        }
    }

    pub fn extensions(&mut self) {
        // Names, identities and settings that repeat what the chart already says.
        const SILENT: [&str; 17] = [
            "uniqueId",
            "uniqueID",
            "creationId",
            "dataDisplayOptions16",
            "dispNaAsBlank",
            "autoCat",
            "numFmt",
            "layout",
            "formulaRef",
            "sqref",
            "showLeaderLines",
            "showDataLabelsRange",
            "invertIfNegative",
            "numRef",
            "strRef",
            // `read_root` reads both.
            "pivotOptions",
            "pivotOptions16",
        ];
        while let Some(list) = self.take("extLst") {
            let loud = list
                .children()
                .filter(Node::is_element)
                .flat_map(|ext| ext.children().filter(Node::is_element))
                .any(|n| {
                    !SILENT.contains(&n.tag_name().name())
                        || n.tag_name().name() == "layout" && n.first_element_child().is_some()
                        || n.tag_name().name() == "showDataLabelsRange"
                            && n.attribute("val") != Some("0")
                });
            self.scope.note(list, loud);
        }
    }

    /// A stored position. Without one the element says nothing.
    pub fn layout(&mut self) {
        if let Some(node) = self.take("layout")
            && node.first_element_child().is_some()
        {
            self.scope.note(node, true);
        }
    }

    pub fn optional_val(&mut self, tag: &str, default: &'a str) -> Result<Option<&'a str>> {
        self.take(tag)
            .map(|n| self.scope.val(n, Some(default)))
            .transpose()
    }

    pub fn number<T: std::str::FromStr>(&mut self, tag: &str) -> Result<T> {
        let node = self.require(tag)?;
        parsed(self.scope.val(node, None)?)
    }

    pub fn optional_number<T: std::str::FromStr>(&mut self, tag: &str) -> Result<Option<T>> {
        self.take(tag)
            .map(|n| parsed(self.scope.val(n, None)?))
            .transpose()
    }

    pub fn flag(&mut self, tag: &str) -> Result<Option<bool>> {
        self.optional_val(tag, "1")?.map(boolean).transpose()
    }
}

pub(super) fn parsed<T: std::str::FromStr>(value: &str) -> Result<T> {
    value
        .trim()
        .trim_end_matches('%')
        .parse()
        .map_err(|_| Error::InvalidXml)
}
