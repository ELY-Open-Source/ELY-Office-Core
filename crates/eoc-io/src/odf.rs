pub(crate) mod clean;
pub(crate) mod embedded;
mod fonts;
mod guard;
pub(crate) mod missing;
pub(crate) mod pages;
mod picture;
pub(crate) mod sheet;
pub(crate) mod slides;
#[cfg(test)]
mod tests;
mod text;
pub(super) use fonts::{embedded_families, embedded_fonts};
/// Whether a cell can have this number format. ODF 1.3 added elapsed times.
pub(crate) fn writes_number(code: &str, since_13: bool) -> bool {
    sheet::grid::writes_number(code, since_13)
}

/// Whether text of a document can state this format.
pub(crate) fn writes_text(format: &eoc_model::Format) -> bool {
    word::properties::text_attributes(format).is_ok()
}

/// Whether text on a slide can state this format.
pub(crate) fn writes_slide_text(format: &eoc_model::Format) -> bool {
    word::properties::slide_attributes(format).is_ok()
}

pub(crate) use text::{FO, paragraph, read as read_text, script, set as set_text};
mod verify;
mod word;
pub(crate) use word::{
    Columns, DocumentFonts, Held, NoteStyles, ScriptFonts, assemble_tables, hold_flow, hold_levels,
    holds_field, holds_running_field, protected as section_protected, read_document_fonts,
    running_texts, runs, separate_formulas, table_token, valid_language, write_columns,
    write_fonts, write_held, write_note_styles, write_running_styles,
};

use std::collections::BTreeSet;
use std::ops::Range;

use eoc_model::{DiagnosticKind, Location, Model};
use roxmltree::{Document, Namespace, Node};

use crate::xml::{Edits, parse};
use crate::{DocumentApp, Error, Input, OdfVersion, Parts, Result};

pub(crate) const OFFICE: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
pub(crate) const TEXT: &str = "urn:oasis:names:tc:opendocument:xmlns:text:1.0";
pub(crate) const TABLE: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
pub(crate) const DRAW: &str = "urn:oasis:names:tc:opendocument:xmlns:drawing:1.0";
pub(crate) const SVG: &str = "urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0";
pub(crate) const MANIFEST: &str = "urn:oasis:names:tc:opendocument:xmlns:manifest:1.0";
pub(crate) const STYLE: &str = "urn:oasis:names:tc:opendocument:xmlns:style:1.0";
pub(crate) const XLINK: &str = "http://www.w3.org/1999/xlink";
const CALCEXT: &str = "urn:org:documentfoundation:names:experimental:calc:xmlns:calcext:1.0";
const LOEXT: &str = "urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0";
pub(crate) const INDEX: &str = "META-INF/manifest.xml";
pub(crate) const CONTENT: &str = "content.xml";
const MASTER: &[u8] = b"master-page";
pub(crate) const MIME: &str = "mimetype";
pub(crate) const STYLES: &str = "styles.xml";

const KINDS: [(DocumentApp, &str, &str); 3] = [
    (
        DocumentApp::Doc,
        "text",
        "application/vnd.oasis.opendocument.text",
    ),
    (
        DocumentApp::Table,
        "spreadsheet",
        "application/vnd.oasis.opendocument.spreadsheet",
    ),
    (
        DocumentApp::Show,
        "presentation",
        "application/vnd.oasis.opendocument.presentation",
    ),
];

fn media(app: DocumentApp) -> &'static str {
    KINDS[app as usize].2
}

fn name(app: DocumentApp) -> &'static str {
    KINDS[app as usize].1
}

pub(super) fn blank(app: DocumentApp, profile: OdfVersion) -> Result<Parts> {
    let mut out = Parts::default();
    let version = profile.as_str();
    let ext = if profile == OdfVersion::V1_4Extended {
        format!(r#" xmlns:loext="{LOEXT}""#)
    } else {
        String::new()
    };
    let mut manifest = format!(
        r#"<manifest:manifest xmlns:manifest="{MANIFEST}" manifest:version="{version}">
<manifest:file-entry manifest:full-path="/" manifest:media-type="{}" manifest:version="{version}"/>
<manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>"#,
        media(app)
    );
    let blank = match app {
        DocumentApp::Doc => "<text:p/>",
        DocumentApp::Table => sheet::blank(),
        DocumentApp::Show => {
            manifest.push_str(r#"<manifest:file-entry manifest:full-path="styles.xml" manifest:media-type="text/xml"/>"#);
            out.add(STYLES, format!(
                r#"<office:document-styles xmlns:office="{OFFICE}" xmlns:style="{STYLE}" office:version="{version}">
<office:automatic-styles><style:page-layout style:name="pm1">
<style:page-layout-properties xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0"
fo:page-width="25.4cm" fo:page-height="19.05cm" style:print-orientation="landscape"/>
</style:page-layout></office:automatic-styles>
<office:master-styles><style:master-page style:name="Default" style:page-layout-name="pm1"/></office:master-styles>
</office:document-styles>"#
            ))?;
            slides::blank()
        }
    };
    manifest.push_str("</manifest:manifest>");
    out.add(INDEX, manifest)?;
    out.add(MIME, media(app).into())?;
    let tag = name(app);
    out.add(CONTENT, format!(
        r#"<office:document-content xmlns:office="{OFFICE}" xmlns:text="{TEXT}" xmlns:table="{TABLE}" xmlns:draw="{DRAW}" xmlns:svg="{SVG}"{ext} office:version="{version}">
<office:body><office:{tag}>{blank}</office:{tag}></office:body></office:document-content>"#
    ))?;
    Ok(out)
}

pub(crate) fn manifest_entry<'a, 's>(root: Node<'a, 's>, path: &str) -> Result<Node<'a, 's>> {
    optional_entry(root, path)?.ok_or(Error::InvalidPackage)
}

fn read_rgb(raw: &str) -> Result<[u8; 3]> {
    let code = raw.strip_prefix('#').ok_or(Error::Unsupported)?;
    if code.len() != 6 || !code.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(Error::Unsupported);
    }
    let [_, r, g, b] = u32::from_str_radix(code, 16)
        .map_err(|_| Error::Unsupported)?
        .to_be_bytes();
    Ok([r, g, b])
}

fn write_rgb([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}

fn add_styles(out: &mut Parts, styles: String) -> Result<()> {
    if out.contains(STYLES) {
        return out.set(STYLES, styles);
    }
    let original = out.text(INDEX)?;
    let manifest = parse(original)?;
    let root = manifest.root_element();
    if optional_entry(root, STYLES)?.is_some() {
        return Err(Error::Unrepresentable);
    }
    let mut edits = Edits::default();
    edits.append(root, format!(
        r#"<manifest:file-entry xmlns:manifest="{MANIFEST}" manifest:full-path="styles.xml" manifest:media-type="text/xml"/>"#
    ))?;
    let updated = edits.apply(original)?;
    out.set(INDEX, updated)?;
    out.add(STYLES, styles)
}

fn optional_entry<'a, 's>(root: Node<'a, 's>, path: &str) -> Result<Option<Node<'a, 's>>> {
    let mut entries = root.children().filter(|n| {
        n.has_tag_name((MANIFEST, "file-entry"))
            && n.attribute((MANIFEST, "full-path")) == Some(path)
    });
    let item = entries.next();
    if entries.next().is_some() {
        return Err(Error::InvalidPackage);
    }
    Ok(item)
}

pub(crate) fn manifest_defects(
    parts: &Parts,
) -> Result<std::collections::BTreeSet<(String, String)>> {
    let index = parse(parts.text(INDEX)?)?;
    let mut found = std::collections::BTreeSet::new();
    let mut listed = std::collections::BTreeSet::new();
    for entry in index
        .root_element()
        .children()
        .filter(|n| n.has_tag_name((MANIFEST, "file-entry")))
    {
        let path = entry
            .attribute((MANIFEST, "full-path"))
            .ok_or(Error::InvalidPackage)?;
        listed.insert(path);
        if !path.ends_with('/') && !parts.contains(path) {
            found.insert(("manifest".to_owned(), path.to_owned()));
        }
    }
    for name in parts.names() {
        if name != MIME
            && !name.starts_with("META-INF/")
            && !name.ends_with('/')
            && !listed.contains(name)
        {
            found.insert(("part".to_owned(), name.to_owned()));
        }
    }
    Ok(found)
}

pub(crate) fn body<'a, 's>(root: Node<'a, 's>, app: DocumentApp) -> Result<Node<'a, 's>> {
    let mut bodies = root.children().filter(|n| n.has_tag_name((OFFICE, "body")));
    let mut values = bodies
        .next()
        .ok_or(Error::InvalidPackage)?
        .children()
        .filter(Node::is_element);
    let value = values.next().ok_or(Error::InvalidPackage)?;
    if !value.has_tag_name((OFFICE, name(app)))
        || values.next().is_some()
        || bodies.next().is_some()
    {
        return Err(Error::InvalidPackage);
    }
    Ok(value)
}

fn extension<'a, 's>(root: Node<'a, 's>) -> Option<&'a Namespace<'s>> {
    root.descendants()
        .filter(Node::is_element)
        .flat_map(|n| n.namespaces())
        .find(|ns| matches!(ns.uri(), LOEXT | CALCEXT))
}

pub(crate) fn styles<'a>(parts: &'a Parts, version: &str) -> Result<Document<'a>> {
    let sheet = parse(parts.text(STYLES)?)?;
    let root = sheet.root_element();
    if !root.has_tag_name((OFFICE, "document-styles"))
        || root.attribute((OFFICE, "version")) != Some(version)
    {
        return Err(Error::InvalidPackage);
    }
    Ok(sheet)
}

fn version(root: Node<'_, '_>, parts: &Parts) -> Result<OdfVersion> {
    match root
        .attribute((OFFICE, "version"))
        .ok_or(Error::InvalidPackage)?
    {
        "1.2" => Ok(OdfVersion::V1_2),
        "1.3" => Ok(OdfVersion::V1_3),
        "1.4" => {
            if extension(root).is_some()
                || (parts.contains(STYLES)
                    && extension(styles(parts, "1.4")?.root_element()).is_some())
            {
                Ok(OdfVersion::V1_4Extended)
            } else {
                Ok(OdfVersion::V1_4)
            }
        }
        _ => Err(Error::Unsupported),
    }
}

fn has_script(root: Node<'_, '_>) -> bool {
    root.descendants().any(clean::has_trigger)
}

fn has_project(parts: &Parts) -> bool {
    parts.names().any(|name| {
        name.split('/').any(|segment| {
            segment.eq_ignore_ascii_case("Basic") || segment.eq_ignore_ascii_case("Scripts")
        })
    })
}

pub(super) fn style_has_script(parts: &Parts) -> Result<bool> {
    Ok(parts.contains(STYLES) && has_script(parse(parts.text(STYLES)?)?.root_element()))
}

pub(super) fn has_macros(parts: &Parts) -> Result<bool> {
    Ok(has_project(parts)
        || has_script(parse(parts.text(CONTENT)?)?.root_element())
        || style_has_script(parts)?)
}

pub(super) fn inspect(parts: &Parts) -> Result<(Input, bool)> {
    let mime = parts.text(MIME)?;
    let index = parse(parts.text(INDEX)?)?;
    let root = index.root_element();
    if !root.has_tag_name((MANIFEST, "manifest")) {
        return Err(Error::InvalidPackage);
    }
    let main = manifest_entry(root, "/")?;
    let sheet = optional_entry(root, STYLES)?;
    if main.attribute((MANIFEST, "media-type")) != Some(mime)
        || manifest_entry(root, CONTENT)?.attribute((MANIFEST, "media-type")) != Some("text/xml")
        || sheet.is_some() != parts.contains(STYLES)
        || sheet.is_some_and(|n| n.attribute((MANIFEST, "media-type")) != Some("text/xml"))
    {
        return Err(Error::InvalidPackage);
    }
    if root
        .descendants()
        .any(|n| n.has_tag_name((MANIFEST, "encryption-data")))
    {
        return Err(Error::Unsupported);
    }
    let tree = parse(parts.text(CONTENT)?)?;
    let document = tree.root_element();
    if !document.has_tag_name((OFFICE, "document-content")) {
        return Err(Error::InvalidPackage);
    }
    let profile = version(document, parts)?;
    if main
        .attribute((MANIFEST, "version"))
        .is_some_and(|v| v != profile.as_str())
        || root
            .attribute((MANIFEST, "version"))
            .is_some_and(|v| v != profile.as_str())
    {
        return Err(Error::InvalidPackage);
    }
    let native = mime.strip_suffix("-template").unwrap_or(mime);
    let (app, _, _) = KINDS
        .into_iter()
        .find(|(_, _, m)| *m == native)
        .ok_or(Error::Unsupported)?;
    body(document, app)?;
    let input = if native == mime {
        Input::Document(app.odf(profile))
    } else {
        Input::Template(app.odf(profile))
    };
    let read_only = crate::signature::present(parts)? || has_project(parts) || has_script(document);
    Ok((input, read_only))
}

pub(crate) fn units<'a, 'i>(
    body: Node<'a, 'i>,
    app: DocumentApp,
) -> impl Iterator<Item = Node<'a, 'i>> {
    let paragraphs = (app == DocumentApp::Doc).then(|| word::body_units(body));
    let other = (app != DocumentApp::Doc).then(|| {
        let tag = if app == DocumentApp::Table {
            (TABLE, "table")
        } else {
            (DRAW, "page")
        };
        body.children().filter(move |node| node.has_tag_name(tag))
    });
    paragraphs
        .into_iter()
        .flatten()
        .chain(other.into_iter().flatten())
}

pub(crate) fn image_path(href: &str) -> Result<Option<String>> {
    let path = href.split(['?', '#']).next().ok_or(Error::InvalidPackage)?;
    if path.is_empty()
        || path.starts_with(['/', '\\'])
        || path.split('/').next().is_some_and(|p| p.contains(':'))
    {
        return Ok(None);
    }
    let mut name = Vec::new();
    name.try_reserve_exact(path.len())
        .map_err(|_| Error::Limit)?;
    for part in path.split('/') {
        match part {
            "." => continue,
            ".." if name.is_empty() => return Ok(None),
            ".." => {
                name.truncate(name.iter().rposition(|&b| b == b'/').unwrap_or(0));
                continue;
            }
            "" => return Err(Error::InvalidPackage),
            _ => {}
        }
        if !name.is_empty() {
            name.push(b'/');
        }
        let start = name.len();
        crate::xml::decode_uri(part, &mut name)?;
        let segment = &name[start..];
        if matches!(segment, b"." | b"..") || segment.iter().any(|&b| matches!(b, b'/' | b'\\' | 0))
        {
            return Err(Error::InvalidPackage);
        }
    }
    if name.is_empty() || matches!(path.rsplit('/').next(), Some("." | "..")) {
        return Err(Error::InvalidPackage);
    }
    String::from_utf8(name)
        .map(Some)
        .map_err(|_| Error::InvalidPackage)
}

fn load_images(parts: &Parts, unit: Node<'_, '_>) -> Result<()> {
    for node in unit
        .descendants()
        .filter(|n| n.has_tag_name((DRAW, "image")))
    {
        if node
            .ancestors()
            .any(|n| n.has_attribute(("http://www.w3.org/XML/1998/namespace", "base")))
        {
            continue;
        }
        if let Some(href) = node.attribute((XLINK, "href"))
            && let Some(path) = image_path(href)?
        {
            parts.bytes(&path)?;
        }
    }
    Ok(())
}

fn uses_styles(unit: Node<'_, '_>) -> bool {
    let paragraph = unit.tag_name().namespace() == Some(TEXT);
    if paragraph
        && unit
            .ancestors()
            .skip(1)
            .any(|n| n.has_tag_name((TEXT, "list")) || n.has_tag_name((TEXT, "numbered-paragraph")))
    {
        return true;
    }
    unit.descendants().any(|node| {
        if paragraph && node.has_tag_name((DRAW, "object")) {
            return true;
        }
        // An unnamed picture can inherit cropping and protection from the default graphic style.
        if paragraph
            && node.has_tag_name((DRAW, "frame"))
            && node.has_attribute((SVG, "width"))
            && node.has_attribute((SVG, "height"))
            && node
                .children()
                .any(|child| child.has_tag_name((DRAW, "image")))
        {
            return true;
        }
        node.attributes().any(|attr| {
            matches!(
                attr.namespace(),
                Some(TEXT | TABLE | DRAW | STYLE | slides::PRESENTATION)
            ) && (matches!(
                attr.name(),
                "style-name" | "master-page-name" | "class-names" | "presentation-page-layout-name"
            ) || attr.name().ends_with("-style-name"))
        })
    })
}

fn page_styles(parts: &Parts, root: Node<'_, '_>, masters: &BTreeSet<&str>) -> Result<()> {
    let mut found = BTreeSet::new();
    let mut layouts = BTreeSet::new();
    for page in root
        .children()
        .filter(|n| n.has_tag_name((OFFICE, "master-styles")))
        .flat_map(|n| n.children())
        .filter(|n| n.has_tag_name((STYLE, "master-page")))
    {
        let Some(name) = page
            .attribute((STYLE, "name"))
            .filter(|s| masters.contains(s))
        else {
            continue;
        };
        if !found.insert(name) {
            return Err(Error::InvalidPackage);
        }
        let layout = page
            .attribute((STYLE, "page-layout-name"))
            .filter(|name| !name.is_empty())
            .ok_or(Error::InvalidPackage)?;
        layouts.insert(layout);
        load_images(parts, page)?;
    }
    if found.len() != masters.len() {
        return Err(Error::InvalidPackage);
    }
    found.clear();
    for layout in root
        .children()
        .filter(|n| n.has_tag_name((OFFICE, "automatic-styles")))
        .flat_map(|n| n.children())
        .filter(|n| n.has_tag_name((STYLE, "page-layout")))
    {
        if let Some(name) = layout
            .attribute((STYLE, "name"))
            .filter(|s| layouts.contains(s))
            && !found.insert(name)
        {
            return Err(Error::InvalidPackage);
        }
    }
    if found.len() != layouts.len() {
        return Err(Error::InvalidPackage);
    }
    Ok(())
}

pub(super) fn read_range(
    parts: &Parts,
    app: DocumentApp,
    range: Range<usize>,
    model: &mut Model,
    remaining: &mut usize,
) -> Result<usize> {
    let tree = parse(parts.text(CONTENT)?)?;
    let root = tree.root_element();
    let body = body(root, app)?;
    let mut total = 0;
    let mut masters = BTreeSet::new();
    let has_styles = parts.contains(STYLES);
    let declares = |name: &[u8]| {
        parts.peek(STYLES, |bytes| {
            bytes.windows(name.len()).any(|part| part == name)
        })
    };
    // A default style applies to paragraphs that name no style.
    let mut needs_styles = has_styles
        && (app == DocumentApp::Table || app == DocumentApp::Doc && declares(b"default-style")?);
    let mut opening = app == DocumentApp::Doc && has_styles;
    for node in units(body, app) {
        let opens = opening && word::is_paragraph(node);
        opening &= !opens;
        if range.contains(&total) {
            // The first paragraph takes over the first master page without naming it.
            if opens && !needs_styles {
                needs_styles = declares(MASTER)?;
            }
            if app == DocumentApp::Show {
                let master = node
                    .attribute((DRAW, "master-page-name"))
                    .filter(|s| !s.is_empty())
                    .ok_or(Error::InvalidPackage)?;
                masters.insert(master);
            } else if has_styles && !needs_styles {
                needs_styles = uses_styles(node);
            }
            load_images(parts, node)?;
        }
        total += 1;
    }
    if total == 0 && app == DocumentApp::Table {
        return Err(Error::InvalidPackage);
    }
    let sheet = if !masters.is_empty() || needs_styles || (range.end >= total && has_styles) {
        let version = root
            .attribute((OFFICE, "version"))
            .ok_or(Error::InvalidPackage)?;
        let sheet = styles(parts, version)?;
        if !masters.is_empty() {
            page_styles(parts, sheet.root_element(), &masters)?;
        }
        Some(sheet)
    } else {
        None
    };
    let styles = sheet.as_ref().map(Document::root_element);
    match app {
        DocumentApp::Doc => word::read(body, styles, range, model, remaining, parts)?,
        DocumentApp::Table => {
            model.set_calculation_settings(sheet::settings::read(root)?)?;
            let (structure, key) = guard::structure(body);
            model.set_structure_protection(structure)?;
            model.set_protection_key(None, key)?;
            let fonts = text::Fonts::new(root, styles);
            let mut display = crate::conversion::sheets::table_styles(root, styles)?;
            let grid = sheet::grid::Reader::new(root, styles, parts)?;
            let rules = sheet::rules::Reader::new(body, &grid)?;
            let defaults = grid.text_defaults();
            if defaults != eoc_model::Format::default() {
                model.set_document_format(Some(defaults))?;
            }
            let parents = sheet::notes::parents(root);
            let mut names = crate::sheet::Names::default();
            for node in units(body, app).take(range.start) {
                names.skip(&crate::conversion::sheets::ods_sheet(node, &mut display));
            }
            let nodes = tree.descendants().count();
            let editable = crate::xml::leaves_room(tree.input_text(), nodes);
            let mut loaded = Vec::new();
            if range.start == 0 {
                sheet::book::read_names(model, body, None)?;
            }
            for node in units(body, app).take(range.end).skip(range.start) {
                let id = sheet::read_with_grid(node, model, remaining, &fonts, &grid, &parents)?;
                let spec = crate::conversion::sheets::ods_sheet(node, &mut display);
                crate::sheet::record_sheet(
                    &mut names,
                    model,
                    id,
                    CONTENT,
                    node,
                    spec,
                    sheet::protection(node)?,
                )?;
                if model.sheet(id).is_some() {
                    model.set_protection_key(Some(id), sheet::key(node)?)?;
                }
                sheet::book::read_names(model, node, Some(id))?;
                if !editable {
                    model.report(DiagnosticKind::UnsupportedObject, Location::Object(id))?;
                }
                loaded.push(id);
            }
            let mut plain = Vec::new();
            for (node, &id) in units(body, app).skip(range.start).zip(&loaded) {
                rules.read(node, model, id, remaining)?;
                plain.push((id, sheet::anchors(node)?));
            }
            crate::sheet::signs::read(model, &plain)?;
            let mut drawings = sheet::drawings::Reader::new(parts, root, styles)?;
            let tabs: Vec<_> = units(body, app).take(range.end).collect();
            crate::sheet::load_drawings(
                model,
                range.start,
                &loaded,
                |index, sheets, remaining| drawings.read(tabs[index], sheets, remaining),
                remaining,
            )?;
            sheet::filters::read(body, model, &loaded, remaining)?;
            sheet::pivot::read(body, model, &loaded, remaining)?;
            model.limit_charts(eoc_model::ChartRules::Stored);
        }
        DocumentApp::Show => {
            slides::read(body, styles, range, model, remaining, parts)?;
            model.limit_charts(crate::chart::rules(version(root, parts)?));
        }
    }
    Ok(total)
}

/// See `sheet::settle_drawings`.
pub(super) fn late_drawings(
    parts: &Parts,
    model: &Model,
    remaining: &mut usize,
) -> Result<crate::sheet::SettledDrawings> {
    let tree = parse(parts.text(CONTENT)?)?;
    let root = tree.root_element();
    let body = body(root, DocumentApp::Table)?;
    let version = root
        .attribute((OFFICE, "version"))
        .ok_or(Error::InvalidPackage)?;
    let styles = parts
        .contains(STYLES)
        .then(|| styles(parts, version))
        .transpose()?;
    let styles = styles.as_ref().map(Document::root_element);
    let mut drawings = sheet::drawings::Reader::new(parts, root, styles)?;
    let tabs: Vec<_> = units(body, DocumentApp::Table).collect();
    let read = |index: usize, sheets: &[(eoc_model::ObjectId, &str)], remaining: &mut usize| {
        let tab = tabs.get(index).ok_or(Error::SourceChanged)?;
        drawings.read(*tab, sheets, remaining)
    };
    crate::sheet::settle_drawings(model, read, remaining)
}

#[cfg(test)]
fn read_all(body: Node<'_, '_>, app: DocumentApp, model: &mut Model) -> Result<()> {
    let mut parts = blank(app, OdfVersion::V1_4)?;
    let source = &body.document().input_text()[body.range()];
    parts.set(CONTENT, format!(
        r#"<o:document-content xmlns:o="{OFFICE}" o:version="1.4"><o:body>{source}</o:body></o:document-content>"#
    ))?;
    let mut remaining = crate::MAX_EXPANDED_BYTES;
    read_range(&parts, app, 0..usize::MAX, model, &mut remaining)?;
    Ok(())
}

pub(super) fn write(
    input: Input,
    parts: &Parts,
    before: &Model,
    after: &Model,
    out: &mut Parts,
) -> Result<()> {
    let app = input.app();
    if let Input::Template(_) = input {
        let original = parts.text(INDEX)?;
        let index = parse(original)?;
        let root = manifest_entry(index.root_element(), "/")?;
        let attr = root
            .attribute_node((MANIFEST, "media-type"))
            .ok_or(Error::InvalidPackage)?;
        let mut edits = Edits::default();
        edits.replace(attr.range_value(), media(app).into());
        out.set(INDEX, edits.apply(original)?)?;
        out.set(MIME, media(app).into())?;
    }
    let notes = (app == DocumentApp::Table)
        .then(|| sheet::notes::prepare(parts, before, after))
        .transpose()?;
    let parts = notes
        .as_ref()
        .and_then(|n| n.source.as_ref())
        .unwrap_or(parts);
    let lifted = (app == DocumentApp::Doc)
        .then(|| word::guard::lifted(parts, before, after))
        .transpose()?
        .flatten();
    let parts = match &lifted {
        Some(parts) => {
            out.set(CONTENT, parts.text(CONTENT)?.to_owned())?;
            parts
        }
        None => parts,
    };
    let released = (app == DocumentApp::Doc)
        .then(|| word::release(parts, before, after))
        .transpose()?
        .flatten();
    let parts = match &released {
        Some(parts) => {
            out.set(CONTENT, parts.text(CONTENT)?.to_owned())?;
            parts
        }
        None => parts,
    };
    let drawings = (app == DocumentApp::Table)
        .then(|| sheet::drawings::prepare(parts, before, after))
        .transpose()?
        .unwrap_or_default();
    let parts = drawings.source.as_ref().unwrap_or(parts);
    let original = parts.text(CONTENT)?;
    let tree = parse(original)?;
    let body = body(tree.root_element(), app)?;
    let mut edits = Edits::default();
    let mut pictures = None;
    let mut written = None;
    match app {
        DocumentApp::Doc => {
            written = word::write(body, before, after, &mut edits, parts, out)?;
        }
        DocumentApp::Table => {
            sheet::write(body, before, after, &mut edits, parts, &drawings.charts)?;
        }
        DocumentApp::Show
            if picture::present(before)?
                || picture::present(after)?
                || slides::objects::needed(body, before, after)? =>
        {
            let root = tree.root_element();
            let version = root
                .attribute((OFFICE, "version"))
                .ok_or(Error::InvalidPackage)?;
            let sheet = parts
                .contains(STYLES)
                .then(|| styles(parts, version))
                .transpose()?;
            let mut writer =
                picture::Writer::new(parts, out, root, sheet.as_ref().map(Document::root_element))?;
            slides::pictures::write(body, before, after, &mut edits, &mut writer)?;
            pictures = Some(writer.finish(&mut edits)?);
        }
        DocumentApp::Show => slides::write(body, before, after, &mut edits)?,
    }
    let root = tree.root_element();
    out.set(CONTENT, preserve_extension(root, edits.apply(original)?)?)?;
    let mut doc_units = None;
    if let Some(doc) = written {
        verify::pictures(parts, out, app, &doc.changes)?;
        doc_units = Some(doc.finish(out)?);
    } else if let Some(changes) = pictures {
        verify::pictures(parts, out, app, &changes)?;
    } else if before.order() != after.order() {
        verify::check(parts, out, app)?;
    }
    if app == DocumentApp::Table {
        sheet::book::finish(before, after, out)?;
        sheet::grid::write(before, after, out)?;
        guard::write_structure(before, after, out)?;
        sheet::filters::write(before, after, out)?;
        sheet::pivot::write(before, after, out)?;
        if let Some(notes) = notes.as_ref() {
            notes.finish(after, out)?;
        }
        drawings.finish(after, out)?;
    }
    if app == DocumentApp::Doc {
        word::write_properties(
            parts,
            before,
            after,
            out,
            doc_units.as_deref().unwrap_or(after.order()),
        )?;
        word::guard::set(parts, before, after, out)?;
    }
    Ok(())
}

fn preserve_extension(root: Node<'_, '_>, mut content: String) -> Result<String> {
    let Some(local) = extension(root) else {
        return Ok(content);
    };
    if root.lookup_namespace_uri(local.name()) == Some(local.uri()) {
        return Ok(content);
    }
    let xml = parse(&content)?;
    let saved = xml.root_element();
    if extension(saved).is_none() {
        let uri = local.uri();
        let family = if uri == CALCEXT { "calcext" } else { "loext" };
        let mut prefix = local.name().unwrap_or(family).to_owned();
        let mut index = 0;
        while saved.lookup_namespace_uri(Some(&prefix)).is_some() {
            index += 1;
            prefix = format!("{family}{index}");
        }
        let at = saved
            .attribute_node((OFFICE, "version"))
            .ok_or(Error::InvalidPackage)?
            .range()
            .start;
        content.insert_str(at, &format!(r#"xmlns:{prefix}="{uri}" "#));
    }
    Ok(content)
}
