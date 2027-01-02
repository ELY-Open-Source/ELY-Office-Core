use super::{decode::Decoder, *};

const MAP: [ThemeColor; 12] = {
    use ThemeColor::*;
    [
        Background1,
        Text1,
        Background2,
        Text2,
        Accent1,
        Accent2,
        Accent3,
        Accent4,
        Accent5,
        Accent6,
        Hyperlink,
        FollowedHyperlink,
    ]
};

fn map(node: Node<'_, '_>) -> Result<SlideColorMap> {
    let mut entries = BTreeMap::new();
    for slot in MAP {
        if let Some(value) = node.attribute(drawing_name(slot)) {
            let mapped = color_slot(value)
                .filter(|v| SLOTS.contains(v))
                .ok_or(Error::InvalidXml)?;
            if mapped != SlideColorMap::physical(slot) {
                entries.insert(slot, mapped);
            }
        }
    }
    Ok(SlideColorMap::Override(entries))
}

impl Decoder {
    pub fn mapping(&mut self, root: Node<'_, '_>) -> Result<()> {
        let p = self.class.presentation();
        let a = self.class.drawing();
        self.mapping = match (child(root, p, "clrMap")?, child(root, p, "clrMapOvr")?) {
            (Some(n), None) => {
                let value = map(n)?;
                let explicit =
                    !matches!(&value,SlideColorMap::Override(entries) if entries.is_empty());
                self.master_mapping = explicit.then_some(value);
                self.effective_mapping.clone_from(&self.master_mapping);
                self.master_mapping.clone()
            }
            (None, Some(n)) => {
                match (
                    child(n, a, "masterClrMapping")?,
                    child(n, a, "overrideClrMapping")?,
                ) {
                    (Some(_), None) => {
                        self.effective_mapping.clone_from(&self.master_mapping);
                        Some(SlideColorMap::Master)
                    }
                    (None, Some(m)) => {
                        let value = map(m)?;
                        self.effective_mapping = Some(value.clone());
                        Some(value)
                    }
                    _ => return Err(Error::InvalidXml),
                }
            }
            (None, None) => None,
            _ => return Err(Error::InvalidXml),
        };
        Ok(())
    }

    pub fn mapped_theme(&self) -> Option<Theme> {
        let raw = self.theme.as_ref()?;
        let mut theme = raw.clone();
        for slot in MAP {
            if let Some(rgb) = raw.colors.get(&self.physical(slot)) {
                theme.colors.insert(slot, *rgb);
            }
        }
        Some(theme)
    }

    pub(super) fn physical(&self, slot: ThemeColor) -> ThemeColor {
        if let Some(SlideColorMap::Override(colors)) = &self.effective_mapping
            && let Some(mapped) = colors.get(&slot)
        {
            return *mapped;
        }
        SlideColorMap::physical(slot)
    }

    pub fn read_fills(&mut self, root: Node<'_, '_>) -> Result<()> {
        let a = self.class.drawing();
        let theme = required(root, a, "themeElements")?;
        let formats = required(theme, a, "fmtScheme")?;
        let mut fills = BTreeMap::new();
        for (tag, base) in [("fillStyleLst", 1_u32), ("bgFillStyleLst", 1001)] {
            let Some(list) = child(formats, a, tag)? else {
                continue;
            };
            for (index, fill) in xml::children(list)
                .filter(|n| n.tag_name().namespace() == Some(a))
                .enumerate()
            {
                let key = base
                    .checked_add(u32::try_from(index).map_err(|_| Error::Limit)?)
                    .ok_or(Error::Limit)?;
                if fill.has_tag_name((a, "noFill")) {
                    fills.insert(key, Some(SlidePaint::None));
                } else if fill.has_tag_name((a, "solidFill")) {
                    if let Some(scheme) = child(fill, a, "schemeClr")?
                        && scheme.attribute("val") == Some("phClr")
                        && scheme.first_element_child().is_none()
                        && fill.children().filter(Node::is_element).count() == 1
                    {
                        fills.insert(key, None);
                    } else {
                        let complete = self.complete;
                        if let Some(value) = self.color(fill)? {
                            fills.insert(key, Some(value));
                        }
                        self.complete = complete;
                    }
                }
            }
        }
        self.fills = Arc::new(fills);
        self.styles = Arc::new(style::Styles::read(root, self.class, &self.media)?);
        Ok(())
    }

    pub(super) fn reference(&mut self, node: Node<'_, '_>) -> Result<Option<SlidePaint>> {
        let index = numeric::<u32>(node, "idx")?.ok_or(Error::InvalidXml)?;
        match index {
            0 | 1000 => Ok(Some(SlidePaint::None)),
            _ => match self.fills.get(&index) {
                Some(None) => self.color(node),
                Some(Some(paint)) => Ok(Some(paint.clone())),
                None => {
                    let paint = self.listed(index, node)?;
                    self.complete &= paint.is_some();
                    Ok(paint)
                }
            },
        }
    }
}

pub(super) fn layer(root: Node<'_, '_>, reader: &mut Decoder) -> Result<SlideLayer> {
    let mut layer = SlideLayer {
        background: reader.background(root)?,
        color_map: reader.mapping.clone(),
        show_master_shapes: boolean(root, "showMasterSp")?,
        show_master_placeholder_animations: boolean(root, "showMasterPhAnim")?,
        ..Default::default()
    };
    if let Some(hf) = child(root, reader.class.presentation(), "hf")? {
        layer.show_date = boolean(hf, "dt")?;
        layer.show_footer = boolean(hf, "ftr")?;
        layer.show_slide_number = boolean(hf, "sldNum")?;
        layer.show_header = boolean(hf, "hdr")?;
    }
    Ok(layer)
}

fn font_scheme<'a, 'i>(root: Node<'a, 'i>, a: &str) -> Result<Node<'a, 'i>> {
    let elements = if root.has_tag_name((a, "themeOverride")) {
        root
    } else {
        required(root, a, "themeElements")?
    };
    required(elements, a, "fontScheme")
}

pub(crate) fn read_fonts(root: Node<'_, '_>, class: Conformance) -> Result<SlideFonts> {
    let a = class.drawing();
    let scheme = font_scheme(root, a)?;
    let mut fonts = SlideFonts::default();
    for (name, entries) in [
        ("majorFont", &mut fonts.major),
        ("minorFont", &mut fonts.minor),
    ] {
        let collection = required(scheme, a, name)?;
        for node in xml::children(collection).filter(|n| n.tag_name().namespace() == Some(a)) {
            let key = match node.tag_name().name() {
                tag @ ("ea" | "cs") => tag,
                "font" => node
                    .attribute("script")
                    .filter(|s| !s.trim().is_empty())
                    .ok_or(Error::InvalidXml)?,
                _ => continue,
            };
            let face = node.attribute("typeface").ok_or(Error::InvalidXml)?;
            if !face.is_empty()
                && (face.trim().is_empty()
                    || entries.insert(key.to_owned(), face.to_owned()).is_some())
            {
                return Err(Error::InvalidXml);
            }
        }
    }
    Ok(fonts)
}

pub(super) fn theme_fonts<'a>(design: &'a SlideDesign, path: &str) -> Result<&'a SlideFonts> {
    static DEFAULT: std::sync::LazyLock<SlideFonts> = std::sync::LazyLock::new(SlideFonts::default);
    let mut references = design
        .masters
        .values()
        .filter(|m| m.theme.as_deref() == Some(path))
        .map(|m| &m.layer.theme_fonts);
    let value = references.next().unwrap_or(&DEFAULT);
    if references.any(|fonts| fonts != value) {
        return Err(Error::Unrepresentable);
    }
    Ok(value)
}

pub(super) fn update_fonts(source: &str, class: Conformance, fonts: &SlideFonts) -> Result<String> {
    let doc = parse(source)?;
    let root = doc.root_element();
    let old = read_fonts(root, class)?;
    if &old == fonts {
        return Ok(source.to_owned());
    }
    let a = class.drawing();
    let scheme = font_scheme(root, a)?;
    let mut edits = Edits::default();
    for (name, entries) in [("majorFont", &fonts.major), ("minorFont", &fonts.minor)] {
        let collection = required(scheme, a, name)?;
        let mut found = BTreeSet::new();
        for node in xml::children(collection).filter(|n| n.tag_name().namespace() == Some(a)) {
            let key = match node.tag_name().name() {
                k @ ("ea" | "cs") => k,
                "font" => node.attribute("script").ok_or(Error::InvalidXml)?,
                _ => continue,
            };
            if !found.insert(key) {
                return Err(Error::Unrepresentable);
            }
            let value = entries.get(key).map_or("", String::as_str);
            if node.attribute("typeface") != Some(value) {
                set_attribute(node, "typeface", value, &mut edits)?;
            }
        }
        let mut append = String::new();
        for (script, name) in entries {
            if found.contains(script.as_str()) {
                continue;
            }
            if script.len() != 4 || !script.bytes().all(|b| b.is_ascii_alphabetic()) {
                return Err(Error::Unrepresentable);
            }
            append.push_str(&format!(
                r#"<a:font xmlns:a="{a}" script="{script}" typeface="{}"/>"#,
                encode::attribute(name)?
            ));
        }
        if !append.is_empty() {
            if let Some(ext) = child(collection, a, "extLst")? {
                edits.replace(ext.range().start..ext.range().start, append);
            } else {
                edits.append(collection, append)?;
            }
        }
    }
    edits.apply(source)
}

pub(super) fn root_flags(layer: &SlideLayer, master: bool) -> Result<String> {
    let mut attributes = String::new();
    for (tag, flag) in [
        ("showMasterSp", layer.show_master_shapes),
        ("showMasterPhAnim", layer.show_master_placeholder_animations),
    ] {
        if let Some(value) = flag {
            if master {
                return Err(Error::Unrepresentable);
            }
            attributes.push_str(&format!(r#" {tag}="{}""#, u8::from(value)));
        }
    }
    Ok(attributes)
}

pub(super) fn flags(layer: &SlideLayer) -> String {
    let mut attributes = String::new();
    for (tag, value) in [
        ("dt", layer.show_date),
        ("hdr", layer.show_header),
        ("ftr", layer.show_footer),
        ("sldNum", layer.show_slide_number),
    ] {
        if let Some(value) = value {
            attributes.push_str(&format!(r#" {tag}="{}""#, u8::from(value)));
        }
    }
    if attributes.is_empty() {
        String::new()
    } else {
        format!("<p:hf{attributes}/>")
    }
}

pub(super) fn mapping(layer: &SlideLayer, master: bool) -> Result<String> {
    let entries = match &layer.color_map {
        Some(SlideColorMap::Master) if master => return Err(Error::Unrepresentable),
        Some(SlideColorMap::Master) => {
            return Ok("<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>".to_owned());
        }
        Some(SlideColorMap::Override(map)) => Some(map),
        None if master => None,
        None => return Ok(String::new()),
    };
    let mut attributes = String::new();
    for slot in MAP {
        let value = entries
            .and_then(|items| items.get(&slot))
            .copied()
            .unwrap_or(SlideColorMap::physical(slot));
        attributes.push_str(&format!(
            r#" {}="{}""#,
            drawing_name(slot),
            drawing_name(value)
        ));
    }
    if master {
        Ok(format!("<p:clrMap{attributes}/>"))
    } else {
        Ok(format!(
            "<p:clrMapOvr><a:overrideClrMapping{attributes}/></p:clrMapOvr>"
        ))
    }
}

pub(super) fn update(
    root: Node<'_, '_>,
    old: &SlideLayer,
    new: &SlideLayer,
    class: Conformance,
    edits: &mut Edits,
) -> Result<()> {
    let master = root.has_tag_name((class.presentation(), "sldMaster"));
    let page = root.has_tag_name((class.presentation(), "sld"));
    if old.color_map != new.color_map {
        patch::children(
            root,
            &mapping(old, master)?,
            &mapping(new, master)?,
            class,
            edits,
        )?;
    }
    if old.show_master_shapes != new.show_master_shapes
        || old.show_master_placeholder_animations != new.show_master_placeholder_animations
    {
        if master {
            return Err(Error::Unrepresentable);
        }
        for (tag, prior, next) in [
            (
                "showMasterSp",
                old.show_master_shapes,
                new.show_master_shapes,
            ),
            (
                "showMasterPhAnim",
                old.show_master_placeholder_animations,
                new.show_master_placeholder_animations,
            ),
        ] {
            if prior == next {
                continue;
            }
            if let Some(v) = next {
                set_attribute(root, tag, if v { "1" } else { "0" }, edits)?;
            } else if let Some(attr) = xml::unqualified(root, tag) {
                edits.replace(attr.range(), String::new());
            }
        }
    }
    let (before, after) = (flags(old), flags(new));
    if before != after {
        if page {
            return Err(Error::Unrepresentable);
        }
        patch::children(root, &before, &after, class, edits)?;
    }
    Ok(())
}
