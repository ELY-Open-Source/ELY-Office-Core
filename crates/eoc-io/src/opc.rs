pub(crate) mod attach;
pub(crate) mod chain;
pub(crate) mod class;
mod table;
pub(crate) use table::{attach_sheet_table, remove_sheet_table, unlink as unlink_part};
pub(crate) mod pivot;
pub(crate) use attach::{
    attach_part, attach_sheet_hyperlinks, attach_word_hyperlinks, attach_word_xml,
};
pub(crate) mod clean;
pub(crate) mod fonts;
pub(crate) mod missing;
pub(crate) mod pages;
pub(crate) mod picture;
pub(crate) mod relationship;
mod reservation;
pub(crate) mod sheet_refs;
mod slide_refs;
pub(crate) mod triggers;
mod verify;
pub(crate) use verify::check_word_structure;
mod word_refs;

use std::collections::BTreeMap;

use eoc_model::{Model, TabKind};
use relationship::{Relation, Relations};
use roxmltree::{Document, Node};

use crate::xml::{Edits, escape, parse};
use crate::{Conformance, DocumentApp, Error, Input, Parts, Result, sheet, slides, word};

pub(crate) const TYPES: &str = "[Content_Types].xml";
pub(crate) const NS: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
pub(crate) const CONTENT_TYPES: [(DocumentApp, &str, &str, &str); 3] = [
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

/// MS-OFFMACRO2 and MS-XLSX name these relations of macro sheets outside the standard.
const MACRO_SHEETS: [&str; 2] = [
    "http://schemas.microsoft.com/office/2006/relationships/xlMacrosheet",
    "http://schemas.microsoft.com/office/2006/relationships/xlIntlMacrosheet",
];

fn main_type(app: DocumentApp) -> &'static str {
    CONTENT_TYPES[app as usize].1
}

fn identify(content: &str, class: Conformance) -> Result<Input> {
    if content == "application/vnd.openxmlformats-officedocument.presentationml.slideshow.main+xml"
    {
        return Ok(Input::Slideshow(class));
    }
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
    build(app, class, |b| match app {
        DocumentApp::Doc => word::blank(b),
        DocumentApp::Table => sheet::blank(b),
        DocumentApp::Show => slides::blank(b),
    })
}

/// A Word file without styles and links, to which a test adds its own.
#[cfg(test)]
pub(crate) fn unstyled(class: Conformance) -> Result<Parts> {
    build(DocumentApp::Doc, class, word::unstyled)
}

pub(crate) fn build(
    app: DocumentApp,
    class: Conformance,
    populate: impl FnOnce(&mut Builder) -> Result<()>,
) -> Result<Parts> {
    let mut b = Builder {
        app,
        class,
        parts: Parts::default(),
        links: Relations::new(),
        types: BTreeMap::new(),
    };
    populate(&mut b)?;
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

pub(crate) fn override_xml(name: &str, content: &str) -> Result<String> {
    Ok(format!(
        r#"<Override xmlns="{NS}" PartName="/{}" ContentType="{}"/>"#,
        escape(name)?,
        escape(content)?
    ))
}

pub(crate) fn declaration<'a, 's>(root: Node<'a, 's>, main: &str) -> Result<Node<'a, 's>> {
    if !root.has_tag_name((NS, "Types")) {
        return Err(Error::InvalidPackage);
    }
    let mut specific = None;
    let mut default = None;
    let ext = main.rsplit_once('.').map(|(_, ext)| ext);
    for node in root.children().filter(Node::is_element) {
        if node.has_tag_name((NS, "Override"))
            && node
                .attribute("PartName")
                .and_then(|s| s.strip_prefix('/'))
                .is_some_and(|name| name.eq_ignore_ascii_case(main))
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

#[derive(Clone)]
struct Declared {
    kind: Option<String>,
    repeated: bool,
}

/// The content types of a package, with the same answers as `declaration`.
#[derive(Clone)]
struct ContentTypes {
    parts: BTreeMap<String, Declared>,
    extensions: BTreeMap<String, Declared>,
}

impl ContentTypes {
    fn read(root: Node<'_, '_>) -> Self {
        let mut types = Self {
            parts: BTreeMap::new(),
            extensions: BTreeMap::new(),
        };
        for node in root.children().filter(Node::is_element) {
            let (map, key) = if node.has_tag_name((NS, "Override")) {
                let name = node.attribute("PartName");
                let name = name.and_then(|name| name.strip_prefix('/'));
                (&mut types.parts, name.map(str::to_owned))
            } else if node.has_tag_name((NS, "Default")) {
                let extension = node.attribute("Extension");
                (
                    &mut types.extensions,
                    extension.map(str::to_ascii_lowercase),
                )
            } else {
                continue;
            };
            let Some(key) = key else { continue };
            let kind = node.attribute("ContentType").map(str::to_owned);
            map.entry(key)
                .and_modify(|known| known.repeated = true)
                .or_insert(Declared {
                    kind,
                    repeated: false,
                });
        }
        types
    }

    fn find(&self, part: &str) -> Option<&str> {
        let specific = self.parts.get(part);
        let default = part
            .rsplit_once('.')
            .and_then(|(_, extension)| self.extensions.get(&extension.to_ascii_lowercase()));
        if [specific, default]
            .into_iter()
            .flatten()
            .any(|d| d.repeated)
        {
            return None;
        }
        specific.or(default)?.kind.as_deref()
    }
}

pub(crate) struct Opc<'a> {
    pub(crate) class: Conformance,
    pub(crate) main: &'a str,
    pub(crate) parts: &'a Parts,
    pub(crate) links: Relations,
    pub(super) input: Input,
    pub(super) has_macros: bool,
    pub(super) signed: bool,
    pub(super) write_protected: bool,
    pub(super) content_type: String,
    tree: Document<'a>,
    types: ContentTypes,
}

impl<'a> Opc<'a> {
    pub(super) fn open(parts: &'a Parts) -> Result<Self> {
        let links = relationship::read(parts)?;
        let root = links.get("").ok_or(Error::InvalidPackage)?;
        let mut main = None;
        for rel in root.values() {
            let class = [Conformance::Transitional, Conformance::Strict]
                .into_iter()
                .find(|&class| rel.matches(class, "officeDocument"));
            if let Some(class) = class
                && main.replace((class, rel.internal("", parts)?)).is_some()
            {
                return Err(Error::InvalidPackage);
            }
        }
        let (class, target) = main.ok_or(Error::InvalidPackage)?;
        let main = parts
            .names()
            .find(|n| *n == target)
            .ok_or(Error::InvalidPackage)?;
        let types = parse(parts.text(TYPES)?)?;
        let root = types.root_element();
        if declaration(root, "_rels/.rels")?.attribute("ContentType")
            != Some("application/vnd.openxmlformats-package.relationships+xml")
        {
            return Err(Error::InvalidPackage);
        }
        let content_type = declaration(root, main)?
            .attribute("ContentType")
            .ok_or(Error::InvalidPackage)?;
        let input = identify(content_type, class)?;
        let mut has_macros = matches!(input, Input::MacroEnabled(_));
        let signed = crate::signature::present(parts)?;
        for kind in root.children().filter_map(|n| n.attribute("ContentType")) {
            has_macros |= kind == "application/vnd.ms-office.vbaProject";
        }
        for link in links.values().flat_map(|entries| entries.values()) {
            has_macros |=
                link.kind.ends_with("/vbaProject") || MACRO_SHEETS.contains(&link.kind.as_str());
        }
        let tree = parse(parts.text(main)?)?;
        let doc = tree.root_element();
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
        let mut book = Self {
            class,
            main,
            parts,
            links,
            input,
            has_macros,
            signed,
            write_protected: false,
            content_type: content_type.to_owned(),
            tree,
            types: ContentTypes::read(root),
        };
        book.write_protected = reservation::read(&book, book.tree.root_element())?;
        Ok(book)
    }

    /// The main part, parsed once for every reader of this package.
    /// The same package seen from another part, so that links and pictures are looked up beside that one.
    pub(crate) fn view<'b>(&self, part: &'b str) -> Result<Opc<'b>>
    where
        'a: 'b,
    {
        let links = self.links.get(part).cloned().unwrap_or_default();
        Ok(Opc {
            class: self.class,
            main: part,
            parts: self.parts,
            links: std::iter::once((part.to_owned(), links)).collect(),
            input: self.input,
            has_macros: self.has_macros,
            signed: self.signed,
            write_protected: self.write_protected,
            content_type: self.content_type.clone(),
            tree: parse(self.parts.text(part)?)?,
            types: self.types.clone(),
        })
    }

    pub(crate) fn tree(&self) -> &Document<'a> {
        &self.tree
    }

    pub(crate) fn xml(&self, name: &str) -> Result<&'a str> {
        self.parts.text(name)
    }

    pub(crate) fn declared_type(&self, part: &str) -> Result<&str> {
        self.types.find(part).ok_or(Error::InvalidPackage)
    }

    pub(crate) fn hyperlink_fragment(&self, from: &str, id: &str) -> Option<&str> {
        let link = self.links.get(from)?.get(id)?;
        if link.external || !link.matches(self.class, "hyperlink") {
            return None;
        }
        link.target.strip_prefix('#')
    }

    pub(crate) fn check_copy_link(&self, from: &str, id: &str) -> Result<()> {
        self.links
            .get(from)
            .and_then(|links| links.get(id))
            .filter(|link| !link.broken_link(from, self.parts))
            .map(|_| ())
            .ok_or(Error::Unrepresentable)
    }

    /// True when the relationship is there and its part is not.
    pub(crate) fn lacks(&self, from: &str, id: &str) -> bool {
        self.links
            .get(from)
            .and_then(|links| links.get(id))
            .is_some_and(|link| link.broken_link(from, self.parts))
    }

    pub(crate) fn broken_link(&self, from: &str, id: &str) -> bool {
        self.links
            .get(from)
            .and_then(|links| links.get(id))
            .is_none_or(|link| {
                !link.matches(self.class, "hyperlink") || link.broken_link(from, self.parts)
            })
    }

    /// Like `related`, for a relationship type outside the standard.
    pub(crate) fn linked(&self, from: &str, id: &str, kind: &str) -> Result<String> {
        let rel = self
            .links
            .get(from)
            .and_then(|links| links.get(id))
            .filter(|r| r.kind == kind)
            .ok_or(Error::InvalidPackage)?;
        rel.internal(from, self.parts)
    }

    /// The text of the first part that is linked with a type outside the standard.
    pub(crate) fn extra(&self, from: &str, kind: &str) -> Result<Option<&'a str>> {
        let mut links = self.links.get(from).into_iter().flat_map(|l| l.values());
        links
            .find(|link| link.kind == kind)
            .map(|link| self.xml(&link.internal(from, self.parts)?))
            .transpose()
    }

    pub(crate) fn related(&self, from: &str, id: &str, kind: &str) -> Result<String> {
        let rel = self.links.get(from).and_then(|links| links.get(id));
        if rel.is_none()
            && self.unlinked(from)
            && let Some(spare) = missing::spare(self.class, kind, id)
        {
            self.parts.note_unlinked(from, id);
            return Ok(spare);
        }
        rel.filter(|r| r.matches(self.class, kind))
            .ok_or(Error::InvalidPackage)?
            .internal(from, self.parts)
    }

    /// True for a part whose relationships are not in the file.
    pub(crate) fn unlinked(&self, from: &str) -> bool {
        let name = relationship::path(from);
        !self.parts.contains(&name) || self.parts.absent(&name)
    }

    /// The part of a workbook tab. Worksheets have no kind.
    pub(crate) fn tab(&self, id: &str) -> Result<(Option<TabKind>, String)> {
        let Some(rel) = self.links.get(self.main).and_then(|links| links.get(id)) else {
            return Ok((None, self.related(self.main, id, "worksheet")?));
        };
        let kind = if rel.matches(self.class, "worksheet") {
            None
        } else if rel.matches(self.class, "chartsheet") {
            Some(TabKind::Chart)
        } else if rel.matches(self.class, "dialogsheet") {
            Some(TabKind::Dialog)
        } else if MACRO_SHEETS.contains(&rel.kind.as_str()) {
            Some(TabKind::Macro)
        } else {
            return Err(Error::InvalidPackage);
        };
        Ok((kind, rel.internal(self.main, self.parts)?))
    }

    pub(crate) fn move_revision(&self, name: &str) -> Result<eoc_model::RevisionId> {
        self.parts.move_revision(name)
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

    /// The targets of every internal link of this kind.
    pub(crate) fn all_related(&self, from: &str, kind: &str) -> Vec<String> {
        let links = self.links.get(from).into_iter();
        links
            .flat_map(|links| links.values())
            .filter(|link| link.matches(self.class, kind))
            .filter_map(|link| link.internal(from, self.parts).ok())
            .collect()
    }

    pub(crate) fn load_images(&self, from: &str, root: Node<'_, '_>) -> Result<()> {
        let links = self.links.get(from);
        for node in root
            .descendants()
            .filter(|n| n.is_element() && crate::xml::selected(*n))
        {
            let background = node.has_tag_name((self.class.sheet(), "picture"));
            if background
                && node
                    .attribute((self.class.rel(), "id"))
                    .is_none_or(str::is_empty)
            {
                return Err(Error::InvalidPackage);
            }
            let picture = background
                || node.has_tag_name((self.class.drawing(), "blip"))
                || node.has_tag_name(("urn:schemas-microsoft-com:vml", "imagedata"));
            for attr in node.attributes().filter(|attr| {
                attr.namespace() == Some(self.class.rel())
                    && matches!(attr.name(), "embed" | "id" | "link")
            }) {
                let image = links
                    .and_then(|m| m.get(attr.value()))
                    .filter(|r| r.matches(self.class, "image"));
                if let Some(rel) = image {
                    if !rel.external {
                        let name = rel.internal(from, self.parts)?;
                        self.parts.bytes(&name)?;
                    }
                } else if picture && !attr.value().is_empty() && self.unlinked(from) {
                    self.parts.note_unlinked(from, attr.value());
                } else if picture && !attr.value().is_empty() {
                    return Err(Error::InvalidPackage);
                }
            }
        }
        Ok(())
    }

    pub(crate) fn load_theme(&self, from: &str) -> Result<()> {
        if let Some(path) = self.single_related(from, "theme")? {
            let theme = parse(self.xml(&path)?)?;
            let root = theme.root_element();
            if !root.has_tag_name((self.class.drawing(), "theme")) {
                return Err(Error::InvalidPackage);
            }
            self.load_images(&path, root)?;
        }
        Ok(())
    }

    pub(crate) fn styles(&self) -> Result<Option<Document<'a>>> {
        let Some(path) = self.single_related(self.main, "styles")? else {
            return Ok(None);
        };
        let tree = parse(self.xml(&path)?)?;
        let tag = match self.input.app() {
            DocumentApp::Doc => (self.class.word(), "styles"),
            DocumentApp::Table => (self.class.sheet(), "styleSheet"),
            DocumentApp::Show => return Err(Error::InvalidPackage),
        };
        if !tree.root_element().has_tag_name(tag) {
            return Err(Error::InvalidPackage);
        }
        Ok(Some(tree))
    }

    pub(super) fn read_range(
        &self,
        range: std::ops::Range<usize>,
        model: &mut Model,
        remaining: &mut usize,
    ) -> Result<usize> {
        if self.input.app() == DocumentApp::Show
            && self.single_related(self.main, "styles")?.is_some()
        {
            return Err(Error::InvalidPackage);
        }
        self.load_theme(self.main)?;
        match self.input.app() {
            DocumentApp::Doc => word::read(self, range, model, remaining),
            DocumentApp::Table => sheet::read_range(self, range, model, remaining),
            DocumentApp::Show => slides::read(self, range, model, remaining),
        }
    }

    pub(super) fn declare_document(&self, out: &mut Parts) -> Result<()> {
        let text = self.parts.text(TYPES)?;
        let tree = parse(text)?;
        let root = tree.root_element();
        let node = declaration(root, self.main)?;
        let mut edits = Edits::default();
        let kind = main_type(self.input.app());
        if node.has_tag_name((NS, "Override")) {
            let attr = node
                .attribute_node("ContentType")
                .ok_or(Error::InvalidPackage)?;
            edits.replace(attr.range_value(), kind.into());
        } else {
            edits.append(root, override_xml(self.main, kind)?)?;
        }
        out.set(TYPES, edits.apply(text)?)
    }

    pub(super) fn write(&self, before: &Model, after: &Model, out: &mut Parts) -> Result<()> {
        // Without the links of the workbook nobody knows which part holds which sheet.
        if self.input.app() == DocumentApp::Table && self.unlinked(self.main) {
            return Err(Error::Unrepresentable);
        }
        if matches!(self.input, Input::Template(_)) {
            self.declare_document(out)?;
        }
        let mut late = word::Late::default();
        match self.input.app() {
            DocumentApp::Doc => word::write(self, before, after, out).map(|formats| late = formats),
            DocumentApp::Table => sheet::write(self, before, after, out)
                .inspect_err(|code| eprintln!("stage=worksheet_write code={code:?}")),
            DocumentApp::Show => slides::write(self, before, after, out),
        }?;
        self.sync_alternates(out)?;
        if self.input.app() == DocumentApp::Show {
            slide_refs::check(self, out)?;
        }
        let structural = !before.walk().eq(after.walk())
            || (self.input.app() == DocumentApp::Table && sheet::metadata_changed(before, after));
        let mut verify_assets = structural;
        if !structural && self.input.app() != DocumentApp::Table {
            for id in after.walk() {
                if self.input.app() == DocumentApp::Show
                    && matches!(
                        after.object(id)?,
                        eoc_model::Object::Table(_) | eoc_model::Object::Chart(_)
                    )
                    && (before.object(id)? != after.object(id)?
                        || before.slide_frame(id)? != after.slide_frame(id)?)
                {
                    verify_assets = true;
                    break;
                }
                if let eoc_model::Object::Drawing(eoc_model::Drawing {
                    shape: eoc_model::Shape::Picture(_),
                    ..
                }) = after.object(id)?
                    && before.object(id)? != after.object(id)?
                {
                    verify_assets = true;
                    break;
                }
            }
        }
        if verify_assets {
            let deleted = if structural && self.input.app() == DocumentApp::Doc {
                word_refs::deleted(self, before, after)?
            } else {
                Vec::new()
            };
            verify::check(self, out, &deleted)?;
        }
        if structural {
            match self.input.app() {
                DocumentApp::Doc => word_refs::check(self, out, before, after)?,
                DocumentApp::Table => sheet_refs::check(self, out, before, after)
                    .inspect_err(|code| eprintln!("stage=worksheet_references code={code:?}"))?,
                DocumentApp::Show => {}
            }
        }
        if self.input.app() == DocumentApp::Doc {
            word::write_structure(self, before, after, &late, out)?;
        } else if self.input.app() == DocumentApp::Table {
            sheet::styles::write(before, after, out)?;
            sheet::links::write(self, before, after, out)?;
            sheet::write_tables(self, before, after, out)?;
        }
        Ok(())
    }

    pub(crate) fn sync_alternates(&self, out: &mut Parts) -> Result<()> {
        let changed: Vec<_> = self
            .parts
            .names()
            .filter(|name| {
                out.contains(name)
                    && !self.parts.unchanged(out, name)
                    && *name != TYPES
                    && !name.ends_with(".rels")
            })
            .collect();
        let packages = if self.input.app() == DocumentApp::Show && !changed.is_empty() {
            let mut targets = std::collections::BTreeSet::new();
            for (from, links) in &self.links {
                for edge in links
                    .values()
                    .filter(|edge| !edge.external && edge.matches(self.class, "package"))
                {
                    targets.insert(relationship::resolve(from, &edge.target)?);
                }
            }
            targets
        } else {
            Default::default()
        };
        for name in changed {
            if packages.contains(name) {
                let types = parse(self.parts.text(TYPES)?)?;
                if declaration(types.root_element(), name)?.attribute("ContentType")
                    == Some(crate::chart::BOOK)
                {
                    continue;
                }
            }
            let original = self.parts.text(name)?;
            let updated = out.text(name)?;
            if (original.contains("AlternateContent") || updated.contains("AlternateContent"))
                && let Some(merged) = crate::xml::sync(original, updated)?
            {
                out.set(name, merged)?;
            }
        }
        Ok(())
    }
}
