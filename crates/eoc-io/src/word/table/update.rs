//! Preserve the table's style binding and rewrite only direct cell properties that changed.
use super::{Conformance, Error, Result, Table, geometry, grid, one, rows, xml};
use crate::word::prefix;
use crate::xml::Edits;
use eoc_model::{BorderStyle, Cell, CellDirection, CellLayout, TableLayout, VerticalAlign};
use roxmltree::Node;

/// The cell whose blocks are needed.
pub(in crate::word) enum Content<'e, 'a, 'i> {
    /// Edits the blocks in the element of a cell that had the first address and has the second one.
    Kept(Node<'a, 'i>, [(u32, u32); 2], &'e mut Edits),
    /// Gives the markup of the blocks in a new cell.
    New((u32, u32)),
}

type Inner<'c, 'a, 'i> = &'c mut dyn FnMut(Content<'_, 'a, 'i>) -> Result<String>;

pub(in crate::word) fn update<'a, 'i>(
    node: Node<'a, 'i>,
    before: &Table,
    after: &Table,
    class: Conformance,
    inner: Inner<'_, 'a, 'i>,
) -> Result<String> {
    let mut edits = Edits::default();
    let plan = patch(node, before, after, class, inner, &mut edits)?;
    let text = edits.apply_node(node)?;
    if plan.iter().zip(0..).all(|(to, from)| *to == Some(from)) && before.rows() == after.rows() {
        return Ok(text);
    }
    Ok(rows::without_places(&text, &prefix(node, class.word())?))
}

/// Text properties that only a table style can give to the blocks of a cell.
pub(super) fn styled(cell: &CellLayout) -> bool {
    cell.horizontal.is_some()
        || cell.line.is_some()
        || cell.flow.is_some()
        || cell.format != Default::default()
        || cell.direction == CellDirection::RightToLeft
}

fn same_text_style(a: &CellLayout, b: &CellLayout) -> bool {
    a.horizontal == b.horizontal
        && a.line == b.line
        && a.flow == b.flow
        && a.format == b.format
        && (a.direction == CellDirection::RightToLeft)
            == (b.direction == CellDirection::RightToLeft)
}

/// Whether the table has markup that a table written anew could not keep.
pub(in crate::word) fn bound(node: Node<'_, '_>, class: Conformance) -> bool {
    let w = class.word();
    super::unknown(node, w).is_some()
        || node.descendants().any(|n| {
            n.tag_name().namespace() == Some(w)
                && matches!(
                    n.tag_name().name(),
                    "tblStyle"
                        | "tblLook"
                        | "cnfStyle"
                        | "tblStyleRowBandSize"
                        | "tblStyleColBandSize"
                        | "tblBorders"
                        | "sdt"
                )
                || n.tag_name().name() != "p"
                    && n.attributes().any(|a| {
                        a.name().starts_with("rsid") || matches!(a.name(), "paraId" | "textId")
                    })
        })
}

/// Whether rows, columns and merged cells are the ones of the source.
pub(in crate::word) fn same_grid(before: &Table, after: &Table) -> bool {
    let header = |table: &Table| table.document_layout().map_or(0, |l| l.header_rows);
    let rows = |table: &Table| {
        table
            .document_layout()
            .map(|l| l.rows.clone())
            .unwrap_or_default()
    };
    let spans = |table: &Table| -> Vec<_> {
        let merged = table.merged_cells();
        merged
            .map(|(at, cell)| (at, cell.row_span, cell.column_span))
            .collect()
    };
    (before.rows(), before.columns()) == (after.rows(), after.columns())
        && header(before) == header(after)
        && rows(before) == rows(after)
        && spans(before) == spans(after)
}

fn patch<'a, 'i>(
    node: Node<'a, 'i>,
    before: &Table,
    after: &Table,
    class: Conformance,
    inner: Inner<'_, 'a, 'i>,
    edits: &mut Edits,
) -> Result<rows::Plan> {
    let w = class.word();
    let blank = TableLayout::default();
    let old = before.document_layout().unwrap_or(&blank);
    let new = after.document_layout().unwrap_or(&blank);
    let found = rows::plan(before, after);
    let plan = if same_grid(before, after) {
        // As many rows went as came when a row stands in another place.
        let stay: rows::Plan = (0..before.rows()).map(Some).collect();
        let moved = |plan: &rows::Plan| {
            let mut pairs = plan.iter().zip(&stay);
            pairs.any(|(to, from)| to.is_some() && to != from)
        };
        found.filter(moved).unwrap_or(stay)
    } else {
        found.ok_or(Error::Unrepresentable)?
    };
    let lead = grid::lead(node, w)?;
    if lead > 0 && old.widths != new.widths {
        return Err(Error::Unrepresentable);
    }
    table_properties(node, w, before.columns(), old, new, edits)?;
    let empty = Cell::default();
    let normal = CellLayout::default();
    let mut vertical = std::collections::BTreeMap::new();
    for (r, row) in super::rows(node, w).enumerate() {
        let Some(to) = *plan.get(r).ok_or(Error::Unrepresentable)? else {
            continue;
        };
        for (tc, place) in grid::extents(row, w, lead)? {
            let (at, to) = ((r as u32, place.start), (to, place.start));
            let pr = one(tc, w, "tcPr")?;
            let span = place.end - place.start;
            if pr.is_some_and(|pr| {
                xml::children(pr).any(|n| {
                    matches!(n.tag_name().name(), "vMerge" | "hMerge")
                        && n.attribute((w, "val")) != Some("restart")
                })
            }) {
                if let Some(&(end, a, b)) = vertical.get(&at.1)
                    && at.0 < end
                {
                    decoration(tc, w, a, b, edits)?;
                }
                continue;
            }
            let first = before.cell(at.0, at.1).unwrap_or(&empty);
            let last = after.cell(to.0, to.1).unwrap_or(&empty);
            let a = old.cells.get(&at).unwrap_or(&normal);
            let b = new.cells.get(&to).unwrap_or(&normal);
            if last.style.is_some() || !last.text.is_empty() || !same_text_style(a, b) {
                return Err(Error::Unrepresentable);
            }
            inner(Content::Kept(tc, [at, to], edits))?;
            let mut moved = a.clone();
            moved.story.clone_from(&b.story);
            if &moved == b {
                continue;
            }
            if first.column_span != span {
                return Err(Error::Unrepresentable);
            }
            if first.row_span > 1 {
                let mut adjusted = moved;
                adjusted.preferred_width = b.preferred_width;
                adjusted.margins = b.margins;
                if &adjusted != b {
                    return Err(Error::Unrepresentable);
                }
                vertical.insert(at.1, (at.0 + first.row_span, a, b));
            }
            decoration(tc, w, a, b, edits)?;
        }
    }
    let blocks = &mut |at| inner(Content::New(at));
    rows::change(node, after, &plan, (w, lead), blocks, edits)?;
    Ok(plan)
}

pub(super) fn insert_first(parent: Node<'_, '_>, text: String, edits: &mut Edits) -> Result<()> {
    if let Some(first) = xml::children(parent).find(Node::is_element) {
        let at = first.range().start;
        edits.replace(at..at, text);
        Ok(())
    } else {
        edits.append(parent, text)
    }
}

type Change<'a> = (&'a str, Option<String>);

fn table_properties(
    node: Node<'_, '_>,
    w: &'static str,
    columns: u32,
    old: &TableLayout,
    new: &TableLayout,
    edits: &mut Edits,
) -> Result<()> {
    let pr = one(node, w, "tblPr")?;
    let mut changes = Vec::new();
    let position = |mut value: eoc_model::FloatingTable| {
        value.allow_overlap = true;
        value
    };
    if old.floating.map(position) != new.floating.map(position) {
        changes.push((
            "tblpPr",
            new.floating
                .map(|floating| geometry::render_position(w, floating))
                .transpose()?,
        ));
    }
    if old.floating.map(|p| p.allow_overlap) != new.floating.map(|p| p.allow_overlap) {
        let specified = pr
            .map(|n| one(n, w, "tblOverlap"))
            .transpose()?
            .flatten()
            .is_some();
        if specified || new.floating.is_some_and(|p| !p.allow_overlap) {
            changes.push((
                "tblOverlap",
                new.floating
                    .map(|p| geometry::render_overlap(w, p.allow_overlap)),
            ));
        }
    }
    if old.right_to_left != new.right_to_left {
        let value = format!(r#"<w:bidiVisual xmlns:w="{w}"/>"#);
        changes.push(("bidiVisual", new.right_to_left.then_some(value)));
    }
    if old.preferred_width != new.preferred_width {
        changes.push((
            "tblW",
            new.preferred_width
                .map(|n| geometry::render_width(w, "tblW", n)),
        ));
    }
    if old.lines != new.lines {
        return Err(Error::Unrepresentable);
    }
    if old.alignment != new.alignment {
        // The alignment of a row would win over the one that is written here.
        let rows = super::rows(node, w).map(|row| one(row, w, "trPr"));
        for row in rows {
            if row?
                .map(|pr| one(pr, w, "jc"))
                .transpose()?
                .flatten()
                .is_some()
            {
                return Err(Error::Unrepresentable);
            }
        }
        let value = new.alignment.map(|a| geometry::render_alignment(w, a));
        changes.push(("jc", value.transpose()?));
    }
    if old.indent != new.indent {
        changes.push(("tblInd", new.indent.map(|n| geometry::render_indent(w, n))));
    }
    if old.fixed != new.fixed {
        let kind = if new.fixed { "fixed" } else { "autofit" };
        changes.push((
            "tblLayout",
            Some(format!(r#"<w:tblLayout xmlns:w="{w}" w:type="{kind}"/>"#)),
        ));
    }
    if old.margins != new.margins {
        changes.push((
            "tblCellMar",
            margin_change(pr, w, "tblCellMar", old.margins, new.margins)?,
        ));
    }
    apply(
        node,
        w,
        "tblPr",
        &[
            "tblStyle",
            "tblpPr",
            "tblOverlap",
            "bidiVisual",
            "tblStyleRowBandSize",
            "tblStyleColBandSize",
            "tblW",
            "jc",
            "tblCellSpacing",
            "tblInd",
            "tblBorders",
            "shd",
            "tblLayout",
            "tblCellMar",
            "tblLook",
        ],
        changes,
        edits,
    )?;
    if old.widths != new.widths {
        if let Some(grid) = one(node, w, "tblGrid")? {
            let cols = || xml::children(grid).filter(Node::is_element);
            if cols().count() == columns as usize {
                for (i, col) in cols().enumerate() {
                    let old = old.widths.get(i).copied().unwrap_or_default();
                    let new = new.widths.get(i).copied().unwrap_or_default();
                    if old != new {
                        let attr = if new == 0 {
                            String::new()
                        } else {
                            format!(r#" w:w="{new}""#)
                        };
                        edits.replace(col.range(), format!(r#"<w:gridCol xmlns:w="{w}"{attr}/>"#));
                    }
                }
            } else {
                edits.replace(grid.range(), grid::render(&new.widths, columns, w)?);
            }
        } else {
            let first = xml::children(node)
                .find(|n| n.has_tag_name((w, "tr")) || n.has_tag_name((w, "sdt")))
                .ok_or(Error::InvalidPackage)?;
            let at = first.range().start;
            edits.replace(at..at, grid::render(&new.widths, columns, w)?);
        }
    }
    Ok(())
}

fn margin_change(
    pr: Option<Node<'_, '_>>,
    w: &str,
    key: &str,
    a: geometry::Margins,
    b: geometry::Margins,
) -> Result<Option<String>> {
    let mut changed = [None; 4];
    let mut sides = Vec::new();
    let node = pr.map(|n| one(n, w, key)).transpose()?.flatten();
    for (index, mut name) in geometry::SIDES {
        if a[index] == b[index] {
            continue;
        }
        if let Some(node) = node
            && matches!(index, 1 | 3)
        {
            let legacy = if index == 1 { "right" } else { "left" };
            if one(node, w, legacy)?.is_some() {
                name = legacy;
            }
        }
        changed[index] = b[index];
        let value =
            b[index].map(|n| geometry::render_width(w, name, eoc_model::PreferredWidth::Twips(n)));
        sides.push((name, value));
    }
    if let (Some(pr), Some(node)) = (pr, node) {
        let mut inner = Edits::default();
        apply(
            pr,
            w,
            key,
            &["top", "start", "left", "bottom", "end", "right"],
            sides,
            &mut inner,
        )?;
        return Ok(Some(inner.apply_node(node)?));
    }
    Ok(geometry::render_margins(w, key, changed))
}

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

fn decoration(
    tc: Node<'_, '_>,
    w: &str,
    a: &CellLayout,
    b: &CellLayout,
    edits: &mut Edits,
) -> Result<()> {
    let mut changes = Vec::new();
    if a.preferred_width != b.preferred_width {
        changes.push((
            "tcW",
            b.preferred_width
                .map(|n| geometry::render_width(w, "tcW", n)),
        ));
    }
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
    if a.margins != b.margins {
        changes.push((
            "tcMar",
            margin_change(one(tc, w, "tcPr")?, w, "tcMar", a.margins, b.margins)?,
        ));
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
            "tcMar",
            "textDirection",
            "vAlign",
        ],
        changes,
        edits,
    )
}
