use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{Model, SlideId};
use roxmltree::Node;

use super::Graft;
use crate::opc::{self, Opc, TYPES, attach, declaration, override_xml, relationship};
use crate::xml::{self, Edits, escape, parse};
use crate::{Error, Parts, Result, slides};

const RELS: &str = "application/vnd.openxmlformats-package.relationships+xml";
const SLIDE: &str = "application/vnd.openxmlformats-officedocument.presentationml.slide+xml";
const JUMP: &str = "ppaction://hlinksldjump";

pub(super) struct Join {
    pub parts: Parts,
    pub model: Model,
    pub names: BTreeSet<String>,
}

pub(super) fn reserved(parts: &Parts) -> Result<BTreeSet<String>> {
    let book = Opc::open(parts)?;
    let types = parse(parts.text(TYPES)?)?;
    Ok(attach::reserved_parts(&book, parts, types.root_element()))
}

/// Finds an unused part name in the same directory. Names compare without case in a package.
pub(super) fn vacant(path: &str, reserved: &mut BTreeSet<String>) -> Result<String> {
    let (stem, extension) = path.rsplit_once('.').ok_or(Error::InvalidPackage)?;
    let stem = stem.trim_end_matches(|c: char| c.is_ascii_digit());
    let name = std::iter::once(path.to_owned())
        .chain((1..=u32::from(u16::MAX)).map(|n| format!("{stem}{n}.{extension}")))
        .find(|name| {
            !reserved.contains(&name.to_ascii_lowercase())
                && !reserved.contains(&relationship::path(name).to_ascii_lowercase())
        })
        .ok_or(Error::Limit)?;
    reserved.insert(name.to_ascii_lowercase());
    Ok(name)
}

pub(super) fn pages(graft: &Graft) -> Result<BTreeMap<SlideId, String>> {
    let book = Opc::open(&graft.donor)?;
    let paths = slides::paths(&book)?;
    let ids = graft.base.model().slides();
    if ids.len() != paths.len() {
        return Err(Error::InvalidSlideIndex);
    }
    Ok(ids.iter().copied().zip(paths).collect())
}

pub(super) struct Jump {
    pub bytes: std::ops::Range<usize>,
    /// The model holds this action and reports it when it is lost.
    pub known: bool,
    /// The action needs no page or show of the source file.
    pub relative: bool,
    /// The target page part, when it exists.
    pub target: Option<String>,
}

/// Actions that stay inside a presentation.
pub(super) fn jumps(book: &Opc<'_>, path: &str, root: Node<'_, '_>) -> Result<Vec<Jump>> {
    let (a, r) = (book.class.drawing(), book.class.rel());
    let mut result = Vec::new();
    for node in root.descendants().filter(|n| {
        n.tag_name().namespace() == Some(a)
            && matches!(
                n.tag_name().name(),
                "hlinkClick" | "hlinkHover" | "hlinkMouseOver"
            )
    }) {
        let action = xml::unqualified(node, "action").map_or("", |a| a.value());
        let name = action.split_once('?').map_or(action, |(name, _)| name);
        let edge = node
            .attribute((r, "id"))
            .and_then(|id| book.links.get(path)?.get(id));
        let slide = edge.is_some_and(|edge| edge.matches(book.class, "slide"));
        let custom = name == "ppaction://customshow";
        let show = name == "ppaction://hlinkshowjump";
        if !slide && name != JUMP && !custom && !show {
            continue;
        }
        let relative = show && opc::pages::show_action(action);
        let target = edge
            .filter(|_| slide)
            .and_then(|edge| edge.internal(path, book.parts).ok());
        let shape = node.has_tag_name((a, "hlinkClick"))
            && node
                .parent_element()
                .is_some_and(|n| n.tag_name().name() == "cNvPr");
        result.push(Jump {
            bytes: node.range(),
            known: shape && (relative || target.is_some() || opc::pages::holds(book, action)?),
            relative,
            target,
        });
    }
    Ok(result)
}

// A sound whose file is missing cannot be copied. The model reports it.
fn silent(book: &Opc<'_>, path: &str, node: Node<'_, '_>) -> bool {
    let p = book.class.presentation();
    node.has_tag_name((p, "sndAc"))
        && node
            .descendants()
            .filter(|n| n.has_tag_name((p, "snd")))
            .filter_map(|n| n.attribute((book.class.rel(), "embed")))
            .any(|id| {
                book.links
                    .get(path)
                    .and_then(|links| links.get(id))
                    .is_none_or(|edge| !edge.external && edge.internal(path, book.parts).is_err())
            })
}

struct Import<'a, 'p> {
    book: &'a Opc<'p>,
    out: &'a mut Parts,
    map: BTreeMap<String, String>,
    reserved: &'a mut BTreeSet<String>,
    names: &'a mut BTreeSet<String>,
    types: &'a mut String,
}

impl Import<'_, '_> {
    fn declare(&mut self, name: &str, kind: &str) -> Result<()> {
        self.types.push_str(&override_xml(name, kind)?);
        self.names.insert(name.to_owned());
        Ok(())
    }

    fn kind(&self, path: &str) -> Result<String> {
        let types = parse(self.book.xml(TYPES)?)?;
        Ok(declaration(types.root_element(), path)?
            .attribute("ContentType")
            .ok_or(Error::InvalidPackage)?
            .to_owned())
    }

    fn part(&mut self, path: &str) -> Result<String> {
        if let Some(name) = self.map.get(path) {
            return Ok(name.clone());
        }
        let name = vacant(path, self.reserved)?;
        self.map.insert(path.to_owned(), name.clone());
        let kind = self.kind(path)?;
        if kind.ends_with("presentationml.slide+xml")
            || kind.ends_with("presentation.main+xml")
            || kind.ends_with("template.main+xml")
            || kind.ends_with("slideshow.main+xml")
        {
            return Err(Error::Unrepresentable);
        }
        self.store(&name, &kind, self.book.parts.bytes(path)?.to_vec())?;
        self.edges(path, &name, |_, _| Ok(None))?;
        Ok(name)
    }

    fn store(&mut self, name: &str, kind: &str, data: Vec<u8>) -> Result<()> {
        self.out.add_bytes(name, data)?;
        self.declare(name, kind)
    }

    // The callback may supply another target. An empty target drops the relationship.
    fn edges(
        &mut self,
        from: &str,
        to: &str,
        choose: impl Fn(&str, &relationship::Relation) -> Result<Option<String>>,
    ) -> Result<()> {
        let path = relationship::path(from);
        if !self.book.parts.contains(&path) {
            return Ok(());
        }
        let source = self.book.xml(&path)?;
        let doc = parse(source)?;
        let mut edits = Edits::default();
        for node in doc
            .root_element()
            .children()
            .filter(|n| n.has_tag_name((relationship::NS, "Relationship")))
        {
            let id = node.attribute("Id").ok_or(Error::InvalidPackage)?;
            let edge = self
                .book
                .links
                .get(from)
                .and_then(|links| links.get(id))
                .ok_or(Error::InvalidPackage)?;
            let target = match choose(id, edge)? {
                Some(target) if target.is_empty() => {
                    edits.replace(node.range(), String::new());
                    continue;
                }
                Some(target) => target,
                None if edge.external || edge.target.starts_with('#') => continue,
                None => {
                    let (file, _) = edge.target.split_once('#').unwrap_or((&edge.target, ""));
                    let full = relationship::resolve(from, file)?;
                    if !self.book.parts.contains(&full) {
                        return Err(Error::Unrepresentable);
                    }
                    self.part(&full)?
                }
            };
            let fragment = edge
                .target
                .split_once('#')
                .map_or(String::new(), |(_, tail)| format!("#{tail}"));
            let attr = xml::unqualified(node, "Target").ok_or(Error::InvalidPackage)?;
            edits.replace(
                attr.range_value(),
                format!("/{}{}", escape(&target)?, escape(&fragment)?),
            );
        }
        let name = relationship::path(to);
        self.out.add(&name, edits.apply(source)?)?;
        self.declare(&name, RELS)
    }

    fn definition(
        &mut self,
        path: &str,
        name: &str,
        keep: &BTreeMap<String, String>,
    ) -> Result<()> {
        let kind = self.kind(path)?;
        self.map.insert(path.to_owned(), name.to_owned());
        let class = self.book.class;
        self.store(name, &kind, self.book.parts.bytes(path)?.to_vec())?;
        self.edges(path, name, |_, edge| {
            if edge.external {
                return Ok(None);
            }
            for kind in ["slideLayout", "slideMaster", "theme"] {
                if edge.matches(class, kind) {
                    let full = edge.internal(path, self.book.parts)?;
                    return match keep.get(&full) {
                        Some(name) => Ok(Some(name.clone())),
                        None if kind == "slideLayout" => Ok(Some(String::new())),
                        None => Err(Error::InvalidPackage),
                    };
                }
            }
            Ok(None)
        })
    }
}

fn numbers(
    parts: &Parts,
    class: crate::Conformance,
    path: &str,
    used: &mut BTreeSet<u32>,
) -> Result<()> {
    let doc = parse(parts.text(path)?)?;
    for node in doc.descendants().filter(|n| {
        n.tag_name().namespace() == Some(class.presentation())
            && matches!(n.tag_name().name(), "sldMasterId" | "sldLayoutId" | "sldId")
    }) {
        if let Some(id) = xml::unqualified(node, "id") {
            used.insert(
                id.value()
                    .trim()
                    .parse()
                    .map_err(|_| Error::InvalidPackage)?,
            );
        }
    }
    Ok(())
}

fn next(used: &mut BTreeSet<u32>, start: u32, end: u32) -> Result<u32> {
    let id = (start..=end)
        .find(|id| !used.contains(id))
        .ok_or(Error::Limit)?;
    used.insert(id);
    Ok(id)
}

// Layout numbers are unique across every master in a presentation.
fn renumber(
    parts: &mut Parts,
    class: crate::Conformance,
    path: &str,
    used: &mut BTreeSet<u32>,
) -> Result<()> {
    let source = parts.text(path)?.to_owned();
    let doc = parse(&source)?;
    let links = {
        let rels = parse(parts.text(&relationship::path(path))?)?;
        rels.root_element()
            .children()
            .filter_map(|n| n.attribute("Id"))
            .map(str::to_owned)
            .collect::<BTreeSet<_>>()
    };
    let mut edits = Edits::default();
    for node in doc
        .descendants()
        .filter(|n| n.has_tag_name((class.presentation(), "sldLayoutId")))
    {
        let rel = node
            .attribute((class.rel(), "id"))
            .ok_or(Error::InvalidPackage)?;
        if !links.contains(rel) {
            edits.replace(node.range(), String::new());
            continue;
        }
        let id = next(used, 2_147_483_648, u32::MAX)?;
        if let Some(attr) = xml::unqualified(node, "id") {
            edits.replace(attr.range_value(), id.to_string());
        }
    }
    parts.set(path, edits.apply(&source)?)
}

fn register(
    parts: &mut Parts,
    class: crate::Conformance,
    main: &str,
    masters: &[String],
    slides: &[String],
    used: &mut BTreeSet<u32>,
) -> Result<()> {
    let (p, r) = (class.presentation(), class.rel());
    let rels = relationship::path(main);
    let ids = attach::reserved_ids(parts, main, r, &rels, &BTreeSet::new())?;
    let mut free = (1..=u32::MAX)
        .map(|n| format!("rIdPaste{n}"))
        .filter(|id| !ids.contains(id));
    let mut links = String::new();
    let mut lists = [String::new(), String::new()];
    for (index, (paths, kind, tag, range)) in [
        (
            masters,
            "slideMaster",
            "sldMasterId",
            2_147_483_648..=u32::MAX,
        ),
        (slides, "slide", "sldId", 256..=2_147_483_647),
    ]
    .into_iter()
    .enumerate()
    {
        for path in paths {
            let rel = free.next().ok_or(Error::Limit)?;
            links.push_str(&attach::relationship_xml(class, &rel, path, kind)?);
            let id = next(used, *range.start(), *range.end())?;
            lists[index].push_str(&format!(
                r#"<p:{tag} xmlns:p="{p}" xmlns:r="{r}" id="{id}" r:id="{rel}"/>"#
            ));
        }
    }
    let data = attach::append_relationships(parts, &rels, links)?;
    parts.set(&rels, data)?;
    let source = parts.text(main)?.to_owned();
    let doc = parse(&source)?;
    let mut edits = Edits::default();
    for (name, entries) in ["sldMasterIdLst", "sldIdLst"].into_iter().zip(lists) {
        if entries.is_empty() {
            continue;
        }
        let list = xml::children(doc.root_element())
            .find(|n| n.has_tag_name((p, name)))
            .ok_or(Error::Unrepresentable)?;
        let extension = xml::children(list).find(|n| n.has_tag_name((p, "extLst")));
        if let Some(node) = extension {
            edits.replace(node.range().start..node.range().start, entries);
        } else {
            edits.append(list, entries)?;
        }
    }
    parts.set(main, edits.apply(&source)?)
}

/// Bindings of placed pictures and frames. An index only has meaning in the original layout.
pub(super) fn unbound<'a, 'i>(root: Node<'a, 'i>, p: &str) -> Vec<Node<'a, 'i>> {
    root.descendants()
        .filter(|n| n.has_tag_name((p, "ph")))
        .filter(|node| {
            let owner = node.ancestors().find(|n| {
                n.has_tag_name((p, "pic"))
                    || n.has_tag_name((p, "graphicFrame"))
                    || n.has_tag_name((p, "sp"))
            });
            owner.is_some_and(|shape| {
                !shape.has_tag_name((p, "sp"))
                    && shape.descendants().any(|n| n.tag_name().name() == "xfrm")
            })
        })
        .collect()
}

fn slide_xml(
    book: &Opc<'_>,
    path: &str,
    unbind: bool,
    targets: &BTreeMap<String, String>,
) -> Result<String> {
    let source = book.xml(path)?;
    let doc = parse(source)?;
    let root = doc.root_element();
    let p = book.class.presentation();
    let mut edits = Edits::default();
    for jump in jumps(book, path, root)? {
        if !jump.relative
            && jump
                .target
                .is_none_or(|target| !targets.contains_key(&target))
        {
            edits.replace(jump.bytes, String::new());
        }
    }
    for node in root.descendants().filter(|n| silent(book, path, *n)) {
        edits.replace(node.range(), String::new());
    }
    if unbind {
        for node in unbound(root, p) {
            edits.replace(node.range(), String::new());
        }
    }
    edits.apply(source)
}

pub(super) fn join(
    source: &Parts,
    before: &Model,
    after: &Model,
    grafts: &[Graft],
) -> Result<Option<Join>> {
    let mut wanted: BTreeMap<SlideId, usize> = BTreeMap::new();
    for &page in after.slides() {
        let Some(origin) = after.slide_source(page) else {
            continue;
        };
        if before.slides().contains(&origin) || wanted.contains_key(&origin) {
            continue;
        }
        // A copy of a page that was added in this session has no stored markup.
        if let Some(owner) = grafts
            .iter()
            .position(|graft| graft.pages.contains_key(&origin))
        {
            wanted.insert(origin, owner);
        }
    }
    let design = after.slide_design();
    let active: Vec<_> = grafts
        .iter()
        .enumerate()
        .filter(|(index, graft)| {
            wanted.values().any(|owner| owner == index)
                || graft
                    .design
                    .values()
                    .any(|key| design.masters.contains_key(key))
        })
        .collect();
    if active.is_empty() {
        return Ok(None);
    }
    let mut parts = source.clone();
    let mut names = BTreeSet::new();
    let mut held = reserved(source)?;
    let host = Opc::open(source)?;
    let class = host.class;
    let main = host.main.to_owned();
    for key in design
        .layouts
        .keys()
        .chain(design.masters.keys())
        .chain(design.themes.keys())
    {
        held.insert(key.to_ascii_lowercase());
    }
    let mut used = BTreeSet::new();
    numbers(source, class, &main, &mut used)?;
    for edge in host.links.get(&main).into_iter().flat_map(|m| m.values()) {
        if edge.matches(class, "slideMaster") {
            numbers(source, class, &edge.internal(&main, source)?, &mut used)?;
        }
    }
    let mut merged = before.slide_design().clone();
    let mut types = String::new();
    let (mut masters, mut listed) = (Vec::new(), Vec::new());
    let mut models = Vec::new();
    for (index, graft) in active {
        let book = Opc::open(&graft.donor)?;
        if book.class != class {
            return Err(Error::Unrepresentable);
        }
        let paths = pages(graft)?;
        let chosen: BTreeMap<_, _> = wanted
            .iter()
            .filter(|(_, owner)| **owner == index)
            .map(|(&page, _)| (page, paths[&page].clone()))
            .collect();
        let mut import = Import {
            book: &book,
            out: &mut parts,
            map: BTreeMap::new(),
            reserved: &mut held,
            names: &mut names,
            types: &mut types,
        };
        let stored = graft.base.model().slide_design();
        for (from, to) in &graft.design {
            if stored.themes.contains_key(from) && design.themes.contains_key(to) {
                merged
                    .themes
                    .insert(to.clone(), stored.themes[from].clone());
            } else if stored.masters.contains_key(from) && design.masters.contains_key(to) {
                let mut master = stored.masters[from].clone();
                master.theme = master.theme.and_then(|key| graft.design.get(&key).cloned());
                merged.masters.insert(to.clone(), master);
            } else if stored.layouts.contains_key(from) && design.layouts.contains_key(to) {
                let mut layout = stored.layouts[from].clone();
                layout.master = graft
                    .design
                    .get(&layout.master)
                    .ok_or(Error::InvalidPackage)?
                    .clone();
                merged.layouts.insert(to.clone(), layout);
            } else {
                continue;
            }
            if import.out.contains(to) {
                import.map.insert(from.clone(), to.clone());
                continue;
            }
            import.definition(from, to, &graft.design)?;
            if stored.masters.contains_key(from) {
                masters.push(to.clone());
            }
        }
        let mut targets = BTreeMap::new();
        for path in chosen.values() {
            targets.insert(path.clone(), vacant(path, import.reserved)?);
        }
        let mut rows = Vec::new();
        for (page, path) in &chosen {
            let name = &targets[path];
            let layout = graft.pages[page].clone();
            let text = slide_xml(&book, path, graft.unbind, &targets)?;
            import.store(name, SLIDE, text.into_bytes())?;
            import.edges(path, name, |_, edge| {
                if edge.external {
                    return Ok(None);
                }
                if edge.matches(class, "slideLayout") {
                    return Ok(Some(layout.clone()));
                }
                if edge.matches(class, "slide") {
                    let target = edge.internal(path, book.parts).ok();
                    return Ok(Some(
                        target
                            .and_then(|target| targets.get(&target).cloned())
                            .unwrap_or_default(),
                    ));
                }
                if edge.matches(class, "audio") && edge.internal(path, book.parts).is_err() {
                    return Ok(Some(String::new()));
                }
                // Notes and comments are written again from the model.
                if slides::review::private(&book, edge) {
                    return Ok(Some(String::new()));
                }
                Ok(None)
            })?;
            check(import.out, class, name)?;
            listed.push(name.clone());
            rows.push((*page, Some(layout)));
        }
        models.push((graft, rows));
    }
    for path in &masters {
        renumber(&mut parts, class, path, &mut used)?;
    }
    register(&mut parts, class, &main, &masters, &listed, &mut used)?;
    let declared = parse(parts.text(TYPES)?)?;
    let mut edits = Edits::default();
    edits.append(declared.root_element(), types)?;
    let text = edits.apply(declared.input_text())?;
    parts.set(TYPES, text)?;
    parts.pasted = grafts.iter().map(|graft| graft.copies.clone()).collect();
    let mut joined: Option<Model> = None;
    for (graft, rows) in models {
        joined = Some(joined.as_ref().unwrap_or(before).with_source_slides(
            graft.base.model(),
            &rows,
            merged.clone(),
        )?);
    }
    Ok(joined.map(|model| Join {
        parts,
        model,
        names,
    }))
}

fn check(parts: &Parts, class: crate::Conformance, path: &str) -> Result<()> {
    let rels = relationship::path(path);
    let doc = parse(parts.text(path)?)?;
    let links = parse(parts.text(&rels)?)?;
    let ids: BTreeSet<_> = links
        .root_element()
        .children()
        .filter_map(|n| n.attribute("Id"))
        .collect();
    let dangling = doc
        .descendants()
        .flat_map(|n| n.attributes())
        .filter(|a| a.namespace() == Some(class.rel()) && !a.value().is_empty())
        .any(|a| !ids.contains(a.value()));
    if dangling {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

/// Points text links at the copies made by the same paste instead of the source pages.
pub(crate) fn retarget(
    out: &mut Parts,
    paths: &BTreeMap<SlideId, String>,
    before: &Model,
    after: &Model,
) -> Result<()> {
    let batches = out.pasted.clone();
    if batches.is_empty() {
        return Ok(());
    }
    let live: BTreeSet<_> = after.slides().iter().copied().collect();
    let sources: BTreeMap<_, _> = before
        .slides()
        .iter()
        .filter(|id| !live.contains(id) && batches.iter().any(|batch| batch.contains_key(id)))
        .map(|id| (paths[id].as_str(), *id))
        .collect();
    let mut changes = Vec::new();
    {
        let book = Opc::open(out)?;
        for &page in after
            .slides()
            .iter()
            .filter(|id| !before.slides().contains(id))
        {
            let path = &paths[&page];
            let mut moved = BTreeMap::new();
            for (id, edge) in book.links.get(path).into_iter().flatten() {
                if !edge.matches(book.class, "slide") {
                    continue;
                }
                let Some(&origin) = sources.get(edge.internal(path, out)?.as_str()) else {
                    continue;
                };
                let own = batches
                    .iter()
                    .filter(|batch| batch.values().any(|copy| *copy == page))
                    .find_map(|batch| batch.get(&origin));
                let mut copies = batches
                    .iter()
                    .filter_map(|batch| batch.get(&origin))
                    .filter(|copy| live.contains(copy));
                let only = copies.next().filter(|_| copies.next().is_none());
                let copy = own
                    .filter(|copy| live.contains(copy))
                    .or(only)
                    .ok_or(Error::Unrepresentable)?;
                moved.insert(id.clone(), paths[copy].clone());
            }
            if moved.is_empty() {
                continue;
            }
            let rels = relationship::path(path);
            let source = out.text(&rels)?;
            let doc = parse(source)?;
            let mut edits = Edits::default();
            for node in doc.root_element().children() {
                if let Some(target) = node.attribute("Id").and_then(|id| moved.get(id)) {
                    let attr = xml::unqualified(node, "Target").ok_or(Error::InvalidPackage)?;
                    edits.replace(attr.range_value(), format!("/{}", escape(target)?));
                }
            }
            changes.push((rels, edits.apply(source)?));
        }
    }
    for (path, text) in changes {
        out.set(&path, text)?;
    }
    Ok(())
}

/// Removes imported parts that no written page uses.
pub(super) fn prune(out: &mut Parts, names: &BTreeSet<String>) -> Result<()> {
    let mut reached = BTreeSet::new();
    {
        let book = Opc::open(out)?;
        let mut pending = vec![String::new()];
        while let Some(from) = pending.pop() {
            for edge in book.links.get(&from).into_iter().flat_map(|m| m.values()) {
                if edge.external {
                    continue;
                }
                let file = edge.target.split('#').next().unwrap_or_default();
                if file.is_empty() {
                    continue;
                }
                let target = relationship::resolve(&from, file)?;
                if out.contains(&target) && reached.insert(target.clone()) {
                    pending.push(target);
                }
            }
        }
    }
    let unused: BTreeSet<_> = names
        .iter()
        .filter(|name| {
            let owner = relationship::source(name).unwrap_or_else(|| (*name).clone());
            !reached.contains(&owner)
        })
        .cloned()
        .collect();
    if unused.is_empty() {
        return Ok(());
    }
    for name in &unused {
        if out.contains(name) {
            out.remove(name)?;
        }
    }
    let source = out.text(TYPES)?.to_owned();
    let doc = parse(&source)?;
    let mut edits = Edits::default();
    for node in doc
        .root_element()
        .children()
        .filter(|n| n.has_tag_name((opc::NS, "Override")))
    {
        if node
            .attribute("PartName")
            .and_then(|name| name.strip_prefix('/'))
            .is_some_and(|name| unused.contains(name))
        {
            edits.replace(node.range(), String::new());
        }
    }
    out.set(TYPES, edits.apply(&source)?)
}
