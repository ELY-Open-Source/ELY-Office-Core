//! Preserve the table's style binding and rewrite only direct cell properties that changed.
use super::{Conformance, Error, Result, Styles, Table, grid, one, xml};
use crate::word;
use crate::xml::Edits;
use eoc_model::{
    Alignment, BorderStyle, Cell, CellDirection, CellLayout, TableLayout, VerticalAlign,
};
use roxmltree::Node;

pub(in crate::word) fn update(
    node: Node<'_, '_>,
    before: &Table,
    after: &Table,
    class: Conformance,
) -> Result<String> {
    let mut edits = Edits::default();
    match patch(node, before, after, class, &mut edits) {
        Ok(()) => edits.apply_node(node),
        Err(Error::Unrepresentable) if !bound(node, class, before) => super::write(after, class),
        Err(error) => Err(error),
    }
}

fn bound(node: Node<'_, '_>, class: Conformance, before: &Table) -> bool {
    let w = class.word();
    if node.descendants().any(|n| {
        n.tag_name().namespace() == Some(w)
            && matches!(
                n.tag_name().name(),
                "tblStyle"
                    | "tblLook"
                    | "cnfStyle"
                    | "tblStyleRowBandSize"
                    | "tblStyleColBandSize"
                    | "rPr"
            )
            || n.attributes().any(|a| {
                a.name().starts_with("rsid")
                    || matches!(a.name(), "paraId" | "textId")
                    || a.namespace() == Some(w) && a.name().starts_with("theme")
            })
    }) {
        return true;
    }
    let mut budget = crate::MAX_EXPANDED_BYTES;
    !matches!(Styles::new(None,class).and_then(|s| s.read(node,&mut budget)), Ok(plain) if &plain==before)
}

fn patch(
    node: Node<'_, '_>,
    before: &Table,
    after: &Table,
    class: Conformance,
    edits: &mut Edits,
) -> Result<()> {
    let w = class.word();
    let blank = TableLayout::default();
    let old = before.document_layout().unwrap_or(&blank);
    let new = after.document_layout().unwrap_or(&blank);
    if before.rows() != after.rows()
        || before.columns() != after.columns()
        || old.widths != new.widths
        || old.fixed != new.fixed
        || old.header_rows != new.header_rows
        || old.rows != new.rows
    {
        return Err(Error::Unrepresentable);
    }
    let empty = Cell::default();
    let normal = CellLayout::default();
    for (r, row) in xml::children(node)
        .filter(|n| n.has_tag_name((w, "tr")))
        .enumerate()
    {
        let mut column = 0u32;
        for tc in xml::children(row).filter(|n| n.has_tag_name((w, "tc"))) {
            let at = (r as u32, column);
            let pr = one(tc, w, "tcPr")?;
            let span = grid::span(pr, w)?;
            column = column.checked_add(span).ok_or(Error::Limit)?;
            if pr.is_some_and(|pr| {
                xml::children(pr).any(|n| {
                    matches!(n.tag_name().name(), "vMerge" | "hMerge")
                        && n.attribute((w, "val")) != Some("restart")
                })
            }) {
                continue;
            }
            let first = before.cell(at.0, at.1).unwrap_or(&empty);
            let last = after.cell(at.0, at.1).unwrap_or(&empty);
            if first.column_span != last.column_span
                || first.row_span != last.row_span
                || last.style.is_some()
            {
                return Err(Error::Unrepresentable);
            }
            let a = old.cells.get(&at).unwrap_or(&normal);
            let b = new.cells.get(&at).unwrap_or(&normal);
            if first == last && a == b {
                continue;
            }
            if a != b && (first.row_span > 1 || first.column_span != span) {
                return Err(Error::Unrepresentable);
            }
            decoration(tc, w, a, b, edits)?;
            let mut source = first.text.split('\n');
            let mut target = last.text.split('\n');
            let mut nested = a.nested.iter().zip(&b.nested);
            if a.nested.len() != b.nested.len() {
                return Err(Error::Unrepresentable);
            }
            for block in xml::children(tc) {
                if block.has_tag_name((w, "tbl")) {
                    let ((i, old), (j, new)) = nested.next().ok_or(Error::Unrepresentable)?;
                    if i != j {
                        return Err(Error::Unrepresentable);
                    }
                    if old != new {
                        patch(block, old, new, class, edits)?;
                    }
                } else if block.has_tag_name((w, "p")) {
                    let from = source.next().ok_or(Error::Unrepresentable)?;
                    let to = target.next().ok_or(Error::Unrepresentable)?;
                    paragraph(block, w, a, b, (from, to), edits)?;
                }
            }
            if source.next().is_some() || target.next().is_some() || nested.next().is_some() {
                return Err(Error::Unrepresentable);
            }
        }
    }
    Ok(())
}

fn insert_first(parent: Node<'_, '_>, text: String, edits: &mut Edits) -> Result<()> {
    if let Some(first) = xml::children(parent).find(Node::is_element) {
        let at = first.range().start;
        edits.replace(at..at, text);
        Ok(())
    } else {
        edits.append(parent, text)
    }
}

type Change<'a> = (&'a str, Option<String>);

fn apply(
    parent: Node<'_, '_>,
    w: &str,
    key: &str,
    order: &[&str],
    changes: Vec<Change<'_>>,
    edits: &mut Edits,
) -> Result<()> {
    if changes.is_empty() {
        return Ok(());
    }
    let pr = one(parent, w, key)?;
    let mut tail = String::new();
    for (name, value) in changes {
        if let Some(pr) = pr {
            if let Some(old) = one(pr, w, name)? {
                edits.replace(old.range(), value.unwrap_or_default());
                continue;
            }
            if let Some(value) = value {
                let position = order
                    .iter()
                    .position(|&s| s == name)
                    .ok_or(Error::Unrepresentable)?;
                if let Some(next) =
                    xml::children(pr).find(|n| order[position + 1..].contains(&n.tag_name().name()))
                {
                    let at = next.range().start;
                    edits.replace(at..at, value);
                } else {
                    tail.push_str(&value);
                }
            }
        } else if let Some(value) = value {
            tail.push_str(&value);
        }
    }
    if !tail.is_empty() {
        if let Some(pr) = pr {
            edits.append(pr, tail)?;
        } else {
            insert_first(
                parent,
                format!(r#"<w:{key} xmlns:w="{w}">{tail}</w:{key}>"#),
                edits,
            )?;
        }
    }
    Ok(())
}

fn paragraph(
    block: Node<'_, '_>,
    w: &str,
    a: &CellLayout,
    b: &CellLayout,
    (from, to): (&str, &str),
    edits: &mut Edits,
) -> Result<()> {
    let mut changes = Vec::new();
    if (a.direction == CellDirection::RightToLeft) != (b.direction == CellDirection::RightToLeft) {
        let value = u8::from(b.direction == CellDirection::RightToLeft);
        changes.push((
            "bidi",
            Some(format!(r#"<w:bidi xmlns:w="{w}" w:val="{value}"/>"#)),
        ));
    }
    if a.horizontal != b.horizontal {
        let new = b.horizontal.map(|align| {
            let name = match align {
                Alignment::Start => "start",
                Alignment::End => "end",
                Alignment::Center => "center",
                Alignment::Justify => "both",
                Alignment::Distribute => "distribute",
            };
            format!(r#"<w:jc xmlns:w="{w}" w:val="{name}"/>"#)
        });
        changes.push(("jc", new));
    }
    let mut runs = xml::children(block)
        .filter(|n| n.has_tag_name((w, "r")))
        .peekable();
    if runs.peek().is_none() && (from != to || a.format != b.format) {
        if !from.is_empty() {
            return Err(Error::Unrepresentable);
        }
        let prefix = word::prefix(block, w)?;
        let properties = if a.format != b.format {
            word::properties::update_format(block, None, w, &a.format, &b.format)?
        } else {
            String::new()
        };
        let content = word::content(&prefix, to)?;
        let run = format!("<{prefix}r>{properties}{content}</{prefix}r>");
        if one(block, w, "pPr")?.is_none() {
            let xml: String = changes.into_iter().filter_map(|(_, s)| s).collect();
            let value = if xml.is_empty() {
                run
            } else {
                format!(r#"<w:pPr xmlns:w="{w}">{xml}</w:pPr>{run}"#)
            };
            return edits.append(block, value);
        }
        apply(block, w, "pPr", &["bidi", "jc", "cnfStyle"], changes, edits)?;
        return edits.append(block, run);
    }
    apply(block, w, "pPr", &["bidi", "jc", "cnfStyle"], changes, edits)?;
    if from != to {
        word::update(block, w, from, to, None, edits)?;
    }
    if a.format != b.format {
        for run in runs {
            let pr = one(run, w, "rPr")?;
            let raw = word::properties::update_format(run, pr, w, &a.format, &b.format)?;
            if let Some(pr) = pr {
                edits.replace(pr.range(), raw);
            } else {
                insert_first(run, raw, edits)?;
            }
        }
    }
    Ok(())
}

fn decoration(
    tc: Node<'_, '_>,
    w: &str,
    a: &CellLayout,
    b: &CellLayout,
    edits: &mut Edits,
) -> Result<()> {
    let mut changes = Vec::new();
    if a.borders != b.borders {
        let mut sides = Vec::new();
        let pr = one(tc, w, "tcPr")?;
        let borders = pr.map(|p| one(p, w, "tcBorders")).transpose()?.flatten();
        for (i, mut name) in [(0, "top"), (3, "start"), (2, "bottom"), (1, "end")] {
            if a.borders[i] == b.borders[i] {
                continue;
            }
            if let Some(node) = borders
                && matches!(i, 1 | 3)
            {
                let alias = if i == 1 { "right" } else { "left" };
                if one(node, w, alias)?.is_some() {
                    name = alias;
                }
            }
            let attr = if let Some(edge) = b.borders[i] {
                let style = match edge.style {
                    BorderStyle::Single => "single",
                    BorderStyle::Double => "double",
                    BorderStyle::Dotted => "dotted",
                    BorderStyle::Dashed => "dashed",
                };
                let width = edge.width_eighth_pt;
                if !(2..=96).contains(&width) {
                    return Err(Error::Unrepresentable);
                }
                let [r, g, b] = edge.color;
                format!(r#"w:val="{style}" w:sz="{width}" w:color="{r:02X}{g:02X}{b:02X}""#)
            } else {
                r#"w:val="nil""#.to_owned()
            };
            sides.push((name, Some(format!(r#"<w:{name} xmlns:w="{w}" {attr}/>"#))));
        }
        if let Some(node) = borders {
            let mut inner = Edits::default();
            apply(
                pr.ok_or(Error::Unrepresentable)?,
                w,
                "tcBorders",
                &["top", "start", "left", "bottom", "end", "right"],
                sides,
                &mut inner,
            )?;
            changes.push(("tcBorders", Some(inner.apply_node(node)?)));
        } else {
            let value: String = sides.into_iter().filter_map(|(_, v)| v).collect();
            changes.push((
                "tcBorders",
                Some(format!(
                    r#"<w:tcBorders xmlns:w="{w}">{value}</w:tcBorders>"#
                )),
            ));
        }
    }
    if a.fill != b.fill {
        let value = if let Some([r, g, b]) = b.fill {
            format!(r#"<w:shd xmlns:w="{w}" w:val="clear" w:fill="{r:02X}{g:02X}{b:02X}"/>"#)
        } else {
            format!(r#"<w:shd xmlns:w="{w}" w:val="nil"/>"#)
        };
        changes.push(("shd", Some(value)));
    }
    if a.direction != b.direction {
        let direction = match (w == Conformance::Transitional.word(), b.direction) {
            (true, CellDirection::TopToBottom) => Some("tbRl"),
            (true, CellDirection::BottomToTop) => Some("btLr"),
            (_, CellDirection::TopToBottom) => Some("rl"),
            (_, CellDirection::BottomToTop) => Some("lr"),
            _ => None,
        };
        changes.push((
            "textDirection",
            direction.map(|value| format!(r#"<w:textDirection xmlns:w="{w}" w:val="{value}"/>"#)),
        ));
    }
    if a.vertical != b.vertical {
        let value = match b.vertical {
            VerticalAlign::Top => "top",
            VerticalAlign::Center => "center",
            VerticalAlign::Bottom => "bottom",
        };
        changes.push((
            "vAlign",
            Some(format!(r#"<w:vAlign xmlns:w="{w}" w:val="{value}"/>"#)),
        ));
    }
    apply(
        tc,
        w,
        "tcPr",
        &[
            "cnfStyle",
            "tcW",
            "gridSpan",
            "hMerge",
            "vMerge",
            "tcBorders",
            "shd",
            "textDirection",
            "vAlign",
        ],
        changes,
        edits,
    )
}
