use super::*;

pub(super) fn fragment(class: Conformance, value: &str) -> Result<String> {
    let at = value.find([' ', '/', '>']).ok_or(Error::InvalidXml)?;
    Ok(format!(
        r#"{} xmlns:a="{}" xmlns:p="{}"{}"#,
        &value[..at],
        class.drawing(),
        class.presentation(),
        &value[at..]
    ))
}

fn raw<'i>(node: Node<'_, 'i>) -> &'i str {
    &node.document().input_text()[node.range()]
}

fn slot(name: &str) -> &str {
    match name {
        "solidFill" | "noFill" | "blipFill" | "gradFill" | "grpFill" | "pattFill" => "fill",
        "noAutofit" | "normAutofit" | "spAutoFit" => "fit",
        "buAutoNum" | "buChar" | "buNone" | "buBlip" => "bullet",
        "srgbClr" | "schemeClr" | "sysClr" | "scrgbClr" | "prstClr" | "hslClr" => "color",
        "spcPct" | "spcPts" => "spacing",
        "buSzPct" | "buSzPts" | "buSzTx" => "bulletSize",
        "buClrTx" | "buClr" => "bulletColor",
        "buFontTx" | "buFont" => "bulletFont",
        "overrideClrMapping" | "masterClrMapping" => "mapping",
        _ => name,
    }
}

fn order(parent: &str) -> &'static [&'static str] {
    match parent {
        "presentation" => &[
            "sldMasterIdLst",
            "notesMasterIdLst",
            "handoutMasterIdLst",
            "sldIdLst",
            "sldSz",
            "notesSz",
            "smartTags",
            "embeddedFontLst",
            "custShowLst",
            "photoAlbum",
            "custDataLst",
            "kinsoku",
            "defaultTextStyle",
            "modifyVerifier",
            "extLst",
        ],
        "cSld" => &["bg", "spTree", "custDataLst", "controls", "extLst"],
        "sldMaster" => &[
            "cSld",
            "clrMap",
            "sldLayoutIdLst",
            "transition",
            "timing",
            "hf",
            "txStyles",
            "extLst",
        ],
        "sldLayout" => &["cSld", "clrMapOvr", "transition", "timing", "hf", "extLst"],
        "sld" => &["cSld", "clrMapOvr", "transition", "timing", "extLst"],
        "txStyles" => &["titleStyle", "bodyStyle", "otherStyle", "extLst"],
        "sp" => &["txBody", "extLst"],
        "spPr" => &[
            "xfrm",
            "prstGeom",
            "custGeom",
            "fill",
            "ln",
            "effectLst",
            "effectDag",
            "scene3d",
            "sp3d",
            "extLst",
        ],
        "bgPr" => &["fill", "effectLst", "effectDag", "extLst"],
        "txBody" => &["bodyPr", "lstStyle", "p"],
        "bodyPr" => &["fit", "scene3d", "sp3d", "flatTx", "extLst"],
        "lstStyle" | "defaultTextStyle" | "titleStyle" | "bodyStyle" | "otherStyle" => &[
            "defPPr", "lvl1pPr", "lvl2pPr", "lvl3pPr", "lvl4pPr", "lvl5pPr", "lvl6pPr", "lvl7pPr",
            "lvl8pPr", "lvl9pPr", "extLst",
        ],
        "p" => &["pPr", "r", "fld", "br", "endParaRPr"],
        "defRPr" | "rPr" => &[
            "fill",
            "effectLst",
            "effectDag",
            "highlight",
            "uLnTx",
            "uLn",
            "uFillTx",
            "uFill",
            "latin",
            "ea",
            "cs",
            "sym",
            "hlinkClick",
            "hlinkMouseOver",
            "rtl",
            "extLst",
        ],
        "nvPr" => &[
            "ph",
            "audioCd",
            "wavAudioFile",
            "audioFile",
            "videoFile",
            "quickTimeFile",
            "custDataLst",
            "extLst",
        ],
        _ => &[
            "lnSpc",
            "spcBef",
            "spcAft",
            "bulletColor",
            "bulletSize",
            "bulletFont",
            "bullet",
            "tabLst",
            "defRPr",
            "extLst",
        ],
    }
}

fn lookup<'a, 'i>(parent: Node<'a, 'i>, ns: &str, name: &str) -> Result<Option<Node<'a, 'i>>> {
    let mut matches = xml::children(parent).filter(|n| {
        n.tag_name().namespace() == Some(ns) && slot(n.tag_name().name()) == slot(name)
    });
    let first = matches.next();
    if matches.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    Ok(first)
}

fn before(node: Node<'_, '_>, key: &str, class: Conformance) -> Option<usize> {
    let order = order(node.tag_name().name());
    let position = |n: &str| order.iter().position(|name| *name == slot(n));
    let index = position(key)?;
    xml::children(node).find_map(|n| {
        let name = n.tag_name();
        let known = name
            .namespace()
            .is_some_and(|ns| ns == class.drawing() || ns == class.presentation());
        (known && position(name.name()).is_some_and(|rank| rank > index)).then(|| n.range().start)
    })
}

pub(super) fn insert(
    node: Node<'_, '_>,
    key: &str,
    class: Conformance,
    value: String,
    edits: &mut Edits,
) -> Result<()> {
    if let Some(at) = before(node, key, class) {
        edits.replace(at..at, value);
        Ok(())
    } else {
        edits.append(node, value)
    }
}

/// Replaced as one piece, because their members have no names of their own.
const WHOLE: [&str; 4] = ["tabLst", "gradFill", "pattFill", "blipFill"];

/// A mixed fill that the model holds was read in full, so nothing is lost with it. Extensions of
/// a picture go with the picture.
fn mixed(old: Node<'_, '_>, target: Node<'_, '_>, class: Conformance) -> bool {
    let name = old.tag_name();
    name == target.tag_name()
        && matches!(name.name(), "gradFill" | "pattFill" | "blipFill")
        && !target.descendants().any(|n| {
            let owner = n.parent().map(|parent| parent.tag_name().name());
            n.has_tag_name((class.drawing(), "extLst")) && owner != Some("blip")
        })
}

fn update(
    node: Node<'_, '_>,
    old: Node<'_, '_>,
    new: Node<'_, '_>,
    class: Conformance,
    edits: &mut Edits,
) -> Result<()> {
    let keys: BTreeSet<_> = old
        .attributes()
        .chain(new.attributes())
        .map(|a| a.name())
        .collect();
    for key in keys {
        let value = new.attribute(key);
        if old.attribute(key) == value {
            continue;
        }
        if let Some(value) = value {
            if old.attribute(key).is_none() && node.attribute(key).is_some() {
                return Err(Error::Unrepresentable);
            }
            set_attribute(node, key, value, edits)?;
        } else if let Some(attr) = xml::unqualified(node, key) {
            edits.replace(attr.range(), String::new());
        }
    }
    let mut seen = BTreeSet::new();
    let mut append = String::new();
    for element in new
        .children()
        .chain(old.children())
        .filter(Node::is_element)
    {
        let key = element.tag_name().name();
        let ns = element.tag_name().namespace().ok_or(Error::InvalidXml)?;
        if !seen.insert((ns, slot(key))) {
            continue;
        }
        let previous = lookup(old, ns, key)?;
        let next = lookup(new, ns, key)?;
        if previous.map(raw) == next.map(raw) {
            continue;
        }
        let actual = lookup(node, ns, key)?;
        match (previous, next, actual) {
            (Some(a), Some(b), Some(target))
                if a.tag_name() == b.tag_name()
                    && target.tag_name() == a.tag_name()
                    && !WHOLE.contains(&key) =>
            {
                update(target, a, b, class, edits)?;
            }
            (Some(a), replacement, Some(target))
                if decode::safe(target, class) || mixed(a, target, class) =>
            {
                let text = replacement
                    .map(|v| fragment(class, raw(v)))
                    .transpose()?
                    .unwrap_or_default();
                edits.replace(target.range(), text);
            }
            (None, Some(b), None) => {
                let value = fragment(class, raw(b))?;
                if let Some(at) = before(node, key, class) {
                    edits.replace(at..at, value);
                } else {
                    append.push_str(&value);
                }
            }
            (None, Some(b), Some(target))
                if target.tag_name() == b.tag_name() && !WHOLE.contains(&key) =>
            {
                update(target, parse("<x/>")?.root_element(), b, class, edits)?;
            }
            _ => return Err(Error::Unrepresentable),
        }
    }
    if !append.is_empty() {
        edits.append(node, append)?;
    }
    Ok(())
}

pub(super) fn children(
    node: Node<'_, '_>,
    old: &str,
    new: &str,
    class: Conformance,
    edits: &mut Edits,
) -> Result<()> {
    if old == new {
        return Ok(());
    }
    let wrap = |s: &str| {
        format!(
            r#"<x xmlns:a="{}" xmlns:p="{}">{s}</x>"#,
            class.drawing(),
            class.presentation()
        )
    };
    let a = wrap(old);
    let b = wrap(new);
    update(
        node,
        parse(&a)?.root_element(),
        parse(&b)?.root_element(),
        class,
        edits,
    )
}
