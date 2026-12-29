mod relationship;

use std::collections::BTreeMap;

use eoc_model::Model;
use relationship::{Relation, Relations};
use roxmltree::Node;

use crate::xml::{Edits, escape, parse};
use crate::{Conformance, DocumentApp, Error, Input, Parts, Result, sheet, slides, word};

const TYPES: &str = "[Content_Types].xml";
const NS: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
const CONTENT_TYPES: [(DocumentApp, &str, &str, &str); 3] = [
    (
        DocumentApp::Doc,
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.template.main+xml",
        "application/vnd.ms-word.document.macroEnabled.main+xml",
    ),
    (
        DocumentApp::Table,
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.template.main+xml",
        "application/vnd.ms-excel.sheet.macroEnabled.main+xml",
    ),
    (
        DocumentApp::Show,
        "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml",
        "application/vnd.openxmlformats-officedocument.presentationml.template.main+xml",
        "application/vnd.ms-powerpoint.presentation.macroEnabled.main+xml",
    ),
];

fn main_type(app: DocumentApp) -> &'static str {
    CONTENT_TYPES[app as usize].1
}

fn identify(content: &str, class: Conformance) -> Result<Input> {
    for (app, native, template, macros) in CONTENT_TYPES {
        if content == native {
            return Ok(Input::Document(app.ooxml(class)));
        }
        if content == template {
            return Ok(Input::Template(app.ooxml(class)));
        }
        if content == macros && class == Conformance::Transitional {
            return Ok(Input::MacroEnabled(app));
        }
    }
    Err(Error::Unsupported)
}

pub(crate) struct Builder {
    pub(crate) class: Conformance,
    app: DocumentApp,
    parts: Parts,
    links: Relations,
    types: BTreeMap<String, String>,
}

impl Builder {
    pub(crate) fn main(&mut self, name: &str, xml: String) -> Result<()> {
        self.part(name, main_type(self.app), xml)?;
        self.rel("", "rId1", "officeDocument", name)
    }

    pub(crate) fn part(&mut self, name: &str, content_type: &str, xml: String) -> Result<()> {
        self.parts.add(name, xml)?;
        self.types.insert(name.to_owned(), content_type.to_owned());
        Ok(())
    }

    pub(crate) fn rel(&mut self, from: &str, id: &str, kind: &str, target: &str) -> Result<()> {
        let rel = Relation {
            kind: format!("{}/{kind}", self.class.rel()),
            target: target.to_owned(),
            external: false,
        };
        if self
            .links
            .entry(from.to_owned())
            .or_default()
            .insert(id.to_owned(), rel)
            .is_some()
        {
            return Err(Error::InvalidPackage);
        }
        Ok(())
    }
}

pub(super) fn blank(app: DocumentApp, class: Conformance) -> Result<Parts> {
    let mut b = Builder {
        app,
        class,
        parts: Parts::default(),
        links: Relations::new(),
        types: BTreeMap::new(),
    };
    match app {
        DocumentApp::Doc => word::blank(&mut b)?,
        DocumentApp::Table => sheet::blank(&mut b)?,
        DocumentApp::Show => slides::blank(&mut b)?,
    }
    let mut types = format!(
        r#"<Types xmlns="{NS}"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#
    );
    for (name, content) in b.types {
        types.push_str(&override_xml(&name, &content)?);
    }
    types.push_str("</Types>");
    b.parts.add(TYPES, types)?;
    relationship::write(b.links, &mut b.parts)?;
    Ok(b.parts)
}

fn override_xml(name: &str, content: &str) -> Result<String> {
    Ok(format!(
        r#"<Override xmlns="{NS}" PartName="/{}" ContentType="{}"/>"#,
        escape(name)?,
        escape(content)?
    ))
}

fn declaration<'a, 's>(root: Node<'a, 's>, main: &str) -> Result<Node<'a, 's>> {
    if !root.has_tag_name((NS, "Types")) {
        return Err(Error::InvalidPackage);
    }
    let mut specific = None;
    let mut default = None;
    let ext = main.rsplit_once('.').map(|(_, ext)| ext);
    for node in root.children().filter(Node::is_element) {
        if node.has_tag_name((NS, "Override"))
            && node.attribute("PartName").and_then(|s| s.strip_prefix('/')) == Some(main)
            && specific.replace(node).is_some()
        {
            return Err(Error::InvalidPackage);
        }
        if node.has_tag_name((NS, "Default"))
            && ext
                .zip(node.attribute("Extension"))
                .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
            && default.replace(node).is_some()
        {
            return Err(Error::InvalidPackage);
        }
    }
    specific.or(default).ok_or(Error::InvalidPackage)
}

pub(crate) struct Opc<'a> {
    pub(crate) class: Conformance,
    pub(crate) main: &'a str,
    parts: &'a Parts,
    links: Relations,
    pub(super) input: Input,
    pub(super) read_only: bool,
}

impl<'a> Opc<'a> {
    pub(super) fn open(parts: &'a Parts) -> Result<Self> {
        let links = relationship::read(parts)?;
        let root = links.get("").ok_or(Error::InvalidPackage)?;
        let mut main = None;
        for rel in root.values() {
            for class in [Conformance::Transitional, Conformance::Strict] {
                if rel.matches(class, "officeDocument") {
                    let target = rel.internal("", parts)?;
                    if main.replace((class, target)).is_some() {
                        return Err(Error::InvalidPackage);
                    }
                }
            }
        }
        let (class, target) = main.ok_or(Error::InvalidPackage)?;
        let main = parts
            .names()
            .find(|n| *n == target)
            .ok_or(Error::InvalidPackage)?;
        let types = parse(parts.text(TYPES)?)?;
        let root = types.root_element();
        let node = declaration(root, main)?;
        let input = identify(
            node.attribute("ContentType").ok_or(Error::InvalidPackage)?,
            class,
        )?;
        let read_only = matches!(input, Input::MacroEnabled(_))
            || root.children().filter_map(|n| n.attribute("ContentType")).any(|kind| {
                matches!(kind, "application/vnd.ms-office.vbaProject" | "application/vnd.openxmlformats-package.digital-signature-xmlsignature+xml")
            })
            || links.values().flat_map(|m| m.values()).any(|r| {
                r.kind.ends_with("/vbaProject") || r.kind.ends_with("/digital-signature/origin")
            });
        let data = parse(parts.text(main)?)?;
        let doc = data.root_element();
        let (ns, tag) = match input.app() {
            DocumentApp::Doc => (class.word(), "document"),
            DocumentApp::Table => (class.sheet(), "workbook"),
            DocumentApp::Show => (class.presentation(), "presentation"),
        };
        let conformance = if input.app() == DocumentApp::Doc {
            doc.attribute((ns, "conformance"))
        } else {
            doc.attribute("conformance")
        };
        if !doc.has_tag_name((ns, tag)) || conformance.is_some_and(|c| c != class.as_str()) {
            return Err(Error::InvalidPackage);
        }
        Ok(Self {
            class,
            main,
            parts,
            links,
            input,
            read_only,
        })
    }

    pub(crate) fn xml(&self, name: &str) -> Result<&'a str> {
        self.parts.text(name)
    }

    pub(crate) fn related(&self, from: &str, id: &str, kind: &str) -> Result<String> {
        let rel = self
            .links
            .get(from)
            .and_then(|links| links.get(id))
            .filter(|r| r.matches(self.class, kind))
            .ok_or(Error::InvalidPackage)?;
        rel.internal(from, self.parts)
    }

    pub(crate) fn single_related(&self, from: &str, kind: &str) -> Result<Option<String>> {
        let mut matches = self
            .links
            .get(from)
            .into_iter()
            .flat_map(|links| links.values())
            .filter(|r| r.matches(self.class, kind));
        let target = matches
            .next()
            .map(|r| r.internal(from, self.parts))
            .transpose()?;
        if matches.next().is_some() {
            return Err(Error::InvalidPackage);
        }
        Ok(target)
    }

    pub(super) fn read(&self, model: &mut Model) -> Result<()> {
        match self.input.app() {
            DocumentApp::Doc => word::read(self, model),
            DocumentApp::Table => sheet::read(self, model),
            DocumentApp::Show => slides::read(self, model),
        }
    }

    pub(super) fn write(&self, before: &Model, after: &Model, out: &mut Parts) -> Result<()> {
        if let Input::Template(format) = self.input {
            let text = self.parts.text(TYPES)?;
            let tree = parse(text)?;
            let root = tree.root_element();
            let node = declaration(root, self.main)?;
            let mut edits = Edits::default();
            let kind = main_type(format.app());
            if node.has_tag_name((NS, "Override")) {
                let attr = node
                    .attribute_node("ContentType")
                    .ok_or(Error::InvalidPackage)?;
                edits.replace(attr.range_value(), kind.into());
            } else {
                edits.append(root, override_xml(self.main, kind)?)?;
            }
            out.set(TYPES, edits.apply(text)?)?;
        }
        match self.input.app() {
            DocumentApp::Doc => word::write(self, before, after, out),
            DocumentApp::Table => sheet::write(self, before, after, out),
            DocumentApp::Show => slides::write(self, before, after, out),
        }
    }
}
