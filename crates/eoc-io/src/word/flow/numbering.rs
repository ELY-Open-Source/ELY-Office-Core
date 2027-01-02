//! ECMA-376-1 §17.9. The abstract levels are shared, counters belong to a numbering instance.
mod write;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eoc_model::Alignment;
use eoc_model::{ListLevel, ListSuffix, Marker, NumberFormat, Numbering, ParagraphFlow};
use roxmltree::Node;

use super::paragraph::indentation;
use crate::word::properties::read_format;
use crate::word::sections::{measure, on, one};
use crate::{Error, MAX_EXPANDED_BYTES, Result, xml};

pub(super) use write::Writer;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Key {
    pub id: u32,
    pub level: u8,
}

fn integer(value: &str) -> Result<u32> {
    value
        .trim_ascii()
        .parse()
        .map_err(|_| Error::InvalidPackage)
}

fn id(node: Node<'_, '_>, w: &str, key: &str) -> Result<u32> {
    integer(node.attribute((w, key)).ok_or(Error::InvalidPackage)?)
}

fn value<'a>(node: Node<'a, '_>, w: &str, key: &str) -> Result<Option<&'a str>> {
    one(node, w, key)?
        .map(|n| n.attribute((w, "val")).ok_or(Error::InvalidPackage))
        .transpose()
}

fn number(node: Node<'_, '_>, w: &str, key: &str) -> Result<Option<u32>> {
    value(node, w, key)?.map(integer).transpose()
}

fn index(level: u32) -> Result<u8> {
    if level > 8 {
        return Err(Error::InvalidPackage);
    }
    Ok(level as u8)
}

pub(super) fn key(node: Node<'_, '_>, w: &str) -> Result<Option<Key>> {
    let Some(id) = number(node, w, "numId")?.filter(|&id| id != 0) else {
        return Ok(None);
    };
    let level = index(number(node, w, "ilvl")?.unwrap_or_default())?;
    Ok(Some(Key { id, level }))
}

pub(super) fn suppressed(ppr: Node<'_, '_>, w: &str) -> Result<bool> {
    let Some(pr) = one(ppr, w, "numPr")? else {
        return Ok(false);
    };
    Ok(number(pr, w, "numId")? == Some(0))
}

fn number_tab(pr: Node<'_, '_>, w: &str) -> Result<Option<i32>> {
    let Some(tabs) = one(pr, w, "tabs")? else {
        return Ok(None);
    };
    let mut tab = None;
    for n in xml::children(tabs)
        .filter(|n| n.has_tag_name((w, "tab")) && n.attribute((w, "val")) == Some("num"))
    {
        let raw = n.attribute((w, "pos")).ok_or(Error::InvalidPackage)?;
        if tab.replace(measure(Some(raw), 0i32)?).is_some() {
            return Err(Error::Unsupported);
        }
    }
    Ok(tab)
}

/// Whether the label has only characters that take the font for Latin text. Symbols count as such.
fn western(marker: Marker, pattern: &str) -> bool {
    use NumberFormat as F;
    let number = match marker {
        Marker::Bullet => true,
        Marker::Number(format) => matches!(
            format,
            F::Decimal
                | F::UpperRoman
                | F::LowerRoman
                | F::UpperLetter
                | F::LowerLetter
                | F::Ordinal
                | F::CardinalText
                | F::OrdinalText
                | F::Hex
                | F::DecimalZero
                | F::NumberInDash
                | F::HalfWidth
        ),
    };
    number
        && pattern
            .chars()
            .all(|c| c < '\u{2e80}' || matches!(c, '\u{f000}'..='\u{f0ff}'))
}

/// Word names only these two slots for the bullets and numbers it offers.
fn label_font(run: Node<'_, '_>, w: &str) -> Option<String> {
    let fonts = one(run, w, "rFonts").ok().flatten()?;
    let name = |slot| {
        fonts
            .attribute((w, slot))
            .filter(|name| !name.trim().is_empty())
    };
    let family = name("ascii")?;
    (name("hAnsi") == Some(family)).then(|| family.to_owned())
}

fn level(node: Node<'_, '_>, w: &str, position: u8) -> Result<ListLevel> {
    if one(node, w, "lvlPicBulletId")?.is_some()
        || one(node, w, "isLgl")?
            .map(|n| on(n.attribute((w, "val")), true))
            .transpose()?
            == Some(true)
        || one(node, w, "numFmt")?.is_some_and(|n| n.has_attribute((w, "format")))
    {
        return Err(Error::Unsupported);
    }
    let marker = match value(node, w, "numFmt")?.unwrap_or("decimal") {
        "bullet" => Marker::Bullet,
        name => Marker::Number(NumberFormat::from_word(name).ok_or(Error::Unsupported)?),
    };
    let pattern = if let Some(text) = one(node, w, "lvlText")? {
        let pattern = text.attribute((w, "val")).unwrap_or_default();
        if pattern.is_empty() && on(text.attribute((w, "null")), false)? {
            return Err(Error::Unsupported);
        }
        pattern.to_owned()
    } else {
        String::new()
    };
    let suffix = match value(node, w, "suff")?.unwrap_or("tab") {
        "tab" => ListSuffix::Tab,
        "space" => ListSuffix::Space,
        "nothing" => ListSuffix::Nothing,
        _ => return Err(Error::InvalidPackage),
    };
    let alignment = match value(node, w, "lvlJc")? {
        None => None,
        Some("start" | "left") => Some(Alignment::Start),
        Some("center") => Some(Alignment::Center),
        Some("end" | "right") => Some(Alignment::End),
        _ => return Err(Error::Unsupported),
    };
    let run = one(node, w, "rPr")?;
    let mut format = run
        .map(|pr| read_format(pr, w))
        .transpose()?
        .unwrap_or_default();
    if format.font_family.is_none() && western(marker, &pattern) {
        format.font_family = run.and_then(|pr| label_font(pr, w));
    }
    let mut flow = ParagraphFlow::default();
    let mut tab = None;
    if let Some(pr) = one(node, w, "pPr")? {
        tab = number_tab(pr, w)?;
        if let Some(ind) = one(pr, w, "ind")? {
            indentation(ind, w, &mut flow)?;
        }
    }
    let restart_after = number(node, w, "lvlRestart")?
        .filter(|&n| n <= u32::from(position))
        .map(|n| n as u8);
    Ok(ListLevel {
        marker,
        pattern,
        start: number(node, w, "start")?.unwrap_or_default(),
        restart_after,
        suffix,
        alignment,
        tab,
        format,
        indent: flow.start,
        first_line: flow.first_line,
    })
}

type Levels = Arc<[ListLevel]>;

struct Instance<'a, 'i> {
    node: Node<'a, 'i>,
    base: u32,
}

struct Resolved {
    instance: String,
    levels: Levels,
    starts: [Option<u32>; 9],
    replaced: bool,
}

pub(super) struct Catalog<'a, 'i> {
    root: Option<Node<'a, 'i>>,
    w: &'static str,
    templates: BTreeMap<u32, Node<'a, 'i>>,
    instances: BTreeMap<u32, Instance<'a, 'i>>,
    primary: BTreeMap<u32, Option<u32>>,
    cache: BTreeMap<u32, Result<Resolved>>,
    levels: BTreeMap<u32, Result<Levels>>,
    seen: BTreeSet<Key>,
    remaining: usize,
}

fn charge(budget: &mut usize, bytes: usize) -> Result<()> {
    *budget = budget.checked_sub(bytes).ok_or(Error::Limit)?;
    Ok(())
}

impl<'a, 'i> Catalog<'a, 'i> {
    pub fn new(root: Option<Node<'a, 'i>>, w: &'static str) -> Result<Self> {
        let mut result = Self {
            root,
            w,
            templates: BTreeMap::new(),
            instances: BTreeMap::new(),
            primary: BTreeMap::new(),
            cache: BTreeMap::new(),
            levels: BTreeMap::new(),
            seen: BTreeSet::new(),
            remaining: MAX_EXPANDED_BYTES,
        };
        let Some(root) = root else { return Ok(result) };
        if !root.has_tag_name((w, "numbering")) {
            return Err(Error::InvalidPackage);
        }
        for node in xml::children(root) {
            if node.has_tag_name((w, "abstractNum")) {
                let index = id(node, w, "abstractNumId")?;
                if result.templates.insert(index, node).is_some() {
                    return Err(Error::InvalidPackage);
                }
            } else if node.has_tag_name((w, "num")) {
                let index = id(node, w, "numId")?;
                let base = number(node, w, "abstractNumId")?.ok_or(Error::InvalidPackage)?;
                if result
                    .instances
                    .insert(index, Instance { node, base })
                    .is_some()
                {
                    return Err(Error::InvalidPackage);
                }
                if !xml::children(node).any(|n| n.has_tag_name((w, "lvlOverride"))) {
                    result
                        .primary
                        .entry(base)
                        .and_modify(|entry| *entry = None)
                        .or_insert(Some(index));
                }
            }
        }
        Ok(result)
    }

    fn template(node: Node<'_, '_>, w: &str) -> Result<Levels> {
        if one(node, w, "numStyleLink")?.is_some() {
            return Err(Error::Unsupported);
        }
        let mut levels = BTreeMap::new();
        for item in xml::children(node).filter(|n| n.has_tag_name((w, "lvl"))) {
            let i = index(id(item, w, "ilvl")?)?;
            if levels.insert(i, level(item, w, i)?).is_some() {
                return Err(Error::InvalidPackage);
            }
        }
        if levels.keys().enumerate().any(|(i, &n)| usize::from(n) != i) {
            return Err(Error::Unsupported);
        }
        Ok(levels.into_values().collect::<Vec<_>>().into())
    }

    fn resolve(&mut self, id_value: u32) -> Result<Resolved> {
        let w = self.w;
        let instance = self.instances.get(&id_value).ok_or(Error::InvalidPackage)?;
        let template = *self
            .templates
            .get(&instance.base)
            .ok_or(Error::InvalidPackage)?;
        let mut levels = self
            .levels
            .entry(instance.base)
            .or_insert_with(|| Self::template(template, w))
            .clone()?;
        let mut starts = [None; 9];
        let mut custom = BTreeMap::new();
        let mut overridden = [false; 9];
        for item in xml::children(instance.node).filter(|n| n.has_tag_name((w, "lvlOverride"))) {
            let i = index(id(item, w, "ilvl")?)?;
            let slot = usize::from(i);
            if std::mem::replace(&mut overridden[slot], true) {
                return Err(Error::InvalidPackage);
            }
            starts[slot] = number(item, w, "startOverride")?;
            if let Some(replacement) = one(item, w, "lvl")? {
                custom.insert(slot, level(replacement, w, i)?);
            }
        }
        let replaced = !custom.is_empty();
        if replaced {
            for item in levels.iter() {
                charge(
                    &mut self.remaining,
                    size_of::<ListLevel>() + item.pattern.len(),
                )?;
            }
            let mut all = levels.to_vec();
            for (i, replacement) in custom {
                if i > all.len() {
                    return Err(Error::Unsupported);
                }
                if i == all.len() {
                    all.push(replacement);
                } else {
                    all[i] = replacement;
                }
            }
            levels = all.into();
        }
        let name = value(template, w, "name")?.filter(|s| !s.trim().is_empty());
        let alias = match self.primary.get(&instance.base) {
            Some(None) => None,
            _ if replaced => None,
            _ => name,
        };
        let label = if let Some(name) = alias {
            charge(&mut self.remaining, name.len())?;
            name.to_owned()
        } else {
            id_value.to_string()
        };
        Ok(Resolved {
            instance: label,
            levels,
            starts,
            replaced,
        })
    }

    pub fn note(&mut self, key: Key) {
        self.seen.insert(key);
    }

    fn load(&mut self, id: u32) -> Result<()> {
        if !self.cache.contains_key(&id) {
            let entry = self.resolve(id);
            self.cache.insert(id, entry);
        }
        self.cache
            .get(&id)
            .ok_or(Error::InvalidPackage)?
            .as_ref()
            .map(drop)
            .map_err(|e| *e)
    }

    // ECMA-376-1 §§17.3.1.19 and 17.9.24 ignore ilvl in a paragraph style. Word 16 uses it when no level
    // links to the style.
    pub fn style(&mut self, node: Node<'_, '_>, style: &str) -> Result<Option<(Key, Numbering)>> {
        let w = self.w;
        let Some(id) = number(node, w, "numId")?.filter(|&v| v != 0) else {
            return Ok(None);
        };
        self.load(id)?;
        let source = self
            .cache
            .get_mut(&id)
            .ok_or(Error::InvalidPackage)?
            .as_mut()
            .map_err(|e| *e)?;
        let instance = self.instances.get(&id).ok_or(Error::InvalidPackage)?;
        let template = self
            .templates
            .get(&instance.base)
            .ok_or(Error::InvalidPackage)?;
        let mut matching = None;
        for item in xml::children(*template).filter(|n| n.has_tag_name((w, "lvl"))) {
            if value(item, w, "pStyle")? == Some(style) {
                let position = index(self::id(item, w, "ilvl")?)?;
                if matching.replace(position).is_some() {
                    return Err(Error::Unsupported);
                }
            }
        }
        let level = match matching {
            Some(level) => level,
            None => index(number(node, w, "ilvl")?.unwrap_or_default())?,
        };
        if usize::from(level) >= source.levels.len() {
            return Err(Error::Unsupported);
        }
        // A style is reused by every paragraph. Its override is the instance's initial count.
        if source.starts.iter().any(Option::is_some) {
            charge(
                &mut self.remaining,
                template.range().len() + size_of_val(source.levels.as_ref()),
            )?;
            let levels = Arc::make_mut(&mut source.levels);
            for (i, start) in source.starts.iter_mut().enumerate() {
                if let Some(n) = start.take() {
                    levels.get_mut(i).ok_or(Error::InvalidPackage)?.start = n;
                }
            }
            source.replaced = true;
        }
        charge(
            &mut self.remaining,
            source.instance.len() + size_of::<Numbering>(),
        )?;
        Ok(Some((
            Key { id, level },
            Numbering {
                instance: source.instance.clone(),
                levels: Arc::clone(&source.levels),
                level,
                restart: None,
            },
        )))
    }

    /// The list of a paragraph that is no longer in it, which does not count as a use.
    pub fn peek(&mut self, key: Key) -> Result<Numbering> {
        let first = !self.seen.contains(&key);
        let found = self.bind(key);
        if first {
            self.seen.remove(&key);
        }
        found
    }

    pub fn bind(&mut self, key: Key) -> Result<Numbering> {
        self.load(key.id)?;
        let source = self
            .cache
            .get(&key.id)
            .ok_or(Error::InvalidPackage)?
            .as_ref()
            .map_err(|e| *e)?;
        let level = usize::from(key.level);
        if level >= source.levels.len() {
            return Err(Error::InvalidPackage);
        }
        let restart = if self.seen.insert(key) {
            source.starts[level]
        } else {
            None
        };
        charge(
            &mut self.remaining,
            source.instance.len() + size_of::<Numbering>(),
        )?;
        Ok(Numbering {
            instance: source.instance.clone(),
            levels: Arc::clone(&source.levels),
            level: key.level,
            restart,
        })
    }
}
