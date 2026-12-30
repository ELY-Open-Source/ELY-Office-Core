//! ECMA-376-1 §§14.2.7, 17.15.1.20, 17.18.97 and 20.1.6.
mod colors;
mod preset;

use std::collections::BTreeMap;
use std::sync::Arc;

use eoc_model::{DiagnosticKind, Location, Model, Theme, ThemeColor, ThemeColor::*};
use roxmltree::Node;

use super::sections::one;
use crate::opc::{Opc, attach_word_xml};
use crate::xml::{self, Edits};
use crate::{Conformance, Error, Parts, Result};

type Mapping = BTreeMap<ThemeColor, ThemeColor>;
type Palette = BTreeMap<ThemeColor, [u8; 3]>;

const SLOTS: [ThemeColor; 12] = [
    Dark1,
    Light1,
    Dark2,
    Light2,
    Accent1,
    Accent2,
    Accent3,
    Accent4,
    Accent5,
    Accent6,
    Hyperlink,
    FollowedHyperlink,
];

pub(super) fn color_name(slot: ThemeColor) -> &'static str {
    match slot {
        Dark1 => "dark1",
        Light1 => "light1",
        Dark2 => "dark2",
        Light2 => "light2",
        Accent1 => "accent1",
        Accent2 => "accent2",
        Accent3 => "accent3",
        Accent4 => "accent4",
        Accent5 => "accent5",
        Accent6 => "accent6",
        Hyperlink => "hyperlink",
        FollowedHyperlink => "followedHyperlink",
    }
}

pub(super) fn color(value: &str) -> Option<ThemeColor> {
    match value {
        "text1" => Some(Dark1),
        "background1" => Some(Light1),
        "text2" => Some(Dark2),
        "background2" => Some(Light2),
        _ => SLOTS.into_iter().find(|&slot| color_name(slot) == value),
    }
}

fn drawing_name(slot: ThemeColor) -> &'static str {
    match slot {
        Dark1 => "dk1",
        Light1 => "lt1",
        Dark2 => "dk2",
        Light2 => "lt2",
        Hyperlink => "hlink",
        FollowedHyperlink => "folHlink",
        other => color_name(other),
    }
}

fn mapping(book: &Opc<'_>) -> Result<Mapping> {
    let mut map = SLOTS.into_iter().map(|k| (k, k)).collect::<Mapping>();
    let Some(name) = book.single_related(book.main, "settings")? else {
        return Ok(map);
    };
    let settings = xml::parse(book.xml(&name)?)?;
    let w = book.class.word();
    let root = settings.root_element();
    if !root.has_tag_name((w, "settings")) {
        return Err(Error::InvalidPackage);
    }
    if let Some(remap) = one(root, w, "clrSchemeMapping")? {
        for (key, target) in &mut map {
            let attr = match *key {
                Dark1 => "t1",
                Light1 => "bg1",
                Dark2 => "t2",
                Light2 => "bg2",
                slot => color_name(slot),
            };
            if let Some(value) = remap.attribute((w, attr)) {
                *target = color(value)
                    .filter(|&slot| color_name(slot) == value)
                    .ok_or(Error::InvalidPackage)?;
            }
        }
    }
    Ok(map)
}

fn child<'a, 'i>(parent: Node<'a, 'i>, ns: &str, local: &str) -> Result<Node<'a, 'i>> {
    one(parent, ns, local)?.ok_or(Error::InvalidPackage)
}

struct Scheme<'a, 'i> {
    slots: BTreeMap<ThemeColor, Node<'a, 'i>>,
    latin: [Node<'a, 'i>; 2],
    class: Conformance,
}

impl<'a, 'i> Scheme<'a, 'i> {
    fn parse(root: Node<'a, 'i>, class: Conformance) -> Result<Self> {
        let a = class.drawing();
        if !root.has_tag_name((a, "theme")) {
            return Err(Error::InvalidPackage);
        }
        let elements = child(root, a, "themeElements")?;
        let colors = child(elements, a, "clrScheme")?;
        let fonts = child(elements, a, "fontScheme")?;
        child(elements, a, "fmtScheme")?;
        let face = |kind: &str| -> Result<_> {
            let collection = child(fonts, a, kind)?;
            for tag in ["ea", "cs"] {
                child(collection, a, tag)?
                    .attribute("typeface")
                    .ok_or(Error::InvalidPackage)?;
            }
            child(collection, a, "latin")
        };
        let mut slots = BTreeMap::new();
        for slot in SLOTS {
            let wrapper = child(colors, a, drawing_name(slot))?;
            let mut choices =
                xml::children(wrapper).filter(|n| n.tag_name().namespace() == Some(a));
            let choice = choices.next().ok_or(Error::InvalidPackage)?;
            if choices.next().is_some() {
                return Err(Error::InvalidPackage);
            }
            slots.insert(slot, choice);
        }
        Ok(Self {
            slots,
            latin: [face("majorFont")?, face("minorFont")?],
            class,
        })
    }

    fn theme(&self, map: &Mapping) -> Result<Theme> {
        let face = |node: Node<'_, '_>| {
            node.attribute("typeface")
                .map(str::to_owned)
                .ok_or(Error::InvalidPackage)
        };
        let physical = colors::resolve(self, map)?;
        let colors = map
            .iter()
            .filter_map(|(&role, slot)| physical.get(slot).map(|&rgb| (role, rgb)))
            .collect();
        Ok(Theme {
            major: face(self.latin[0])?,
            minor: face(self.latin[1])?,
            colors,
        })
    }

    fn update(&self, map: &Mapping, old: &Theme, new: &Theme) -> Result<String> {
        let mut edits = Edits::default();
        for (node, before, after) in [
            (self.latin[0], &old.major, &new.major),
            (self.latin[1], &old.minor, &new.minor),
        ] {
            if before != after {
                let attr = node
                    .attribute_node("typeface")
                    .ok_or(Error::InvalidPackage)?;
                let value = xml::escape(after)?
                    .replace('\t', "&#9;")
                    .replace('\n', "&#10;");
                edits.replace(attr.range_value(), value);
            }
        }
        let mut changed = Palette::new();
        for (&role, &rgb) in &new.colors {
            let slot = map[&role];
            if changed.insert(slot, rgb).is_some_and(|v| v != rgb) {
                return Err(Error::Unrepresentable);
            }
        }
        for (slot, rgb) in changed {
            let previous = map.iter().find_map(|(role, &physical)| {
                (physical == slot).then(|| old.colors.get(role)).flatten()
            });
            if previous != Some(&rgb) {
                colors::write(self.slots[&slot], self.class, rgb, &mut edits)?;
            }
        }
        let result = edits.apply(self.latin[0].document().input_text())?;
        let document = xml::parse(&result)?;
        let current = Self::verify(document.root_element(), self.class, map)?;
        if current.major != new.major
            || current.minor != new.minor
            || new
                .colors
                .iter()
                .any(|(role, rgb)| current.colors.get(role) != Some(rgb))
        {
            return Err(Error::Unrepresentable);
        }
        Ok(result)
    }

    fn verify(root: Node<'_, '_>, class: Conformance, map: &Mapping) -> Result<Theme> {
        Scheme::parse(root, class)?.theme(map)
    }
}

pub(super) fn read(book: &Opc<'_>, model: &mut Model) -> Result<()> {
    let Some(path) = book.single_related(book.main, "theme")? else {
        return Ok(());
    };
    let doc = xml::parse(book.xml(&path)?)?;
    let source = Scheme::parse(doc.root_element(), book.class)?;
    let map = mapping(book)?;
    let theme = source.theme(&map)?;
    let part: Arc<str> = Arc::from(path);
    let mut report = |node: Node<'_, '_>| {
        model.report(
            DiagnosticKind::UnsupportedObject,
            Location::Source {
                part: Arc::clone(&part),
                bytes: node.range(),
                object: None,
            },
        )
    };
    for node in source.latin {
        if node
            .attribute("typeface")
            .is_none_or(|s| s.trim().is_empty())
        {
            report(node)?;
            return Ok(());
        }
    }
    for (&role, &slot) in &map {
        if !theme.colors.contains_key(&role) {
            report(source.slots[&slot])?;
        }
    }
    model.set_theme(theme)?;
    Ok(())
}

pub(super) fn write(book: &Opc<'_>, before: &Model, after: &Model, out: &mut Parts) -> Result<()> {
    if before.theme() == after.theme() {
        return Ok(());
    }
    let new = after.theme().ok_or(Error::Unrepresentable)?;
    let map = mapping(book)?;
    if let Some(path) = book.single_related(book.main, "theme")? {
        let current = out.text(&path)?;
        let doc = xml::parse(current)?;
        let scheme = Scheme::parse(doc.root_element(), book.class)?;
        let old = before.theme().ok_or(Error::Unrepresentable)?;
        if &scheme.theme(&map)? != old {
            return Err(Error::Unrepresentable);
        }
        let updated = scheme.update(&map, old, new)?;
        if updated != current {
            out.set(&path, updated)?;
        }
    } else {
        let base = crate::slides::theme(book.class.drawing());
        let doc = xml::parse(&base)?;
        let scheme = Scheme::parse(doc.root_element(), book.class)?;
        let updated = scheme.update(&map, &scheme.theme(&map)?, new)?;
        attach_word_xml(book, out, "theme", updated)?;
    }
    Ok(())
}
