//! ODF 1.2 §§20.181, 20.195, 20.215 and 20.335. The Latin slot is the language of a
//! Format. Slides read and write the Asian or the complex slot as its second language.
use super::{BTreeMap, BTreeSet, Error, FO, Node, OFFICE, Result, STYLE, TextAttributes, held};

#[cfg(test)]
mod tests;

fn alpha(value: &str) -> bool {
    value.bytes().all(|byte| byte.is_ascii_alphabetic())
}

fn primary(value: &str) -> bool {
    (2..=3).contains(&value.len()) && alpha(value)
}

fn script(value: &str) -> bool {
    value.len() == 4 && alpha(value) && !value.eq_ignore_ascii_case("none")
}

fn country(value: &str) -> bool {
    value.len() == 2 && alpha(value)
}

struct Tag<'a> {
    language: &'a str,
    script: Option<&'a str>,
    region: Option<&'a str>,
    simple: bool,
}

impl<'a> Tag<'a> {
    // Parse RFC 5646 §2.1 subtags without guessing a locale or consulting a registry.
    fn parse(value: &'a str) -> Option<Self> {
        if value
            .split('-')
            .any(|s| !(1..=8).contains(&s.len()) || !s.bytes().all(|b| b.is_ascii_alphanumeric()))
        {
            return None;
        }
        let mut parts = value.split('-').peekable();
        let language = parts.next()?;
        if language.eq_ignore_ascii_case("x") {
            parts.next()?;
            return Some(Self {
                language,
                script: None,
                region: None,
                simple: false,
            });
        }
        if !primary(language) {
            return None;
        }
        let mut simple = true;
        for _ in 0..3 {
            if parts.next_if(|s| s.len() == 3 && alpha(s)).is_none() {
                break;
            }
            simple = false;
        }
        let script = parts.next_if(|s| script(s));
        let region =
            parts.next_if(|s| country(s) || s.len() == 3 && s.bytes().all(|b| b.is_ascii_digit()));
        simple &= region.is_none_or(country) && parts.peek().is_none();
        let mut variants = BTreeSet::new();
        while let Some(variant) =
            parts.next_if(|s| s.len() >= 5 || s.len() == 4 && s.as_bytes()[0].is_ascii_digit())
        {
            if !variants.insert(variant.to_ascii_lowercase()) {
                return None;
            }
        }
        let mut extensions = BTreeSet::new();
        while let Some(key) = parts.next() {
            if key.eq_ignore_ascii_case("x") {
                parts.next()?;
                break;
            }
            if key.len() != 1 || !extensions.insert(key.as_bytes()[0].to_ascii_lowercase()) {
                return None;
            }
            parts.next_if(|s| s.len() >= 2)?;
            while parts.next_if(|s| s.len() >= 2).is_some() {}
        }
        Some(Self {
            language,
            script,
            region,
            simple,
        })
    }
}

pub(in crate::odf::word) fn read(props: Node<'_, '_>) -> Result<Option<String>> {
    let lang = props.attribute((FO, "language"));
    let writing = props.attribute((FO, "script"));
    let region = props.attribute((FO, "country"));
    if !lang.is_none_or(primary) || !writing.is_none_or(script) || !region.is_none_or(country) {
        return Err(Error::Unsupported);
    }
    if let Some(value) = props.attribute((STYLE, "rfc-language-tag")) {
        let tag = Tag::parse(value).ok_or(Error::Unsupported)?;
        for (fallback, actual) in [
            (lang, Some(tag.language)),
            (writing, tag.script),
            (region, tag.region),
        ] {
            if let Some(part) = fallback
                && !actual.is_some_and(|code| code.eq_ignore_ascii_case(part))
            {
                return Err(Error::Unsupported);
            }
        }
        return Ok(Some(value.to_owned()));
    }
    let Some(language) = lang else {
        if writing.is_some() || region.is_some() {
            return Err(Error::Unsupported);
        }
        return Ok(None);
    };
    let mut tag = language.to_owned();
    for part in [writing, region].into_iter().flatten() {
        tag.push('-');
        tag.push_str(part);
    }
    Ok(Some(tag))
}

pub(crate) fn valid(value: &str) -> bool {
    Tag::parse(value).is_some()
}

const PARTS: [&str; 4] = ["language", "script", "country", "rfc-language-tag"];

/// The second language and the slot it comes from. Two filled slots leave the complex one unread.
pub(super) fn read_other(props: Node<'_, '_>) -> Option<(String, &'static str)> {
    ["asian", "complex"].into_iter().find_map(|slot| {
        let part = |name: &str| {
            props
                .attribute((STYLE, format!("{name}-{slot}").as_str()))
                .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("none"))
        };
        let [language, script, country, whole] = PARTS.map(part);
        let tag = match (whole, language) {
            (Some(tag), _) => tag.to_owned(),
            (None, Some(language)) => [Some(language), script, country]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("-"),
            (None, None) => return None,
        };
        (valid(&tag) && held::slot(&tag) == Some(slot)).then_some((tag, slot))
    })
}

/// Whether the attribute belongs to the slot.
pub(super) fn in_slot(name: &str, slot: &str) -> bool {
    name.strip_suffix(slot)
        .and_then(|name| name.strip_suffix('-'))
        .is_some_and(|name| PARTS.contains(&name))
}

pub(super) fn write_other(value: &str, attrs: &mut TextAttributes) -> Result<()> {
    let slot = held::slot(value).ok_or(Error::Unrepresentable)?;
    let mut latin = BTreeMap::new();
    write(value, &mut latin)?;
    attrs.extend(latin.into_iter().filter_map(|(key, value)| {
        let (_, name) = key.split_once(':')?;
        Some((format!("style:{name}-{slot}"), value))
    }));
    Ok(())
}

pub(super) fn write(value: &str, attrs: &mut TextAttributes) -> Result<()> {
    let tag = Tag::parse(value).ok_or(Error::Unrepresentable)?;
    if tag.simple {
        attrs.insert("fo:language".into(), tag.language.to_owned());
        if let Some(script) = tag.script {
            attrs.insert("fo:script".into(), script.to_owned());
        }
        if let Some(region) = tag.region {
            attrs.insert("fo:country".into(), region.to_owned());
        }
    } else {
        attrs.insert("style:rfc-language-tag".into(), value.to_owned());
    }
    Ok(())
}

// A named character language takes precedence over automatic properties on an outer span or paragraph.
pub(super) fn character_styles<'a>(
    root: Node<'a, '_>,
    sheet: Option<Node<'a, '_>>,
) -> BTreeSet<&'a str> {
    let mut named = BTreeSet::new();
    let Some(sheet) = sheet else { return named };
    let text_style = |node: &Node<'_, '_>| {
        node.has_tag_name((STYLE, "style")) && node.attribute((STYLE, "family")) == Some("text")
    };
    let mut children = BTreeMap::<&str, Vec<&str>>::new();
    let mut pending = Vec::new();
    for style in sheet
        .children()
        .filter(|n| n.has_tag_name((OFFICE, "styles")))
        .flat_map(|n| n.children())
        .filter(text_style)
    {
        let Some(name) = style.attribute((STYLE, "name")) else {
            continue;
        };
        if let Some(parent) = style.attribute((STYLE, "parent-style-name")) {
            children.entry(parent).or_default().push(name);
        }
        if style.children().any(|n| {
            n.has_tag_name((STYLE, "text-properties"))
                && (n.has_attribute((FO, "language"))
                    || n.has_attribute((STYLE, "rfc-language-tag")))
        }) {
            pending.push(name);
        }
    }
    while let Some(name) = pending.pop() {
        if named.insert(name)
            && let Some(mut derived) = children.remove(name)
        {
            pending.append(&mut derived);
        }
    }
    let mut active = named.clone();
    for style in root
        .children()
        .filter(|n| n.has_tag_name((OFFICE, "automatic-styles")))
        .flat_map(|n| n.children())
        .filter(text_style)
    {
        let Some(name) = style.attribute((STYLE, "name")) else {
            continue;
        };
        if style
            .attribute((STYLE, "parent-style-name"))
            .is_some_and(|parent| named.contains(parent))
        {
            active.insert(name);
        } else {
            active.remove(name);
        }
    }
    active
}

// Changing a named language can uncover a previously masked automatic paragraph language.
pub(super) fn covered<'a>(
    model: &eoc_model::Model,
    runs: &'a [eoc_model::CharacterStyle],
) -> Result<Vec<&'a std::ops::Range<usize>>> {
    let mut ranges = Vec::new();
    for run in runs {
        let mut next = Some(run.style);
        while let Some(id) = next {
            let style = model.style(id)?;
            if style.format.language.is_some() {
                ranges.push(&run.bytes);
                break;
            }
            next = style.parent;
        }
    }
    Ok(ranges)
}

// Editing an existing declaration must clear its actual fallback attributes as well.
pub(in crate::odf::word) fn source(props: Node<'_, '_>, attrs: &mut TextAttributes) {
    for (ns, name, key) in [
        (FO, "language", "fo:language"),
        (FO, "script", "fo:script"),
        (FO, "country", "fo:country"),
        (STYLE, "rfc-language-tag", "style:rfc-language-tag"),
    ] {
        if let Some(value) = props.attribute((ns, name)) {
            attrs.insert(key.into(), value.to_owned());
        } else {
            attrs.remove(key);
        }
    }
}
