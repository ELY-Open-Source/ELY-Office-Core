//! Columns that begin and end within a page stand in a section of the text, not in a page style.
use eoc_model::{Column, Section, SectionBreak};
use roxmltree::Node;

use super::super::{body_units, units};
use super::{Catalog, child, page, write::automatic};
use crate::odf::{self, CONTENT, OFFICE, STYLE, STYLES, TABLE, TEXT, text::FO};
use crate::xml::{self, Edits};
use crate::{DocumentApp, Error, MAX_EXPANDED_BYTES, Parts, Result};

/// Blocks of the body that stand in columns of their own. The width comes from the page.
#[derive(Clone, Debug)]
pub(crate) struct Columns {
    pub(crate) blocks: std::ops::Range<usize>,
    pub(crate) section: Section,
}

/// The nearest section of the text with a style for columns.
fn holder<'a, 'i>(
    catalog: &Catalog<'a, 'i>,
    p: Node<'a, 'i>,
) -> Result<Option<(usize, Node<'a, 'i>)>> {
    for node in p
        .ancestors()
        .take_while(|n| !n.has_tag_name((TABLE, "table-cell")))
        .filter(|n| n.has_tag_name((TEXT, "section")))
    {
        let style = node
            .attribute((TEXT, "style-name"))
            .and_then(|name| catalog.areas.iter().find_map(|all| all.get(name)))
            .copied()
            .flatten();
        if let Some(style) = style
            && let Some(props) = child(style, STYLE, "section-properties")?
            && let Some(columns) = child(props, STYLE, "columns")?
        {
            return Ok(Some((node.range().start, columns)));
        }
    }
    Ok(None)
}

pub(super) fn present(body: Node<'_, '_>) -> bool {
    body.descendants()
        .any(|n| n.has_tag_name((TEXT, "section")) && n.has_attribute((TEXT, "style-name")))
}

/// For each paragraph of the body the section that begins with it. `pages` names the ones with a
/// page style. The others begin within a page, where columns begin or end.
pub(super) fn read(
    catalog: &Catalog<'_, '_>,
    body: Node<'_, '_>,
    pages: &[Option<Section>],
    remaining: &mut usize,
) -> Result<Vec<Option<Section>>> {
    let mut current = Section::default();
    let mut active = None;
    let mut found = Vec::new();
    for (p, page) in units(body).zip(pages) {
        let holder = holder(catalog, p)?;
        let place = holder.map(|(place, _)| place);
        let columns = |base: &Section, remaining: &mut usize| -> Result<(Vec<Column>, bool)> {
            let Some((_, node)) = holder else {
                return Ok((base.columns.clone(), base.separator));
            };
            let (width, _) = base.page.content_size()?;
            page::read_columns(node, width, remaining)
        };
        let mut begins = None;
        if let Some(page) = page {
            current = page.clone();
            let (own, separator) = columns(&current, remaining)?;
            begins = Some(Section {
                columns: own,
                separator,
                ..current.clone()
            });
        } else if place != active {
            let (own, separator) = columns(&current, remaining)?;
            begins = Some(Section {
                start: SectionBreak::Continuous,
                page: current.page,
                number_format: current.number_format,
                different_even: current.different_even,
                columns: own,
                separator,
                ..Section::default()
            });
        }
        active = place;
        found.push(begins);
    }
    Ok(found)
}

fn top<'a, 'i>(body: Node<'a, 'i>, node: Node<'a, 'i>) -> Result<Node<'a, 'i>> {
    node.ancestors()
        .find(|n| n.parent_element() == Some(body))
        .ok_or(Error::Unrepresentable)
}

/// Puts the blocks of a new document into sections with their columns.
pub(crate) fn write(parts: &mut Parts, count: usize, all: &[Columns]) -> Result<()> {
    if all.is_empty() {
        return Ok(());
    }
    let source = parts.text(CONTENT)?;
    let tree = xml::parse(source)?;
    let root = tree.root_element();
    let body = odf::body(root, DocumentApp::Doc)?;
    let blocks: Vec<_> = body_units(body).collect();
    if blocks.len() != count {
        return Err(Error::Unrepresentable);
    }
    let mut places = std::collections::BTreeMap::<usize, String>::new();
    let mut styles = String::new();
    for (index, columns) in all.iter().enumerate() {
        let range = &columns.blocks;
        let (Some(first), Some(last)) = (blocks.get(range.start), blocks.get(range.end - 1)) else {
            return Err(Error::Unrepresentable);
        };
        let (from, to) = (top(body, *first)?, top(body, *last)?);
        // A list cannot begin outside and end inside.
        let outside = |at: Option<usize>, edge: Node<'_, '_>| -> Result<bool> {
            let other = at.and_then(|at| blocks.get(at));
            Ok(other.map(|n| top(body, *n)).transpose()? != Some(edge))
        };
        if !outside(range.start.checked_sub(1), from)? || !outside(Some(range.end), to)? {
            return Err(Error::Unrepresentable);
        }
        let number = index + 1;
        styles.push_str(&format!(
            r#"<style:style xmlns:style="{STYLE}" xmlns:fo="{FO}" style:name="EocColumns{number}" style:family="section"><style:section-properties>{}</style:section-properties></style:style>"#,
            page::column_xml(&columns.section)?
        ));
        let open = format!(
            r#"<text:section xmlns:text="{TEXT}" text:style-name="EocColumns{number}" text:name="EocColumns{number}">"#
        );
        places
            .entry(from.range().start)
            .or_default()
            .push_str(&open);
        places
            .entry(to.range().end)
            .or_default()
            .push_str("</text:section>");
    }
    let mut edits = Edits::default();
    for (at, markup) in places {
        edits.replace(at..at, markup);
    }
    let rest = automatic(root, styles, "body", &mut edits)?;
    if !rest.is_empty() || child(root, OFFICE, "body")?.is_none() {
        return Err(Error::InvalidPackage);
    }
    let content = edits.apply(source)?;
    verify(&content, parts.text(STYLES)?, all)?;
    parts.set(CONTENT, content)
}

/// Whether the blocks read back with the columns they were given.
fn verify(content: &str, styles: &str, all: &[Columns]) -> Result<()> {
    let (tree, sheet) = (xml::parse(content)?, xml::parse(styles)?);
    let root = tree.root_element();
    let catalog = Catalog::new(root, sheet.root_element())?;
    let blocks: Vec<_> = body_units(odf::body(root, DocumentApp::Doc)?).collect();
    let mut remaining = MAX_EXPANDED_BYTES;
    for columns in all.iter().filter(|all| all.section.columns.len() > 1) {
        let (width, _) = columns.section.page.content_size()?;
        for block in &blocks[columns.blocks.clone()] {
            let (_, node) = holder(&catalog, *block)?.ok_or(Error::Unrepresentable)?;
            let (found, _) = page::read_columns(node, width, &mut remaining)?;
            if found != columns.section.columns {
                return Err(Error::Unrepresentable);
            }
        }
    }
    Ok(())
}
