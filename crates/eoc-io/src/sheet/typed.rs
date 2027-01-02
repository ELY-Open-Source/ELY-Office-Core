use eoc_model::{Cell, CellKind, CellValue, Table};
use roxmltree::Node;

use super::{area, child, children, reference, strings};
use crate::{
    Error, Result,
    xml::{self, Edits},
};

/// The text of a formula in the file, before it is escaped.
pub(super) fn stored_formula(source: &str) -> Result<String> {
    // A colon before the sheet mark belongs to a span of sheets.
    let span = source.find(':') < source.rfind('!') && source.contains(':');
    let mut stored = if span || source.contains(['(', '@', '#']) {
        eoc_table::formula::to_excel_formula(source).map_err(|_| Error::Unrepresentable)?
    } else {
        source.to_owned()
    };
    if !stored.starts_with('=') {
        return Err(Error::InvalidXml);
    }
    stored.remove(0);
    Ok(stored)
}

pub(super) fn formula_xml(source: &str) -> Result<String> {
    xml::escape(&stored_formula(source)?)
}

pub(super) fn read(
    node: Node<'_, '_>,
    text: &str,
    system: eoc_model::DateSystem,
) -> Result<CellValue> {
    if let Some(f) = child(node, "f")?
        && let Some(source) = f.text().filter(|s| !s.trim().is_empty())
    {
        return Ok(CellValue::Formula(format!("={source}")));
    }
    let value = match strings::kind(node) {
        "n" | "d" | "b" | "e" if text.is_empty() => CellValue::Blank,
        "n" => CellValue::Number(xml::finite_number(text)?),
        "d" => CellValue::Number(super::iso::date(text, system)?),
        "b" => CellValue::Boolean(match text.trim() {
            "0" | "false" => false,
            "1" | "true" => true,
            _ => return Err(Error::InvalidXml),
        }),
        "e" => CellValue::Error(text.to_owned()),
        "s" | "str" | "inlineStr" => CellValue::Text(text.to_owned()),
        _ => return Err(Error::Unsupported),
    };
    Ok(value)
}

pub(super) fn merges(sheet: Node<'_, '_>, table: &mut Table) -> Result<()> {
    let Some(list) = child(sheet, "mergeCells")? else {
        return Ok(());
    };
    let blanks = table
        .indexed_cells(CellKind::Blank)
        .collect::<std::collections::BTreeSet<_>>();
    for node in children(list, "mergeCell") {
        let (rows, cols) = area(node.attribute("ref").ok_or(Error::InvalidXml)?)?;
        let (r, c) = (rows.start, cols.start);
        let mut cell = table.cell(r, c).cloned().unwrap_or_default();
        if cell.row_span != 1 || cell.column_span != 1 {
            return Err(Error::InvalidXml);
        }
        for &(row, col) in blanks.range((r, c)..=(rows.end - 1, cols.end - 1)) {
            if (row, col) != (r, c)
                && cols.contains(&col)
                && table
                    .cell(row, col)
                    .is_some_and(|cell| cell.row_span == 1 && cell.column_span == 1)
            {
                table.remove(row, col);
            }
        }
        let value = table.value(r, c);
        cell.row_span = rows.end - r;
        cell.column_span = cols.end - c;
        table.set_typed(r, c, cell, value)?;
    }
    Ok(())
}

pub(super) fn update_merges(
    sheet: Node<'_, '_>,
    edits: &mut Edits,
    old: &Table,
    new: &Table,
    ns: &str,
) -> Result<()> {
    let ranges = |((row, column), cell): ((u32, u32), &Cell)| {
        ((row, column), cell.row_span, cell.column_span)
    };
    if old
        .merged_cells()
        .map(ranges)
        .eq(new.merged_cells().map(ranges))
    {
        return Ok(());
    }
    let list = child(sheet, "mergeCells")?;
    if let Some(node) = list
        && (node.parent() != Some(sheet)
            || node
                .attributes()
                .any(|a| a.name() != "count" || a.namespace().is_some())
            || node.children().any(|n| {
                if n.is_text() {
                    return !n.text().is_some_and(|s| s.trim().is_empty());
                }
                !n.has_tag_name((ns, "mergeCell"))
                    || n.has_children()
                    || n.attributes().len() != 1
                    || !n.has_attribute("ref")
            }))
    {
        return Err(Error::Unrepresentable);
    }
    let mut xml = String::new();
    let count = new.merged_cells().count();
    if count > 0 {
        xml.push_str(&format!(r#"<mergeCells xmlns="{ns}" count="{count}">"#));
        for ((row, column), cell) in new.merged_cells() {
            let a = reference(row, column);
            let b = reference(row + cell.row_span - 1, column + cell.column_span - 1);
            xml.push_str(&format!(r#"<mergeCell ref="{a}:{b}"/>"#));
            if xml.len() > crate::MAX_EXPANDED_BYTES {
                return Err(Error::Limit);
            }
        }
        xml.push_str("</mergeCells>");
    }
    if let Some(list) = list {
        edits.replace(list.range(), xml);
    } else {
        let anchor = sheet
            .children()
            .rfind(|n| {
                n.tag_name().namespace() == Some(ns)
                    && matches!(
                        n.tag_name().name(),
                        "sheetData"
                            | "sheetCalcPr"
                            | "sheetProtection"
                            | "protectedRanges"
                            | "scenarios"
                            | "autoFilter"
                            | "sortState"
                            | "dataConsolidate"
                            | "customSheetViews"
                    )
            })
            .ok_or(Error::Unrepresentable)?;
        let at = anchor.range().end;
        edits.replace(at..at, xml);
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Value<'a> {
    Blank,
    Text(&'a str),
    Number(std::borrow::Cow<'a, str>),
    Boolean(bool),
    Error(&'a str),
    Formula(&'a str),
    /// The runs of a string with more than one font.
    Rich(String),
}

impl<'a> Value<'a> {
    pub(super) fn at(table: &'a Table, r: u32, c: u32) -> Result<Self> {
        let text = table.cell(r, c).ok_or(Error::InvalidRange)?.text.as_str();
        Ok(match table.cell_kind(r, c) {
            CellKind::Blank => Self::Blank,
            CellKind::Text => Self::Text(text),
            CellKind::Number => {
                let CellValue::Number(n) = table.value(r, c) else {
                    return Err(Error::InvalidXml);
                };
                let same = || xml::finite_number(text).is_ok_and(|v| v.to_bits() == n.to_bits());
                if text.len() <= xml::LONGEST_NUMBER && same() {
                    Self::Number(text.into())
                } else {
                    Self::Number(xml::number(n).into())
                }
            }
            CellKind::Boolean => match table.value(r, c) {
                CellValue::Boolean(b) => Self::Boolean(b),
                _ => return Err(Error::InvalidXml),
            },
            CellKind::Error => Self::Error(text),
            CellKind::Formula => Self::Formula(table.formula(r, c).ok_or(Error::InvalidXml)?),
        })
    }

    pub(super) fn encode(&self, ns: &str) -> Result<(&'static str, String)> {
        Ok(match self {
            Self::Blank => ("n", String::new()),
            Self::Text(s) => (
                "inlineStr",
                format!(
                    r#"<is xmlns="{ns}"><t xml:space="preserve">{}</t></is>"#,
                    strings::encode(s)?
                ),
            ),
            Self::Rich(runs) => ("inlineStr", format!(r#"<is xmlns="{ns}">{runs}</is>"#)),
            Self::Number(s) => {
                xml::finite_number(s)?;
                ("n", format!(r#"<v xmlns="{ns}">{s}</v>"#))
            }
            Self::Boolean(b) => ("b", format!(r#"<v xmlns="{ns}">{}</v>"#, u8::from(*b))),
            Self::Error(s) => ("e", format!(r#"<v xmlns="{ns}">{}</v>"#, xml::escape(s)?)),
            Self::Formula(s) => {
                let text = formula_xml(s)?;
                let space = xml::space(&text);
                ("n", format!(r#"<f xmlns="{ns}"{space}>{text}</f>"#))
            }
        })
    }
}
