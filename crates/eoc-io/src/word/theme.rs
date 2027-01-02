//! ECMA-376-1 §§14.2.7, 17.15.1.20, 17.18.97 and 20.1.6.
pub(super) mod colors;
mod preset;
pub(crate) use colors::explicit;

use std::collections::BTreeMap;
use std::sync::Arc;

use eoc_model::{
    DiagnosticKind, Location, Model, Theme, ThemeColor, ThemeColor::*, ThemeFont, WordSettings,
};
use roxmltree::Node;

use super::sections::one;
use crate::opc::{Opc, attach_word_xml};
use crate::xml::{self, Edits};
use crate::{Conformance, Error, Parts, Result};

type Mapping = BTreeMap<ThemeColor, ThemeColor>;
type Palette = BTreeMap<ThemeColor, [u8; 3]>;

pub(crate) const SLOTS: [ThemeColor; 12] = [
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
        Text1 => "text1",
        Text2 => "text2",
        Background1 => "background1",
        Background2 => "background2",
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

pub(crate) fn drawing_name(slot: ThemeColor) -> &'static str {
    match slot {
        Text1 => "tx1",
        Text2 => "tx2",
        Background1 => "bg1",
        Background2 => "bg2",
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

pub(crate) struct Scheme<'a, 'i> {
    slots: BTreeMap<ThemeColor, Node<'a, 'i>>,
    latin: [Node<'a, 'i>; 2],
    class: Conformance,
}

pub(crate) fn latin<'a, 'i>(fonts: Node<'a, 'i>, class: Conformance) -> Result<[Node<'a, 'i>; 2]> {
    let a = class.drawing();
    let face = |kind: &str| -> Result<_> {
        let collection = child(fonts, a, kind)?;
        for tag in ["ea", "cs"] {
            child(collection, a, tag)?
                .attribute("typeface")
                .ok_or(Error::InvalidPackage)?;
        }
        child(collection, a, "latin")
    };
    Ok([face("majorFont")?, face("minorFont")?])
}

fn color_nodes<'a, 'i>(
    colors: Node<'a, 'i>,
    class: Conformance,
) -> Result<BTreeMap<ThemeColor, Node<'a, 'i>>> {
    let a = class.drawing();
    let mut slots = BTreeMap::new();
    for slot in SLOTS {
        let wrapper = child(colors, a, drawing_name(slot))?;
        let mut choices = xml::children(wrapper).filter(|n| n.tag_name().namespace() == Some(a));
        let choice = choices.next().ok_or(Error::InvalidPackage)?;
        if choices.next().is_some() {
            return Err(Error::InvalidPackage);
        }
        slots.insert(slot, choice);
    }
    Ok(slots)
}

pub(crate) fn palette(colors: Node<'_, '_>, class: Conformance, map: &Mapping) -> Result<Palette> {
    colors::resolve(&color_nodes(colors, class)?, class, map)
}

/// The twelve scheme colors in the order of the theme part.
pub(crate) fn sheet_colors(
    root: Node<'_, '_>,
    class: Conformance,
) -> Result<[Option<[u8; 3]>; 12]> {
    let a = class.drawing();
    if !root.has_tag_name((a, "theme")) {
        return Err(Error::InvalidPackage);
    }
    let scheme = child(child(root, a, "themeElements")?, a, "clrScheme")?;
    let colors = palette(scheme, class, &SLOTS.into_iter().map(|k| (k, k)).collect())?;
    Ok(SLOTS.map(|slot| colors.get(&slot).copied()))
}

/// The major and the minor Latin font of a theme part.
pub(crate) fn sheet_fonts(root: Node<'_, '_>, class: Conformance) -> Result<[Option<String>; 2]> {
    let a = class.drawing();
    let elements = child(root, a, "themeElements").ok();
    let scheme = elements.and_then(|n| child(n, a, "fontScheme").ok());
    Ok(["majorFont", "minorFont"].map(|slot| {
        scheme
            .and_then(|n| child(n, a, slot).ok())
            .and_then(|n| child(n, a, "latin").ok())
            .and_then(|n| n.attribute("typeface"))
            .filter(|name| !name.trim().is_empty())
            .map(str::to_owned)
    }))
}

/// DrawingML colors against the scheme of one theme part.
#[derive(Default)]
pub(crate) struct Swatches(Palette);

impl Swatches {
    pub(crate) fn read(root: Node<'_, '_>, class: Conformance) -> Result<Self> {
        let a = class.drawing();
        let scheme = child(child(root, a, "themeElements")?, a, "clrScheme")?;
        Ok(Self(palette(
            scheme,
            class,
            &SLOTS.into_iter().map(|k| (k, k)).collect(),
        )?))
    }

    /// `base` replaces the placeholder color. None means no fixed opaque value.
    pub(crate) fn color(
        &self,
        node: Node<'_, '_>,
        class: Conformance,
        base: Option<[u8; 3]>,
    ) -> Result<Option<[u8; 3]>> {
        colors::single(node, class, &self.0, base)
    }
}

pub(crate) fn update_palette(
    colors: Node<'_, '_>,
    class: Conformance,
    old: &Palette,
    new: &Palette,
    edits: &mut Edits,
) -> Result<()> {
    let slots = color_nodes(colors, class)?;
    if old.keys().ne(new.keys()) {
        return Err(Error::Unrepresentable);
    }
    for (&slot, &rgb) in new {
        if old.get(&slot) != Some(&rgb) {
            colors::write(
                *slots.get(&slot).ok_or(Error::Unrepresentable)?,
                class,
                rgb,
                edits,
            )?;
        }
    }
    Ok(())
}

impl<'a, 'i> Scheme<'a, 'i> {
    pub(crate) fn parse(root: Node<'a, 'i>, class: Conformance) -> Result<Self> {
        let a = class.drawing();
        if !root.has_tag_name((a, "theme")) {
            return Err(Error::InvalidPackage);
        }
        let elements = child(root, a, "themeElements")?;
        let colors = child(elements, a, "clrScheme")?;
        let fonts = child(elements, a, "fontScheme")?;
        child(elements, a, "fmtScheme")?;
        Ok(Self {
            slots: color_nodes(colors, class)?,
            latin: latin(fonts, class)?,
            class,
        })
    }

    pub(crate) fn theme(&self, map: &Mapping) -> Result<Theme> {
        let face = |node: Node<'_, '_>| {
            node.attribute("typeface")
                .map(str::to_owned)
                .ok_or(Error::InvalidPackage)
        };
        let physical = colors::resolve(&self.slots, self.class, map)?;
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

    pub(crate) fn update(&self, map: &Mapping, old: &Theme, new: &Theme) -> Result<String> {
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
            let slot = *map.get(&role).ok_or(Error::Unrepresentable)?;
            if changed.insert(slot, rgb).is_some_and(|v| v != rgb) {
                return Err(Error::Unrepresentable);
            }
        }
        for (slot, rgb) in changed {
            let previous = map.iter().find_map(|(role, &physical)| {
                (physical == slot).then(|| old.colors.get(role)).flatten()
            });
            if previous != Some(&rgb) {
                let node = *self.slots.get(&slot).ok_or(Error::InvalidPackage)?;
                colors::write(node, self.class, rgb, &mut edits)?;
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

#[derive(Clone)]
pub(super) enum ThemeFace {
    Latin(ThemeFont),
    Localized(Arc<str>),
}

pub(super) type Faces = BTreeMap<&'static str, ThemeFace>;

fn script(language: &str) -> Option<String> {
    let lower = language.to_ascii_lowercase();
    let mut tags = lower.split('-');
    let primary = tags.next()?;
    let region = tags.next().unwrap_or_default();
    if region.len() == 4 && region.bytes().all(|b| b.is_ascii_alphabetic()) {
        let mut tag = region.to_owned();
        tag[..1].make_ascii_uppercase();
        return Some(tag);
    }
    let name = match primary {
        "zh" if matches!(region, "tw" | "hk" | "mo") => "Hant",
        "zh" => "Hans",
        "ja" => "Jpan",
        "ko" => "Hang",
        "ar" | "fa" | "ur" | "ps" => "Arab",
        "he" | "yi" => "Hebr",
        "th" => "Thai",
        "hi" | "mr" | "ne" => "Deva",
        "ta" => "Taml",
        "te" => "Telu",
        "bn" => "Beng",
        "en" | "es" | "fr" | "de" | "it" | "pt" | "pl" | "nl" | "tr" | "sv" => "Latn",
        "ru" | "uk" | "bg" => "Cyrl",
        "el" => "Grek",
        "vi" => "Viet",
        _ => return None,
    };
    Some(name.to_owned())
}

fn typefaces(scheme: &Scheme<'_, '_>, settings: &WordSettings) -> Result<Faces> {
    let a = scheme.class.drawing();
    let mut faces = Faces::new();
    for (latin, slot, names) in [
        (
            scheme.latin[0],
            ThemeFont::Major,
            ["majorAscii", "majorHAnsi", "majorEastAsia", "majorBidi"],
        ),
        (
            scheme.latin[1],
            ThemeFont::Minor,
            ["minorAscii", "minorHAnsi", "minorEastAsia", "minorBidi"],
        ),
    ] {
        let collection = latin.parent_element().ok_or(Error::InvalidPackage)?;
        for (index, (default, language)) in [
            ("latin", &settings.theme_language),
            ("latin", &settings.theme_language),
            ("ea", &settings.theme_asian_language),
            ("cs", &settings.theme_complex_language),
        ]
        .into_iter()
        .enumerate()
        {
            let preferred = language.as_deref().and_then(script).and_then(|script| {
                xml::children(collection)
                    .find(|n| {
                        n.has_tag_name((a, "font"))
                            && n.attribute("script") == Some(script.as_str())
                    })
                    .and_then(|n| n.attribute("typeface"))
                    .filter(|f| !f.trim().is_empty())
            });
            let value = if let Some(font) = preferred {
                ThemeFace::Localized(font.into())
            } else if default == "latin" {
                ThemeFace::Latin(slot)
            } else if let Some(font) = child(collection, a, default)?
                .attribute("typeface")
                .filter(|f| !f.trim().is_empty())
            {
                ThemeFace::Localized(font.into())
            } else {
                continue;
            };
            faces.insert(names[index], value);
        }
    }
    Ok(faces)
}

pub(super) fn read(book: &Opc<'_>, model: &mut Model) -> Result<Faces> {
    let Some(path) = book.single_related(book.main, "theme")? else {
        return Ok(Faces::new());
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
            return Ok(Faces::new());
        }
    }
    for (&role, &slot) in &map {
        if !theme.colors.contains_key(&role) {
            report(source.slots[&slot])?;
        }
    }
    model.set_theme(theme)?;
    typefaces(&source, model.word_settings())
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
