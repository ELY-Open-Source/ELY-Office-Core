use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{FormulaKind, Object};
use roxmltree::{Attribute, Node};

use super::ConversionEffect::{Discard, Flatten, LoseEditability};
use super::{ConversionDifference, ConversionEffect, ConversionSubject};
use crate::odf::{self, DRAW, MANIFEST, OFFICE, STYLE, SVG, TABLE, TEXT};
use crate::opc::{self, Opc, relationship};
use crate::sheet::drawings::Carried;
use crate::xml::blocks::{Blocks, List};
use crate::{
    Conformance, DocumentApp, Error, FileFormat, Input, MAX_EXPANDED_BYTES, Package, Parts, Result,
    sheet, slides, xml,
};

const XML: &str = "http://www.w3.org/XML/1998/namespace";
const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

pub(super) fn check(
    package: &Package,
    changes: &mut Vec<ConversionDifference>,
    to_ods: bool,
    taken: Option<&Carried>,
) -> Result<()> {
    let mut report = Report {
        changes,
        remaining: MAX_EXPANDED_BYTES,
        display_remaining: MAX_EXPANDED_BYTES,
        notes: 0,
        grouped: 0,
        to_ods,
    };
    let format = match package.input {
        Input::Document(format) | Input::Template(format) => format,
        Input::MacroEnabled(_) | Input::Slideshow(_) => return Err(Error::ReadOnly),
        Input::Import(_) => {
            let import = package.imported.as_ref().ok_or(Error::InvalidPackage)?;
            changes
                .try_reserve(import.differences.len())
                .map_err(|_| Error::Limit)?;
            changes.extend_from_slice(&import.differences);
            return Ok(());
        }
    };
    let parts = &package.parts;
    let app = format.app();
    match format {
        FileFormat::Docx(class) | FileFormat::Xlsx(class) | FileFormat::Pptx(class) => {
            ooxml(parts, &opc::blank(app, class)?, app, taken, &mut report)
        }
        FileFormat::Odt(v) | FileFormat::Ods(v) | FileFormat::Odp(v) => {
            opendocument(parts, &odf::blank(app, v)?, app, &mut report)
        }
    }?;
    // Compare declarations with the original load even after editing or removing a group.
    if app == DocumentApp::Table {
        let model = package.base.model();
        let mut grouped = 0usize;
        for &id in model.order() {
            let Object::Table(table) = model.object(id)? else {
                return Err(Error::Unrepresentable);
            };
            for region in table.formula_regions() {
                let declarations = match &region.kind {
                    FormulaKind::Shared { members, .. } => members.len(),
                    FormulaKind::DataTable if matches!(format, FileFormat::Ods(_)) => region
                        .rows
                        .len()
                        .checked_mul(region.columns.len())
                        .ok_or(Error::Limit)?,
                    _ => 1,
                };
                grouped = grouped.checked_add(declarations).ok_or(Error::Limit)?;
            }
        }
        if report.notes != model.comments().count() || report.grouped != grouped {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(())
}

struct Report<'a> {
    changes: &'a mut Vec<ConversionDifference>,
    remaining: usize,
    display_remaining: usize,
    notes: usize,
    grouped: usize,
    to_ods: bool,
}

impl Report<'_> {
    fn reserve(&mut self, path: &str, name: &str) -> Result<()> {
        self.remaining = self
            .remaining
            .checked_sub(size_of::<ConversionDifference>())
            .and_then(|n| n.checked_sub(path.len()))
            .and_then(|n| n.checked_sub(name.len()))
            .ok_or(Error::Limit)?;
        self.changes.try_reserve(1).map_err(|_| Error::Limit)
    }

    fn part(&mut self, path: &str) -> Result<()> {
        self.reserve(path, "")?;
        self.changes.push(ConversionDifference {
            subject: ConversionSubject::Part(path.into()),
            effect: Discard,
        });
        Ok(())
    }

    fn scan(
        &mut self,
        path: &str,
        source: &str,
        inspect: impl FnMut(&mut Markup<'_, '_>, Node<'_, '_>) -> Result<()>,
    ) -> Result<()> {
        self.scan_tree(path, &xml::parse(source)?, inspect)
    }

    /// Like `scan`, without building the tree of a long list.
    fn scan_blocks(
        &mut self,
        path: &str,
        source: &str,
        list: List,
        mut inspect: impl FnMut(&mut Markup<'_, '_>, Node<'_, '_>) -> Result<()>,
    ) -> Result<()> {
        let blocks = Blocks::split(source, list)?;
        let frame = blocks.frame();
        let doc = blocks.parse(&frame)?;
        if !blocks.is_split() {
            return self.scan_tree(path, &doc, inspect);
        }
        let holder = blocks.list(doc.root_element())?;
        for node in doc.descendants() {
            let mut part = Markup {
                report: self,
                path,
                place: &|range| blocks.frame_range(range),
            };
            part.visit(node, &mut inspect)?;
            if node != holder {
                continue;
            }
            blocks.visit(path, holder, |root, first, at| {
                let mut part = Markup {
                    report: self,
                    path,
                    place: &|range| at.range(range),
                };
                let items = blocks.list(root)?;
                part.texts(items)?;
                for node in items.descendants().skip(1) {
                    part.visit(node, &mut inspect)?;
                }
                Ok(first)
            })?;
        }
        Ok(())
    }

    fn scan_tree(
        &mut self,
        path: &str,
        doc: &roxmltree::Document<'_>,
        mut inspect: impl FnMut(&mut Markup<'_, '_>, Node<'_, '_>) -> Result<()>,
    ) -> Result<()> {
        let mut part = Markup {
            report: self,
            path,
            place: &|range| range,
        };
        for node in doc.descendants() {
            part.visit(node, &mut inspect)?;
        }
        Ok(())
    }
}

struct Markup<'a, 'b> {
    report: &'a mut Report<'b>,
    path: &'a str,
    /// Maps a range of the parsed text to the part.
    place: &'a dyn Fn(Range<usize>) -> Range<usize>,
}

impl Markup<'_, '_> {
    // The conversion writes only the active branch, so inspect every source branch here.
    fn visit(
        &mut self,
        node: Node<'_, '_>,
        inspect: &mut impl FnMut(&mut Markup<'_, '_>, Node<'_, '_>) -> Result<()>,
    ) -> Result<()> {
        if node.has_tag_name((MC, "AlternateContent")) {
            self.lost(node, Flatten)
        } else if node.has_tag_name((MC, "Choice")) || node.has_tag_name((MC, "Fallback")) {
            if xml::selected(node) {
                self.container(node, |a| a.namespace().is_none() && a.name() == "Requires")
            } else {
                self.lost(node, Discard)
            }
        } else if node.is_element() {
            inspect(self, node)
        } else if node.is_comment() {
            self.change(node.range(), "#comment", Discard)
        } else if node.is_pi() {
            self.change(node.range(), "#processing-instruction", Discard)
        } else {
            Ok(())
        }
    }

    fn change(&mut self, bytes: Range<usize>, name: &str, effect: ConversionEffect) -> Result<()> {
        self.report.reserve(self.path, name)?;
        self.report.changes.push(ConversionDifference {
            subject: ConversionSubject::Markup {
                part: self.path.to_owned(),
                bytes: (self.place)(bytes),
                name: name.to_owned(),
            },
            effect,
        });
        Ok(())
    }

    fn lost(&mut self, node: Node<'_, '_>, effect: ConversionEffect) -> Result<()> {
        self.change(node.range(), node.tag_name().name(), effect)
    }

    fn attributes(
        &mut self,
        node: Node<'_, '_>,
        retained: impl Fn(Attribute<'_, '_>) -> bool,
    ) -> Result<()> {
        for attr in node.attributes().filter(|&a| !retained(a)) {
            let effect = match (attr.namespace(), attr.name()) {
                (Some(TABLE), "formula") => LoseEditability,
                (Some(OFFICE), "value-type") => Flatten,
                _ => Discard,
            };
            self.change(attr.range(), attr.name(), effect)?;
        }
        Ok(())
    }

    fn container(
        &mut self,
        node: Node<'_, '_>,
        retained: impl Fn(Attribute<'_, '_>) -> bool,
    ) -> Result<()> {
        self.attributes(node, retained)?;
        self.texts(node)
    }

    fn texts(&mut self, node: Node<'_, '_>) -> Result<()> {
        for text in node.children().filter(Node::is_text) {
            if text.text().is_some_and(|s| !s.trim_ascii().is_empty()) {
                self.change(text.range(), "#text", Discard)?;
            }
        }
        Ok(())
    }

    fn plain(&mut self, node: Node<'_, '_>) -> Result<()> {
        self.container(node, |_| false)
    }
}

fn space(attr: Attribute<'_, '_>) -> bool {
    attr.namespace() == Some(XML)
        && attr.name() == "space"
        && matches!(attr.value(), "preserve" | "default")
}

fn parent<'a>(node: Node<'a, '_>) -> &'a str {
    xml::parent(node).map_or("", |p| p.tag_name().name())
}

fn word(part: &mut Markup<'_, '_>, node: Node<'_, '_>, class: Conformance) -> Result<()> {
    let w = class.word();
    if node.tag_name().namespace() != Some(w) {
        return part.lost(node, Discard);
    }
    match (parent(node), node.tag_name().name()) {
        ("", "document") => part.container(node, |a| {
            space(a) || a.namespace() == Some(w) && a.name() == "conformance"
        }),
        ("document", "body") | ("body", "p") | ("p", "r") => part.container(node, space),
        // The page of the document goes over into every other format.
        ("body", "sectPr") => part.plain(node),
        ("sectPr", "pgSz") if xml::selected(node) => part.container(node, |a| {
            a.namespace() == Some(w) && matches!(a.name(), "w" | "h")
        }),
        ("sectPr", "pgMar") if xml::selected(node) => part.container(node, |a| {
            let sides = ["top", "right", "bottom", "left", "header", "footer"];
            a.namespace() == Some(w)
                && (sides.contains(&a.name()) || a.name() == "gutter" && a.value() == "0")
        }),
        ("r", "t") => part.attributes(node, space),
        ("r", "tab" | "cr" | "noBreakHyphen" | "softHyphen") => part.plain(node),
        ("r", "br") => part.container(node, |a| {
            a.namespace() == Some(w) && a.name() == "type" && a.value() == "textWrapping"
        }),
        (_, "fldSimple" | "fldChar" | "instrText" | "sdt") => part.lost(node, LoseEditability),
        (_, "hyperlink" | "ins" | "moveTo" | "smartTag" | "customXml") => part.lost(node, Flatten),
        _ => part.lost(node, Discard),
    }
}

fn workbook(
    part: &mut Markup<'_, '_>,
    node: Node<'_, '_>,
    class: Conformance,
    active: usize,
) -> Result<()> {
    if node.tag_name().namespace() != Some(class.sheet()) {
        return part.lost(node, Discard);
    }
    match (parent(node), node.tag_name().name()) {
        ("", "workbook") => part.container(node, |a| {
            a.namespace().is_none() && a.name() == "conformance"
        }),
        ("workbook", "sheets" | "bookViews" | "definedNames") => part.plain(node),
        ("workbook", "workbookPr") if xml::selected(node) => {
            part.container(node, |a| a.namespace().is_none() && a.name() == "date1904")
        }
        ("workbook", "calcPr") if xml::selected(node) => part.container(node, |a| {
            a.namespace().is_none()
                && matches!(
                    a.name(),
                    "calcId"
                        | "calcMode"
                        | "calcOnSave"
                        | "fullCalcOnLoad"
                        | "forceFullCalc"
                        | "iterate"
                        | "iterateCount"
                        | "iterateDelta"
                        | "fullPrecision"
                )
        }),
        ("bookViews", "workbookView") => part.container(node, |a| {
            a.namespace().is_none()
                && matches!(a.name(), "activeTab" | "firstSheet")
                && a.value().parse() == Ok(active)
        }),
        ("sheets", "sheet") => part.container(node, |a| {
            a.namespace().is_none() && matches!(a.name(), "name" | "sheetId" | "state")
                || a.namespace() == Some(class.rel()) && a.name() == "id"
        }),
        ("definedNames", "definedName")
            if node.children().all(|n| n.is_text()) && xml::selected(node) =>
        {
            part.attributes(node, |a| {
                a.namespace().is_none() && matches!(a.name(), "name" | "localSheetId")
            })
        }
        (_, "definedName") => part.lost(node, LoseEditability),
        _ => part.lost(node, Discard),
    }
}

/// The view that EOC gives a new worksheet, which says nothing.
fn bare_view(node: Node<'_, '_>) -> bool {
    let list = if node.has_tag_name("sheetView") {
        node.parent()
    } else {
        Some(node)
    };
    let mut views = list.into_iter().flat_map(|list| list.children());
    views.next().is_some_and(|view| {
        !view.has_children()
            && view.attributes().len() == 1
            && xml::unqualified(view, "workbookViewId").is_some_and(|id| id.value() == "0")
    }) && views.next().is_none()
}

fn worksheet(
    part: &mut Markup<'_, '_>,
    node: Node<'_, '_>,
    class: Conformance,
    used: &mut BTreeSet<usize>,
) -> Result<()> {
    if node.tag_name().namespace() != Some(class.sheet()) {
        return part.lost(node, Discard);
    }
    match (parent(node), node.tag_name().name()) {
        ("", "worksheet") | ("worksheet", "sheetData") | ("c", "is") | ("is", "r") => {
            part.plain(node)
        }
        ("worksheet", "sheetViews") | ("sheetViews", "sheetView") if bare_view(node) => Ok(()),
        ("worksheet", "dimension") => {
            part.container(node, |a| a.namespace().is_none() && a.name() == "ref")
        }
        ("sheetData", "row") => part.container(node, |a| {
            a.namespace().is_none() && matches!(a.name(), "r" | "spans")
        }),
        ("row", "c") => {
            if let Some(kind) = node.attribute_node("t")
                && matches!(kind.value(), "d" | "e" | "b")
                && !xml::children(node).any(|child| child.has_tag_name((class.sheet(), "v")))
            {
                part.change(kind.range(), kind.name(), Flatten)?;
            }
            part.container(node, |a| {
                a.namespace().is_none() && matches!(a.name(), "r" | "t")
            })
        }
        ("is" | "r", "t") => part.attributes(node, space),
        ("c", "v") => {
            let cell = xml::parent(node).ok_or(Error::InvalidXml)?;
            match cell.attribute("t") {
                Some("s") if xml::selected(node) => {
                    let raw: String = xml::children(node)
                        .filter(Node::is_text)
                        .filter_map(|n| n.text())
                        .collect();
                    used.insert(
                        sheet::decode_name(&raw)?
                            .trim()
                            .parse()
                            .map_err(|_| Error::InvalidXml)?,
                    );
                }
                None | Some("s" | "str" | "n" | "b" | "e") => {}
                _ => part.lost(node, Flatten)?,
            }
            part.attributes(node, space)
        }
        ("c", "f")
            if xml::selected(node)
                && matches!(node.attribute("t"), Some("shared" | "array" | "dataTable")) =>
        {
            part.report.grouped += 1;
            if part.report.to_ods
                && node.attribute("t") == Some("shared")
                && node.has_attribute("ref")
            {
                let index = xml::unqualified(node, "si").ok_or(Error::Unrepresentable)?;
                part.change(index.range(), "si", Flatten)?;
            }
            part.attributes(node, |a| {
                a.namespace().is_none()
                    && matches!(a.name(), "t" | "ref" | "si" | "dt2D" | "dtr" | "r1" | "r2")
            })
        }
        ("c", "f")
            if xml::selected(node)
                && sheet::cache::ordinary(xml::parent(node).ok_or(Error::InvalidXml)?)?
                && node
                    .text()
                    .is_some_and(|source| eoc_table::formula::parse(source).is_ok()) =>
        {
            part.attributes(node, |a| {
                a.namespace().is_none() && a.name() == "t" && a.value() == "normal"
            })
        }
        ("worksheet", "mergeCells") => {
            part.container(node, |a| a.namespace().is_none() && a.name() == "count")
        }
        ("mergeCells", "mergeCell") => {
            part.container(node, |a| a.namespace().is_none() && a.name() == "ref")
        }
        (_, "f" | "formula" | "formula1" | "formula2") => part.lost(node, LoseEditability),
        (_, "mergeCell" | "hyperlink") => part.lost(node, Flatten),
        _ => part.lost(node, Discard),
    }
}

fn shared_strings(
    report: &mut Report<'_>,
    path: &str,
    source: &str,
    class: Conformance,
    used: &BTreeSet<usize>,
) -> Result<()> {
    let mut index = 0;
    report.scan_blocks(path, source, List::Root, |part, node| {
        if node.tag_name().namespace() != Some(class.sheet()) {
            return part.lost(node, Discard);
        }
        match (parent(node), node.tag_name().name()) {
            ("", "sst") => part.container(node, |a| {
                a.namespace().is_none() && matches!(a.name(), "count" | "uniqueCount")
            }),
            ("sst", "si") => {
                let referenced = used.contains(&index);
                index += 1;
                if referenced {
                    part.plain(node)
                } else {
                    part.lost(node, Discard)
                }
            }
            ("si", "r") => part.plain(node),
            ("si" | "r", "t") => part.attributes(node, space),
            _ => part.lost(node, Discard),
        }
    })
}

fn comments(report: &mut Report<'_>, path: &str, source: &str, class: Conformance) -> Result<()> {
    let doc = xml::parse(source)?;
    let list = sheet::child(doc.root_element(), "commentList")?.ok_or(Error::InvalidXml)?;
    let mut used = BTreeSet::new();
    for note in sheet::children(list, "comment") {
        let author = note.attribute("authorId").ok_or(Error::InvalidXml)?;
        used.insert(author.parse::<usize>().map_err(|_| Error::InvalidXml)?);
    }
    let mut index = 0;
    report.scan_tree(path, &doc, |part, node| {
        if node.tag_name().namespace() != Some(class.sheet()) || !xml::selected(node) {
            return part.lost(node, Discard);
        }
        match (parent(node), node.tag_name().name()) {
            ("", "comments")
            | ("comments", "authors" | "commentList")
            | ("comment", "text")
            | ("text", "r") => part.plain(node),
            ("authors", "author") => {
                let referenced = used.contains(&index);
                index += 1;
                if referenced {
                    part.attributes(node, space)
                } else {
                    part.lost(node, Discard)
                }
            }
            ("commentList", "comment") => {
                part.report.notes += 1;
                part.container(node, |a| match (a.namespace(), a.name()) {
                    (None, "ref" | "authorId")
                    | (Some(sheet::notes::EXTRA), "visible" | "created") => true,
                    (Some(MC), "Ignorable") => a.value().split_ascii_whitespace().all(|prefix| {
                        node.lookup_namespace_uri(Some(prefix)) == Some(sheet::notes::EXTRA)
                    }),
                    _ => false,
                })
            }
            ("text" | "r", "t") => part.attributes(node, space),
            ("r", "rPr") => part.lost(node, Flatten),
            _ => part.lost(node, Discard),
        }
    })
}

fn presentation(part: &mut Markup<'_, '_>, node: Node<'_, '_>, class: Conformance) -> Result<()> {
    if node.tag_name().namespace() != Some(class.presentation()) {
        return part.lost(node, Discard);
    }
    match (parent(node), node.tag_name().name()) {
        ("", "presentation") => part.container(node, |a| {
            a.namespace().is_none() && a.name() == "conformance"
        }),
        ("presentation", "sldIdLst" | "sldMasterIdLst") => part.plain(node),
        ("sldIdLst", "sldId") => part.container(node, |a| {
            a.name() == "id" && (a.namespace().is_none() || a.namespace() == Some(class.rel()))
        }),
        ("sldMasterIdLst", "sldMasterId") => part.container(node, |a| {
            a.name() == "id"
                && (a.namespace().is_none() && a.value() == "2147483648"
                    || a.namespace() == Some(class.rel()) && a.value() == "rId1")
        }),
        ("presentation", "sldSz" | "notesSz") => {
            let slide = node.has_tag_name("sldSz");
            part.container(node, |a| {
                a.namespace().is_none()
                    && matches!(a.name(), "cx" | "cy")
                    && a.value()
                        == if (a.name() == "cx") == slide {
                            "9144000"
                        } else {
                            "6858000"
                        }
            })
        }
        _ => part.lost(node, Discard),
    }
}

fn slide(
    part: &mut Markup<'_, '_>,
    node: Node<'_, '_>,
    class: Conformance,
    page: usize,
    ordinal: &mut usize,
) -> Result<()> {
    let tag = node.tag_name();
    let p = class.presentation();
    if tag.namespace() == Some(p) {
        return match (parent(node), tag.name()) {
            ("", "sld") => part.container(node, |a| {
                a.namespace().is_none() && a.name() == "show" && matches!(a.value(), "1" | "true")
            }),
            ("sld", "cSld") => part.container(node, |a| {
                a.namespace().is_none()
                    && a.name() == "name"
                    && a.value() == format!("Slide {page}")
            }),
            ("cSld", "spTree")
            | ("spTree", "nvGrpSpPr" | "grpSpPr")
            | ("nvGrpSpPr", "cNvGrpSpPr" | "nvPr")
            | ("sp", "nvSpPr" | "spPr" | "txBody")
            | ("nvSpPr", "nvPr") => part.plain(node),
            ("spTree", "sp") => {
                *ordinal += 1;
                if xml::children(node).any(|child| child.has_tag_name((p, "txBody"))) {
                    part.plain(node)
                } else {
                    part.lost(node, Discard)
                }
            }
            (owner @ ("nvGrpSpPr" | "nvSpPr"), "cNvPr") => part.container(node, |a| {
                a.namespace().is_none()
                    && match a.name() {
                        "id" => true,
                        "name" if owner == "nvGrpSpPr" => a.value().is_empty(),
                        "name" => {
                            // The shape writer also numbers names by cNvPr.id after the root's ID 1.
                            let number = *ordinal + 1;
                            a.value() == format!("TextBox {ordinal}")
                                || (a.value() == format!("TextBox {number}")
                                    && xml::unqualified(node, "id")
                                        .is_some_and(|id| id.value() == number.to_string()))
                        }
                        _ => false,
                    }
            }),
            ("nvSpPr", "cNvSpPr") => part.container(node, |a| {
                a.namespace().is_none() && a.name() == "txBox" && matches!(a.value(), "1" | "true")
            }),
            (_, "ph") => part.lost(node, Flatten),
            _ => part.lost(node, Discard),
        };
    }
    if tag.namespace() != Some(class.drawing()) {
        return part.lost(node, Discard);
    }
    match (parent(node), tag.name()) {
        ("spPr", "xfrm" | "noFill")
        | ("prstGeom", "avLst")
        | ("txBody", "bodyPr" | "p")
        | ("p", "r" | "br") => part.plain(node),
        ("xfrm", "off") => part.container(node, |a| {
            a.namespace().is_none() && matches!(a.name(), "x" | "y")
        }),
        ("xfrm", "ext") => part.container(node, |a| {
            a.namespace().is_none() && matches!(a.name(), "cx" | "cy")
        }),
        ("spPr", "prstGeom") => part.container(node, |a| {
            a.namespace().is_none() && a.name() == "prst" && a.value() == "rect"
        }),
        ("r" | "fld", "t") => part.attributes(node, space),
        (_, "fld") => part.lost(node, LoseEditability),
        _ => part.lost(node, Discard),
    }
}

const SLIDE: &str = "application/vnd.openxmlformats-officedocument.presentationml.slide+xml";
const STRINGS: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml";
const RELS: &str = "application/vnd.openxmlformats-package.relationships+xml";

fn types(
    report: &mut Report<'_>,
    parts: &Parts,
    expected: &BTreeMap<String, &str>,
    taken: &BTreeSet<String>,
) -> Result<()> {
    report.scan(opc::TYPES, parts.text(opc::TYPES)?, |part, node| {
        if node.tag_name().namespace() != Some(opc::NS) {
            return part.lost(node, Discard);
        }
        let known = match (parent(node), node.tag_name().name()) {
            ("", "Types") => return part.plain(node),
            ("Types", "Default") => match node.attribute("Extension") {
                Some("rels") if node.attribute("ContentType") == Some(RELS) => "Extension",
                Some("xml")
                    if matches!(
                        node.attribute("ContentType"),
                        Some("application/xml" | "text/xml")
                    ) =>
                {
                    "Extension"
                }
                Some(extension) if taken.contains(&extension.to_ascii_lowercase()) => "Extension",
                _ => return part.lost(node, Discard),
            },
            ("Types", "Override") => {
                let path = node.attribute("PartName").and_then(|s| s.strip_prefix('/'));
                if path
                    .and_then(|name| expected.get(name))
                    .copied()
                    .is_none_or(|kind| node.attribute("ContentType") != Some(kind))
                {
                    return part.lost(node, Discard);
                }
                "PartName"
            }
            _ => return part.lost(node, Discard),
        };
        part.container(node, |a| {
            a.namespace().is_none() && (a.name() == known || a.name() == "ContentType")
        })
    })
}

fn links(
    report: &mut Report<'_>,
    parts: &Parts,
    path: &str,
    class: Conformance,
    allowed: impl Fn(Node<'_, '_>, &str) -> bool,
) -> Result<()> {
    report.scan(path, parts.text(path)?, |part, node| {
        if node.has_tag_name((relationship::NS, "Relationships")) && node.parent_element().is_none()
        {
            return part.plain(node);
        }
        if node.has_tag_name((relationship::NS, "Relationship"))
            && parent(node) == "Relationships"
            && matches!(node.attribute("TargetMode"), None | Some("Internal"))
            && let Some(kind) = node
                .attribute("Type")
                .and_then(|s| s.strip_prefix(class.rel()))
            && allowed(node, kind)
        {
            part.container(node, |a| {
                a.namespace().is_none()
                    && matches!(a.name(), "Id" | "Type" | "Target" | "TargetMode")
            })
        } else {
            part.lost(node, Discard)
        }
    })
}

fn default_link(node: Node<'_, '_>, kind: &str, app: DocumentApp) -> bool {
    let link = (kind, node.attribute("Id"), node.attribute("Target"));
    match app {
        DocumentApp::Doc => matches!(
            link,
            ("/styles", Some("rId1"), Some("/word/styles.xml"))
                | ("/settings", Some("rId2"), Some("/word/settings.xml"))
        ),
        DocumentApp::Table => false,
        DocumentApp::Show => matches!(
            link,
            (
                "/slideMaster",
                Some("rId1"),
                Some("/ppt/slideMasters/slideMaster1.xml")
            ) | ("/theme", Some("rId3"), Some("/ppt/theme/theme1.xml"))
        ),
    }
}

fn ooxml(
    parts: &Parts,
    blank: &Parts,
    app: DocumentApp,
    taken: Option<&Carried>,
    report: &mut Report<'_>,
) -> Result<()> {
    let book = Opc::open(parts)?;
    let class = book.class;
    let paths = match app {
        DocumentApp::Doc => Vec::new(),
        DocumentApp::Table => sheet::worksheets(&book)?.1,
        DocumentApp::Show => slides::paths(&book)?,
    };
    let mut expected = BTreeMap::new();
    expected.insert(book.main.to_owned(), book.content_type.as_str());
    let mut ids = BTreeSet::new();
    let main = book.xml(book.main)?;
    match app {
        DocumentApp::Doc => report.scan(book.main, main, |part, node| word(part, node, class))?,
        DocumentApp::Table => {
            let doc = xml::parse(main)?;
            let list = sheet::child(doc.root_element(), "sheets")?.ok_or(Error::InvalidXml)?;
            let mut active = None;
            for (index, tab) in sheet::children(list, "sheet").enumerate() {
                ids.insert(
                    tab.attribute((class.rel(), "id"))
                        .ok_or(Error::InvalidXml)?
                        .to_owned(),
                );
                if matches!(tab.attribute("state"), None | Some("visible")) {
                    active.get_or_insert(index);
                }
            }
            report.scan_tree(book.main, &doc, |part, node| {
                workbook(part, node, class, active.unwrap_or(0))
            })?;
        }
        DocumentApp::Show => {
            let doc = xml::parse(main)?;
            for list in xml::children(doc.root_element())
                .filter(|n| n.has_tag_name((class.presentation(), "sldIdLst")))
            {
                for page in
                    xml::children(list).filter(|n| n.has_tag_name((class.presentation(), "sldId")))
                {
                    ids.insert(
                        page.attribute((class.rel(), "id"))
                            .ok_or(Error::InvalidXml)?
                            .to_owned(),
                    );
                }
            }
            report.scan_tree(book.main, &doc, |part, node| {
                presentation(part, node, class)
            })?;
        }
    }
    let mut used = BTreeSet::new();
    let mut slide_links = BTreeSet::new();
    let mut sheet_links = BTreeMap::new();
    let nothing = Carried::default();
    let taken = taken.unwrap_or(&nothing);
    for (index, path) in paths.into_iter().enumerate() {
        let source = book.xml(&path)?;
        if app == DocumentApp::Table {
            let drawn = book
                .single_related(&path, "drawing")?
                .is_some_and(|drawing| taken.parts.contains_key(&drawing));
            let sparks = taken.sparklines.get(index).is_some_and(Option::is_some);
            report.scan_blocks(&path, source, List::Rows, |part, node| {
                if sparks && node.ancestors().any(sheet::holds_sparklines) {
                    return Ok(());
                }
                if sparks
                    && node.has_tag_name((class.sheet(), "extLst"))
                    && node.children().any(sheet::holds_sparklines)
                {
                    return part.plain(node);
                }
                if drawn && node.has_tag_name((class.sheet(), "drawing")) {
                    return part.attributes(node, |a| {
                        a.namespace() == Some(class.rel()) && a.name() == "id"
                    });
                }
                worksheet(part, node, class, &mut used)
            })?;
            let notes = book.single_related(&path, "comments")?;
            if notes.is_some() || drawn {
                sheet_links.insert(relationship::path(&path), (notes.is_some(), drawn));
            }
            if let Some(notes) = notes {
                comments(report, &notes, book.xml(&notes)?, class)?;
                expected.insert(notes, sheet::notes::COMMENTS);
            }
            expected.insert(path, sheet::WORKSHEET);
        } else {
            let mut ordinal = 0;
            report.scan(&path, source, |part, node| {
                slide(part, node, class, index + 1, &mut ordinal)
            })?;
            slide_links.insert(relationship::path(&path));
            expected.insert(path, SLIDE);
        }
    }
    if !used.is_empty() {
        let path = book
            .single_related(book.main, "sharedStrings")?
            .ok_or(Error::InvalidPackage)?;
        shared_strings(report, &path, book.xml(&path)?, class, &used)?;
        expected.insert(path, STRINGS);
    }
    let root_rels = relationship::path("");
    let main_rels = relationship::path(book.main);
    let standard = xml::parse(blank.text(opc::TYPES)?)?;
    let as_new = |path: &str| -> Result<bool> {
        Ok(blank.contains(path)
            && parts.contains(path)
            && parts.bytes(path)? == blank.bytes(path)?)
    };
    let plain_styles = as_new(crate::word::STYLES)?;
    let plain_settings = as_new(crate::word::SETTINGS)?;
    for path in parts.names() {
        if path == opc::TYPES || expected.contains_key(path) || path.ends_with('/') {
            continue;
        }
        if path == root_rels {
            links(report, parts, path, class, |_, kind| {
                kind == "/officeDocument"
            })?;
        } else if path == main_rels {
            links(report, parts, path, class, |node, kind| {
                default_link(node, kind, app)
                    && match kind {
                        "/styles" => plain_styles,
                        "/settings" => plain_settings,
                        _ => true,
                    }
                    || !used.is_empty() && kind == "/sharedStrings"
                    || taken.theme.is_some() && kind == "/theme"
                    || matches!(
                        (app, kind),
                        (DocumentApp::Table, "/worksheet") | (DocumentApp::Show, "/slide")
                    ) && node.attribute("Id").is_some_and(|id| ids.contains(id))
            })?;
        } else if let Some(&(notes, drawn)) = sheet_links.get(path) {
            links(report, parts, path, class, |_, kind| {
                notes && kind == "/comments" || drawn && kind == "/drawing"
            })?;
        } else if let Some(content) = taken.parts.get(path) {
            expected.insert(path.into(), content);
            continue;
        } else if relationship::source(path).is_some_and(|from| taken.parts.contains_key(&from)) {
            expected.insert(path.into(), RELS);
            continue;
        } else if slide_links.contains(path) {
            links(report, parts, path, class, |node, kind| {
                kind == "/slideLayout"
                    && node.attribute("Target") == Some("/ppt/slideLayouts/slideLayout1.xml")
            })?;
        } else if match app {
            DocumentApp::Doc => matches!(path, crate::word::STYLES | crate::word::SETTINGS),
            DocumentApp::Table => false,
            DocumentApp::Show => !matches!(
                path,
                "ppt/presentation.xml"
                    | "ppt/_rels/presentation.xml.rels"
                    | "ppt/slides/slide1.xml"
                    | "ppt/slides/_rels/slide1.xml.rels"
            ),
        } && as_new(path)?
        {
            let declaration = opc::declaration(standard.root_element(), path)?;
            expected.insert(
                path.into(),
                declaration
                    .attribute("ContentType")
                    .ok_or(Error::InvalidPackage)?,
            );
            continue;
        } else {
            report.part(path)?;
            if path.ends_with(".rels") && (path.starts_with("_rels/") || path.contains("/_rels/")) {
                links(report, parts, path, class, |_, _| false)?;
            }
            continue;
        }
        expected.insert(path.into(), RELS);
    }
    let extensions: BTreeSet<_> = taken
        .parts
        .keys()
        .filter_map(|path| path.rsplit_once('.'))
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .collect();
    types(report, parts, &expected, &extensions)
}

fn manifest(part: &mut Markup<'_, '_>, node: Node<'_, '_>) -> Result<()> {
    if node.has_tag_name((MANIFEST, "manifest")) && node.parent_element().is_none() {
        return part.container(node, |a| {
            a.namespace() == Some(MANIFEST) && a.name() == "version"
        });
    }
    let path = node.attribute((MANIFEST, "full-path"));
    if node.has_tag_name((MANIFEST, "file-entry"))
        && parent(node) == "manifest"
        && matches!(path, Some("/" | odf::CONTENT | odf::STYLES))
    {
        part.container(node, |a| {
            a.namespace() == Some(MANIFEST)
                && (matches!(a.name(), "full-path" | "media-type")
                    || a.name() == "version" && path == Some("/"))
        })
    } else {
        part.lost(node, Discard)
    }
}

fn odf_cell(part: &mut Markup<'_, '_>, cell: Node<'_, '_>, merged: bool) -> Result<()> {
    let kind = cell.attribute((OFFICE, "value-type"));
    let key = match kind {
        Some("string") | None => "string-value",
        Some("float" | "percentage" | "currency") => "value",
        Some("date") => "date-value",
        Some("time") => "time-value",
        Some("boolean") => "boolean-value",
        Some("error") => "error",
        _ => "",
    };
    let matrix = odf::sheet::matrix::present(cell);
    let scenario = odf::sheet::scenario::native(cell);
    if matrix || scenario {
        part.report.grouped += 1;
    }
    let formula = scenario
        || cell.has_attribute((TABLE, "formula"))
            && (matrix || odf::sheet::cache::eligible(cell, merged)?)
            && odf::sheet::typed_formula(cell).is_some();
    part.container(cell, |a| match (a.namespace(), a.name()) {
        (Some(TABLE), "number-columns-repeated") => true,
        (Some(TABLE), "number-rows-spanned" | "number-columns-spanned") => merged,
        (Some(TABLE), "number-matrix-rows-spanned" | "number-matrix-columns-spanned") => {
            matrix && formula
        }
        (Some(TABLE), "formula") => formula,
        (Some(OFFICE), "value-type") => {
            matches!(a.value(), "string" | "float" | "boolean" | "error" | "void")
                && (!cell.has_attribute((TABLE, "formula")) || formula)
        }
        (Some(OFFICE), name) => name == key,
        _ => false,
    })?;
    let stored = if kind == Some("void") {
        Some("")
    } else {
        cell.attribute((OFFICE, key))
    };
    if let Some(value) = stored {
        let mut rest = Some(value);
        let mut first = None;
        for p in cell.children().filter(|n| n.has_tag_name((TEXT, "p"))) {
            if first.is_some() {
                rest = rest.and_then(|s| s.strip_prefix('\n'));
            }
            first.get_or_insert(p);
            let display = odf::read_text(p, part.report.display_remaining)?;
            part.report.display_remaining -= display.len();
            rest = rest.and_then(|s| s.strip_prefix(display.as_str()));
        }
        if let Some(p) = first
            && rest != Some("")
        {
            part.lost(p, Discard)?;
        }
    }
    Ok(())
}

fn used_table_styles<'a>(doc: &'a roxmltree::Document<'_>) -> BTreeSet<&'a str> {
    let mut styles = BTreeMap::new();
    let mut pending = Vec::new();
    for node in doc.descendants().filter(Node::is_element) {
        if node.has_tag_name((TABLE, "table"))
            && let Some(name) = node.attribute((TABLE, "style-name"))
        {
            pending.push(name);
        }
        if node.has_tag_name((STYLE, "style"))
            && node.attribute((STYLE, "family")) == Some("table")
            && let (Some(name), Some(parent)) = (
                node.attribute((STYLE, "name")),
                node.attribute((STYLE, "parent-style-name")),
            )
        {
            styles.insert(name, parent);
        }
    }
    let mut used = BTreeSet::new();
    while let Some(name) = pending.pop() {
        if used.insert(name)
            && let Some(&parent) = styles.get(name)
        {
            pending.push(parent);
        }
    }
    used
}

fn odf_table(
    part: &mut Markup<'_, '_>,
    node: Node<'_, '_>,
    used: &BTreeSet<&str>,
    merged: bool,
) -> Result<()> {
    let tag = node.tag_name();
    match (tag.namespace(), parent(node), tag.name()) {
        (Some(OFFICE), "table-cell", "annotation") => {
            part.report.notes += 1;
            part.container(node, |a| {
                a.namespace() == Some(OFFICE) && a.name() == "display"
            })
        }
        (Some(OFFICE), _, "annotation" | "annotation-end") => Err(Error::Unrepresentable),
        (Some(odf::sheet::notes::DC), "annotation", "creator" | "date") => {
            part.attributes(node, |_| false)
        }
        (Some(OFFICE), "document-content", "automatic-styles") => part.plain(node),
        (Some(STYLE), "automatic-styles", "style" | "default-style")
            if node.attribute((STYLE, "family")) == Some("table")
                && (tag.name() == "default-style"
                    || node
                        .attribute((STYLE, "name"))
                        .is_some_and(|n| used.contains(n))) =>
        {
            part.container(node, |a| {
                a.namespace() == Some(STYLE)
                    && matches!(a.name(), "name" | "family" | "parent-style-name")
            })
        }
        (Some(STYLE), "style" | "default-style", "table-properties") => part.container(node, |a| {
            a.namespace() == Some(TABLE) && a.name() == "display"
        }),
        (Some(TABLE), "spreadsheet", "calculation-settings")
            if node
                .parent_element()
                .is_some_and(|p| p.has_tag_name((OFFICE, "spreadsheet"))) =>
        {
            part.container(node, |a| {
                a.namespace() == Some(TABLE) && a.name() == "precision-as-shown"
            })
        }
        (Some(TABLE), "calculation-settings", "null-date" | "iteration")
            if node
                .parent_element()
                .is_some_and(|p| p.has_tag_name((TABLE, "calculation-settings"))) =>
        {
            part.container(node, |a| {
                a.namespace() == Some(TABLE)
                    && matches!(
                        (tag.name(), a.name()),
                        ("null-date", "date-value" | "value-type")
                            | ("iteration", "status" | "steps" | "maximum-difference")
                    )
            })
        }
        (Some(TABLE), "spreadsheet", "table") => part.container(node, |a| {
            a.namespace() == Some(TABLE) && matches!(a.name(), "name" | "display" | "style-name")
        }),
        (Some(TABLE), "table", "table-column") => part.container(node, |a| {
            a.namespace() == Some(TABLE) && a.name() == "number-columns-repeated"
        }),
        (Some(TABLE), "table", "table-row") => part.container(node, |a| {
            a.namespace() == Some(TABLE) && a.name() == "number-rows-repeated"
        }),
        (Some(TABLE), "table-row", "table-cell") => odf_cell(part, node, merged),
        (Some(TABLE), "table-row", "covered-table-cell") if merged => part.container(node, |a| {
            a.namespace() == Some(TABLE) && a.name() == "number-columns-repeated"
        }),
        (Some(TABLE), _, "covered-table-cell") => part.lost(node, Flatten),
        (Some(TABLE), _, "named-range" | "named-expression") => part.lost(node, LoseEditability),
        _ => part.lost(node, Discard),
    }
}

fn odf_slides(
    part: &mut Markup<'_, '_>,
    node: Node<'_, '_>,
    page: &mut usize,
    frame: &mut usize,
) -> Result<()> {
    if node.tag_name().namespace() != Some(DRAW) {
        return part.lost(node, Discard);
    }
    match (parent(node), node.tag_name().name()) {
        ("presentation", "page") => {
            *page += 1;
            part.container(node, |a| {
                a.namespace() == Some(DRAW)
                    && match a.name() {
                        "name" => a.value() == format!("Slide {page}"),
                        "master-page-name" => a.value() == "Default",
                        _ => false,
                    }
            })
        }
        ("page", "frame") => {
            if !node
                .children()
                .any(|child| child.has_tag_name((DRAW, "text-box")))
            {
                return part.lost(node, Discard);
            }
            *frame += 1;
            part.container(node, |a| match (a.namespace(), a.name()) {
                (Some(DRAW), "name") => a.value() == format!("TextBox {frame}"),
                (Some(SVG), "x" | "y" | "width" | "height") => true,
                _ => false,
            })
        }
        ("frame", "text-box") => part.plain(node),
        _ => part.lost(node, Discard),
    }
}

fn odf_text(part: &mut Markup<'_, '_>, node: Node<'_, '_>, app: DocumentApp) -> Result<()> {
    let tag = node.tag_name().name();
    match (parent(node), tag) {
        ("text", "p") if app == DocumentApp::Doc => part.attributes(node, |_| false),
        ("table-cell" | "annotation", "p") if app == DocumentApp::Table => {
            part.attributes(node, |_| false)
        }
        ("text-box", "p") if app == DocumentApp::Show => part.attributes(node, |_| false),
        ("p" | "span", "span") => part.attributes(node, |_| false),
        ("p" | "span", "s") => {
            part.container(node, |a| a.namespace() == Some(TEXT) && a.name() == "c")
        }
        ("p" | "span", "line-break" | "tab") => part.plain(node),
        (_, "a" | "h" | "section" | "list" | "list-item") => part.lost(node, Flatten),
        (
            _,
            "date" | "time" | "page-number" | "page-count" | "word-count" | "file-name"
            | "author-name" | "user-field-get" | "variable-get" | "variable-set" | "expression"
            | "conditional-text" | "bookmark-ref" | "reference-ref" | "sequence" | "sequence-ref"
            | "database-display" | "chapter" | "sheet-name",
        ) => part.lost(node, LoseEditability),
        _ => part.lost(node, Discard),
    }
}

fn opendocument(
    parts: &Parts,
    blank: &Parts,
    app: DocumentApp,
    report: &mut Report<'_>,
) -> Result<()> {
    let mut page = 0;
    let mut frame = 0;
    for path in parts.names() {
        match path {
            odf::MIME => {}
            odf::INDEX => report.scan(path, parts.text(path)?, manifest)?,
            odf::CONTENT => {
                let doc = xml::parse(parts.text(path)?)?;
                let used = if app == DocumentApp::Table {
                    used_table_styles(&doc)
                } else {
                    BTreeSet::new()
                };
                let mut merged = false;
                report.scan_tree(path, &doc, |part, node| {
                    let tag = node.tag_name();
                    match (tag.namespace(), parent(node), tag.name()) {
                        (Some(OFFICE), "", "document-content") => part.container(node, |a| {
                            a.namespace() == Some(OFFICE) && a.name() == "version"
                        }),
                        (Some(OFFICE), "document-content", "body")
                        | (Some(OFFICE), "body", "text" | "spreadsheet" | "presentation") => {
                            part.plain(node)
                        }
                        (Some(TEXT), _, _) => odf_text(part, node, app),
                        _ => match app {
                            DocumentApp::Doc => part.lost(node, Discard),
                            DocumentApp::Table => {
                                if node.has_tag_name((TABLE, "table"))
                                    && parent(node) == "spreadsheet"
                                {
                                    merged = odf::sheet::complete_merges(node)?;
                                }
                                odf_table(part, node, &used, merged)
                            }
                            DocumentApp::Show => odf_slides(part, node, &mut page, &mut frame),
                        },
                    }
                })?;
            }
            _ if path.ends_with('/')
                || blank.contains(path) && blank.bytes(path)? == parts.bytes(path)? => {}
            _ => report.part(path)?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
