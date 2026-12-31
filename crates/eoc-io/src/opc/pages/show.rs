//! ECMA-376 §§19.2.1.13, 19.2.1.30, 21.1.2.3.5 and MS-OI29500 §2.1.1395.
use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{Location, Model, ShowAction, ShowKind, ShowPages, ShowSetup, SlideNavigation};
use roxmltree::Node;

use super::super::{Opc, attach, picture::set_attribute};
use super::navigation::{number, one};
use crate::xml::{Edits, children, parse, unqualified};
use crate::{Error, Parts, Result, slides};

const PROPS: &str = "application/vnd.openxmlformats-officedocument.presentationml.presProps+xml";
const JUMP: &str = "ppaction://hlinkshowjump?jump=";
const CUSTOM: &str = "ppaction://customshow?id=";
const RETURN: &str = "&return=true";

const JUMPS: [(&str, ShowAction); 6] = [
    ("nextslide", ShowAction::Next),
    ("previousslide", ShowAction::Previous),
    ("firstslide", ShowAction::First),
    ("lastslide", ShowAction::Last),
    ("lastslideviewed", ShowAction::LastViewed),
    ("endshow", ShowAction::End),
];

fn custom(value: &str) -> Option<(u32, bool)> {
    let id = value.strip_prefix(CUSTOM)?;
    let short = id.strip_suffix(RETURN);
    Some((short.unwrap_or(id).parse().ok()?, short.is_some()))
}

/// Whether an action opens a custom show that this presentation defines.
pub(crate) fn holds(book: &Opc<'_>, value: &str) -> Result<bool> {
    let Some((id, _)) = custom(value) else {
        return Ok(false);
    };
    Ok(ids(book)?.into_values().any(|known| known == id))
}

pub(crate) fn native(value: &str) -> bool {
    custom(value).is_some()
        || value
            .strip_prefix(JUMP)
            .is_some_and(|name| JUMPS.iter().any(|(key, _)| *key == name))
}

pub(super) fn action(value: &str, names: &BTreeMap<u32, String>) -> Option<ShowAction> {
    if let Some(name) = value.strip_prefix(JUMP) {
        return JUMPS
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, action)| action.clone());
    }
    let (id, returns) = custom(value)?;
    names.get(&id).map(|name| ShowAction::Custom {
        name: name.clone(),
        returns,
    })
}

pub(super) fn encode(action: &ShowAction, shows: &BTreeMap<String, u32>) -> Result<String> {
    if let ShowAction::Custom { name, returns } = action {
        let id = shows.get(name).ok_or(Error::Unrepresentable)?;
        return Ok(format!(
            "{CUSTOM}{id}{}",
            if *returns { RETURN } else { "" }
        ));
    }
    JUMPS
        .iter()
        .find(|(_, value)| value == action)
        .map(|(name, _)| format!("{JUMP}{name}"))
        .ok_or(Error::Unrepresentable)
}

pub(super) fn ids(book: &Opc<'_>) -> Result<BTreeMap<String, u32>> {
    let p = book.class.presentation();
    let doc = parse(book.xml(book.main)?)?;
    let mut ids = BTreeMap::new();
    if let Some(list) = one(doc.root_element(), p, "custShowLst")? {
        for show in children(list).filter(|n| n.has_tag_name((p, "custShow"))) {
            let name = show.attribute("name").ok_or(Error::InvalidXml)?;
            ids.insert(name.to_owned(), number(show, "id")?);
        }
    }
    Ok(ids)
}

/// Text and hover actions are not modelled, so a removed show they open must be kept.
pub(super) fn check_removed(source: &Opc<'_>, out: &Parts) -> Result<()> {
    let book = Opc::open(out)?;
    let kept: BTreeSet<_> = ids(&book)?.into_values().collect();
    let removed: BTreeSet<_> = ids(source)?
        .into_values()
        .filter(|id| !kept.contains(id))
        .collect();
    if removed.is_empty() {
        return Ok(());
    }
    for name in out.names().filter(|n| n.ends_with(".xml")) {
        let text = out.text(name)?;
        if !text.contains("ppaction://customshow") {
            continue;
        }
        let doc = parse(text)?;
        if doc
            .descendants()
            .filter_map(|n| unqualified(n, "action"))
            .filter_map(|a| custom(a.value()))
            .any(|(id, _)| removed.contains(&id))
        {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(())
}

fn flag(node: Node<'_, '_>, name: &str, default: bool) -> Result<bool> {
    match node.attribute(name).map(str::trim) {
        None => Ok(default),
        Some("1" | "true") => Ok(true),
        Some("0" | "false") => Ok(false),
        Some(_) => Err(Error::InvalidXml),
    }
}

fn kind(node: Node<'_, '_>, p: &str) -> Result<ShowKind> {
    if let Some(browse) = one(node, p, "browse")? {
        return Ok(ShowKind::Window {
            scrollbar: flag(browse, "showScrollbar", true)?,
        });
    }
    Ok(match one(node, p, "kiosk")? {
        Some(kiosk) => ShowKind::Kiosk {
            restart_ms: match kiosk.attribute("restart") {
                Some(_) => number(kiosk, "restart")?,
                None => 300_000,
            },
        },
        None => ShowKind::Presenter,
    })
}

/// None marks a page selection that the presentation no longer has.
fn selection(
    node: Node<'_, '_>,
    p: &str,
    names: &BTreeMap<u32, String>,
    count: u32,
) -> Result<Option<ShowPages>> {
    if let Some(range) = one(node, p, "sldRg")? {
        let (first, last) = (number(range, "st")?, number(range, "end")?);
        return Ok(
            (first > 0 && first <= last && last <= count).then_some(ShowPages::Range {
                first,
                last: Some(last),
            }),
        );
    }
    if let Some(show) = one(node, p, "custShow")? {
        return Ok(names
            .get(&number(show, "id")?)
            .map(|name| ShowPages::Custom(name.clone())));
    }
    Ok(Some(ShowPages::All))
}

fn decode(
    node: Node<'_, '_>,
    p: &str,
    names: &BTreeMap<u32, String>,
    count: u32,
) -> Result<(ShowSetup, bool)> {
    let pages = selection(node, p, names, count)?;
    let lost = pages.is_none();
    Ok((
        ShowSetup {
            kind: kind(node, p)?,
            pages: pages.unwrap_or_default(),
            repeat: flag(node, "loop", false)?,
            pause_ms: 0,
            timings: flag(node, "useTimings", true)?,
            animations: flag(node, "showAnimation", true)?,
            narration: flag(node, "showNarration", false)?,
        },
        lost,
    ))
}

pub(super) fn read(
    book: &Opc<'_>,
    names: &BTreeMap<u32, String>,
    nav: &mut SlideNavigation,
) -> Result<()> {
    let Some(path) = book.single_related(book.main, "presProps")? else {
        return Ok(());
    };
    let p = book.class.presentation();
    let doc = parse(book.xml(&path)?)?;
    let Some(node) = one(doc.root_element(), p, "showPr")? else {
        return Ok(());
    };
    let count = u32::try_from(slides::paths(book)?.len()).map_err(|_| Error::Limit)?;
    let (setup, lost) = decode(node, p, names, count)?;
    nav.setup = setup;
    if lost {
        nav.invalid.push(Location::Source {
            part: path.as_str().into(),
            bytes: node.range(),
            object: None,
        });
    }
    Ok(())
}

fn body(setup: &ShowSetup, p: &str, ids: &BTreeMap<String, u32>, count: u32) -> Result<String> {
    let kind = match setup.kind {
        ShowKind::Presenter => format!(r#"<p:present xmlns:p="{p}"/>"#),
        ShowKind::Window { scrollbar } => format!(
            r#"<p:browse xmlns:p="{p}" showScrollbar="{}"/>"#,
            u8::from(scrollbar)
        ),
        ShowKind::Kiosk { restart_ms } => {
            format!(r#"<p:kiosk xmlns:p="{p}" restart="{restart_ms}"/>"#)
        }
    };
    let pages = match &setup.pages {
        ShowPages::All => format!(r#"<p:sldAll xmlns:p="{p}"/>"#),
        ShowPages::Range { first, last } => format!(
            r#"<p:sldRg xmlns:p="{p}" st="{first}" end="{}"/>"#,
            last.unwrap_or(count)
        ),
        ShowPages::Custom(name) => format!(
            r#"<p:custShow xmlns:p="{p}" id="{}"/>"#,
            ids.get(name).ok_or(Error::Unrepresentable)?
        ),
    };
    Ok(kind + &pages)
}

pub(super) fn write(out: &mut Parts, before: &Model, after: &Model) -> Result<()> {
    let setup = after.show_setup();
    let count = u32::try_from(after.slides().len()).map_err(|_| Error::Limit)?;
    let open = matches!(setup.pages, ShowPages::Range { last: None, .. });
    if setup == before.show_setup() && !(open && before.slides().len() != after.slides().len()) {
        return Ok(());
    }
    if setup.pause_ms != 0 {
        return Err(Error::Unrepresentable);
    }
    let source = out.clone();
    let book = Opc::open(&source)?;
    let p = book.class.presentation();
    let ids = ids(&book)?;
    let inner = body(setup, p, &ids, count)?;
    let flags = [
        ("loop", setup.repeat),
        ("showNarration", setup.narration),
        ("showAnimation", setup.animations),
        ("useTimings", setup.timings),
    ];
    let fresh = || {
        let attributes: String = flags
            .iter()
            .map(|(name, on)| format!(r#" {name}="{}""#, u8::from(*on)))
            .collect();
        format!(r#"<p:showPr xmlns:p="{p}"{attributes}>{inner}</p:showPr>"#)
    };
    let Some(path) = book.single_related(book.main, "presProps")? else {
        let xml = format!(
            r#"<p:presentationPr xmlns:p="{p}">{}</p:presentationPr>"#,
            fresh()
        );
        attach::attach_part(
            &book,
            out,
            book.main,
            "presProps",
            "xml",
            PROPS,
            xml.into_bytes(),
        )?;
        return Ok(());
    };
    let doc = parse(book.xml(&path)?)?;
    let root = doc.root_element();
    let mut edits = Edits::default();
    if let Some(node) = one(root, p, "showPr")? {
        let mut content = inner.clone();
        for child in node.children().filter(Node::is_element) {
            if child.tag_name().namespace() != Some(p) {
                return Err(Error::Unrepresentable);
            }
            match child.tag_name().name() {
                "present" | "browse" | "kiosk" | "sldAll" | "sldRg" | "custShow" => {}
                "penClr" | "extLst" => content.push_str(&doc.input_text()[child.range()]),
                _ => return Err(Error::Unrepresentable),
            }
        }
        for (name, on) in flags {
            set_attribute(node, name, if on { "1" } else { "0" }, &mut edits)?;
        }
        edits.set_inner(node, content)?;
    } else {
        let next = root.children().filter(Node::is_element).find(|n| {
            !["htmlPubPr", "webPr", "prnPr"]
                .iter()
                .any(|name| n.has_tag_name((p, *name)))
        });
        if let Some(node) = next {
            let at = node.range().start;
            edits.replace(at..at, fresh());
        } else {
            edits.append(root, fresh())?;
        }
    }
    let xml = edits.apply(doc.input_text())?;
    let saved = parse(&xml)?;
    let names = ids.into_iter().map(|(name, id)| (id, name)).collect();
    let node = one(saved.root_element(), p, "showPr")?.ok_or(Error::Unrepresentable)?;
    let (written, lost) = decode(node, p, &names, count)?;
    if lost || !written.equivalent(setup, count) {
        return Err(Error::Unrepresentable);
    }
    out.set(&path, xml)
}
