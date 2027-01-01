use std::collections::HashMap;

use roxmltree::{Attribute, Node};

use super::super::{attr, child, children, decode_name};
use crate::{Error, Result};

/// The parts a report was read from. Settings that no cell depends on are taken over from them.
pub(super) struct Notes<'a, 'i> {
    pub table: Node<'a, 'i>,
    pub cache: Node<'a, 'i>,
    names: Vec<String>,
    fields: HashMap<String, [Node<'a, 'i>; 2]>,
}

impl<'a, 'i> Notes<'a, 'i> {
    pub fn read(table: Node<'a, 'i>, cache: Node<'a, 'i>) -> Result<Self> {
        let views = child(table, "pivotFields")?.ok_or(Error::InvalidXml)?;
        let sources = child(cache, "cacheFields")?.ok_or(Error::InvalidXml)?;
        let mut names = Vec::new();
        let mut fields = HashMap::new();
        for (view, source) in children(views, "pivotField").zip(children(sources, "cacheField")) {
            let name = decode_name(attr(source, "name")?)?;
            names.push(name.clone());
            fields.insert(name, [view, source]);
        }
        Ok(Self {
            table,
            cache,
            names,
            fields,
        })
    }

    pub fn field(&self, name: &str) -> Option<[Node<'a, 'i>; 2]> {
        self.fields.get(name).copied()
    }

    pub fn place(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|own| own == name)
    }

    /// Field numbers keep their meaning.
    pub fn same_fields(&self, names: &[String]) -> bool {
        self.names.starts_with(names)
    }
}

fn raw<'i>(node: Node<'_, 'i>, range: std::ops::Range<usize>) -> &'i str {
    &node.document().input_text()[range]
}

pub(super) fn carry(xml: &mut String, node: Node<'_, '_>, written: &[&str]) {
    let kept = |a: &Attribute<'_, '_>| a.namespace().is_none() && !written.contains(&a.name());
    for attribute in node.attributes().filter(kept) {
        xml.push(' ');
        xml.push_str(raw(node, attribute.range()));
    }
}

/// Copied elements may use the prefixes their old root declared.
pub(super) fn prefixes(xml: &mut String, node: Node<'_, '_>, written: &[&str]) -> Result<()> {
    for space in node.namespaces() {
        if let Some(name) = space.name()
            && name != "xml"
            && !written.contains(&name)
        {
            let uri = crate::xml::escape(space.uri())?;
            xml.push_str(&format!(r#" xmlns:{name}="{uri}""#));
        }
    }
    Ok(())
}

pub(super) fn copy(xml: &mut String, node: Node<'_, '_>, name: &'static str) -> Result<bool> {
    let Some(part) = child(node, name)? else {
        return Ok(false);
    };
    xml.push_str(raw(node, part.range()));
    Ok(true)
}
