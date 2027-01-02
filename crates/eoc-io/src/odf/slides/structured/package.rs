use roxmltree::Node;

use crate::odf::{
    CONTENT, DRAW, INDEX, MANIFEST, OFFICE, STYLES, XLINK, embedded, manifest_entry, picture,
};
use crate::xml::{Edits, escape, parse};
use crate::{DocumentApp, Error, MAX_EXPANDED_BYTES, OdfVersion, Parts, Result, chart};

const MIME: &str = "application/vnd.oasis.opendocument.chart";
const XML: &str = "http://www.w3.org/XML/1998/namespace";

fn unique(root: Node<'_, '_>, folder: &str) -> bool {
    let mut found = false;
    for node in root.descendants() {
        let Some(link) = node.attribute((XLINK, "href")) else {
            continue;
        };
        if embedded::folder(link)
            .is_ok_and(|name| name == folder || name == format!("{folder}/{CONTENT}"))
        {
            if found || !node.has_tag_name((DRAW, "object")) {
                return false;
            }
            found = true;
        }
    }
    found
}

pub(in crate::odf) fn content(parts: &Parts, node: Node<'_, '_>) -> Result<String> {
    let href = node.attribute((XLINK, "href")).ok_or(Error::Unsupported)?;
    if node.ancestors().any(|n| n.has_attribute((XML, "base")))
        || node
            .attribute((XLINK, "type"))
            .is_some_and(|v| v != "simple")
        || node.children().any(|n| n.is_element())
    {
        return Err(Error::Unsupported);
    }
    let file = embedded::Subdocuments::new(parts)
        .linked(href, MIME)?
        .ok_or(Error::Unsupported)?;
    if !unique(node.document().root_element(), &embedded::folder(href)?) {
        return Err(Error::Unsupported);
    }
    Ok(file)
}

fn available(writer: &picture::Writer<'_, '_>) -> Result<String> {
    let index = parse(writer.parts().text(INDEX)?)?;
    let mut used = std::collections::BTreeSet::new();
    for path in writer.out.names().chain(
        index
            .descendants()
            .filter_map(|n| n.attribute((MANIFEST, "full-path"))),
    ) {
        used.insert(
            path.split('/')
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase(),
        );
    }
    for node in writer.root.descendants() {
        if node.has_attribute((XML, "base")) {
            return Err(Error::Unrepresentable);
        }
        if let Some(href) = node.attribute((XLINK, "href"))
            && let Ok(path) = embedded::folder(href)
        {
            used.insert(
                path.split('/')
                    .next()
                    .unwrap_or_default()
                    .to_ascii_lowercase(),
            );
        }
    }
    (1..=u16::MAX)
        .map(|n| format!("Object{n}"))
        .find(|folder| !used.contains(&folder.to_ascii_lowercase()))
        .ok_or(Error::Limit)
}

fn charge(writer: &mut picture::Writer<'_, '_>, bytes: usize) -> Result<()> {
    if writer.out.entries().len() >= usize::from(u16::MAX) {
        return Err(Error::Limit);
    }
    writer.remaining = writer.remaining.checked_sub(bytes).ok_or(Error::Limit)?;
    Ok(())
}

/// What the folder of an inserted chart starts from.
pub(super) enum Origin<'a> {
    New(OdfVersion),
    /// A copy of the chart in this part, with everything beside it.
    Copy(&'a str),
}

pub(super) fn insert(
    writer: &mut picture::Writer<'_, '_>,
    origin: Origin<'_>,
    body: String,
) -> Result<String> {
    let folder = available(writer)?;
    let path = format!("{folder}/{CONTENT}");
    charge(writer, body.len())?;
    writer.out.add(&path, body.clone())?;
    writer.changes.charts.insert(path, body);
    let source = match origin {
        Origin::New(version) => {
            // PowerPoint 16.0.20625 shows no chart that has no part for its styles.
            let styles = format!(
                r#"<office:document-styles xmlns:office="{OFFICE}" office:version="{}"/>"#,
                version.as_str()
            );
            charge(writer, styles.len())?;
            writer.out.add(&format!("{folder}/{STYLES}"), styles)?;
            None
        }
        Origin::Copy(source) => Some(source),
    };
    if let Some(source) = source {
        let prefix = source.strip_suffix(CONTENT).ok_or(Error::Unrepresentable)?;
        if prefix.trim_end_matches('/').contains('/') {
            return Err(Error::Unrepresentable);
        }
        let original = writer.parts();
        for name in original
            .names()
            .filter(|n| n.starts_with(prefix) && *n != source)
        {
            let bytes = original.bytes(name)?;
            charge(writer, bytes.len())?;
            writer.out.add_bytes(
                &format!("{folder}/{}", &name[prefix.len()..]),
                bytes.to_vec(),
            )?;
        }
        writer
            .changes
            .copied_charts
            .insert(format!("{folder}/"), prefix.to_owned());
    }
    Ok(format!("./{folder}"))
}

pub(super) fn update(writer: &mut picture::Writer<'_, '_>, path: &str, body: String) -> Result<()> {
    let old = writer.parts().text(path)?;
    if old == body {
        return Ok(());
    }
    writer.remaining = (writer.remaining + old.len())
        .checked_sub(body.len())
        .ok_or(Error::Limit)?;
    writer.out.set(path, body.clone())?;
    if writer
        .changes
        .charts
        .insert(path.to_owned(), body)
        .is_some()
    {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

impl picture::Changes {
    pub(in crate::odf) fn chart_declarations(
        &self,
        before: &Parts,
        root: Node<'_, '_>,
        xml: &mut String,
    ) -> Result<()> {
        for path in self.charts.keys().filter(|name| !before.contains(name)) {
            let folder = path.strip_suffix(CONTENT).ok_or(Error::Unrepresentable)?;
            if let Some(original) = self.copied_charts.get(folder) {
                let mut seen = std::collections::BTreeSet::new();
                for node in root
                    .children()
                    .filter(|n| n.has_tag_name((MANIFEST, "file-entry")))
                {
                    let Some(attr) = node.attribute_node((MANIFEST, "full-path")) else {
                        continue;
                    };
                    let Some(suffix) = attr.value().strip_prefix(original) else {
                        continue;
                    };
                    if !seen.insert(suffix) {
                        return Err(Error::Unrepresentable);
                    }
                    let mut edits = Edits::default();
                    edits.replace(attr.range_value(), escape(&format!("{folder}{suffix}"))?);
                    xml.push_str(&edits.apply_node(node)?);
                    if xml.len() > MAX_EXPANDED_BYTES {
                        return Err(Error::Limit);
                    }
                }
            } else {
                let styles = format!("{folder}{STYLES}");
                for (name, kind) in [(folder, MIME), (path, "text/xml"), (&styles, "text/xml")] {
                    xml.push_str(&format!(
                        r#"<manifest:file-entry xmlns:manifest="{MANIFEST}" manifest:full-path="{name}" manifest:media-type="{kind}"/>"#
                    ));
                }
            }
        }
        Ok(())
    }

    pub(in crate::odf) fn verify_charts(
        &self,
        before: &Parts,
        after: &Parts,
        app: DocumentApp,
    ) -> Result<usize> {
        if self.charts.is_empty() && self.copied_charts.is_empty() {
            return Ok(0);
        }
        if app != DocumentApp::Show {
            return Err(Error::Unrepresentable);
        }
        let mut count = 0;
        let manifest = parse(after.text(INDEX)?)?;
        let root = manifest.root_element();
        let body = parse(after.text(CONTENT)?)?;
        for (path, xml) in &self.charts {
            let folder = path.strip_suffix(CONTENT).ok_or(Error::Unrepresentable)?;
            if !before.contains(path) {
                if !folder.starts_with("Object") || folder.trim_end_matches('/').contains('/') {
                    return Err(Error::Unrepresentable);
                }
                count += 1;
                if !self.copied_charts.contains_key(folder) {
                    let styles = format!("{folder}{STYLES}");
                    let listed = manifest_entry(root, &styles)?;
                    if !after.contains(&styles)
                        || listed.attribute((MANIFEST, "media-type")) != Some("text/xml")
                    {
                        return Err(Error::Unrepresentable);
                    }
                    count += 1;
                }
            }
            if after.text(path)? != xml
                || manifest_entry(root, folder)?.attribute((MANIFEST, "media-type")) != Some(MIME)
                || manifest_entry(root, path)?.attribute((MANIFEST, "media-type"))
                    != Some("text/xml")
                || !unique(body.root_element(), folder.trim_end_matches('/'))
            {
                return Err(Error::Unrepresentable);
            }
            chart::local::open(xml, None, &chart::Notes::default())?;
        }
        for (target, origin) in &self.copied_charts {
            if !self.charts.contains_key(&format!("{target}{CONTENT}")) {
                return Err(Error::Unrepresentable);
            }
            for name in before.names().filter(|name| name.starts_with(origin)) {
                let suffix = &name[origin.len()..];
                if suffix == CONTENT {
                    continue;
                }
                let copied = format!("{target}{suffix}");
                if before.contains(&copied) || before.bytes(name)? != after.bytes(&copied)? {
                    return Err(Error::Unrepresentable);
                }
                count += 1;
            }
        }
        Ok(count)
    }
}
