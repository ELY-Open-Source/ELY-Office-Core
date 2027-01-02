//! ODF 1.4 Part 3 §§16.29.29, 20. Font sizes use hundredths of a point in the model.
use eoc_model::{EMU_PER_PT, EMU_PER_TWIP, Script};

use super::*;

struct Local {
    format: Format,
    removable: bool,
}

pub(in crate::odf::word) struct Direct<'a, 'i> {
    styles: BTreeMap<&'a str, BTreeMap<&'a str, Option<Local>>>,
    character_languages: BTreeSet<&'a str>,
    pub(in crate::odf::word) fonts: text::Fonts<'a, 'i>,
}

pub(super) fn color(value: &str) -> Option<[u8; 3]> {
    let value = value.strip_prefix('#')?;
    if value.len() != 6 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some([0, 2, 4].map(|i| u8::from_str_radix(&value[i..i + 2], 16).unwrap_or_default()))
}

pub(in crate::odf) fn checked_text(
    props: Node<'_, '_>,
    named_scripts: bool,
) -> Result<(Format, bool)> {
    let local = read_value(props, named_scripts)?;
    Ok((local.format, local.removable))
}

fn read_value(props: Node<'_, '_>, named_scripts: bool) -> Result<Local> {
    let (second, slot) = named_scripts
        .then(|| language::read_other(props))
        .flatten()
        .unzip();
    let mut format = Format {
        language: language::read(props)?,
        alt_language: second,
        ..Format::default()
    };
    let lines = lines::read(props, &mut format);
    let mut removable = true;
    for attr in props.attributes() {
        let value = attr.value().trim_ascii();
        let known = match (attr.namespace(), attr.name()) {
            (Some(FO | STYLE), name) if lines.contains(&name) => true,
            (Some(FO), "language" | "country" | "script") | (Some(STYLE), "rfc-language-tag") => {
                true
            }
            (Some(FO), "font-family") => {
                format.font_family = text::family(value)
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned);
                format.font_family.is_some()
            }
            (Some(FO), "letter-spacing") if named_scripts => {
                let twip = i128::from(EMU_PER_TWIP);
                format.spacing = if value == "normal" {
                    Some(0)
                } else {
                    let emu = odf::slides::scaled_emu(value, 1).ok();
                    emu.and_then(|n| i32::try_from((n + n.signum() * twip / 2) / twip).ok())
                };
                format.spacing.is_some()
            }
            (Some(FO), "font-size") => {
                let scale = i128::from(EMU_PER_PT);
                format.font_size_hundredths_pt = odf::slides::scaled_emu(value, 100)
                    .ok()
                    .and_then(|n| u32::try_from((n + scale / 2) / scale).ok())
                    .and_then(NonZeroU32::new);
                format.font_size_hundredths_pt.is_some()
            }
            (Some(FO), "font-weight") => {
                format.bold = match value {
                    "bold" | "700" => Some(true),
                    "normal" | "400" => Some(false),
                    _ => None,
                };
                format.bold.is_some()
            }
            (Some(FO), "font-style") => {
                format.italic = match value {
                    "italic" => Some(true),
                    "normal" => Some(false),
                    _ => None,
                };
                format.italic.is_some()
            }
            (Some(TEXT), "display") => {
                format.hidden = match value {
                    "none" => Some(true),
                    "true" => Some(false),
                    "condition" if hidden_condition(props) => Some(true),
                    _ => None,
                };
                format.hidden.is_some()
            }
            (Some(TEXT), "condition") => hidden_condition(props),
            (Some(FO), "color")
                if props.attribute((STYLE, "use-window-font-color")) != Some("true") =>
            {
                format.color_rgb = color(value);
                format.color_rgb.is_some()
            }
            (Some(STYLE), "use-window-font-color") => {
                value == "false" && props.has_attribute((FO, "color"))
            }
            (Some(FO), "background-color") => {
                format.highlight_rgb = color(value);
                format.highlight_rgb.is_some()
            }
            (Some(STYLE), "text-position") => {
                format.script = match value.split_ascii_whitespace().next() {
                    Some("super") => Some(Script::Superscript),
                    Some("sub") => Some(Script::Subscript),
                    Some("0%") => Some(Script::Baseline),
                    _ => None,
                };
                matches!(
                    value,
                    "super" | "sub" | "0%" | "0% 100%" | "super 58%" | "sub 58%"
                )
            }
            (Some(STYLE), "font-family-asian" | "font-family-complex") if named_scripts => {
                text::family(value).is_some_and(|f| !f.trim().is_empty())
            }
            (Some(STYLE), key) if slot.is_some_and(|slot| language::in_slot(key, slot)) => true,
            (Some(STYLE), key) => key
                .strip_suffix("-asian")
                .or_else(|| key.strip_suffix("-complex"))
                .is_some_and(|base| {
                    matches!(
                        base,
                        "font-family" | "font-size" | "font-weight" | "font-style"
                    ) && props.attribute((FO, base)) == Some(value)
                }),
            _ => false,
        };
        removable &= known;
    }
    Ok(Local { format, removable })
}

fn inherit(target: &mut Format, other: &Format, language: bool) {
    target.bold = target.bold.or(other.bold);
    target.italic = target.italic.or(other.italic);
    target.hidden = target.hidden.or(other.hidden);
    target.color_rgb = target.color_rgb.or(other.color_rgb);
    target.highlight_rgb = target.highlight_rgb.or(other.highlight_rgb);
    target.script = target.script.or(other.script);
    target.underline = target.underline.or(other.underline);
    target.underline_rgb = target.underline_rgb.or(other.underline_rgb);
    target.strike = target.strike.or(other.strike);
    target.caps = target.caps.or(other.caps);
    target.small_caps = target.small_caps.or(other.small_caps);
    target.font_size_hundredths_pt = target
        .font_size_hundredths_pt
        .or(other.font_size_hundredths_pt);
    if target.font_family.is_none() {
        target.font_family.clone_from(&other.font_family);
    }
    if language && target.language.is_none() {
        target.language.clone_from(&other.language);
    }
}

fn drops(old: &Format, new: &Format) -> bool {
    (old.font_family.is_some() && new.font_family.is_none())
        || (old.language.is_some() && new.language.is_none())
        || (old.font_size_hundredths_pt.is_some() && new.font_size_hundredths_pt.is_none())
        || (old.bold.is_some() && new.bold.is_none())
        || (old.italic.is_some() && new.italic.is_none())
        || (old.hidden.is_some() && new.hidden.is_none())
        || (old.color_rgb.is_some() && new.color_rgb.is_none())
        || (old.highlight_rgb.is_some() && new.highlight_rgb.is_none())
        || (old.script.is_some() && new.script.is_none())
        || (old.underline.is_some() && new.underline.is_none())
        || (old.underline_rgb.is_some() && new.underline_rgb.is_none())
        || (old.strike.is_some() && new.strike.is_none())
        || (old.caps.is_some() && new.caps.is_none())
        || (old.small_caps.is_some() && new.small_caps.is_none())
}

// A cloned automatic style keeps its named parent and all unrelated properties.
pub(super) fn clear(style: Node<'_, '_>, old: &Format, edits: &mut Edits) -> Result<()> {
    let mut candidates = style
        .children()
        .filter(|n| n.has_tag_name((STYLE, "text-properties")));
    let props = candidates.next().ok_or(Error::Unrepresentable)?;
    if candidates.next().is_some() || props.has_children() {
        return Err(Error::Unrepresentable);
    }
    let mut keys = text_attributes(old)?;
    if old.language.is_some() {
        language::source(props, &mut keys);
    }
    if old.hidden.is_some() && hidden_condition(props) {
        keys.insert("text:condition".into(), String::new());
    }
    if old.font_family.is_some() {
        for name in ["font-name", "font-name-asian", "font-name-complex"] {
            keys.insert(format!("style:{name}"), String::new());
        }
    }
    let mut removed = 0;
    for attr in props.attributes() {
        let prefix = match attr.namespace() {
            Some(FO) => "fo",
            Some(STYLE) => "style",
            Some(TEXT) => "text",
            _ => continue,
        };
        let key = attr.name();
        if !keys.contains_key(&format!("{prefix}:{key}")) {
            continue;
        }
        if let Some(base) = key
            .strip_suffix("-asian")
            .or_else(|| key.strip_suffix("-complex"))
            && !matches!(base, "font-name" | "font-family")
            && props.attribute((FO, base)) != Some(attr.value())
        {
            return Err(Error::Unrepresentable);
        }
        if key == "text-position"
            && !matches!(
                attr.value().trim_ascii(),
                "sub" | "super" | "0%" | "0% 100%" | "sub 58%" | "super 58%"
            )
        {
            return Err(Error::Unrepresentable);
        }
        removed += 1;
    }
    if removed == props.attributes().len() {
        edits.replace(props.range(), String::new());
        return Ok(());
    }
    for (ns, prefix) in TEXT_NAMESPACES {
        let changes: Vec<_> = keys
            .keys()
            .filter_map(|key| {
                let (family, name) = key.split_once(':')?;
                (family == prefix).then_some((name, None))
            })
            .collect();
        attributes(props, ns, prefix, &changes, edits)?;
    }
    Ok(())
}

fn overlaps<'a>(formats: &'a [TextFormat], range: &Range<usize>) -> &'a [TextFormat] {
    let left = formats.partition_point(|r| r.bytes.end <= range.start);
    let right = formats.partition_point(|r| r.bytes.start < range.end);
    &formats[left..right]
}

fn append(
    result: &mut Vec<TextFormat>,
    bytes: Range<usize>,
    format: &Format,
    budget: &mut usize,
) -> Result<()> {
    if bytes.is_empty() || format == &Format::default() {
        return Ok(());
    }
    if let Some(last) = result.last_mut()
        && last.bytes.end == bytes.start
        && last.format == *format
    {
        last.bytes.end = bytes.end;
    } else {
        charge(
            budget,
            size_of::<TextFormat>()
                + format.font_family.as_ref().map_or(0, String::len)
                + format.language.as_ref().map_or(0, String::len),
        )?;
        result.try_reserve(1).map_err(|_| Error::Limit)?;
        result.push(TextFormat {
            bytes,
            format: format.clone(),
        });
    }
    Ok(())
}

impl<'a, 'i> Direct<'a, 'i> {
    pub(in crate::odf::word) fn new(
        root: Node<'a, 'i>,
        sheet: Option<Node<'a, 'i>>,
    ) -> Result<Self> {
        let mut result = Self {
            styles: BTreeMap::new(),
            character_languages: BTreeSet::new(),
            fonts: text::Fonts::new(root, sheet),
        };
        for style in root
            .children()
            .filter(|n| n.has_tag_name((OFFICE, "automatic-styles")))
            .flat_map(|c| c.children())
            .filter(|n| n.has_tag_name((STYLE, "style")))
        {
            let Some(family @ ("text" | "paragraph")) = style.attribute((STYLE, "family")) else {
                continue;
            };
            let Some(name) = style.attribute((STYLE, "name")) else {
                continue;
            };
            let mut props = style
                .children()
                .filter(|n| n.has_tag_name((STYLE, "text-properties")));
            let local = props
                .next()
                .map(|props| -> Result<Local> {
                    let mut local = read_value(props, false)?;
                    local.format.font_family = result.fonts.uniform(props).map(str::to_owned);
                    local.removable &= family == "text" && reusable_text(style).is_some();
                    Ok(local)
                })
                .transpose()?;
            if props.next().is_some() {
                return Err(Error::InvalidPackage);
            }
            result
                .styles
                .entry(family)
                .or_default()
                .entry(name)
                .and_modify(|old| *old = None)
                .or_insert(local);
        }
        if result
            .styles
            .values()
            .flat_map(|styles| styles.values())
            .flatten()
            .any(|local| local.format.language.is_some())
        {
            result.character_languages = language::character_styles(root, sheet);
        }
        Ok(result)
    }

    fn local(&self, node: Node<'_, '_>) -> Option<&Local> {
        let family = match (node.tag_name().namespace(), node.tag_name().name()) {
            (Some(TEXT), "span") => "text",
            (Some(TEXT), "p" | "h") => "paragraph",
            _ => return None,
        };
        let name = node.attribute((TEXT, "style-name"))?;
        self.styles.get(family)?.get(name)?.as_ref()
    }

    pub(super) fn removable(&self, node: Node<'_, '_>) -> bool {
        self.local(node).is_some_and(|local| local.removable)
    }

    pub(super) fn original(&self, node: Node<'_, '_>) -> Result<&Format> {
        self.local(node)
            .map(|local| &local.format)
            .ok_or(Error::Unrepresentable)
    }

    pub(in crate::odf::word) fn read(
        &self,
        p: Node<'_, '_>,
        value: &str,
        remaining: &mut usize,
    ) -> Result<Vec<TextFormat>> {
        self.read_skipping(p, value, remaining, &BTreeSet::new())
    }

    fn read_skipping(
        &self,
        p: Node<'_, '_>,
        value: &str,
        remaining: &mut usize,
        skip: &BTreeSet<usize>,
    ) -> Result<Vec<TextFormat>> {
        let mut result = Vec::new();
        if self.styles.is_empty() {
            return Ok(result);
        }
        let decoded = text::decode(p, value.len(), |node, _, _, bytes| {
            let mut format = Format::default();
            let mut language = true;
            for current in node.ancestors().skip(1) {
                if !skip.contains(&current.range().start)
                    && let Some(local) = self.local(current)
                {
                    inherit(&mut format, &local.format, language);
                }
                if current == p {
                    break;
                }
                if !self.character_languages.is_empty()
                    && (current.has_tag_name((TEXT, "span")) || current.has_tag_name((TEXT, "a")))
                    && current
                        .attribute((TEXT, "style-name"))
                        .is_some_and(|name| self.character_languages.contains(name))
                {
                    language = false;
                }
            }
            let bytes = bytes.start.min(value.len())..bytes.end.min(value.len());
            if let Some(name) = format.font_family.as_deref() {
                let families = self.fonts.by_script(node)?;
                if families.iter().flatten().any(|&face| face != name) {
                    let mut fallback = format.clone();
                    fallback.font_family = None;
                    for (offset, c) in fragment(value, bytes.clone())?.char_indices() {
                        let at = bytes.start + offset;
                        let local = text::script(c).and_then(|i| families[i]) == Some(name);
                        let chosen = if local { &format } else { &fallback };
                        append(&mut result, at..at + c.len_utf8(), chosen, remaining)?;
                    }
                    return Ok(());
                }
            }
            append(&mut result, bytes, &format, remaining)
        })?;
        if decoded != value {
            return Err(Error::Unrepresentable);
        }
        Ok(result)
    }

    pub(super) fn changes(
        &self,
        p: Node<'_, '_>,
        value: &str,
        formats: &[TextFormat],
        budget: &mut usize,
        skip: &mut BTreeSet<usize>,
    ) -> Result<Vec<TextFormat>> {
        let mut current = self.read(p, value, budget)?;
        if current == formats {
            return Ok(Vec::new());
        }
        let mut cleared = Vec::new();
        for old in &current {
            let mut at = old.bytes.start;
            for part in overlaps(formats, &old.bytes) {
                let start = at.max(part.bytes.start);
                let end = old.bytes.end.min(part.bytes.end);
                if start > at {
                    cleared.push(at..start);
                }
                if drops(&old.format, &part.format) {
                    cleared.push(start..end);
                }
                at = end;
            }
            if at < old.bytes.end {
                cleared.push(at..old.bytes.end);
            }
        }
        if !cleared.is_empty() {
            text::decode(p, value.len(), |node, _, _, bytes| {
                if bytes.is_empty() {
                    return Ok(());
                }
                let i = cleared.partition_point(|r| r.end <= bytes.start);
                if cleared.get(i).is_some_and(|r| r.start < bytes.end) {
                    for current in node.ancestors().skip(1) {
                        if let Some(local) = self.local(current)
                            && local.format != Format::default()
                        {
                            skip.insert(current.range().start);
                        }
                        if current == p {
                            break;
                        }
                    }
                }
                Ok(())
            })?;
            current = self.read_skipping(p, value, budget, skip)?;
        }
        let mut result = Vec::new();
        for target in formats {
            let mut at = target.bytes.start;
            for old in overlaps(&current, &target.bytes) {
                let left = old.bytes.start.max(at);
                let right = old.bytes.end.min(target.bytes.end);
                append(&mut result, at..left, &target.format, budget)?;
                if old.format != target.format {
                    append(&mut result, left..right, &target.format, budget)?;
                }
                at = right;
            }
            append(&mut result, at..target.bytes.end, &target.format, budget)?;
        }
        Ok(result)
    }
}
