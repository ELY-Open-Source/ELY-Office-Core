use super::decode::Decoder;
use super::*;

pub(super) struct Catalog {
    pub design: SlideDesign,
    readers: BTreeMap<String, Decoder>,
    pub incomplete: BTreeSet<String>,
}

pub(super) fn links(
    book: &Opc<'_>,
    path: &str,
    root: Node<'_, '_>,
    element: &str,
    rel: &str,
) -> Result<Vec<String>> {
    let p = book.class.presentation();
    let mut targets = Vec::new();
    let mut ids = BTreeSet::new();
    if let Some(list) = child(root, p, &format!("{element}Lst"))? {
        for n in xml::children(list).filter(|n| n.has_tag_name((p, element))) {
            if let Some(attr) = n
                .attributes()
                .find(|a| a.name() == "id" && a.namespace().is_none())
                && !ids.insert(
                    attr.value()
                        .trim()
                        .parse::<u32>()
                        .map_err(|_| Error::InvalidXml)?,
                )
            {
                return Err(Error::InvalidPackage);
            }
            let key = n
                .attribute((book.class.rel(), "id"))
                .ok_or(Error::InvalidPackage)?;
            targets.push(book.related(path, key, rel)?);
        }
    }
    Ok(targets)
}

const STYLES: [(&str, Option<PlaceholderKind>); 3] = [
    ("titleStyle", Some(PlaceholderKind::Title)),
    ("bodyStyle", Some(PlaceholderKind::Body)),
    ("otherStyle", None),
];

pub(super) fn style_names() -> impl Iterator<Item = (&'static str, Option<PlaceholderKind>)> {
    STYLES.into_iter()
}

pub(super) fn layer(root: Node<'_, '_>, reader: &mut Decoder) -> Result<SlideLayer> {
    let p = reader.class.presentation();
    let mut value = colors::layer(root, reader)?;
    if let Some(styles) = child(root, p, "txStyles")? {
        for (tag, role) in STYLES {
            if let Some(style) = child(styles, p, tag)? {
                let props = match role {
                    Some(kind) => value
                        .placeholders
                        .entry(Placeholder { kind, index: None })
                        .or_default(),
                    None => &mut value.text,
                };
                reader.levels(style, props)?;
            }
        }
    }
    let common = required(root, p, "cSld")?;
    let shapes = required(common, p, "spTree")?;
    let mut indices = BTreeSet::new();
    for shape in xml::children(shapes).filter(|s| s.has_tag_name((p, "sp"))) {
        let Some(key) = placeholder(shape, p, None)? else {
            continue;
        };
        if key.index.is_none() || !indices.insert(key.index) {
            return Err(Error::InvalidPackage);
        }
        if let Some(nv) = child(shape, p, "nvSpPr")?
            && let Some(props) = child(nv, p, "cNvPr")?
            && let Some(hidden) = boolean(props, "hidden")?
        {
            value.placeholder_hidden.insert(key, hidden);
        }
        let mut props = BoxProperties::default();
        if let Some(body) = child(shape, p, "txBody")? {
            reader.properties(body, &mut props)?;
            let a = reader.class.drawing();
            if key.kind.is_slide_field()
                && body
                    .descendants()
                    .any(|n| n.has_tag_name((a, "t")) || n.has_tag_name((a, "fld")))
                && !prompt(shape, p)?
            {
                value.placeholder_text.insert(key, text(body, a)?);
                frames::field_format(reader, body, &mut props)?;
            }
        }
        if let Some(appearance) = child(shape, p, "spPr")? {
            let frame = super::super::bounds(shape, reader.class)?;
            let size = frame.map_or(reader.page, |(.., width, height)| [width, height]);
            props.fill = reader.cover(appearance, size)?;
            if let Some((left_emu, top_emu, width_emu, height_emu)) = frame
                && width_emu != 0
                && height_emu != 0
            {
                value.placeholder_frames.insert(
                    key,
                    SlideRect {
                        left_emu,
                        top_emu,
                        width_emu,
                        height_emu,
                    },
                );
            }
        }
        value.placeholders.insert(key, props);
    }
    Ok(value)
}

impl Catalog {
    pub fn load(book: &Opc<'_>, active: &[String]) -> Result<Self> {
        let mut result = Self {
            design: SlideDesign {
                own_fields: true,
                ..Default::default()
            },
            readers: BTreeMap::new(),
            incomplete: BTreeSet::new(),
        };
        result.design.defaults.text.margins = crate::slides::TEXT_INSETS.map(Some);
        let doc = parse(book.xml(book.main)?)?;
        let root = doc.root_element();
        if let Some(styles) = child(root, book.class.presentation(), "defaultTextStyle")? {
            let mut reader = Decoder::new(book.class);
            reader.levels(styles, &mut result.design.defaults.text)?;
            if !reader.complete {
                result.incomplete.insert(book.main.to_owned());
            }
        }
        let page = match child(root, book.class.presentation(), "sldSz")? {
            Some(size) => [
                numeric(size, "cx")?.ok_or(Error::InvalidXml)?,
                numeric(size, "cy")?.ok_or(Error::InvalidXml)?,
            ],
            None => [9_144_000, 6_858_000],
        };
        let mut masters = BTreeSet::new();
        let mut layouts = BTreeMap::new();
        for path in links(book, book.main, root, "sldMasterId", "slideMaster")? {
            if !masters.insert(path) {
                return Err(Error::InvalidPackage);
            }
        }
        for path in active {
            if let Some(layout) = book.single_related(path, "slideLayout")? {
                let master = book
                    .single_related(&layout, "slideMaster")?
                    .ok_or(Error::InvalidPackage)?;
                masters.insert(master.clone());
                layouts.insert(layout, master);
            }
        }
        let mut readers = BTreeMap::new();
        let mut themes = BTreeMap::new();
        for path in masters {
            crate::stream::checkpoint()?;
            let doc = parse(book.xml(&path)?)?;
            let root = doc.root_element();
            tree(&doc, book.class.presentation(), "sldMaster")?;
            let theme = book.single_related(&path, "theme")?;
            let (mut reader, fonts) = if let Some(key) = &theme {
                if let Some(pair) = themes.get(key).cloned() {
                    pair
                } else {
                    let doc = parse(book.xml(key)?)?;
                    let theme = Scheme::parse(doc.root_element(), book.class)?.theme(&identity())?;
                    if theme.colors.len() != SLOTS.len() {
                        result.incomplete.insert(key.clone());
                    }
                    result.design.themes.insert(key.clone(), theme.clone());
                    let mut reader = Decoder::new(book.class);
                    reader.media.open(book, key, doc.root_element())?;
                    reader.theme = Some(theme);
                    reader.read_fills(doc.root_element())?;
                    let fonts = colors::read_fonts(doc.root_element(), book.class)?;
                    let pair = (reader, fonts);
                    themes.insert(key.clone(), pair.clone());
                    pair
                }
            } else {
                (Decoder::new(book.class), SlideFonts::default())
            };
            reader.page = page;
            reader.mapping(root)?;
            reader.media.open(book, &path, root)?;
            let mut layer = layer(root, &mut reader)?;
            layer.theme_fonts = fonts;
            if !reader.complete {
                result.incomplete.insert(path.clone());
            }
            result
                .design
                .masters
                .insert(path.clone(), SlideMaster { theme, layer });
            readers.insert(path.clone(), reader);
            let mut seen = BTreeSet::new();
            for key in links(book, &path, root, "sldLayoutId", "slideLayout")? {
                if !seen.insert(key.clone())
                    || book.single_related(&key, "slideMaster")?.as_ref() != Some(&path)
                {
                    return Err(Error::InvalidPackage);
                }
                layouts.insert(key, path.clone());
            }
        }
        for (path, master) in layouts {
            let doc = parse(book.xml(&path)?)?;
            let root = doc.root_element();
            tree(&doc, book.class.presentation(), "sldLayout")?;
            let mut reader = readers.get(&master).ok_or(Error::InvalidPackage)?.clone();
            reader.complete = true;
            reader.mapping(root)?;
            let local = overrides::read(book, &path, &mut reader)?;
            reader.media.open(book, &path, root)?;
            let mut layer = layer(root, &mut reader)?;
            if let Some(value) = local {
                if !value.complete {
                    result.incomplete.insert(value.path.clone());
                }
                value.apply(&mut layer);
            }
            if !reader.complete {
                result.incomplete.insert(path.clone());
            }
            result
                .design
                .layouts
                .insert(path.clone(), SlideLayout { master, layer });
            result.readers.insert(path, reader);
        }
        Ok(result)
    }

    pub fn page_reader(
        &self,
        class: Conformance,
        layout: Option<&str>,
        root: Node<'_, '_>,
    ) -> Result<Decoder> {
        let mut reader = match layout {
            Some(key) => self.readers.get(key).ok_or(Error::InvalidPackage)?.clone(),
            None => Decoder::new(class),
        };
        reader.complete = true;
        reader.mapping(root)?;
        Ok(reader)
    }
}
