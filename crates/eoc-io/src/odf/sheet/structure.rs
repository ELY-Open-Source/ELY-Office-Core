use std::collections::{BTreeMap, BTreeSet};

use roxmltree::Node;

use super::{COLUMN_GROUPS, OFFICE, ROW_GROUPS, TABLE, TEXT};
use crate::odf::{CONTENT, INDEX, STYLE, STYLES, styles};
use crate::{Error, Parts, Result};

fn table_styles(root: Node<'_, '_>, known: &mut BTreeMap<String, bool>) -> Result<()> {
    for group in root.children().filter(|n| {
        n.has_tag_name((OFFICE, "automatic-styles")) || n.has_tag_name((OFFICE, "styles"))
    }) {
        for style in group
            .children()
            .filter(|n| n.attribute((STYLE, "family")) == Some("table"))
        {
            let visible = !style.has_attribute((STYLE, "parent-style-name"))
                && style
                    .children()
                    .filter(|n| n.has_tag_name((STYLE, "table-properties")))
                    .all(|n| matches!(n.attribute((TABLE, "display")), None | Some("true" | "1")));
            if style.has_tag_name((STYLE, "default-style")) {
                if !visible {
                    return Err(Error::Unrepresentable);
                }
            } else if style.has_tag_name((STYLE, "style")) {
                let name = style
                    .attribute((STYLE, "name"))
                    .ok_or(Error::InvalidPackage)?;
                if known.insert(name.to_owned(), visible).is_some() {
                    return Err(Error::Unrepresentable);
                }
            }
        }
    }
    Ok(())
}

fn independent(sheet: Node<'_, '_>) -> bool {
    sheet.descendants().filter(Node::is_element).all(|n| {
        let tag = n.tag_name();
        let simple = match tag.namespace() {
            Some(TABLE) => {
                n == sheet
                    || ROW_GROUPS.contains(&tag.name())
                    || COLUMN_GROUPS.contains(&tag.name())
                    || matches!(
                        tag.name(),
                        "table-column"
                            | "table-row"
                            | "table-cell"
                            | "covered-table-cell"
                            | "named-expressions"
                            | "named-expression"
                            | "named-range"
                    )
            }
            Some(TEXT) => matches!(tag.name(), "p" | "span" | "s" | "line-break" | "tab"),
            _ => false,
        };
        simple
            && (!n.has_attribute((TABLE, "formula")) || super::typed::formula(n).is_some())
            && n.attributes().all(|attr| {
                matches!(attr.namespace(), Some(TABLE | TEXT | OFFICE))
                    && !matches!(
                        attr.name(),
                        "id" | "content-validation-name" | "template-name"
                    )
                    && (attr.name() != "print-ranges"
                        || n == sheet && attr.namespace() == Some(TABLE))
            })
    })
}

pub(super) fn verify(
    body: Node<'_, '_>,
    (parts, charts): (&Parts, &BTreeSet<String>),
    sheets: &[Node<'_, '_>],
    unchanged: &BTreeSet<usize>,
) -> Result<BTreeSet<String>> {
    // The user may have lifted a protection that is understood.
    if crate::odf::guard::structure(body).0 == eoc_model::SheetProtection::Source
        || body.children().filter(Node::is_element).any(|n| {
            !n.has_tag_name((TABLE, "table"))
                && !n.has_tag_name((TABLE, "calculation-settings"))
                && !n.has_tag_name((TABLE, "named-expressions"))
                && !super::filters::simple_group(n)
        })
        || parts.names().any(|name| {
            name.ends_with(".xml")
                && !matches!(name, CONTENT | INDEX | STYLES | "meta.xml" | "settings.xml")
                && !charts
                    .iter()
                    .any(|folder| name.starts_with(folder.as_str()))
        })
    {
        return Err(Error::Unrepresentable);
    }
    let mut known = BTreeMap::new();
    let root = body.document().root_element();
    table_styles(root, &mut known)?;
    if parts.contains(STYLES) {
        let version = root
            .attribute((OFFICE, "version"))
            .ok_or(Error::InvalidPackage)?;
        let external = styles(parts, version)?;
        table_styles(external.root_element(), &mut known)?;
    }
    let mut names = BTreeSet::new();
    for (index, &sheet) in sheets.iter().enumerate() {
        let name = sheet
            .attribute((TABLE, "name"))
            .filter(|name| !name.is_empty())
            .ok_or(Error::Unrepresentable)?;
        if sheet
            .attribute((TABLE, "style-name"))
            .is_some_and(|name| !known.contains_key(name))
        {
            return Err(Error::Unrepresentable);
        }
        if !names.insert(name.to_uppercase())
            || (!unchanged.contains(&index)
                && (super::protected(sheet)? || sheet.has_attribute((TABLE, "protection-key"))))
            || !independent(sheet)
        {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(names)
}
