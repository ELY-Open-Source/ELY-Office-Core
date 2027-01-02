//! Parts that the manifest or a frame names and an OpenDocument package lacks.
//! Word and PowerPoint 16.0.20625 need only content.xml. They open a package without its type or its manifest.
use std::collections::BTreeSet;

use eoc_model::{DiagnosticKind, Location, Model};
use roxmltree::Node;

use super::{CONTENT, DRAW, INDEX, KINDS, MANIFEST, MIME, OFFICE, STYLE, STYLES, XLINK};
use crate::opc::missing::{Gap, PICTURE};
use crate::xml::{escape, parse};
use crate::{DocumentApp, Parts, Result};

const CHART: &str = "application/vnd.oasis.opendocument.chart";
const PICTURES: [(&str, &str); 9] = [
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
    ("bmp", "image/bmp"),
    ("tif", "image/tiff"),
    ("tiff", "image/tiff"),
    ("emf", "image/x-emf"),
    ("wmf", "image/x-wmf"),
];

/// The only element of the body says which application the content belongs to.
fn content_app(root: Node<'_, '_>) -> Option<(DocumentApp, &'static str)> {
    let body = root.children().find(|n| n.has_tag_name((OFFICE, "body")))?;
    let kind = body.children().find(Node::is_element)?;
    KINDS
        .into_iter()
        .find(|(_, name, _)| kind.has_tag_name((OFFICE, *name)))
        .map(|(app, _, media)| (app, media))
}

fn manifest(parts: &Parts, media: &str, version: &str) -> Result<String> {
    let mut entries = format!(
        r#"<manifest:file-entry manifest:full-path="/" manifest:version="{}" manifest:media-type="{}"/>"#,
        escape(version)?,
        escape(media)?
    );
    for name in parts.names().filter(|name| *name != MIME) {
        let kind = if let Some(folder) = name.strip_suffix(CONTENT).filter(|dir| !dir.is_empty()) {
            let doc = parse(parts.text(name)?)?;
            let chart = doc.descendants().any(|n| n.has_tag_name((OFFICE, "chart")));
            entries.push_str(&format!(
                r#"<manifest:file-entry manifest:full-path="{}" manifest:media-type="{}"/>"#,
                escape(folder)?,
                if chart { CHART } else { "" }
            ));
            "text/xml"
        } else {
            let extension = name.rsplit_once('.').map_or("", |(_, end)| end);
            let known = PICTURES
                .iter()
                .find(|(end, _)| extension.eq_ignore_ascii_case(end));
            match known {
                Some((_, kind)) => *kind,
                None if extension == "xml" => "text/xml",
                None => "",
            }
        };
        if !name.ends_with('/') {
            entries.push_str(&format!(
                r#"<manifest:file-entry manifest:full-path="{}" manifest:media-type="{kind}"/>"#,
                escape(name)?
            ));
        }
    }
    Ok(format!(
        r#"<manifest:manifest xmlns:manifest="{MANIFEST}" manifest:version="{}">{entries}</manifest:manifest>"#,
        escape(version)?
    ))
}

/// Styles without settings of their own, with every parent style and master page that the content names.
fn styles(root: Node<'_, '_>, version: &str) -> Result<String> {
    let mut names: BTreeSet<&str> = root
        .descendants()
        .filter_map(|n| n.attribute((STYLE, "master-page-name")))
        .filter(|name| !name.is_empty())
        .collect();
    if names.is_empty() {
        names.insert("Standard");
    }
    let defined: BTreeSet<_> = root
        .descendants()
        .filter(|n| n.has_tag_name((STYLE, "style")))
        .filter_map(|n| n.attribute((STYLE, "name")))
        .collect();
    let parents: BTreeSet<_> = root
        .descendants()
        .filter_map(|n| {
            let name = n.attribute((STYLE, "parent-style-name"))?;
            Some((n.attribute((STYLE, "family"))?, name))
        })
        .filter(|(_, name)| !name.is_empty() && !defined.contains(name))
        .collect();
    let mut common = String::new();
    for (family, name) in parents {
        common.push_str(&format!(
            r#"<style:style style:name="{}" style:family="{}"/>"#,
            escape(name)?,
            escape(family)?
        ));
    }
    let mut masters = String::new();
    for name in names {
        masters.push_str(&format!(
            r#"<style:master-page style:name="{}" style:page-layout-name="eocPage"/>"#,
            escape(name)?
        ));
    }
    Ok(format!(
        r#"<office:document-styles xmlns:office="{OFFICE}" xmlns:style="{STYLE}" office:version="{}"><office:styles>{common}</office:styles><office:automatic-styles><style:page-layout style:name="eocPage"/></office:automatic-styles><office:master-styles>{masters}</office:master-styles></office:document-styles>"#,
        escape(version)?
    ))
}

/// Puts a stand-in in the place of every part that is named and missing.
pub(crate) fn fill(parts: &mut Parts) -> Result<()> {
    if parts.contains(crate::opc::TYPES) || !parts.contains(CONTENT) {
        return Ok(());
    }
    let content = parse(parts.text(CONTENT)?)?;
    let root = content.root_element();
    let Some((app, media)) = content_app(root) else {
        return Ok(());
    };
    let version = root.attribute((OFFICE, "version")).unwrap_or("1.2");
    let mut lost = Vec::new();
    let mut found: Vec<(&str, String)> = Vec::new();
    if !parts.contains(INDEX) {
        found.push((INDEX, manifest(parts, media, version)?));
        lost.push(INDEX);
    }
    let text = match found.first() {
        Some((_, text)) => text.as_str(),
        None => parts.text(INDEX)?,
    };
    let index = parse(text)?;
    let entries: Vec<_> = index
        .root_element()
        .children()
        .filter(|n| n.has_tag_name((MANIFEST, "file-entry")))
        .filter_map(|n| Some((n, n.attribute((MANIFEST, "full-path"))?)))
        .collect();
    let mut typed = None;
    if !parts.contains(MIME) {
        let stated = entries
            .iter()
            .find(|(_, path)| *path == "/")
            .and_then(|(n, _)| n.attribute((MANIFEST, "media-type")))
            .filter(|media| !media.is_empty());
        typed = Some(stated.unwrap_or(media).to_owned());
        lost.push(MIME);
    }
    let mut gaps = Vec::new();
    let mut pictures = BTreeSet::new();
    let mut sheet = None;
    for (entry, path) in &entries {
        if path.ends_with('/') || *path == "/" || parts.contains(path) {
            continue;
        }
        gaps.push(Gap::listed(INDEX, path, entry.range()));
        if *path == STYLES {
            // Every slide takes its master page from there. PowerPoint refuses a deck without it.
            if app != DocumentApp::Show {
                sheet = Some(styles(root, version)?);
            }
        } else if entry
            .attribute((MANIFEST, "media-type"))
            .is_some_and(|media| media.starts_with("image/"))
        {
            pictures.insert((*path).to_owned());
        }
    }
    // A picture that only its frame still names.
    for node in root
        .descendants()
        .filter(|n| n.has_tag_name((DRAW, "image")))
    {
        let Some(link) = node.attribute_node((XLINK, "href")) else {
            continue;
        };
        if let Ok(Some(path)) = super::image_path(link.value())
            && !parts.contains(&path)
            && !path.contains(':')
            && entries.iter().all(|(_, known)| *known != path)
        {
            gaps.push(Gap::listed(CONTENT, &path, link.range_value()));
            pictures.insert(path);
        }
    }
    for gap in &gaps {
        eprintln!("stage=part_missing name={}", gap.target);
    }
    let lost: Vec<String> = lost.into_iter().map(str::to_owned).collect();
    let manifest = (!parts.contains(INDEX)).then(|| text.to_owned());
    drop(entries);
    drop(index);
    drop(content);
    if let Some(manifest) = manifest {
        parts.stand_in(INDEX, manifest.into_bytes())?;
    }
    if let Some(typed) = typed {
        parts.stand_in(MIME, typed.into_bytes())?;
    }
    if let Some(sheet) = sheet {
        parts.stand_in(STYLES, sheet.into_bytes())?;
    }
    for picture in pictures {
        // The name comes from the file, so one that no part can have stays unread.
        if let Err(error) = parts.stand_in(&picture, PICTURE.to_vec()) {
            eprintln!("stage=part_missing name={picture} code={error:?}");
        }
    }
    parts.gaps = gaps.into();
    for name in lost {
        parts.note_unlinked(&name, "");
    }
    Ok(())
}

/// Names what is missing. Called before the first page is read.
pub(crate) fn report(parts: &Parts, model: &mut Model) -> Result<()> {
    for gap in parts.gaps.iter() {
        model.report(DiagnosticKind::BrokenLink, gap.location(None))?;
    }
    // The type and the manifest of the package itself have no place in another part.
    for (name, _) in parts.unlinked() {
        model.report(DiagnosticKind::BrokenLink, Location::Document)?;
        parts.settle_unlinked(&name);
    }
    Ok(())
}
