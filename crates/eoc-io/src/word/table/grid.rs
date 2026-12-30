use roxmltree::Node;

use super::properties::{container, leaf};
use crate::word::sections::{measure, one};
use crate::{Error, MAX_EXPANDED_BYTES, Result, xml};

pub(super) fn span(pr: Option<Node<'_, '_>>, w: &str) -> Result<u32> {
    let Some(pr) = pr else { return Ok(1) };
    let Some(node) = leaf(pr, w, "gridSpan", &["val"])? else {
        return Ok(1);
    };
    let count: u32 = node
        .attribute((w, "val"))
        .ok_or(Error::InvalidPackage)?
        .trim_ascii()
        .parse()
        .map_err(|_| Error::InvalidPackage)?;
    if count == 0 {
        return Err(Error::InvalidPackage);
    }
    Ok(count)
}

pub(super) fn columns(first: Node<'_, '_>, w: &str) -> Result<u32> {
    let mut columns = 0u32;
    for tc in xml::children(first).filter(|n| n.has_tag_name((w, "tc"))) {
        let width = span(one(tc, w, "tcPr")?, w)?;
        columns = columns.checked_add(width).ok_or(Error::Limit)?;
    }
    if columns == 0 {
        return Err(Error::InvalidPackage);
    }
    if columns as usize > MAX_EXPANDED_BYTES / "<w:gridCol/>".len() {
        return Err(Error::Limit);
    }
    Ok(columns)
}

pub(super) fn read(
    node: Node<'_, '_>,
    w: &str,
    columns: u32,
    remaining: &mut usize,
) -> Result<Vec<u32>> {
    let Some(grid) = one(node, w, "tblGrid")? else {
        return Ok(Vec::new());
    };
    container(grid, w, &["gridCol"])?;
    let mut widths = Vec::new();
    for (i, column) in xml::children(grid).filter(Node::is_element).enumerate() {
        if i >= columns as usize {
            return Err(Error::Unsupported);
        }
        super::properties::attributes(column, w, &["w"])?;
        let value = measure(column.attribute((w, "w")), 0u32)?;
        if value != 0 {
            if widths.is_empty() {
                let count = columns as usize;
                *remaining = remaining
                    .checked_sub(count * size_of::<u32>())
                    .ok_or(Error::Limit)?;
                widths.try_reserve_exact(count).map_err(|_| Error::Limit)?;
                widths.resize(count, 0);
            }
            widths[i] = value;
        }
    }
    Ok(widths)
}

pub(super) fn render(widths: &[u32], columns: u32, w: &str) -> Result<String> {
    let mut result = format!(r#"<w:tblGrid xmlns:w="{w}">"#);
    for index in 0..columns {
        let width = widths.get(index as usize).copied().unwrap_or_default();
        if width == 0 {
            result.push_str("<w:gridCol/>");
        } else {
            result.push_str(&format!(r#"<w:gridCol w:w="{width}"/>"#));
        }
        if result.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
    }
    result.push_str("</w:tblGrid>");
    Ok(result)
}
