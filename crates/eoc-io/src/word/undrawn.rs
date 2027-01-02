//! Layout and settings of visible text that Word shows and our pages do not show yet. They are kept
//! and named, and never refused. Text settings of table styles are not looked at.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{DiagnosticKind, Location, Model, ObjectId};
use roxmltree::Node;

use crate::opc::Opc;
use crate::{Result, xml};

pub(super) const W14: &str = "http://schemas.microsoft.com/office/word/2010/wordml";

/// A toggle of a character style reverses that of the paragraph style.
const TOGGLES: &[&str] = &["w:outline", "w:shadow", "w:emboss", "w:imprint", HIDDEN];
const HIDDEN: &str = "w:vanish";
const VALUES: &[&str] = &["w:effect", "w:bdr"];
const EFFECTS: &[&str] = &[
    "w14:glow",
    "w14:shadow",
    "w14:reflection",
    "w14:textOutline",
    "w14:textFill",
];

#[derive(Clone)]
struct State {
    on: bool,
    bytes: Range<usize>,
    in_styles: bool,
}

type States = BTreeMap<&'static str, State>;

fn child<'a, 'i>(node: Node<'a, 'i>, w: &str, name: &str) -> Option<Node<'a, 'i>> {
    xml::children(node).find(|n| n.has_tag_name((w, name)))
}

fn key<'a>(node: Node<'a, '_>, w: &str, name: &str) -> Option<&'a str> {
    child(node, w, name)?.attribute((w, "val"))
}

fn states(pr: Option<Node<'_, '_>>, w: &str, in_styles: bool) -> States {
    let mut found = States::new();
    for node in pr.into_iter().flat_map(xml::children) {
        let local = node.tag_name().name();
        let set = |name: &str| {
            !matches!(
                node.attribute((w, name)),
                None | Some("0" | "false" | "off")
            )
        };
        let value = node.attribute((w, "val"));
        let named = |list: &[&'static str], prefix: &str| {
            let same = |name: &&&str| name.strip_prefix(prefix) == Some(local);
            list.iter().find(same).copied()
        };
        let state = if node.tag_name().namespace() == Some(w) {
            if let Some(name) = named(TOGGLES, "w:") {
                Some((name, value.is_none() || set("val")))
            } else if let Some(name) = named(VALUES, "w:") {
                Some((name, !matches!(value, None | Some("none" | "nil"))))
            } else {
                match local {
                    "fitText" => Some(("w:fitText", true)),
                    "eastAsianLayout" => Some(("w:eastAsianLayout", set("combine") || set("vert"))),
                    _ => None,
                }
            }
        } else if node.tag_name().namespace() == Some(W14) {
            // A plain fill repeats the color of the run, and an outline can state that there is none.
            named(EFFECTS, "w14:").map(|name| {
                let holds = |fill| child(node, W14, fill).is_some();
                let on = match name {
                    "w14:textOutline" => !holds("noFill"),
                    "w14:textFill" => !holds("solidFill"),
                    _ => true,
                };
                (name, on)
            })
        } else {
            None
        };
        if let Some((name, on)) = state {
            let bytes = node.range();
            found.insert(
                name,
                State {
                    on,
                    bytes,
                    in_styles,
                },
            );
        }
    }
    found
}

#[derive(Default)]
pub(super) struct Reader {
    sheet: Arc<str>,
    defaults: States,
    /// With everything that a style inherits.
    styles: BTreeMap<String, States>,
    normal: States,
}

impl Reader {
    pub(super) fn new(book: &Opc<'_>, sheet: Option<Node<'_, '_>>) -> Result<Self> {
        let w = book.class.word();
        let (Some(root), Some(path)) = (sheet, book.single_related(book.main, "styles")?) else {
            return Ok(Self::default());
        };
        let defaults = child(root, w, "docDefaults")
            .and_then(|n| child(n, w, "rPrDefault"))
            .and_then(|n| child(n, w, "rPr"));
        let mut nodes = BTreeMap::new();
        let mut normal = None;
        for node in xml::children(root).filter(|n| n.has_tag_name((w, "style"))) {
            let Some(id) = node.attribute((w, "styleId")) else {
                continue;
            };
            nodes.insert(id, node);
            if matches!(node.attribute((w, "type")), None | Some("paragraph"))
                && matches!(node.attribute((w, "default")), Some("1" | "true" | "on"))
            {
                normal = Some(id);
            }
        }
        let mut styles = BTreeMap::new();
        for &id in nodes.keys() {
            let mut all = States::new();
            let mut seen = BTreeSet::new();
            let mut next = Some(id);
            while let Some(id) = next.filter(|id| seen.insert(*id)) {
                let Some(&node) = nodes.get(id) else { break };
                for (name, state) in states(child(node, w, "rPr"), w, true) {
                    all.entry(name).or_insert(state);
                }
                next = key(node, w, "basedOn");
            }
            if !all.is_empty() {
                styles.insert(id.to_owned(), all);
            }
        }
        Ok(Self {
            sheet: path.into(),
            defaults: states(defaults, w, true),
            normal: normal
                .and_then(|id| styles.get(id))
                .cloned()
                .unwrap_or_default(),
            styles,
        })
    }

    /// What is in force on the run.
    fn run(&self, run: Node<'_, '_>, paragraph: Node<'_, '_>, w: &str) -> States {
        let pr = child(run, w, "rPr");
        let mut found = states(pr, w, false);
        let blank = States::new();
        let letters = pr
            .and_then(|pr| key(pr, w, "rStyle"))
            .and_then(|id| self.styles.get(id))
            .unwrap_or(&blank);
        let lines = match child(paragraph, w, "pPr").and_then(|pr| key(pr, w, "pStyle")) {
            Some(id) => self.styles.get(id).unwrap_or(&blank),
            None => &self.normal,
        };
        for (&name, state) in letters.iter().chain(lines).chain(&self.defaults) {
            if found.contains_key(name) {
                continue;
            }
            let mut state = state.clone();
            if TOGGLES.contains(&name)
                && let (Some(a), Some(b)) = (letters.get(name), lines.get(name))
            {
                state.on = a.on != b.on;
            }
            found.insert(name, state);
        }
        found
    }

    /// Records each setting of the text below `node` once.
    pub(super) fn read(
        &self,
        model: &mut Model,
        part: &Arc<str>,
        node: Node<'_, '_>,
        w: &str,
        object: Option<ObjectId>,
    ) -> Result<()> {
        let mut found = States::new();
        for run in node
            .descendants()
            .filter(|n| n.has_tag_name((w, "r")) && xml::selected(*n))
        {
            let text = || xml::children(run).filter(|n| n.has_tag_name((w, "t")));
            let shown = text().any(|n| n.text().is_some_and(|s| !s.is_empty()))
                || child(run, w, "tab").is_some();
            // The text of a box inside a drawing has a report of its own.
            let boxed = run
                .ancestors()
                .take_while(|n| *n != node)
                .any(|n| n.has_tag_name((w, "txbxContent")));
            let Some(paragraph) = run.ancestors().find(|n| n.has_tag_name((w, "p"))) else {
                continue;
            };
            if !shown || boxed {
                continue;
            }
            let states = self.run(run, paragraph, w);
            if states.get(HIDDEN).is_some_and(|state| state.on) {
                continue;
            }
            for (name, state) in states {
                if state.on {
                    found.entry(name).or_insert(state);
                }
            }
        }
        for (name, state) in found {
            let part = if state.in_styles { &self.sheet } else { part };
            let location = Location::Source {
                part: Arc::clone(part),
                bytes: state.bytes,
                object,
            };
            model.report_text_setting(name, location)?;
        }
        Ok(())
    }

    /// Headers, footers and notes.
    pub(super) fn around(&self, book: &Opc<'_>, model: &mut Model) -> Result<()> {
        for kind in ["header", "footer", "footnotes", "endnotes"] {
            for path in book.all_related(book.main, kind) {
                // The readers of these parts report one that is missing or damaged.
                let Ok(tree) = book.xml(&path).and_then(xml::parse) else {
                    continue;
                };
                let part = Arc::from(path.as_str());
                self.read(model, &part, tree.root_element(), book.class.word(), None)?;
            }
        }
        Ok(())
    }
}

/// Whether the property changes what Word shows.
fn shows(node: Node<'_, '_>, w: &str) -> bool {
    let value = |name| node.attribute((w, name));
    let on = || !matches!(value("val"), Some("0" | "false" | "off"));
    let plain = |value: Option<&str>| matches!(value, None | Some("nil" | "none" | "auto"));
    match node.tag_name().name() {
        "framePr" => true,
        "pBdr" | "pgBorders" => xml::children(node)
            .filter(Node::is_element)
            .any(|edge| !matches!(edge.attribute((w, "val")), None | Some("nil" | "none"))),
        "shd" => {
            !plain(value("fill"))
                || node.has_attribute((w, "themeFill"))
                || !matches!(value("val"), None | Some("clear" | "nil"))
        }
        "textDirection" => !matches!(value("val"), None | Some("lrTb" | "lr" | "tb")),
        "textAlignment" => !matches!(value("val"), None | Some("auto" | "baseline")),
        "lnNumType" => value("countBy").is_some_and(|n| n != "0"),
        "mirrorIndents" | "rtlGutter" => on(),
        _ => false,
    }
}

fn properties<'a, 'i>(holder: Node<'a, 'i>, w: &str) -> impl Iterator<Item = Node<'a, 'i>> {
    let w = w.to_owned();
    xml::children(holder)
        .filter(move |n| n.is_element() && n.tag_name().namespace() == Some(&*w) && shows(*n, &w))
}

fn name(
    model: &mut Model,
    part: &Arc<str>,
    bytes: Range<usize>,
    object: Option<ObjectId>,
) -> Result<()> {
    Ok(model.report(
        DiagnosticKind::UnknownLayoutOption,
        Location::Source {
            part: Arc::clone(part),
            bytes,
            object,
        },
    )?)
}

fn paragraph_properties<'a, 'i>(p: Node<'a, 'i>, w: &str) -> Option<Node<'a, 'i>> {
    xml::children(p).find(|n| n.has_tag_name((w, "pPr")))
}

pub(super) fn paragraph(
    model: &mut Model,
    part: &Arc<str>,
    p: Node<'_, '_>,
    w: &str,
    (id, in_cell): (ObjectId, bool),
) -> Result<()> {
    let Some(pr) = paragraph_properties(p, w) else {
        return Ok(());
    };
    // Table cells show neither borders nor shading nor frames of their paragraphs yet.
    for node in properties(pr, w).filter(|node| in_cell || !super::flow::drawn(*node, w)) {
        name(model, part, node.range(), Some(id))?;
    }
    Ok(())
}

/// Page borders, line numbers and the text direction of a section.
pub(super) fn section(
    model: &mut Model,
    part: &Arc<str>,
    node: Node<'_, '_>,
    w: &str,
    owner: ObjectId,
) -> Result<()> {
    for node in properties(node, w).filter(|node| !super::flow::drawn(*node, w)) {
        name(model, part, node.range(), Some(owner))?;
    }
    Ok(())
}

/// The same for every paragraph of a header or footer part.
pub(super) fn running(root: Node<'_, '_>, w: &str) -> Vec<Range<usize>> {
    root.descendants()
        .filter(|n| n.has_tag_name((w, "pPr")) && xml::selected(*n))
        .flat_map(|pr| properties(pr, w))
        .map(|node| node.range())
        .collect()
}

pub(super) fn name_all(model: &mut Model, part: &str, found: &[Range<usize>]) -> Result<()> {
    let part: Arc<str> = part.into();
    for bytes in found {
        name(model, &part, bytes.clone(), None)?;
    }
    Ok(())
}

/// Properties of the paragraph styles that the body uses, each at the style that states it.
pub(super) fn styles(
    model: &mut Model,
    part: &str,
    root: Node<'_, '_>,
    body: Node<'_, '_>,
    w: &str,
) -> Result<()> {
    let part: Arc<str> = part.into();
    let mut known = BTreeMap::new();
    let mut default = None;
    for style in xml::children(root).filter(|n| {
        n.has_tag_name((w, "style")) && matches!(n.attribute((w, "type")), None | Some("paragraph"))
    }) {
        let Some(key) = style.attribute((w, "styleId")) else {
            continue;
        };
        if matches!(style.attribute((w, "default")), Some("1" | "true" | "on")) {
            default = Some(key);
        }
        known.insert(key, style);
    }
    let named = body
        .descendants()
        .filter(|n| n.has_tag_name((w, "pStyle")) && xml::selected(*n))
        .filter_map(|n| n.attribute((w, "val")));
    let used: BTreeSet<_> = named.chain(default).collect();
    let mut found = BTreeMap::new();
    for key in used {
        let (mut next, mut chain, mut set) = (Some(key), BTreeSet::new(), BTreeSet::new());
        while let Some(style) = next
            .filter(|key| chain.insert(*key))
            .and_then(|key| known.get(key))
        {
            let pr = paragraph_properties(*style, w);
            for node in pr.into_iter().flat_map(xml::children) {
                // A style hides what the one below it states.
                if node.is_element()
                    && set.insert(node.tag_name().name())
                    && node.tag_name().namespace() == Some(w)
                    && shows(node, w)
                    && !super::flow::drawn(node, w)
                {
                    found.insert(node.range().start, node.range());
                }
            }
            next = xml::children(*style)
                .find(|n| n.has_tag_name((w, "basedOn")))
                .and_then(|n| n.attribute((w, "val")));
        }
    }
    for bytes in found.into_values() {
        name(model, &part, bytes, None)?;
    }
    Ok(())
}
