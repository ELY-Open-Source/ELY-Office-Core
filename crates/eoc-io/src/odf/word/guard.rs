//! Sections, tables and generated lists that an ODT can protect (ODF 1.4 Part 3 §§19.700, 19.851).
use std::collections::BTreeMap;

use eoc_model::{GuardKind, GuardedPart, Model, ObjectId};
use roxmltree::Node;

use super::{is_index, properties::attributes, references};
use crate::odf::guard::{self as keys, KEYS};
use crate::odf::{self, CONTENT, TABLE, TEXT};
use crate::xml::{self, Edits};
use crate::{DocumentApp, Error, Parts, Result};

const FLAGS: [&str; 2] = ["protected", "protect"];

fn kind(node: Node<'_, '_>) -> Option<GuardKind> {
    if node.has_tag_name((TEXT, "section")) {
        Some(GuardKind::Section)
    } else if node.has_tag_name((TABLE, "table")) {
        Some(GuardKind::Table)
    } else if is_index(node) || node.has_tag_name((TEXT, "index-title")) {
        Some(GuardKind::List)
    } else {
        None
    }
}

fn parts<'a, 'i>(body: Node<'a, 'i>) -> impl Iterator<Item = (Node<'a, 'i>, GuardKind)> {
    body.descendants()
        .filter_map(|node| Some((node, kind(node)?)))
}

/// The cells of this table without those of tables in them.
fn cells<'a, 'i>(table: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    table.descendants().filter(move |node| {
        let mut around = node.ancestors().skip(1);
        node.has_tag_name((TABLE, "table-cell"))
            && around.find(|n| n.has_tag_name((TABLE, "table"))) == Some(table)
    })
}

fn closed(node: Node<'_, '_>, kind: GuardKind) -> bool {
    let set = |node: Node<'_, '_>, space, name| {
        matches!(node.attribute((space, name)), Some("true" | "1"))
    };
    match kind {
        GuardKind::Table => std::iter::once(node)
            .chain(cells(node))
            .any(|node| FLAGS.iter().any(|name| set(node, TABLE, *name))),
        _ => set(node, TEXT, "protected"),
    }
}

/// Whether a table inside of this one has a protection of its own.
pub(super) fn inner(table: Node<'_, '_>) -> bool {
    let mut tables = table
        .descendants()
        .skip(1)
        .filter(|n| n.has_tag_name((TABLE, "table")));
    tables.any(|table| closed(table, GuardKind::Table))
}

/// Collects which objects stand in which part while a document is read.
pub(super) struct Reader<'a, 'i> {
    places: BTreeMap<usize, (u32, Node<'a, 'i>, GuardKind)>,
    found: BTreeMap<u32, GuardedPart>,
}

impl<'a, 'i> Reader<'a, 'i> {
    pub(super) fn new(body: Node<'a, 'i>) -> Self {
        let places = (0..).zip(parts(body));
        Self {
            places: places
                .map(|(place, (node, kind))| (node.range().start, (place, node, kind)))
                .collect(),
            found: BTreeMap::new(),
        }
    }

    pub(super) fn add(&mut self, block: Node<'_, '_>, id: ObjectId) -> Result<()> {
        if self.places.is_empty() {
            return Ok(());
        }
        // An entry that updates write is closed in its own way.
        let entry = references::contents::generated(block)?;
        for around in block.ancestors() {
            let Some(&(place, node, kind)) = self.places.get(&around.range().start) else {
                continue;
            };
            let other = around != block && kind == GuardKind::Table
                || entry && around.has_tag_name((TEXT, "table-of-content"));
            if other || around.tag_name() != node.tag_name() {
                continue;
            }
            let part = self.found.entry(place).or_insert_with(|| {
                let space = if kind == GuardKind::Table {
                    TABLE
                } else {
                    TEXT
                };
                let key = keys::key(node, space);
                GuardedPart {
                    kind,
                    protected: closed(node, kind),
                    keyed: !matches!(key, Ok(None)),
                    key: key.ok().flatten().filter(|_| kind == GuardKind::Section),
                    members: Vec::new(),
                }
            });
            part.members.push(id);
        }
        Ok(())
    }

    pub(super) fn finish(self, model: &mut Model) -> Result<()> {
        for (place, part) in self.found {
            model.record_guard(place, part)?;
        }
        Ok(())
    }
}

/// The places whose protection or key differs between the two models, with the new state.
fn changes<'a>(before: &Model, after: &'a Model) -> Vec<(u32, &'a GuardedPart)> {
    let old: BTreeMap<_, _> = before.guarded_parts().collect();
    after
        .guarded_parts()
        .filter(|(place, part)| {
            old.get(place)
                .is_some_and(|old| old.protected != part.protected || old.key != part.key)
        })
        .collect()
}

/// The source without the protections that were lifted. The writer refuses edits inside the others.
pub(in crate::odf) fn lifted(
    parts_of: &Parts,
    before: &Model,
    after: &Model,
) -> Result<Option<Parts>> {
    let open: Vec<_> = changes(before, after)
        .into_iter()
        .filter(|(_, part)| !part.protected)
        .collect();
    if open.is_empty() {
        return Ok(None);
    }
    let source = parts_of.text(CONTENT)?;
    let tree = xml::parse(source)?;
    let all: Vec<_> = parts(odf::body(tree.root_element(), DocumentApp::Doc)?).collect();
    let mut edits = Edits::default();
    for (place, _) in open {
        let &(node, kind) = all.get(place as usize).ok_or(Error::InvalidPackage)?;
        let none = FLAGS.map(|name| (name, None));
        match kind {
            GuardKind::Table => {
                for node in std::iter::once(node).chain(cells(node)) {
                    attributes(node, TABLE, "table", &none, &mut edits)?;
                }
                attributes(
                    node,
                    TABLE,
                    "table",
                    &KEYS.map(|name| (name, None)),
                    &mut edits,
                )?;
            }
            _ => {
                let none = [(FLAGS[0], None), (KEYS[0], None), (KEYS[1], None)];
                attributes(node, TEXT, "text", &none, &mut edits)?;
            }
        }
    }
    let mut result = parts_of.clone();
    result.set(CONTENT, edits.apply(source)?)?;
    Ok(Some(result))
}

/// Sets the new protections after everything else is written.
pub(in crate::odf) fn set(
    source: &Parts,
    before: &Model,
    after: &Model,
    out: &mut Parts,
) -> Result<()> {
    let shut: Vec<_> = changes(before, after)
        .into_iter()
        .filter(|(_, part)| part.protected)
        .collect();
    if shut.is_empty() {
        return Ok(());
    }
    let (old, new) = (source.text(CONTENT)?, out.text(CONTENT)?);
    let (old, tree) = (xml::parse(old)?, xml::parse(new)?);
    let old: Vec<_> = parts(odf::body(old.root_element(), DocumentApp::Doc)?).collect();
    let all: Vec<_> = parts(odf::body(tree.root_element(), DocumentApp::Doc)?).collect();
    let same = before.order() == after.order() && old.len() == all.len();
    let name = |node: Node<'_, '_>, kind| {
        let space = if kind == GuardKind::Table {
            TABLE
        } else {
            TEXT
        };
        let name = node.attribute((space, "name")).filter(|s| !s.is_empty());
        name.map(str::to_owned)
    };
    let mut edits = Edits::default();
    for (place, part) in shut {
        let &(from, kind) = old.get(place as usize).ok_or(Error::InvalidPackage)?;
        let named = name(from, kind);
        let mut found = all.iter().filter(|(node, other)| {
            *other == kind && named.is_some() && name(*node, kind) == named
        });
        let node = match (found.next(), found.next()) {
            (Some((node, _)), None) => *node,
            // Without a name of its own only an unchanged order tells which part is meant.
            _ if same => {
                all.get(place as usize)
                    .filter(|(node, other)| *other == kind && name(*node, kind) == named)
                    .ok_or(Error::Unrepresentable)?
                    .0
            }
            _ => return Err(Error::Unrepresentable),
        };
        let [hash, method] = keys::values(part.key.as_ref())?;
        let on = [
            (FLAGS[0], Some("true")),
            (KEYS[0], hash.as_deref()),
            (KEYS[1], method.as_deref()),
        ];
        match kind {
            GuardKind::Table => {
                attributes(node, TABLE, "table", &on, &mut edits)?;
                // Writers that know no protected tables protect every cell.
                for cell in cells(node) {
                    attributes(cell, TABLE, "table", &on[..1], &mut edits)?;
                }
            }
            _ => attributes(node, TEXT, "text", &on, &mut edits)?,
        }
    }
    let content = edits.apply(new)?;
    out.set(CONTENT, content)
}
