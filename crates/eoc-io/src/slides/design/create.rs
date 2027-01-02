use super::*;
use crate::opc::{TYPES, attach, override_xml, picture, relationship};
use eoc_model::PictureData;

const BASE: &str = "application/vnd.openxmlformats-officedocument";
const RELS: &str = "application/vnd.openxmlformats-package.relationships+xml";

#[derive(Default)]
struct Allocate {
    parts: BTreeSet<String>,
    ids: BTreeSet<u32>,
    next: u32,
    declarations: String,
}

impl Allocate {
    fn path(&mut self, key: &str, kind: &str, dir: &str) -> Result<String> {
        let prefix = format!("ppt/{dir}/{kind}");
        let provided = key
            .strip_prefix(&prefix)
            .and_then(|s| s.strip_suffix(".xml"))
            .and_then(|s| s.parse::<u32>().ok())
            .filter(|&n| n > 0);
        let path = provided
            .into_iter()
            .chain(1..=u16::MAX as u32)
            .map(|n| format!("{prefix}{n}.xml"))
            .find(|path| {
                !self.parts.contains(&path.to_ascii_lowercase())
                    && !self
                        .parts
                        .contains(&relationship::path(path).to_ascii_lowercase())
            })
            .ok_or(Error::Limit)?;
        self.parts.insert(path.to_ascii_lowercase());
        let content = if kind == "theme" {
            format!("{BASE}.theme+xml")
        } else {
            format!("{BASE}.presentationml.{kind}+xml")
        };
        self.declarations.push_str(&override_xml(&path, &content)?);
        Ok(path)
    }

    fn reserve(&mut self, src: &str, p: &str, tag: &str) -> Result<()> {
        let doc = parse(src)?;
        for n in doc.descendants().filter(|n| n.has_tag_name((p, tag))) {
            if let Some(id) = numeric(n, "id")? {
                self.ids.insert(id);
            }
        }
        Ok(())
    }

    fn id(&mut self) -> Result<u32> {
        loop {
            let id = self.next;
            self.next = self.next.checked_add(1).ok_or(Error::Limit)?;
            if self.ids.insert(id) {
                return Ok(id);
            }
        }
    }
}

fn skeleton(layer: &SlideLayer, class: Conformance) -> Result<String> {
    if layer
        .placeholder_text
        .keys()
        .chain(layer.placeholder_frames.keys())
        .chain(layer.placeholder_hidden.keys())
        .any(|k| k.index.is_none())
    {
        return Err(Error::Unrepresentable);
    }
    let mut s = String::from("<p:cSld>");
    if let Some(fill) = &layer.background {
        let fill = match fill {
            SlidePaint::Fill(Fill::Picture(fill)) => pictured::write(class, fill, ""),
            _ => encode::paint(fill, class)?,
        };
        s.push_str(&format!("<p:bg><p:bgPr>{fill}</p:bgPr></p:bg>"));
    }
    s.push_str(r#"<p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>"#);
    let mut indices = BTreeSet::new();
    for (key, props) in &layer.placeholders {
        let Some(index) = key.index else { continue };
        if index == u32::MAX || !indices.insert(index) {
            return Err(Error::Unrepresentable);
        }
        save::off_paper(key.kind)?;
        let id = indices.len() + 1;
        let role = ROLES
            .iter()
            .find(|(_, kind)| *kind == key.kind)
            .map(|(s, _)| *s)
            .ok_or(Error::Unrepresentable)?;
        let fill = props
            .fill
            .as_ref()
            .map(|fill| encode::paint(fill, class))
            .transpose()?
            .unwrap_or_default();
        let options = encode::body_properties(props, class)?;
        let levels = encode::levels(props, class)?;
        let frame = layer
            .placeholder_frames
            .get(key)
            .copied()
            .map(frames::frame_node)
            .transpose()?
            .unwrap_or_default();
        let hidden = layer
            .placeholder_hidden
            .get(key)
            .map(|&v| format!(r#" hidden="{}""#, u8::from(v)))
            .unwrap_or_default();
        let text = if let Some(value) = layer.placeholder_text.get(key) {
            format!("<a:p><a:r><a:t>{}</a:t></a:r></a:p>", escape(value)?)
        } else {
            "<a:p/>".to_owned()
        };
        s.push_str(&format!(r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{id}"{hidden}/><p:cNvSpPr/><p:nvPr><p:ph type="{role}" idx="{index}"/></p:nvPr></p:nvSpPr><p:spPr>{frame}{fill}</p:spPr><p:txBody>{options}<a:lstStyle>{levels}</a:lstStyle>{text}</p:txBody></p:sp>"#));
    }
    s.push_str("</p:spTree></p:cSld>");
    Ok(s)
}

fn definition(class: Conformance, layer: &SlideLayer, master: bool) -> Result<String> {
    let a = class.drawing();
    let p = class.presentation();
    let tree = skeleton(layer, class)?;
    let attributes = colors::root_flags(layer, master)?;
    let mapping = colors::mapping(layer, master)?;
    let flags = colors::flags(layer);
    if master {
        if layer.placeholders.keys().any(|k| {
            k.index.is_none() && !matches!(k.kind, PlaceholderKind::Title | PlaceholderKind::Body)
        }) {
            return Err(Error::Unrepresentable);
        }
        let styles = save::master_styles(layer, class)?;
        Ok(format!(
            r#"<p:sldMaster xmlns:p="{p}" xmlns:a="{a}">{tree}{mapping}{flags}{styles}</p:sldMaster>"#
        ))
    } else {
        if layer.text != BoxProperties::default()
            || layer.theme_override.is_none() && layer.theme_fonts != SlideFonts::default()
            || layer.placeholders.keys().any(|k| k.index.is_none())
        {
            return Err(Error::Unrepresentable);
        }
        Ok(format!(
            r#"<p:sldLayout xmlns:p="{p}" xmlns:a="{a}" type="cust" preserve="1"{attributes}>{tree}{mapping}{flags}</p:sldLayout>"#
        ))
    }
}

fn links(
    out: &mut Parts,
    allocate: &mut Allocate,
    class: Conformance,
    from: &str,
    targets: &[(String, &'static str)],
    presentation: bool,
) -> Result<()> {
    let path = relationship::path(from);
    let reserved = attach::reserved_ids(out, from, class.rel(), &path, &allocate.parts)?;
    let mut free = (1..=u16::MAX)
        .map(|i| format!("rId{i}"))
        .filter(|id| !reserved.contains(id));
    let mut links = String::new();
    let mut entries = String::new();
    let mut tag = "";
    for (target, kind) in targets {
        let id = free.next().ok_or(Error::Limit)?;
        links.push_str(&attach::relationship_xml(class, &id, target, kind)?);
        tag = match *kind {
            "slideMaster" if presentation => "sldMasterId",
            "slideLayout" => "sldLayoutId",
            _ => continue,
        };
        let index = allocate.id()?;
        entries.push_str(&format!(
            r#"<p:{tag} xmlns:p="{}" xmlns:r="{}" id="{index}" r:id="{id}"/>"#,
            class.presentation(),
            class.rel()
        ));
    }
    let data = attach::append_relationships(out, &path, links)?;
    if out.contains(&path) {
        out.set(&path, data)?;
    } else {
        out.add(&path, data)?;
        allocate.declarations.push_str(&override_xml(&path, RELS)?);
    }
    if !entries.is_empty() {
        let doc = parse(out.text(from)?)?;
        let root = doc.root_element();
        let mut edits = Edits::default();
        let list = format!("{tag}Lst");
        let p = class.presentation();
        if let Some(node) = child(root, p, &list)? {
            if let Some(ext) = child(node, p, "extLst")? {
                edits.replace(ext.range().start..ext.range().start, entries);
            } else {
                edits.append(node, entries)?;
            }
        } else {
            let value = format!(r#"<p:{list} xmlns:p="{p}">{entries}</p:{list}>"#);
            patch::insert(root, &list, class, value, &mut edits)?;
        }
        out.set(from, edits.apply(doc.input_text())?)?;
    }
    Ok(())
}

fn blank_layout(book: &Opc<'_>, source: &SlideDesign) -> Result<Option<(String, String)>> {
    if source.layouts.len() != 1 || source.masters.len() != 1 {
        return Ok(None);
    }
    let (key, layout) = source
        .layouts
        .first_key_value()
        .ok_or(Error::InvalidPackage)?;
    let master = source
        .masters
        .get(&layout.master)
        .ok_or(Error::InvalidPackage)?;
    if layout.layer != SlideLayer::default() || master.layer != SlideLayer::default() {
        return Ok(None);
    }
    let blank = crate::opc::blank(crate::DocumentApp::Show, book.class)?;
    let template = Opc::open(&blank)?;
    let Some(master_path) = template.single_related(template.main, "slideMaster")? else {
        return Ok(None);
    };
    let Some(target) = template.single_related(&master_path, "slideLayout")? else {
        return Ok(None);
    };
    let Some(theme) = template.single_related(&master_path, "theme")? else {
        return Ok(None);
    };
    let master_links = relationship::path(&master_path);
    let layout_links = relationship::path(&target);
    for name in [&master_path, &target, &theme, &master_links, &layout_links] {
        if !book.parts.contains(name) || book.xml(name)? != template.xml(name)? {
            return Ok(None);
        }
    }
    if let Some(name) = &master.theme {
        let doc = parse(template.xml(&theme)?)?;
        let expected = Scheme::parse(doc.root_element(), book.class)?.theme(&identity())?;
        if source.themes.len() != 1 || source.themes.get(name) != Some(&expected) {
            return Ok(None);
        }
    } else if !source.themes.is_empty() {
        return Ok(None);
    }
    Ok(Some((key.clone(), target)))
}

/// A new part gets the link to its picture when it is in the package.
fn background_picture<'a>(path: &str, layer: &'a SlideLayer) -> Option<(String, &'a PictureData)> {
    match &layer.background {
        Some(SlidePaint::Fill(Fill::Picture(fill))) => Some((path.to_owned(), &fill.data)),
        _ => None,
    }
}

pub(super) fn prepare(
    out: &mut Parts,
    before: &SlideDesign,
    after: &SlideDesign,
) -> Result<BTreeMap<String, String>> {
    if before
        .themes
        .keys()
        .any(|key| !after.themes.contains_key(key))
        || before
            .masters
            .keys()
            .any(|key| !after.masters.contains_key(key))
        || before
            .layouts
            .keys()
            .any(|key| !after.layouts.contains_key(key))
    {
        return Err(Error::Unrepresentable);
    }
    let mut layouts = BTreeMap::new();
    if before.themes.len() == after.themes.len()
        && before.masters.len() == after.masters.len()
        && before.layouts.len() == after.layouts.len()
    {
        return Ok(layouts);
    }
    let book = Opc::open(out)?;
    if *before == SlideDesign::default()
        && let Some((key, target)) = blank_layout(&book, after)?
    {
        layouts.insert(key, target);
        return Ok(layouts);
    }
    let class = book.class;
    let main = book.main.to_owned();
    let mut allocate = Allocate {
        parts: attach::reserved_parts(&book, out, parse(out.text(TYPES)?)?.root_element()),
        next: 2_147_483_648,
        ..Default::default()
    };
    allocate.reserve(out.text(&main)?, class.presentation(), "sldMasterId")?;
    // A new package has a master that `before` does not name. PowerPoint refuses a number that two layouts share.
    for edge in book.links.get(&main).into_iter().flat_map(|m| m.values()) {
        if edge.matches(class, "slideMaster") {
            let path = edge.internal(&main, out)?;
            allocate.reserve(out.text(&path)?, class.presentation(), "sldLayoutId")?;
        }
    }
    let mut targets: BTreeMap<String, Vec<(String, &'static str)>> = BTreeMap::new();
    let mut masters = BTreeMap::new();
    let mut themes = BTreeMap::new();
    let mut pictures = Vec::new();
    for (key, theme) in &after.themes {
        if before.themes.contains_key(key) {
            continue;
        }
        if !after
            .masters
            .values()
            .any(|master| master.theme.as_ref() == Some(key))
            || theme.colors.len() != SLOTS.len()
            || theme.colors.keys().any(|slot| !SLOTS.contains(slot))
        {
            return Err(Error::Unrepresentable);
        }
        let path = allocate.path(key, "theme", "theme")?;
        let src = super::super::theme(class.drawing());
        let doc = parse(&src)?;
        let scheme = Scheme::parse(doc.root_element(), class)?;
        let original = scheme.theme(&identity())?;
        let xml = scheme.update(&identity(), &original, theme)?;
        out.add(
            &path,
            colors::update_fonts(&xml, class, colors::theme_fonts(after, key)?)?,
        )?;
        themes.insert(key.clone(), path);
    }
    for (key, master) in &after.masters {
        if before.masters.contains_key(key) {
            continue;
        }
        let theme = master.theme.as_ref().ok_or(Error::Unrepresentable)?;
        let path = allocate.path(key, "slideMaster", "slideMasters")?;
        out.add(&path, definition(class, &master.layer, true)?)?;
        pictures.extend(background_picture(&path, &master.layer));
        targets
            .entry(main.clone())
            .or_default()
            .push((path.clone(), "slideMaster"));
        targets
            .entry(path.clone())
            .or_default()
            .push((themes.get(theme).unwrap_or(theme).clone(), "theme"));
        masters.insert(key.clone(), path);
    }
    for (key, layout) in &after.layouts {
        if before.layouts.contains_key(key) {
            continue;
        }
        let master = masters.get(&layout.master).unwrap_or(&layout.master);
        let path = allocate.path(key, "slideLayout", "slideLayouts")?;
        out.add(&path, definition(class, &layout.layer, false)?)?;
        pictures.extend(background_picture(&path, &layout.layer));
        targets
            .entry(master.clone())
            .or_default()
            .push((path.clone(), "slideLayout"));
        targets
            .entry(path.clone())
            .or_default()
            .push((master.clone(), "slideMaster"));
        layouts.insert(key.clone(), path);
    }
    for (from, targets) in targets {
        links(out, &mut allocate, class, &from, &targets, from == main)?;
    }
    let types = parse(out.text(TYPES)?)?;
    let mut edits = Edits::default();
    edits.append(types.root_element(), allocate.declarations)?;
    out.set(TYPES, edits.apply(types.input_text())?)?;
    for (path, data) in pictures {
        let current = out.clone();
        let link = picture::attach(&Opc::open(&current)?, out, &path, data)?;
        let linked = format!(r#" r:embed="{link}""#);
        out.set(
            &path,
            current.text(&path)?.replacen(r#" r:embed="""#, &linked, 1),
        )?;
    }
    Ok(layouts)
}
