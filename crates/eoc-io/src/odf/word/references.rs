//! ODF 1.2 Part 1 and ODF 1.3/1.4 Part 3 §§6.1–6.3 and 7.3–7.8.
pub(super) mod contents;
mod database;
pub(super) mod field;
mod place;
mod read;
pub(super) mod styles;
#[cfg(test)]
mod tests;
mod write;

pub(super) use field::{encoding_for_version, read_number};

use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    BodyField, FieldCode, Model, Note, ObjectId, ReferenceKind, SequenceAction, TextReference,
};
use roxmltree::Node;

use super::{CONTENT, OFFICE, TEXT, XLINK, paragraph, protected, runs, text, units};
use crate::odf::{self, STYLE};
use crate::xml::{Edits, escape, parse};
use crate::{DocumentApp, Error, MAX_EXPANDED_BYTES, Parts, Result};

fn charge(budget: &mut usize, n: usize) -> Result<()> {
    *budget = budget.checked_sub(n).ok_or(Error::Limit)?;
    Ok(())
}

fn key<'a>(node: Node<'a, '_>, name: (&str, &str)) -> Result<&'a str> {
    node.attribute(name)
        .filter(|v| !v.trim().is_empty() && !v.chars().any(char::is_control))
        .ok_or(Error::Unsupported)
}

fn attributes(node: Node<'_, '_>, allowed: &[(&str, &str)]) -> Result<()> {
    if node.attributes().all(|a| {
        a.namespace()
            .is_some_and(|ns| allowed.contains(&(ns, a.name())))
    }) {
        Ok(())
    } else {
        Err(Error::Unsupported)
    }
}

fn raw<'a>(node: Node<'a, '_>) -> &'a str {
    &node.document().input_text()[node.range()]
}

struct Source<'a, 'i> {
    value: TextReference,
    node: Node<'a, 'i>,
    end: Option<Node<'a, 'i>>,
}

pub(super) fn read(
    p: Node<'_, '_>,
    value: &str,
    remaining: &mut usize,
) -> Result<Vec<TextReference>> {
    if !read::present(p) {
        return Ok(Vec::new());
    }
    let mut budget = *remaining;
    let source = read::scan(p, value, &mut budget)?;
    let mut result = Vec::new();
    result
        .try_reserve_exact(source.len())
        .map_err(|_| Error::Limit)?;
    result.extend(source.into_iter().map(|s| s.value));
    *remaining = budget;
    Ok(result)
}

fn same(a: &TextReference, b: &TextReference) -> bool {
    a.bytes == b.bytes
        && match (&a.kind, &b.kind) {
            (ReferenceKind::Field(x), ReferenceKind::Field(y)) => {
                x.code() == y.code()
                    && field::number(x) == field::number(y)
                    && x.locked == y.locked
                    && x.dirty == y.dirty
            }
            (x, y) => x == y,
        }
}

fn unresolved<'a>(body: Node<'a, '_>) -> BTreeMap<(&'a str, &'a str), usize> {
    let mut targets = BTreeMap::new();
    let mut issues = BTreeMap::new();
    let mut links = Vec::new();
    let mut web = None;
    for n in body
        .descendants()
        .filter(|n| n.tag_name().namespace() == Some(TEXT))
    {
        let (tag, attr) = match n.tag_name().name() {
            "bookmark" | "bookmark-start" => ("bookmark-ref", "name"),
            "reference-mark" | "reference-mark-start" => ("reference-ref", "name"),
            "sequence" => ("sequence-ref", "ref-name"),
            "note" => ("note-ref", "id"),
            "bookmark-ref" | "reference-ref" | "sequence-ref" | "note-ref" => {
                if let Some(name) = n.attribute((TEXT, "ref-name")) {
                    links.push((n.tag_name().name(), name));
                }
                continue;
            }
            "a" => {
                if let Some(href) = n.attribute((XLINK, "href"))
                    && href.starts_with('#')
                    && text::broken_link(n, web.get_or_insert_with(|| text::internal_targets(body)))
                {
                    *issues.entry(("a", href)).or_default() += 1;
                }
                continue;
            }
            _ => continue,
        };
        if let Some(name) = n.attribute((TEXT, attr)) {
            *targets.entry((tag, name)).or_insert(0usize) += 1;
        }
    }
    for (&(tag, name), &count) in &targets {
        if count > 1 {
            issues.insert((tag, name), count);
        }
    }
    for (tag, name) in links {
        if !targets.contains_key(&(tag, name)) {
            *issues.entry((tag, name)).or_default() += 1;
        }
    }
    issues
}

fn verify(
    original: Node<'_, '_>,
    xml: &str,
    after: &Model,
    changed: &BTreeMap<usize, ObjectId>,
) -> Result<()> {
    let root = parse(xml)?;
    let body = odf::body(root.root_element(), DocumentApp::Doc)?;
    let issues = unresolved(body);
    if !issues.is_empty() {
        let prior = unresolved(original);
        if issues
            .iter()
            .any(|(key, count)| prior.get(key).is_none_or(|n| count > n))
        {
            return Err(Error::Unrepresentable);
        }
    }
    let mut budget = MAX_EXPANDED_BYTES;
    let mut count = 0;
    for (index, p) in units(body).enumerate() {
        let Some(&id) = changed.get(&index) else {
            continue;
        };
        let value = paragraph(after, id)?;
        if text::read(p, MAX_EXPANDED_BYTES)? != value {
            return Err(Error::Unrepresentable);
        }
        let actual = read(p, value, &mut budget)?;
        let properties = after.paragraph_properties(id)?;
        let expected = contents::inner(p, &properties.references)?;
        let mut listed = Vec::new();
        if contents::read(p, value.len(), &mut listed, &mut budget)?
            != properties.continues_contents
        {
            return Err(Error::Unrepresentable);
        }
        if actual.len() != expected.len() || !actual.iter().zip(expected).all(|(a, b)| same(a, b)) {
            return Err(Error::Unrepresentable);
        }
        count += 1;
    }
    if count != changed.len() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

pub(super) fn write(
    before: &Model,
    after: &Model,
    out: &mut Parts,
    ids: &[(usize, ObjectId)],
) -> Result<()> {
    let mut changed = BTreeMap::new();
    for &(index, id) in ids {
        let prior = after.copy_source(id).unwrap_or(id);
        let original = before.paragraph_properties(prior);
        let listed = original.as_ref().is_ok_and(|v| v.continues_contents);
        let old = original
            .map(|v| v.references.as_slice())
            .unwrap_or_default();
        let properties = after.paragraph_properties(id)?;
        let new = &properties.references;
        if old != new.as_slice()
            || listed != properties.continues_contents
            || (!old.is_empty() && paragraph(before, prior)? != paragraph(after, id)?)
        {
            changed.insert(index, id);
        }
    }
    if changed.is_empty() {
        return Ok(());
    }
    let src = out.text(CONTENT)?;
    let tree = parse(src)?;
    let body = odf::body(tree.root_element(), DocumentApp::Doc)?;
    let restricted = runs::restricted(body);
    let mut edits = Edits::default();
    let mut fields = field::Catalog::new(body)?;
    let mut budget = MAX_EXPANDED_BYTES;
    for (index, p) in units(body).enumerate() {
        let Some(&id) = changed.get(&index) else {
            continue;
        };
        if runs::intersects(&restricted, p) || protected(p)? {
            return Err(Error::Unrepresentable);
        }
        let new = paragraph(after, id)?;
        let prior = after.copy_source(id).unwrap_or(id);
        let had_refs = before
            .paragraph_properties(prior)
            .is_ok_and(|v| !v.references.is_empty());
        let old = if had_refs {
            paragraph(before, prior)?
        } else {
            new
        };
        let refs = contents::inner(p, &after.paragraph_properties(id)?.references)?;
        let markup = write::paragraph(
            p,
            old,
            new,
            refs,
            after.text_edits(id),
            &mut fields,
            &mut budget,
        )
        .map_err(|e| {
            if e == Error::Unsupported {
                Error::Unrepresentable
            } else {
                e
            }
        })?;
        if markup != raw(p) {
            charge(&mut budget, markup.len())?;
            edits.replace(p.range(), markup);
        }
    }
    fields.finish(&mut edits)?;
    let content = edits.apply(src)?;
    verify(body, &content, after, &changed).map_err(|e| {
        if matches!(e, Error::Unsupported | Error::InvalidXml) {
            Error::Unrepresentable
        } else {
            e
        }
    })?;
    out.set(CONTENT, content)
}
