use std::collections::{BTreeMap, BTreeSet};

use eoc_model::quota::{self, Quota};

use crate::xml::{escape, parse};
use crate::{Conformance, Error, Parts, Result};

pub(crate) const COMMENT_EX_REL: &str = "http://schemas.microsoft.com/office/2011/relationships";
const THREAD_REL: &str = "http://schemas.microsoft.com/office/2017/10/relationships";
const FEATURE_REL: &str = "http://schemas.microsoft.com/office/2022/11/relationships";
const SLICER_REL: &str = "http://schemas.microsoft.com/office/2007/relationships";
const TIMELINE_REL: &str = "http://schemas.microsoft.com/office/2011/relationships";
pub(crate) const COMMENT_EX_NS: &str = "http://schemas.microsoft.com/office/word/2012/wordml";

pub(crate) const NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

#[derive(Clone)]
pub(crate) struct Relation {
    pub kind: String,
    pub target: String,
    pub external: bool,
}

pub(crate) type Relations = BTreeMap<String, BTreeMap<String, Relation>>;

pub(crate) fn source(path: &str) -> Option<String> {
    if path == "_rels/.rels" {
        return Some(String::new());
    }
    let (dir, name) = path.strip_suffix(".rels")?.rsplit_once('/')?;
    if dir == "_rels" {
        return Some(name.to_owned());
    }
    Some(format!("{}/{name}", dir.strip_suffix("/_rels")?))
}

pub(crate) fn path(from: &str) -> String {
    match from.rsplit_once('/') {
        Some((dir, name)) => format!("{dir}/_rels/{name}.rels"),
        None => format!("_rels/{from}.rels"),
    }
}

pub(crate) fn resolve(from: &str, target: &str) -> Result<String> {
    if target.contains(['\\', '?', '#', ':'])
        || matches!(target.rsplit('/').next(), Some("" | "." | ".."))
    {
        return Err(Error::InvalidPackage);
    }
    let mut segments = Vec::new();
    if !target.starts_with('/') {
        segments.extend(from.split('/'));
        segments.pop();
    }
    for segment in target.strip_prefix('/').unwrap_or(target).split('/') {
        match segment {
            "" => return Err(Error::InvalidPackage),
            "." => {}
            ".." => {
                segments.pop().ok_or(Error::InvalidPackage)?;
            }
            _ => segments.push(segment),
        }
    }
    Ok(segments.join("/"))
}

fn check_depth(all: &Relations) -> Result<()> {
    let mut seen = BTreeSet::new();
    let mut level = vec![String::new()];
    let mut depth = 0u64;
    loop {
        let mut next = Vec::new();
        for from in &level {
            for link in all.get(from).into_iter().flat_map(BTreeMap::values) {
                if link.external {
                    continue;
                }
                // Links that resolve nowhere are refused where they are used.
                if let Ok(target) = resolve(from, &link.target)
                    && seen.insert(target.clone())
                {
                    next.push(target);
                }
            }
        }
        if next.is_empty() {
            return Ok(());
        }
        depth += 1;
        quota::admit(Quota::RelationDepth, depth)?;
        level = next;
    }
}

pub(super) fn read(parts: &Parts) -> Result<Relations> {
    let mut all = Relations::new();
    for file in parts.names().filter(|name| name.ends_with(".rels")) {
        let Some(from) = source(file) else { continue };
        let tree = parse(parts.text(file)?)?;
        let root = tree.root_element();
        if !root.has_tag_name((NS, "Relationships")) {
            return Err(Error::InvalidPackage);
        }
        let entries = all.entry(from).or_default();
        for rel in root
            .children()
            .filter(|n| n.has_tag_name((NS, "Relationship")))
        {
            let attr = |name| {
                rel.attribute(name)
                    .filter(|s| !s.is_empty())
                    .ok_or(Error::InvalidPackage)
            };
            let id = attr("Id")?;
            let item = Relation {
                kind: attr("Type")?.to_owned(),
                target: attr("Target")?.to_owned(),
                external: match rel.attribute("TargetMode") {
                    Some("External") => true,
                    Some("Internal") | None => false,
                    _ => return Err(Error::InvalidPackage),
                },
            };
            if entries.insert(id.to_owned(), item).is_some() {
                return Err(Error::InvalidPackage);
            }
        }
    }
    check_depth(&all)?;
    Ok(all)
}

pub(crate) fn broken(parts: &Parts) -> Result<BTreeSet<(String, String)>> {
    let mut found = BTreeSet::new();
    for (from, links) in read(parts)? {
        for (id, link) in links {
            if link.broken_link(&from, parts) {
                found.insert((from.clone(), id));
            }
        }
    }
    Ok(found)
}

/// The namespace of a relationship kind. Extensions of Microsoft have their own.
pub(super) fn base(class: Conformance, kind: &str) -> &'static str {
    match kind {
        "commentsExtended" => COMMENT_EX_REL,
        "threadedComment" | "person" => THREAD_REL,
        // Strict has no VML. Excel keeps the transitional type there.
        "vmlDrawing" => Conformance::Transitional.rel(),
        "FeaturePropertyBag" => FEATURE_REL,
        "slicer" | "slicerCache" => SLICER_REL,
        "timeline" | "timelineCache" => TIMELINE_REL,
        _ => class.rel(),
    }
}

impl Relation {
    pub(crate) fn matches(&self, class: Conformance, suffix: &str) -> bool {
        let named = |base| {
            self.kind
                .strip_prefix(base)
                .and_then(|s| s.strip_prefix('/'))
                == Some(suffix)
        };
        named(base(class, suffix)) || suffix == "vmlDrawing" && named(class.rel())
    }

    pub(super) fn broken_link(&self, from: &str, parts: &Parts) -> bool {
        if self.external {
            return false;
        }
        let path = self
            .target
            .split_once('#')
            .map_or(self.target.as_str(), |(path, _)| path);
        !path.is_empty()
            && match resolve(from, path) {
                Ok(target) => !parts.contains(&target),
                Err(_) => true,
            }
    }

    pub(crate) fn internal(&self, from: &str, parts: &Parts) -> Result<String> {
        if self.external {
            return Err(Error::InvalidPackage);
        }
        let target = resolve(from, &self.target)?;
        if !parts.contains(&target) {
            return Err(Error::InvalidPackage);
        }
        Ok(target)
    }
}

pub(super) fn write(all: Relations, out: &mut Parts) -> Result<()> {
    for (from, links) in all {
        if !from.is_empty() && !out.contains(&from) {
            return Err(Error::InvalidPackage);
        }
        let mut xml = format!(r#"<Relationships xmlns="{NS}">"#);
        for (id, rel) in links {
            if !out.contains(&rel.target) {
                return Err(Error::InvalidPackage);
            }
            xml.push_str(&format!(
                r#"<Relationship Id="{}" Type="{}" Target="/{}"/>"#,
                escape(&id)?,
                escape(&rel.kind)?,
                escape(&rel.target)?
            ));
        }
        xml.push_str("</Relationships>");
        out.add(&path(&from), xml)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_against_the_source_not_the_relationship_part() -> Result<()> {
        for from in ["", "main.xml", "x/y/p.xml"] {
            assert_eq!(source(&path(from)).as_deref(), Some(from));
            assert_eq!(resolve(from, "/foo/bar")?, "foo/bar");
        }
        assert_eq!(resolve("x/y/p.xml", ".././z/q.xml")?, "x/z/q.xml");
        for target in [".", "..", "b/.", "b/c/..", "/a/b/.", "/a/b/c/.."] {
            assert_eq!(resolve("x/y/p.xml", target), Err(Error::InvalidPackage));
        }
        for target in ["../missing", "file:///x", "//x", "q\\p", ""] {
            assert_eq!(resolve("p", target), Err(Error::InvalidPackage));
        }
        Ok(())
    }
}
