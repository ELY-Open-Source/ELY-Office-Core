mod sheet;
mod slides;
mod text;
mod word;

use eoc_model::Model;
use roxmltree::{Namespace, Node};

use crate::xml::{Edits, parse};
use crate::{DocumentApp, Error, Input, OdfVersion, Parts, Result};

const OFFICE: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
const TEXT: &str = "urn:oasis:names:tc:opendocument:xmlns:text:1.0";
const TABLE: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
const DRAW: &str = "urn:oasis:names:tc:opendocument:xmlns:drawing:1.0";
const SVG: &str = "urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0";
const MANIFEST: &str = "urn:oasis:names:tc:opendocument:xmlns:manifest:1.0";
const STYLE: &str = "urn:oasis:names:tc:opendocument:xmlns:style:1.0";
const LOEXT: &str = "urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0";
const INDEX: &str = "META-INF/manifest.xml";
const CONTENT: &str = "content.xml";
const MIME: &str = "mimetype";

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
            out.add("styles.xml", format!(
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

fn manifest_entry<'a, 's>(root: Node<'a, 's>, path: &str) -> Result<Node<'a, 's>> {
    let mut entries = root.children().filter(|n| {
        n.has_tag_name((MANIFEST, "file-entry"))
            && n.attribute((MANIFEST, "full-path")) == Some(path)
    });
    let item = entries.next().ok_or(Error::InvalidPackage)?;
    if entries.next().is_some() {
        return Err(Error::InvalidPackage);
    }
    Ok(item)
}

fn body<'a, 's>(root: Node<'a, 's>, app: DocumentApp) -> Result<Node<'a, 's>> {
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
        .find(|ns| ns.uri() == LOEXT)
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
                || (parts.contains("styles.xml")
                    && extension(parse(parts.text("styles.xml")?)?.root_element()).is_some())
            {
                Ok(OdfVersion::V1_4Extended)
            } else {
                Ok(OdfVersion::V1_4)
            }
        }
        _ => Err(Error::Unsupported),
    }
}

pub(super) fn read(parts: &Parts, model: &mut Model) -> Result<(Input, bool)> {
    let mime = parts.text(MIME)?;
    let index = parse(parts.text(INDEX)?)?;
    let root = index.root_element();
    if !root.has_tag_name((MANIFEST, "manifest")) {
        return Err(Error::InvalidPackage);
    }
    let main = manifest_entry(root, "/")?;
    if main.attribute((MANIFEST, "media-type")) != Some(mime)
        || manifest_entry(root, CONTENT)?.attribute((MANIFEST, "media-type")) != Some("text/xml")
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
    let body = body(document, app)?;
    match app {
        DocumentApp::Doc => word::read(body, model)?,
        DocumentApp::Table => sheet::read(body, model)?,
        DocumentApp::Show => slides::read(body, model)?,
    }
    let input = if native == mime {
        Input::Document(app.odf(profile))
    } else {
        Input::Template(app.odf(profile))
    };
    let read_only = parts
        .names()
        .any(|n| n.starts_with("META-INF/") && n.ends_with("signatures.xml"));
    Ok((input, read_only))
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
    let original = parts.text(CONTENT)?;
    let tree = parse(original)?;
    let body = body(tree.root_element(), app)?;
    let mut edits = Edits::default();
    match app {
        DocumentApp::Doc => word::write(body, before, after, &mut edits)?,
        DocumentApp::Table => sheet::write(body, before, after, &mut edits)?,
        DocumentApp::Show => slides::write(body, before, after, &mut edits)?,
    }
    let root = tree.root_element();
    let mut content = edits.apply(original)?;
    if let Some(local) = extension(root)
        && root.lookup_namespace_uri(local.name()) != Some(LOEXT)
        && extension(parse(&content)?.root_element()).is_none()
    {
        let mut prefix = local.name().unwrap_or("loext").to_owned();
        let mut index = 0;
        while root.lookup_namespace_uri(Some(&prefix)).is_some() {
            index += 1;
            prefix = format!("loext{index}");
        }
        let at = root
            .attribute_node((OFFICE, "version"))
            .ok_or(Error::InvalidPackage)?
            .range()
            .start;
        content.insert_str(at, &format!(r#"xmlns:{prefix}="{LOEXT}" "#));
    }
    out.set(CONTENT, content)
}
