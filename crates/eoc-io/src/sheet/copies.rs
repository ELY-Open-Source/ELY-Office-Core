//! Parts that belong to a worksheet, repeated for its copy.
use std::collections::{BTreeMap, BTreeSet};

use roxmltree::Node;

use super::notes;
use crate::opc::{self, Opc, relationship};
use crate::xml::{Edits, escape, parse};
use crate::{Error, Parts, Result};

/// Parts that any number of sheets may show. They hold nothing of one sheet.
const SHARED: [&str; 7] = [
    "image", "hdphoto", "media", "audio", "video", "theme", "styles",
];
/// Their names or ids have to be unique in the workbook.
const UNIQUE: [&str; 6] = [
    "table",
    "tableSingleCells",
    "queryTable",
    "pivotTable",
    "slicer",
    "timeline",
];

pub(super) struct Copier<'a, 'b> {
    pub book: &'a Opc<'b>,
    pub out: &'a mut Parts,
    pub types: Node<'a, 'a>,
    /// Lower-case names that are taken.
    pub files: &'a mut BTreeSet<String>,
    /// Content types of the new parts.
    pub declared: &'a mut String,
    /// Messages of threaded comments have ids that are unique in the workbook.
    pub messages: BTreeMap<String, String>,
}

impl Copier<'_, '_> {
    /// Repeats the relations of a worksheet. Ids stay, so the markup of the copy needs no change.
    pub fn sheet(&mut self, from: &str, to: &str) -> Result<()> {
        self.messages = notes::fresh_ids(self.book, from, to)?;
        self.links(from, to, &mut BTreeMap::from([(from.into(), to.into())]))
    }

    fn links(&mut self, from: &str, to: &str, done: &mut BTreeMap<String, String>) -> Result<()> {
        let rels = relationship::path(from);
        if !self.book.parts.contains(&rels) {
            return Ok(());
        }
        let doc = parse(self.book.parts.text(&rels)?)?;
        let links = self.book.links.get(from).ok_or(Error::InvalidPackage)?;
        let mut edits = Edits::default();
        for node in doc
            .root_element()
            .children()
            .filter(|n| n.has_tag_name((relationship::NS, "Relationship")))
        {
            let id = node.attribute("Id").ok_or(Error::InvalidPackage)?;
            let link = links.get(id).ok_or(Error::InvalidPackage)?;
            let kind = link.kind.rsplit('/').next().unwrap_or_default();
            if link.external || SHARED.contains(&kind) {
                continue;
            }
            if UNIQUE.contains(&kind) {
                return Err(Error::Unrepresentable);
            }
            let source = link.internal(from, self.book.parts)?;
            if self.book.parts.absent(&source) {
                return Err(Error::Unrepresentable);
            }
            let target = match done.get(&source) {
                Some(target) => target.clone(),
                None => self.part(&source, kind, done)?,
            };
            let attr = node.attribute_node("Target").ok_or(Error::InvalidPackage)?;
            edits.replace(attr.range_value(), format!("/{}", escape(&target)?));
        }
        let text = edits.apply(doc.input_text())?;
        self.out.add(&relationship::path(to), text)
    }

    fn part(
        &mut self,
        source: &str,
        kind: &str,
        done: &mut BTreeMap<String, String>,
    ) -> Result<String> {
        let target = self.free(source)?;
        let bytes = if matches!(kind, "comments" | "threadedComment") && !self.messages.is_empty() {
            notes::rename_ids(self.book.parts.text(source)?, &self.messages).into_bytes()
        } else {
            self.book.parts.bytes(source)?.to_vec()
        };
        self.out.add_bytes(&target, bytes)?;
        let declaration = opc::declaration(self.types, source)?;
        if declaration.has_tag_name((opc::NS, "Override")) {
            let kind = declaration
                .attribute("ContentType")
                .ok_or(Error::InvalidPackage)?;
            self.declared.push_str(&opc::override_xml(&target, kind)?);
        }
        done.insert(source.to_owned(), target.clone());
        self.links(source, &target, done)?;
        Ok(target)
    }

    /// The name with the next free number, in the same folder.
    fn free(&mut self, source: &str) -> Result<String> {
        let (folder, name) = match source.rfind('/') {
            Some(at) => source.split_at(at + 1),
            None => ("", source),
        };
        let (stem, extension) = match name.rfind('.') {
            Some(at) => name.split_at(at),
            None => (name, ""),
        };
        let stem = stem.trim_end_matches(|c: char| c.is_ascii_digit());
        (1u32..)
            .map(|number| format!("{folder}{stem}{number}{extension}"))
            .find(|name| self.files.insert(name.to_ascii_lowercase()))
            .ok_or(Error::Limit)
    }
}
