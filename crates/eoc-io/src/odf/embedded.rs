use std::collections::BTreeMap;

use crate::odf::{self, CONTENT, INDEX, MANIFEST};
use crate::xml::parse;
use crate::{Error, Parts, Result};

pub(crate) fn folder(href: &str) -> Result<String> {
    if href.contains(['?', '#', ':', '\\']) {
        return Err(Error::Unsupported);
    }
    let path = href.strip_suffix('/').unwrap_or(href);
    odf::image_path(path)?
        .filter(|name| !name.contains(['?', '#', ':']))
        .ok_or(Error::Unsupported)
}

pub(crate) struct Subdocuments<'a> {
    parts: &'a Parts,
    manifest: Option<BTreeMap<String, Option<String>>>,
}

impl<'a> Subdocuments<'a> {
    pub(crate) fn new(parts: &'a Parts) -> Self {
        Self {
            parts,
            manifest: None,
        }
    }

    pub(crate) fn linked(&mut self, href: &str, mime: &str) -> Result<Option<String>> {
        let directory = format!("{}/", folder(href)?);
        let path = format!("{directory}{CONTENT}");
        if self.manifest.is_none() {
            let doc = parse(self.parts.text(INDEX)?)?;
            let mut types = BTreeMap::new();
            for item in doc
                .root_element()
                .children()
                .filter(|n| n.has_tag_name((MANIFEST, "file-entry")))
            {
                if let Some(name) = item.attribute((MANIFEST, "full-path")) {
                    types
                        .entry(name.to_owned())
                        .and_modify(|old| *old = None)
                        .or_insert_with(|| {
                            item.attribute((MANIFEST, "media-type")).map(str::to_owned)
                        });
                }
            }
            self.manifest = Some(types);
        }
        let entries = self.manifest.as_ref().ok_or(Error::InvalidPackage)?;
        if entries.get(&directory).and_then(Option::as_deref) != Some(mime) {
            return Ok(None);
        }
        if entries.get(&path).and_then(Option::as_deref) != Some("text/xml")
            || !self.parts.contains(&path)
        {
            return Err(Error::Unsupported);
        }
        Ok(Some(path))
    }
}
