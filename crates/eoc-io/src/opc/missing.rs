//! Parts that a relationship names and the file lacks.
//! A stand-in takes the place of each one while the rest is read, and is never written unless an edit fills it.
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{DiagnosticKind, Location, Model, Object, ObjectId, Shape};
use roxmltree::Node;

use super::relationship::{self, COMMENT_EX_NS, Relation, Relations, resolve};
use super::{Opc, TYPES, declaration, override_xml};
use crate::xml::blocks::{Blocks, List};
use crate::xml::{Edits, parse, unqualified};
use crate::{Conformance, DocumentApp, Error, Parts, Result, sheet, slides};

mod unlinked;
pub(crate) use unlinked::{spare, spare_bytes};

/// A crossed box, which a picture frame shows at its own place and size.
pub(crate) const PICTURE: &[u8] = include_bytes!("missing.png");
const MODERN_FAMILY: &str = "http://schemas.microsoft.com/office/2018/10/relationships";
const MODERN_NS: &str = "http://schemas.microsoft.com/office/powerpoint/2018/8/main";
const THREADS_FAMILY: &str = "http://schemas.microsoft.com/office/2017/10/relationships";
const THREADS_NS: &str = "http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments";
/// Macro sheets of Excel 4, which MS-XLSX adds to the standard.
const MACRO_FAMILY: &str = "http://schemas.microsoft.com/office/2006/relationships";
const MACRO_NS: &str = "http://schemas.microsoft.com/office/excel/2006/main";
/// Cell formats that a workbook can have.
const FORMATS: usize = 65_490;

/// A relationship without its part.
pub(crate) struct Gap {
    from: String,
    pub(crate) target: String,
    /// The part that names the missing one, and where.
    part: String,
    place: Range<usize>,
}

/// The name of a relationship type without its family, and whether the family is the plain one.
fn kind(rel: &Relation, class: Conformance) -> (&str, &str) {
    let (family, name) = rel.kind.rsplit_once('/').unwrap_or_default();
    let family = if family == class.rel() { "" } else { family };
    (family, name)
}

/// Word and PowerPoint use one pair of theme fonts and Excel another. Excel 16.0.20625 takes this theme.
fn theme(class: Conformance, app: DocumentApp) -> String {
    let colors = [
        "000000", "FFFFFF", "0E2841", "E8E8E8", "156082", "E97132", "196B24", "0F9ED5", "A02B93",
        "4EA72E", "467886", "96607D",
    ];
    let body = if app == DocumentApp::Table {
        "Aptos Narrow"
    } else {
        "Aptos"
    };
    slides::theme_with(class.drawing(), "Office", &colors, ["Aptos Display", body])
}

struct Source<'a> {
    class: Conformance,
    app: DocumentApp,
    main: &'a str,
    parts: &'a Parts,
    links: &'a Relations,
    kinds: &'a BTreeMap<String, Vec<String>>,
}

impl Source<'_> {
    fn attributes(&self, name: &str, tags: &[&str], key: &str) -> Result<BTreeSet<String>> {
        let w = self.class.word();
        let doc = parse(self.parts.text(name)?)?;
        Ok(doc
            .descendants()
            .filter(|n| n.tag_name().namespace() == Some(w) && tags.contains(&n.tag_name().name()))
            .filter_map(|n| n.attribute((w, key)))
            .map(|value| value.trim().to_owned())
            .filter(|value| value.parse::<i64>().is_ok())
            .collect())
    }

    /// Word 16.0.20625 keeps every note and remark that the text refers to and leaves it empty.
    fn notes(&self, name: &str, entry: &str, tags: &[&str]) -> Result<String> {
        let origin = if entry == "comment" {
            r#" w:author="" w:date="1970-01-01T00:00:00Z""#
        } else {
            ""
        };
        let w = self.class.word();
        let entries: String = self
            .attributes(self.main, tags, "id")?
            .iter()
            .map(|id| format!(r#"<w:{entry} w:id="{id}"{origin}><w:p/></w:{entry}>"#))
            .collect();
        Ok(format!(r#"<w:{name} xmlns:w="{w}">{entries}</w:{name}>"#))
    }

    /// Word 16.0.20625 counts every level in figures and indents each by another half inch.
    fn numbering(&self) -> Result<String> {
        let w = self.class.word();
        let mut ids = BTreeSet::new();
        for rel in self
            .links
            .get(self.main)
            .into_iter()
            .flat_map(BTreeMap::values)
        {
            let (family, name) = kind(rel, self.class);
            let text = family.is_empty()
                && matches!(
                    name,
                    "styles" | "header" | "footer" | "footnotes" | "endnotes" | "comments"
                );
            if text
                && !rel.external
                && let Ok(path) = resolve(self.main, &rel.target)
                && self.parts.contains(&path)
            {
                ids.extend(self.attributes(&path, &["numId"], "val")?);
            }
        }
        ids.extend(self.attributes(self.main, &["numId"], "val")?);
        let levels: String = (0..9)
            .map(|i| {
                format!(
                    r#"<w:lvl w:ilvl="{i}"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%{}."/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{}" w:hanging="720"/></w:pPr></w:lvl>"#,
                    i + 1,
                    720 * (i + 1)
                )
            })
            .collect();
        let lists: String = ids
            .iter()
            .filter(|id| *id != "0")
            .map(|id| format!(r#"<w:num w:numId="{id}"><w:abstractNumId w:val="0"/></w:num>"#))
            .collect();
        Ok(format!(
            r#"<w:numbering xmlns:w="{w}"><w:abstractNum w:abstractNumId="0"><w:multiLevelType w:val="multilevel"/>{levels}</w:abstractNum>{lists}</w:numbering>"#
        ))
    }

    /// The formats, differences and shared texts that the sheets name, so that their numbers stay valid.
    fn cells(&self) -> Result<[usize; 3]> {
        let (mut formats, mut differences, mut texts, mut named) = (1, 0, 0, 0);
        let index = |node: Node<'_, '_>, key| {
            unqualified(node, key)
                .and_then(|attr| attr.value().trim().parse::<usize>().ok())
                .map_or(0, |index| index.saturating_add(1))
        };
        for rel in self
            .links
            .get(self.main)
            .into_iter()
            .flat_map(BTreeMap::values)
        {
            let Ok(path) = resolve(self.main, &rel.target) else {
                continue;
            };
            if kind(rel, self.class) != ("", "worksheet") || !self.parts.contains(&path) {
                continue;
            }
            let body = Blocks::split(self.parts.text(&path)?, List::Rows)?;
            let frame = body.frame();
            let doc = body.parse(&frame)?;
            for node in doc.descendants().filter(Node::is_element) {
                differences = differences.max(index(node, "dxfId"));
                if node.has_tag_name((self.class.sheet(), "col")) {
                    formats = formats.max(index(node, "style"));
                }
            }
            body.visit(&path, doc.root_element(), |rows, first, _| {
                let mut count = 0;
                for node in rows.descendants().filter(Node::is_element) {
                    match node.tag_name().name() {
                        "row" => {
                            count += 1;
                            formats = formats.max(index(node, "s"));
                        }
                        "c" => {
                            formats = formats.max(index(node, "s"));
                            if sheet::strings::kind(node) == "s" {
                                named += 1;
                                let text = sheet::child(node, "v")?.and_then(|v| v.text());
                                let at = text.and_then(|v| v.trim().parse::<usize>().ok());
                                texts = texts.max(at.map_or(0, |at| at.saturating_add(1)));
                            }
                        }
                        _ => {}
                    }
                }
                Ok(first + count)
            })?;
        }
        // A table of shared texts never has more entries than cells that name one.
        Ok([
            formats.min(FORMATS),
            differences.min(FORMATS),
            texts.min(named),
        ])
    }

    /// The frames of a master page as Office places them, for its own slide size.
    fn frames(&self) -> Result<String> {
        let a = self.class.drawing();
        let doc = parse(self.parts.text(self.main)?)?;
        let size = doc
            .descendants()
            .find(|n| n.has_tag_name((self.class.presentation(), "sldSz")));
        let side = |key, default| {
            size.and_then(|n| n.attribute(key)?.parse::<i64>().ok())
                .filter(|side| (1..=i64::from(u32::MAX)).contains(side))
                .unwrap_or(default)
        };
        let (width, height) = (side("cx", 12_192_000), side("cy", 6_858_000));
        Ok([
            ("title", [838_200, 365_125, 10_515_600, 1_325_563]),
            ("body", [838_200, 1_825_625, 10_515_600, 4_351_338]),
            ("dt", [838_200, 6_356_350, 2_743_200, 365_125]),
            ("ftr", [4_038_600, 6_356_350, 4_114_800, 365_125]),
            ("sldNum", [8_610_600, 6_356_350, 2_743_200, 365_125]),
        ]
        .into_iter()
        .zip(1..)
        .map(|((kind, [x, y, cx, cy]), index)| {
            let across = |at: i64| at * width / 12_192_000;
            let down = |at: i64| at * height / 6_858_000;
            let frame = format!(
                r#"<a:xfrm xmlns:a="{a}"><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/></a:xfrm>"#,
                across(x),
                down(y),
                across(cx).max(1),
                down(cy).max(1)
            );
            self.placeholder(index, Some(kind), &frame)
        })
        .collect())
    }

    fn placeholder(&self, index: u32, kind: Option<&str>, frame: &str) -> String {
        let a = self.class.drawing();
        let kind = kind.map_or(String::new(), |kind| format!(r#" type="{kind}""#));
        format!(
            r#"<p:sp><p:nvSpPr><p:cNvPr id="{}" name=""/><p:cNvSpPr/><p:nvPr><p:ph{kind} idx="{index}"/></p:nvPr></p:nvSpPr><p:spPr>{frame}</p:spPr><p:txBody><a:bodyPr xmlns:a="{a}"/><a:p xmlns:a="{a}"/></p:txBody></p:sp>"#,
            u64::from(index) + 2
        )
    }

    /// The placeholders that the slides of a missing layout fill. Their frames come from the master page.
    fn filled(&self, layout: &str) -> Result<String> {
        const KINDS: [&str; 16] = [
            "title", "body", "ctrTitle", "subTitle", "dt", "sldNum", "ftr", "hdr", "obj", "chart",
            "tbl", "clipArt", "dgm", "media", "sldImg", "pic",
        ];
        let mut found = BTreeMap::new();
        for (from, links) in self.links {
            let uses = links.values().any(|rel| {
                kind(rel, self.class) == ("", "slideLayout")
                    && resolve(from, &rel.target).is_ok_and(|path| path == layout)
            });
            let page = links
                .values()
                .all(|rel| kind(rel, self.class) != ("", "slideMaster"));
            if !uses || !page || !self.parts.contains(from) {
                continue;
            }
            let doc = parse(self.parts.text(from)?)?;
            for node in doc
                .descendants()
                .filter(|n| n.has_tag_name((self.class.presentation(), "ph")))
            {
                let index = node
                    .attribute("idx")
                    .map_or(Some(0), |idx| idx.parse().ok());
                let role = node.attribute("type");
                if let Some(index) = index.filter(|index| *index != u32::MAX)
                    && role.is_none_or(|role| KINDS.contains(&role))
                {
                    found
                        .entry(index)
                        .or_insert_with(|| self.placeholder(index, role, ""));
                }
            }
        }
        Ok(found.into_values().collect())
    }

    /// A slide names the part with its remarks, which is still there when the slide is not.
    fn remarks(&self, slide: &str) -> Result<String> {
        const USE: &str = "{6950BFC3-D8DA-4A85-94F7-54DA5524770B}";
        let r = Conformance::Transitional.rel();
        self.links
            .get(slide)
            .into_iter()
            .flatten()
            .find(|(_, rel)| kind(rel, self.class) == (MODERN_FAMILY, "comments"))
            .map_or(Ok(String::new()), |(id, _)| {
                Ok(format!(
                    r#"<p:extLst><p:ext uri="{USE}"><p188:commentRel xmlns:p188="{MODERN_NS}" xmlns:r="{r}" r:id="{}"/></p:ext></p:extLst>"#,
                    crate::xml::escape(id)?
                ))
            })
    }

    /// The content type of a missing part, when the file has lost that entry as well.
    fn content(&self, rel: &Relation) -> Option<String> {
        const OFFICE: &str = "application/vnd.openxmlformats-officedocument";
        Some(match (self.app, kind(rel, self.class)) {
            (_, ("", "image")) => "image/png".into(),
            (_, ("", "theme")) => format!("{OFFICE}.theme+xml"),
            (_, ("", "chart")) => crate::chart::CHART.into(),
            (_, ("", "vmlDrawing")) => format!("{OFFICE}.vmlDrawing"),
            (_, ("", "drawing")) => format!("{OFFICE}.drawing+xml"),
            (_, (THREADS_FAMILY, "person")) => "application/vnd.ms-excel.person+xml".into(),
            (_, (THREADS_FAMILY, "threadedComment")) => {
                "application/vnd.ms-excel.threadedcomments+xml".into()
            }
            (_, (MODERN_FAMILY, name)) => format!("application/vnd.ms-powerpoint.{name}+xml"),
            (_, (MACRO_FAMILY, "xlMacrosheet")) => "application/vnd.ms-excel.macrosheet+xml".into(),
            (_, (MACRO_FAMILY, "xlIntlMacrosheet")) => {
                "application/vnd.ms-excel.intlmacrosheet+xml".into()
            }
            (app, ("" | relationship::COMMENT_EX_REL, name)) => {
                let family = match app {
                    DocumentApp::Doc => "wordprocessingml",
                    DocumentApp::Table => "spreadsheetml",
                    DocumentApp::Show => "presentationml",
                };
                format!("{OFFICE}.{family}.{name}+xml")
            }
            _ => return None,
        })
    }

    fn body(&self, target: &str, rel: &Relation) -> Result<Option<Vec<u8>>> {
        let class = self.class;
        let (w, s, p) = (class.word(), class.sheet(), class.presentation());
        let (a, r) = (class.drawing(), class.rel());
        let c = crate::chart::namespace(class);
        let tree = slides::EMPTY_TREE;
        let map = slides::COLOR_MAP;
        let text = match (self.app, kind(rel, class)) {
            (_, ("", "image")) => return Ok(Some(PICTURE.to_vec())),
            (app, ("", "theme")) => theme(class, app),
            (_, ("", "chart")) => format!(r#"<c:chartSpace xmlns:c="{c}"/>"#),
            (DocumentApp::Doc, ("", name @ ("header" | "footer"))) => {
                let tag = if name == "header" { "hdr" } else { "ftr" };
                format!(r#"<w:{tag} xmlns:w="{w}"><w:p/></w:{tag}>"#)
            }
            (DocumentApp::Doc, ("", "footnotes")) => {
                self.notes("footnotes", "footnote", &["footnoteReference"])?
            }
            (DocumentApp::Doc, ("", "endnotes")) => {
                self.notes("endnotes", "endnote", &["endnoteReference"])?
            }
            (DocumentApp::Doc, ("", "comments")) => {
                let tags = ["commentReference", "commentRangeStart", "commentRangeEnd"];
                self.notes("comments", "comment", &tags)?
            }
            (DocumentApp::Doc, ("", "numbering")) => self.numbering()?,
            (DocumentApp::Doc, ("", "settings")) => format!(r#"<w:settings xmlns:w="{w}"/>"#),
            // The text of Word 16.0.20625 without styles: Aptos of 12 points, 8 points below and 1.16 lines.
            (DocumentApp::Doc, ("", "styles")) => format!(
                r#"<w:styles xmlns:w="{w}"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Aptos" w:hAnsi="Aptos" w:eastAsia="Aptos"/><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="160" w:line="278" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults></w:styles>"#
            ),
            (DocumentApp::Doc, (relationship::COMMENT_EX_REL, "commentsExtended")) => {
                format!(r#"<w15:commentsEx xmlns:w15="{COMMENT_EX_NS}"/>"#)
            }
            (DocumentApp::Table, ("", "worksheet")) => {
                format!(r#"<worksheet xmlns="{s}"><sheetData/></worksheet>"#)
            }
            (DocumentApp::Table, ("", name @ ("chartsheet" | "dialogsheet"))) => {
                format!(r#"<{name} xmlns="{s}"/>"#)
            }
            (DocumentApp::Table, (MACRO_FAMILY, "xlMacrosheet" | "xlIntlMacrosheet")) => {
                format!(
                    r#"<xm:macrosheet xmlns:xm="{MACRO_NS}" xmlns="{s}"><sheetData/></xm:macrosheet>"#
                )
            }
            (DocumentApp::Table, ("", "styles")) => {
                let [formats, differences, _] = self.cells()?;
                let formats = r#"<xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>"#
                    .repeat(formats);
                let differences = "<dxf/>".repeat(differences);
                format!(
                    r#"<styleSheet xmlns="{s}"><fonts count="1"><font><sz val="11"/><color theme="1"/><name val="Aptos Narrow"/><family val="2"/><scheme val="minor"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs>{formats}</cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles><dxfs>{differences}</dxfs></styleSheet>"#
                )
            }
            (DocumentApp::Table, ("", "sharedStrings")) => format!(
                r#"<sst xmlns="{s}">{}</sst>"#,
                "<si><t/></si>".repeat(self.cells()?[2])
            ),
            (DocumentApp::Table, ("", "drawing")) => {
                format!(
                    r#"<xdr:wsDr xmlns:xdr="{}"/>"#,
                    sheet::drawings::namespace(class)
                )
            }
            (_, ("", "vmlDrawing")) => "<xml/>".into(),
            (DocumentApp::Table, ("", "comments")) => {
                format!(r#"<comments xmlns="{s}"><authors/><commentList/></comments>"#)
            }
            (DocumentApp::Table, (THREADS_FAMILY, "threadedComment")) => {
                format!(r#"<ThreadedComments xmlns="{THREADS_NS}"/>"#)
            }
            (DocumentApp::Table, (THREADS_FAMILY, "person")) => {
                format!(r#"<personList xmlns="{THREADS_NS}"/>"#)
            }
            (DocumentApp::Table, ("", "pivotTable")) => {
                format!(r#"<pivotTableDefinition xmlns="{s}"/>"#)
            }
            (
                DocumentApp::Table,
                ("", name @ ("pivotCacheDefinition" | "pivotCacheRecords" | "table" | "calcChain")),
            ) => format!(r#"<{name} xmlns="{s}"/>"#),
            (DocumentApp::Show, ("", "slide")) => {
                let remarks = self.remarks(target)?;
                format!(r#"<p:sld xmlns:p="{p}"><p:cSld>{tree}</p:cSld>{remarks}</p:sld>"#)
            }
            (DocumentApp::Show, ("", "slideLayout")) => {
                let tree = holding(tree, &self.filled(target)?);
                format!(r#"<p:sldLayout xmlns:p="{p}"><p:cSld>{tree}</p:cSld></p:sldLayout>"#)
            }
            (DocumentApp::Show, ("", "slideMaster")) => {
                let layouts: String = self
                    .links
                    .get(target)
                    .into_iter()
                    .flatten()
                    .filter(|(_, rel)| kind(rel, class) == ("", "slideLayout"))
                    .zip(4_000_000_000u32..)
                    .map(|((id, _), number)| {
                        Ok(format!(
                            r#"<p:sldLayoutId id="{number}" r:id="{}"/>"#,
                            crate::xml::escape(id)?
                        ))
                    })
                    .collect::<Result<_>>()?;
                let tree = holding(tree, &self.frames()?);
                format!(
                    r#"<p:sldMaster xmlns:p="{p}" xmlns:r="{r}"><p:cSld>{tree}</p:cSld>{map}<p:sldLayoutIdLst>{layouts}</p:sldLayoutIdLst></p:sldMaster>"#
                )
            }
            (DocumentApp::Show, ("", "notesSlide")) => {
                format!(r#"<p:notes xmlns:p="{p}"><p:cSld>{tree}</p:cSld></p:notes>"#)
            }
            (DocumentApp::Show, ("", name @ ("notesMaster" | "handoutMaster"))) => {
                format!(r#"<p:{name} xmlns:p="{p}"><p:cSld>{tree}</p:cSld>{map}</p:{name}>"#)
            }
            (DocumentApp::Show, ("", "comments")) => format!(r#"<p:cmLst xmlns:p="{p}"/>"#),
            (DocumentApp::Show, ("", "commentAuthors")) => {
                format!(r#"<p:cmAuthorLst xmlns:p="{p}"/>"#)
            }
            (DocumentApp::Show, (MODERN_FAMILY, "comments")) => {
                format!(r#"<p188:cmLst xmlns:p188="{MODERN_NS}"/>"#)
            }
            (DocumentApp::Show, (MODERN_FAMILY, "authors")) => {
                format!(r#"<p188:authorLst xmlns:p188="{MODERN_NS}"/>"#)
            }
            (DocumentApp::Show, ("", "presProps")) => {
                format!(r#"<p:presentationPr xmlns:p="{p}"/>"#)
            }
            (DocumentApp::Show, ("", "viewProps")) => format!(r#"<p:viewPr xmlns:p="{p}"/>"#),
            (DocumentApp::Show, ("", "tableStyles")) => format!(
                r#"<a:tblStyleLst xmlns:a="{a}" def="{{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}}"/>"#
            ),
            _ => return Ok(None),
        };
        Ok(Some(text.into_bytes()))
    }
}

fn holding(tree: &str, shapes: &str) -> String {
    tree.replace("</p:spTree>", &format!("{shapes}</p:spTree>"))
}

/// Gives parts the names that the relationships use for them, as the case of letters makes no
/// difference between the names of parts. Returns whether a name changed.
fn respell(parts: &mut Parts, links: &Relations) -> Result<bool> {
    let mut stored = BTreeMap::new();
    for name in parts.names() {
        stored
            .entry(name.to_ascii_lowercase())
            .and_modify(|name| *name = None)
            .or_insert(Some(name.to_owned()));
    }
    let targets = links.iter().flat_map(|(from, all)| {
        let inside = all.values().filter(|rel| !rel.external);
        inside.filter_map(|rel| resolve(from, &rel.target).ok())
    });
    let mut used = BTreeSet::from([relationship::path("")]);
    for target in targets {
        used.insert(relationship::path(&target));
        used.insert(target);
    }
    let mut changed = false;
    for name in used.iter().filter(|name| !name.is_empty()) {
        if parts.contains(name) {
            continue;
        }
        if let Some(Some(old)) = stored.get(&name.to_ascii_lowercase())
            && !used.contains(old)
            && parts.contains(old)
        {
            parts.rename(old, name)?;
            changed = true;
        }
    }
    Ok(changed)
}

/// Puts a stand-in in the place of every part that is named and missing.
pub(crate) fn fill(parts: &mut Parts) -> Result<()> {
    if !parts.contains(TYPES) {
        return Ok(());
    }
    let mut links = relationship::read(parts)?;
    while respell(parts, &links)? {
        links = relationship::read(parts)?;
    }
    let mut gaps = Vec::new();
    let mut bodies = BTreeMap::new();
    let Some((class, main)) = main(parts, &links) else {
        return Ok(());
    };
    let Some(app) = application(parts, class, &main)? else {
        return Ok(());
    };
    let kinds = unlinked::kinds(parts)?;
    let source = Source {
        class,
        app,
        main: &main,
        parts,
        links: &links,
        kinds: &kinds,
    };
    let relinked = source.relinked()?;
    for (from, found) in relinked {
        parts.stand_in(
            &relationship::path(&from),
            unlinked::written(&found)?.into_bytes(),
        )?;
        if parts.contains(&from) {
            parts.note_unlinked(&from, "");
        }
        links.insert(from, found);
    }
    let source = Source {
        class,
        app,
        main: &main,
        parts,
        links: &links,
        kinds: &kinds,
    };
    let mut seen = BTreeSet::from([String::new()]);
    let mut waiting = vec![String::new()];
    while let Some(from) = waiting.pop() {
        for (id, rel) in links.get(&from).into_iter().flatten() {
            let Ok(target) = resolve(&from, &rel.target) else {
                continue;
            };
            if rel.external {
                continue;
            }
            if !parts.contains(&target) {
                let name = kind(rel, class).1;
                let page = || {
                    links.get(&main).into_iter().flatten().any(|(_, rel)| {
                        kind(rel, class) == ("", "slide")
                            && resolve(&main, &rel.target).is_ok_and(|path| path == target)
                    })
                };
                // Links, media and jumps to a slide are read without their target and reported in their place.
                let link = matches!(name, "hyperlink" | "audio" | "video" | "media" | "track");
                if link || name == "slide" && !page() {
                    continue;
                }
                if !bodies.contains_key(&target) {
                    let body = source.body(&target, rel)?;
                    bodies.insert(target.clone(), body.zip(source.content(rel)));
                }
                // A link that was only inferred is reported with the part that lost it.
                if !parts.absent(&relationship::path(&from)) {
                    gaps.push((from.clone(), id.clone(), target.clone()));
                }
            }
            if seen.insert(target.clone()) {
                waiting.push(target);
            }
        }
    }
    for stray in source.stray(&seen) {
        parts.note_unlinked(&stray, "");
    }
    let gaps = gaps
        .into_iter()
        .map(|(from, id, target)| {
            let name = relationship::path(&from);
            let doc = parse(parts.text(&name)?)?;
            let place = doc
                .root_element()
                .children()
                .find(|n| {
                    n.has_tag_name((relationship::NS, "Relationship"))
                        && n.attribute("Id") == Some(id.as_str())
                })
                .ok_or(Error::InvalidPackage)?
                .range();
            eprintln!("stage=part_missing name={target} source={from}");
            Ok(Gap {
                part: relationship::path(&from),
                from,
                target,
                place,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let source = parts.text(TYPES)?;
    let types = parse(source)?;
    let root = types.root_element();
    let mut edits = Edits::default();
    let mut untyped = false;
    for (name, body) in &bodies {
        let declared = declaration(root, name)
            .ok()
            .and_then(|node| node.attribute("ContentType"));
        if let Some((_, content)) = body
            && matches!(declared, None | Some("application/xml" | "text/xml"))
        {
            edits.append(root, override_xml(name, content)?)?;
            untyped = true;
        }
    }
    let typed = untyped.then(|| edits.apply(source)).transpose()?;
    drop(types);
    if let Some(typed) = typed {
        parts.stand_in(TYPES, typed.into_bytes())?;
    }
    for (name, body) in bodies {
        if let Some((body, _)) = body {
            parts.stand_in(&name, body)?;
        }
    }
    parts.gaps = gaps.into();
    Ok(())
}

fn application(parts: &Parts, class: Conformance, main: &str) -> Result<Option<DocumentApp>> {
    let types = parse(parts.text(TYPES)?)?;
    Ok(declaration(types.root_element(), main)
        .ok()
        .and_then(|node| node.attribute("ContentType"))
        .and_then(|content| super::identify(content, class).ok())
        .map(|input| input.app()))
}

fn main(parts: &Parts, links: &Relations) -> Option<(Conformance, String)> {
    links.get("")?.values().find_map(|rel| {
        let class = [Conformance::Transitional, Conformance::Strict]
            .into_iter()
            .find(|&class| rel.matches(class, "officeDocument"))?;
        Some((class, rel.internal("", parts).ok()?))
    })
}

/// Names the missing parts that belong to no page. Called before the first page is read.
pub(crate) fn report_document(book: &Opc<'_>, model: &mut Model) -> Result<()> {
    let pages = pages(book)?;
    for gap in book.parts.gaps.iter() {
        if page(book, &pages, &gap.from, &gap.target).is_none() {
            model.report(DiagnosticKind::BrokenLink, gap.location(None))?;
        }
    }
    for (from, id) in book.parts.unlinked() {
        if page(book, &pages, &from, &from).is_none() {
            let place = unlinked::place(book, &from, &id)?;
            model.report(DiagnosticKind::BrokenLink, place)?;
            book.parts.settle_unlinked(&from);
        }
    }
    Ok(())
}

/// Names the missing parts of the pages that the model holds, the first of which is start.
pub(crate) fn report_pages(book: &Opc<'_>, model: &mut Model, start: usize) -> Result<()> {
    let pages = pages(book)?;
    let mut found = Vec::new();
    for gap in book.parts.gaps.iter() {
        if let Some(page) = page(book, &pages, &gap.from, &gap.target) {
            found.push((page, gap.location(None)));
        }
    }
    for (from, id) in book.parts.unlinked() {
        match page(book, &pages, &from, &from) {
            Some(page) if page >= start && page < start + held(book, model) => {
                found.push((page, unlinked::place(book, &from, &id)?));
            }
            Some(_) => continue,
            None => {
                let place = unlinked::place(book, &from, &id)?;
                model.report(DiagnosticKind::BrokenLink, place)?;
            }
        }
        book.parts.settle_unlinked(&from);
    }
    if found.is_empty() {
        return Ok(());
    }
    for (page, location) in found {
        let Some(index) = page.checked_sub(start) else {
            continue;
        };
        if book.input.app() == DocumentApp::Show {
            if let Some(&slide) = model.slides().get(index) {
                model.report_slide(slide, DiagnosticKind::BrokenLink, location)?;
            }
        } else if let (Some(&table), Location::Source { part, bytes, .. }) =
            (model.order().get(index), location)
        {
            let location = Location::Source {
                part,
                bytes,
                object: Some(table),
            };
            model.report(DiagnosticKind::BrokenLink, location)?;
        }
    }
    Ok(())
}

/// The number of pages in the model.
fn held(book: &Opc<'_>, model: &Model) -> usize {
    match book.input.app() {
        DocumentApp::Show => model.slides().len(),
        _ => model.order().len(),
    }
}

/// Names the pictures that are shown as a crossed box.
pub(crate) fn report_boxes(parts: &Parts, model: &mut Model) -> Result<()> {
    if parts.gaps.is_empty() && !parts.lost_links() {
        return Ok(());
    }
    let boxes: Vec<_> = model
        .order()
        .iter()
        .copied()
        .filter(|&id| {
            matches!(model.object(id), Ok(Object::Drawing(drawing))
                if matches!(&drawing.shape, Shape::Picture(picture) if picture.data.bytes() == PICTURE))
        })
        .collect();
    for id in boxes {
        model.report(DiagnosticKind::BrokenLink, Location::Object(id))?;
    }
    Ok(())
}

impl Gap {
    /// A part that the list of an OpenDocument package or one of its frames names.
    pub(crate) fn listed(part: &str, target: &str, place: Range<usize>) -> Self {
        Self {
            from: part.to_owned(),
            target: target.to_owned(),
            part: part.to_owned(),
            place,
        }
    }

    pub(crate) fn location(&self, object: Option<ObjectId>) -> Location {
        Location::Source {
            part: self.part.as_str().into(),
            bytes: self.place.clone(),
            object,
        }
    }
}

fn pages(book: &Opc<'_>) -> Result<Vec<String>> {
    if book.parts.gaps.is_empty() && !book.parts.lost_links() {
        return Ok(Vec::new());
    }
    match book.input.app() {
        DocumentApp::Doc => Ok(Vec::new()),
        DocumentApp::Table => Ok(sheet::worksheets(book)?.1),
        DocumentApp::Show => slides::paths(book),
    }
}

/// The page that leads to a missing part, directly or through other parts.
fn page(book: &Opc<'_>, pages: &[String], from: &str, target: &str) -> Option<usize> {
    let index = |path: &str| pages.iter().position(|page| page == path);
    let mut owner = from;
    if let Some(page) = index(target).or_else(|| index(owner)) {
        return Some(page);
    }
    for _ in 0..8 {
        owner = book.links.iter().find_map(|(from, links)| {
            links
                .values()
                .any(|rel| {
                    !rel.external && resolve(from, &rel.target).is_ok_and(|path| path == owner)
                })
                .then_some(from.as_str())
        })?;
        if let Some(page) = index(owner) {
            return Some(page);
        }
    }
    None
}
