use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{CellAddress, Model, ObjectId};
use quick_xml::{Reader, events::Event};
use roxmltree::Node;

use super::super::{
    COLUMN_REPEAT, COLUMNS, ROW_GROUPS, ROW_REPEAT, ROWS, TABLE, append, axis, cells, extend_sheet,
    extent, split,
};
use super::annotations;
use crate::odf::{CONTENT, body, units};
use crate::xml::{Edits, escape, parse};
use crate::{DocumentApp, Error, MAX_EXPANDED_BYTES, Parts, Result};

type Row = BTreeMap<u32, Fragment>;

#[derive(Default)]
pub(super) struct Placements {
    tables: BTreeMap<ObjectId, BTreeMap<u32, Row>>,
    used: usize,
}

/// A piece of markup that stands elsewhere than in its file.
pub(in crate::odf::sheet) struct Fragment {
    raw: String,
    aliases: Vec<(Option<String>, String)>,
}

impl Placements {
    pub(super) fn insert(
        &mut self,
        at: CellAddress,
        raw: String,
        original: Option<Node<'_, '_>>,
    ) -> Result<()> {
        let fragment = Fragment::new(raw, original)?;
        self.charge(fragment.size())?;
        let row = self
            .tables
            .entry(at.table)
            .or_default()
            .entry(at.row)
            .or_default();
        if row.insert(at.column, fragment).is_some() {
            return Err(Error::Unrepresentable);
        }
        Ok(())
    }

    fn charge(&mut self, amount: usize) -> Result<()> {
        self.used = self
            .used
            .checked_add(amount)
            .filter(|n| *n <= MAX_EXPANDED_BYTES)
            .ok_or(Error::Limit)?;
        Ok(())
    }

    pub(super) fn finish(&self, model: &Model, out: &mut Parts) -> Result<()> {
        if self.tables.is_empty() {
            return Ok(());
        }
        let source = out.text(CONTENT)?;
        let tree = parse(source)?;
        let body = body(tree.root_element(), DocumentApp::Table)?;
        let mut edits = Edits::default();
        let mut seen = 0;
        for (sheet, id) in units(body, DocumentApp::Table).zip(model.order()) {
            let Some(rows) = self.tables.get(id) else {
                continue;
            };
            seen += 1;
            let mut next = 0;
            for row in axis(sheet, "table-row", ROW_GROUPS) {
                let span = extent(row, ROW_REPEAT, &mut next, ROWS)?;
                split(row, ROW_REPEAT, span, rows, &mut edits, |values, patch| {
                    attach(row, values, patch)
                })?;
            }
            extend_sheet(sheet, rows, next, &mut edits, |values| {
                tail(sheet, 0, values)
            })?;
        }
        if seen != self.tables.len() {
            return Err(Error::Unrepresentable);
        }
        let result = edits.apply(source)?;
        out.set(CONTENT, result)
    }
}

impl Fragment {
    pub(in crate::odf::sheet) fn new(raw: String, original: Option<Node<'_, '_>>) -> Result<Self> {
        let mut fragment = Self {
            raw,
            aliases: Vec::new(),
        };
        if let Some(node) = original {
            // A moved annotation may be using a prefix declared only on its original cell.
            let mut reader = Reader::from_str(&fragment.raw);
            let start = match reader.read_event().map_err(|_| Error::InvalidXml)? {
                Event::Start(start) | Event::Empty(start) => start,
                _ => return Err(Error::InvalidXml),
            };
            let mut local = BTreeSet::new();
            for attr in start.attributes() {
                let attr = attr.map_err(|_| Error::InvalidXml)?;
                if attr.key.as_ref().starts_with(b"xmlns") {
                    local.insert(attr.key.as_ref().to_owned());
                }
            }
            for ns in node.namespaces() {
                let key = ns
                    .name()
                    .map(|k| format!("xmlns:{k}"))
                    .unwrap_or_else(|| "xmlns".into());
                if !local.contains(key.as_bytes()) {
                    fragment
                        .aliases
                        .push((ns.name().map(str::to_owned), ns.uri().to_owned()));
                }
            }
        }
        Ok(fragment)
    }

    fn size(&self) -> usize {
        let names = self.aliases.iter();
        let names = names.map(|(name, uri)| name.as_ref().map_or(0, String::len) + uri.len());
        self.raw.len() + size_of::<Self>() + names.sum::<usize>()
    }
    pub(in crate::odf::sheet) fn render(
        &self,
        owner: Node<'_, '_>,
        synthetic: bool,
    ) -> Result<String> {
        let mut extra = String::new();
        for (name, uri) in &self.aliases {
            let name = name.as_deref();
            let actual = if synthetic && name == Some("table") {
                Some(TABLE)
            } else {
                owner.lookup_namespace_uri(name)
            };
            if actual != Some(uri.as_str()) {
                let key = name
                    .map(|k| format!("xmlns:{k}"))
                    .unwrap_or_else(|| "xmlns".into());
                append(&mut extra, &format!(r#" {key}="{}""#, escape(uri)?))?;
            }
        }
        let mut raw = self.raw.clone();
        if !extra.is_empty() {
            let at = raw
                .find([' ', '\r', '\n', '\t', '>', '/'])
                .ok_or(Error::InvalidXml)?;
            raw.insert_str(at, &extra);
        }
        Ok(raw)
    }
}

fn attach(row: Node<'_, '_>, changes: &Row, edits: &mut Edits) -> Result<()> {
    let mut next = 0;
    for cell in cells(row) {
        let span = extent(cell, COLUMN_REPEAT, &mut next, COLUMNS)?;
        split(
            cell,
            COLUMN_REPEAT,
            span,
            changes,
            edits,
            |fragment, patch| {
                if !cell.has_tag_name((TABLE, "table-cell")) || annotations(cell).next().is_some() {
                    return Err(Error::Unrepresentable);
                }
                let raw = fragment.render(cell, false)?;
                if let Some(child) = cell
                    .children()
                    .find(|n| n.is_element() && !n.has_tag_name((TABLE, "cell-range-source")))
                {
                    let at = child.range().start;
                    patch.replace(at..at, raw);
                } else {
                    patch.append(cell, raw)?;
                }
                Ok(())
            },
        )?;
    }
    let more = tail(row, next, changes)?;
    if !more.is_empty() {
        edits.append(row, more)?;
    }
    Ok(())
}

fn tail(owner: Node<'_, '_>, first: u32, values: &Row) -> Result<String> {
    let mut xml = String::new();
    let mut next = first;
    for (&column, fragment) in values.range(first..) {
        if column > next {
            let gap = column - next;
            append(
                &mut xml,
                &format!(
                    r#"<table:table-cell xmlns:table="{TABLE}" table:number-columns-repeated="{gap}"/>"#
                ),
            )?;
        }
        append(
            &mut xml,
            &format!(r#"<table:table-cell xmlns:table="{TABLE}">"#),
        )?;
        append(&mut xml, &fragment.render(owner, true)?)?;
        append(&mut xml, "</table:table-cell>")?;
        next = column + 1;
    }
    Ok(xml)
}
