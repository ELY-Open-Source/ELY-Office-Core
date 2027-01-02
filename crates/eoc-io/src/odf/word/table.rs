//! ODF 1.2 Part 1 and 1.3/1.4 Part 3 §§9.1, 17.15–18 and 20.
mod read;
pub(in crate::odf::word) mod stories;
mod styles;
#[cfg(test)]
mod tests;
mod write;

use eoc_model::{Cell, Object, Table, TableLayout};
use roxmltree::Node;

use crate::odf::{OFFICE, STYLE, TABLE, TEXT, text};
use crate::sheet::{COLUMNS, ROWS};
use crate::{Error, MAX_EXPANDED_BYTES, Result};

pub(in crate::odf) use write::Writer;

const COL_REPEAT: &str = "number-columns-repeated";
const ROW_REPEAT: &str = "number-rows-repeated";
const COL_SPAN: &str = "number-columns-spanned";
const ROW_SPAN: &str = "number-rows-spanned";
const SIDES: [&str; 4] = ["border-top", "border-right", "border-bottom", "border-left"];
const PADDING: [&str; 4] = [
    "padding-top",
    "padding-right",
    "padding-bottom",
    "padding-left",
];
const MARGINS: [&str; 4] = ["margin-top", "margin-right", "margin-bottom", "margin-left"];
const LEVELS: usize = 16;

fn charge(remaining: &mut usize, size: usize, count: usize) -> Result<()> {
    let bytes = size.checked_mul(count).ok_or(Error::Limit)?;
    *remaining = remaining.checked_sub(bytes).ok_or(Error::Limit)?;
    Ok(())
}

fn grid(rows: u32, cols: u32, remaining: &mut usize) -> Result<()> {
    if rows > ROWS || cols > COLUMNS {
        return Err(Error::Limit);
    }
    let count = (rows as usize)
        .checked_mul(cols as usize)
        .ok_or(Error::Limit)?;
    charge(remaining, size_of::<TableLayout>(), 1)?;
    charge(remaining, size_of::<Cell>(), count)
}

fn version(root: Node<'_, '_>) -> Result<bool> {
    match root.attribute((OFFICE, "version")) {
        Some("1.2" | "1.3") => Ok(false),
        Some("1.4") => Ok(true),
        _ => Err(Error::Unsupported),
    }
}

/// Whether the author protects this table, one that holds it or any of their cells. Older files name
/// it `protect`.
pub(in crate::odf::word) fn protected(node: Node<'_, '_>) -> Result<bool> {
    let cell = |n: &Node<'_, '_>| n.has_tag_name((TABLE, "table-cell"));
    let around = node
        .ancestors()
        .filter(|n| n.has_tag_name((TABLE, "table")) || cell(n));
    for part in around.chain(node.descendants().filter(cell)) {
        for name in ["protected", "protect"] {
            match part.attribute((TABLE, name)) {
                Some("true" | "1") => return Ok(true),
                None | Some("false" | "0") => {}
                _ => return Err(Error::InvalidXml),
            }
        }
    }
    Ok(false)
}

/// Row, column and the script-specific fonts of one cell's text.
pub(in crate::odf) type CellFonts<'f> = ((u32, u32), text::WordFontRanges<'f>);

/// Reads a table on a slide.
pub(in crate::odf) fn read(
    node: Node<'_, '_>,
    styles: Option<Node<'_, '_>>,
    remaining: &mut usize,
) -> Result<Table> {
    let catalog = styles::Catalog::new(node.document().root_element(), styles)?.on_slides();
    Ok(decode(node, &catalog, None, remaining)?.0)
}

pub(in crate::odf) fn read_with_fonts<'f>(
    node: Node<'_, '_>,
    styles: Option<Node<'_, '_>>,
    fonts: Option<&text::Fonts<'f, '_>>,
    remaining: &mut usize,
) -> Result<(Table, Vec<CellFonts<'f>>)> {
    let root = node.document().root_element();
    let mut catalog = styles::Catalog::new(root, styles)?;
    // Only text documents ask for fonts, and only their models hold the protection of a table.
    catalog.guarded = fonts.is_some() && !super::guard::inner(node);
    decode(node, &catalog, fonts, remaining)
}

fn decode<'f>(
    node: Node<'_, '_>,
    catalog: &styles::Catalog<'_, '_>,
    fonts: Option<&text::Fonts<'f, '_>>,
    remaining: &mut usize,
) -> Result<(Table, Vec<CellFonts<'f>>)> {
    let mut budget = (*remaining).min(MAX_EXPANDED_BYTES);
    let available = budget;
    charge(&mut budget, size_of::<Object>(), 1)?;
    let result = read::decode(node, catalog, fonts, &mut budget, LEVELS)?;
    *remaining -= available - budget;
    Ok(result)
}
