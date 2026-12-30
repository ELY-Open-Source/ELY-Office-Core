use eoc_model::{
    Alignment, BorderStyle, Cell, CellBorder, CellDirection, CellLayout, RowLayout, VerticalAlign,
};
use roxmltree::Node;

use super::grid;
use crate::word::sections::{measure, on, one};
use crate::word::{self, whitespace};
use crate::{Conformance, Error, Result, xml};

pub(super) fn container(node: Node<'_, '_>, w: &str, keys: &[&str]) -> Result<()> {
    if node.attributes().len() != 0
        || node.children().any(|n| {
            !whitespace(n)
                && (n.tag_name().namespace() != Some(w) || !keys.contains(&n.tag_name().name()))
        })
    {
        return Err(Error::Unsupported);
    }
    Ok(())
}

pub(super) fn attributes(node: Node<'_, '_>, w: &str, keys: &[&str]) -> Result<()> {
    if !node.children().all(whitespace)
        || node
            .attributes()
            .any(|a| a.namespace() != Some(w) || !keys.contains(&a.name()))
    {
        return Err(Error::Unsupported);
    }
    Ok(())
}

pub(super) fn leaf<'a, 'i>(
    parent: Node<'a, 'i>,
    w: &str,
    name: &str,
    keys: &[&str],
) -> Result<Option<Node<'a, 'i>>> {
    let value = one(parent, w, name)?;
    if let Some(node) = value {
        attributes(node, w, keys)?;
    }
    Ok(value)
}

fn value<'a>(parent: Node<'a, '_>, w: &str, name: &str) -> Result<Option<&'a str>> {
    leaf(parent, w, name, &["val"])?
        .map(|n| n.attribute((w, "val")).ok_or(Error::InvalidPackage))
        .transpose()
}

fn flag(parent: Node<'_, '_>, w: &str, name: &str) -> Result<bool> {
    match leaf(parent, w, name, &["val"])? {
        None => Ok(false),
        Some(node) => on(node.attribute((w, "val")), true),
    }
}

pub(super) fn row(node: Node<'_, '_>, w: &str) -> Result<(RowLayout, bool)> {
    let Some(pr) = one(node, w, "trPr")? else {
        return Ok((RowLayout::default(), false));
    };
    container(pr, w, &["tblHeader", "trHeight", "cantSplit"])?;
    let mut layout = RowLayout {
        keep_together: flag(pr, w, "cantSplit")?,
        ..RowLayout::default()
    };
    if let Some(height) = leaf(pr, w, "trHeight", &["hRule", "val"])? {
        let n = measure(height.attribute((w, "val")), 0u32)?;
        match height.attribute((w, "hRule")).unwrap_or("auto") {
            "auto" => {}
            "exact" | "atLeast" if n == 0 => return Err(Error::Unsupported),
            rule @ ("exact" | "atLeast") => {
                layout.height = Some(n);
                layout.exact = rule == "exact";
            }
            _ => return Err(Error::InvalidPackage),
        }
    }
    Ok((layout, flag(pr, w, "tblHeader")?))
}

fn color(raw: &str) -> Result<[u8; 3]> {
    if raw == "auto" {
        return Err(Error::Unsupported);
    }
    if raw.len() != 6 || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::InvalidPackage);
    }
    let value = u32::from_str_radix(raw, 16).map_err(|_| Error::InvalidPackage)?;
    let [_, r, g, b] = value.to_be_bytes();
    Ok([r, g, b])
}

fn shade(pr: Node<'_, '_>, w: &str, inherited: Option<[u8; 3]>) -> Result<Option<[u8; 3]>> {
    let Some(node) = leaf(pr, w, "shd", &["val", "color", "fill"])? else {
        return Ok(inherited);
    };
    match node.attribute((w, "val")) {
        Some("clear") => match node.attribute((w, "fill")) {
            Some("auto") | None => Ok(None),
            Some(hex) => Ok(Some(color(hex)?)),
        },
        Some("solid") => Ok(Some(color(node.attribute((w, "color")).unwrap_or("auto"))?)),
        Some("nil") => Ok(None),
        Some(_) => Err(Error::Unsupported),
        None => Err(Error::InvalidPackage),
    }
}

fn border(node: Node<'_, '_>, w: &str) -> Result<Option<CellBorder>> {
    attributes(node, w, &["val", "color", "sz", "space", "shadow", "frame"])?;
    let style = match node.attribute((w, "val")) {
        Some("nil" | "none") => return Ok(None),
        Some("single") => BorderStyle::Single,
        Some("dotted") => BorderStyle::Dotted,
        Some("dashed") => BorderStyle::Dashed,
        Some("double") => BorderStyle::Double,
        Some(_) => return Err(Error::Unsupported),
        None => return Err(Error::InvalidPackage),
    };
    if node.attribute((w, "space")).is_some_and(|s| s != "0")
        || on(node.attribute((w, "shadow")), false)?
        || on(node.attribute((w, "frame")), false)?
    {
        return Err(Error::Unsupported);
    }
    let width_eighth_pt = node
        .attribute((w, "sz"))
        .ok_or(Error::Unsupported)?
        .trim_ascii()
        .parse::<u16>()
        .map_err(|_| Error::InvalidPackage)?;
    if !(2..=96).contains(&width_eighth_pt) {
        return Err(Error::Unsupported);
    }
    let color = color(node.attribute((w, "color")).unwrap_or("auto"))?;
    Ok(Some(CellBorder {
        width_eighth_pt,
        style,
        color,
    }))
}

fn borders(
    pr: Node<'_, '_>,
    class: Conformance,
    key: &str,
    out: &mut [Option<CellBorder>],
) -> Result<()> {
    let w = class.word();
    let Some(node) = one(pr, w, key)? else {
        return Ok(());
    };
    container(
        node,
        w,
        &[
            "top", "right", "end", "bottom", "left", "start", "insideH", "insideV",
        ],
    )?;
    let mut seen = [false; 6];
    for edge in xml::children(node).filter(Node::is_element) {
        let index = match edge.tag_name().name() {
            "top" => 0,
            "end" => 1,
            "bottom" => 2,
            "start" => 3,
            "right" if class == Conformance::Transitional => 1,
            "left" if class == Conformance::Transitional => 3,
            "insideH" => 4,
            "insideV" => 5,
            _ => return Err(Error::Unsupported),
        };
        if std::mem::replace(&mut seen[index], true) {
            return Err(Error::InvalidPackage);
        }
        *out.get_mut(index).ok_or(Error::Unsupported)? = border(edge, w)?;
    }
    Ok(())
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Merge {
    #[default]
    Separate,
    Restart,
    Continue,
}

fn merge(pr: Node<'_, '_>, w: &str, key: &str) -> Result<Merge> {
    let Some(node) = leaf(pr, w, key, &["val"])? else {
        return Ok(Merge::Separate);
    };
    match node.attribute((w, "val")) {
        Some("restart") => Ok(Merge::Restart),
        None | Some("continue") => Ok(Merge::Continue),
        _ => Err(Error::InvalidPackage),
    }
}

#[derive(Default)]
pub(super) struct Piece {
    pub column: u32,
    pub cell: Cell,
    pub style: CellLayout,
    pub horizontal: Merge,
    pub vertical: Merge,
    pub width: Option<u32>,
}

impl Piece {
    pub fn extend(&mut self, next: Piece) -> Result<()> {
        if self.horizontal != Merge::Restart || self.vertical != next.vertical {
            return Err(Error::InvalidPackage);
        }
        self.cell.column_span = self
            .cell
            .column_span
            .checked_add(next.cell.column_span)
            .ok_or(Error::Limit)?;
        next.absorb(&mut self.style, 1)
    }

    pub fn absorb(self, head: &mut CellLayout, edge: usize) -> Result<()> {
        let style = &self.style;
        if !self.cell.text.is_empty()
            || !style.nested.is_empty()
            || style.fill.is_some() && style.fill != head.fill
            || style.horizontal.is_some() && style.horizontal != head.horizontal
            || style.vertical != VerticalAlign::Top && style.vertical != head.vertical
            || style.direction != CellDirection::LeftToRight && style.direction != head.direction
        {
            return Err(Error::Unsupported);
        }
        for (i, &side) in style.borders.iter().enumerate() {
            if side.is_some() && i % 2 != edge % 2 && side != head.borders[i] {
                return Err(Error::Unsupported);
            }
        }
        head.borders[edge] = style.borders[edge];
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Defaults {
    pub fixed: bool,
    rows: u32,
    columns: u32,
    fill: Option<[u8; 3]>,
    borders: [Option<CellBorder>; 6],
}

impl Defaults {
    pub fn read(
        pr: Option<Node<'_, '_>>,
        class: Conformance,
        rows: u32,
        columns: u32,
    ) -> Result<Self> {
        let w = class.word();
        let mut result = Self {
            rows,
            columns,
            ..Self::default()
        };
        if let Some(pr) = pr {
            container(pr, w, &["tblW", "tblLayout", "tblBorders", "shd"])?;
            if let Some(layout) = leaf(pr, w, "tblLayout", &["type"])? {
                result.fixed = match layout.attribute((w, "type")) {
                    Some("fixed") => true,
                    Some("autofit") | None => false,
                    _ => return Err(Error::InvalidPackage),
                };
            }
            result.fill = shade(pr, w, None)?;
            borders(pr, class, "tblBorders", &mut result.borders)?;
        }
        Ok(result)
    }

    pub fn cell(
        &self,
        node: Node<'_, '_>,
        class: Conformance,
        row: u32,
        column: u32,
    ) -> Result<Piece> {
        let w = class.word();
        container(node, w, &["tcPr", "tbl", "p"])?;
        let pr = one(node, w, "tcPr")?;
        let span = grid::span(pr, w)?;
        let end = column.checked_add(span).ok_or(Error::Limit)?;
        let mut result = Piece {
            column,
            cell: Cell {
                column_span: span,
                ..Cell::default()
            },
            style: CellLayout {
                fill: self.fill,
                borders: [
                    self.borders[if row == 0 { 0 } else { 4 }],
                    self.borders[if end == self.columns { 1 } else { 5 }],
                    self.borders[if row + 1 == self.rows { 2 } else { 4 }],
                    self.borders[if column == 0 { 3 } else { 5 }],
                ],
                ..CellLayout::default()
            },
            ..Piece::default()
        };
        let Some(pr) = pr else { return Ok(result) };
        container(
            pr,
            w,
            &[
                "tcW",
                "gridSpan",
                "hMerge",
                "vMerge",
                "tcBorders",
                "shd",
                "textDirection",
                "vAlign",
            ],
        )?;
        result.width = grid::width(pr, w, "tcW")?;
        result.horizontal = merge(pr, w, "hMerge")?;
        if result.horizontal != Merge::Separate && class == Conformance::Strict {
            return Err(Error::Unsupported);
        }
        result.vertical = merge(pr, w, "vMerge")?;
        let style = &mut result.style;
        style.fill = shade(pr, w, style.fill)?;
        borders(pr, class, "tcBorders", &mut style.borders)?;
        style.vertical = match value(pr, w, "vAlign")? {
            None | Some("top") => VerticalAlign::Top,
            Some("center") => VerticalAlign::Center,
            Some("bottom") => VerticalAlign::Bottom,
            Some(_) => return Err(Error::Unsupported),
        };
        // ECMA-376-4 §14.11.7 defines aliases for the Strict direction vocabulary.
        style.direction = match value(pr, w, "textDirection")? {
            None | Some("tb") => CellDirection::LeftToRight,
            Some("rl") => CellDirection::TopToBottom,
            Some("lr") => CellDirection::BottomToTop,
            Some("lrTb") if class == Conformance::Transitional => CellDirection::LeftToRight,
            Some("tbRl") if class == Conformance::Transitional => CellDirection::TopToBottom,
            Some("btLr") if class == Conformance::Transitional => CellDirection::BottomToTop,
            Some(_) => return Err(Error::Unsupported),
        };
        Ok(result)
    }
}

pub(super) fn paragraph(
    node: Node<'_, '_>,
    class: Conformance,
) -> Result<(Option<Alignment>, bool)> {
    let w = class.word();
    container(node, w, &["pPr", "r"])?;
    for run in xml::children(node).filter(|n| n.has_tag_name((w, "r"))) {
        if !word::simple_run(run, w)
            || xml::children(run)
                .any(|child| child.has_tag_name((w, "br")) || child.has_tag_name((w, "cr")))
        {
            return Err(Error::Unsupported);
        }
    }
    let Some(pr) = one(node, w, "pPr")? else {
        return Ok((None, false));
    };
    container(pr, w, &["bidi", "jc"])?;
    let alignment = match value(pr, w, "jc")? {
        None => None,
        Some("center") => Some(Alignment::Center),
        Some("start") => Some(Alignment::Start),
        Some("end") => Some(Alignment::End),
        Some("both") => Some(Alignment::Justify),
        Some("left") if class == Conformance::Transitional => Some(Alignment::Start),
        Some("right") if class == Conformance::Transitional => Some(Alignment::End),
        Some(_) => return Err(Error::Unsupported),
    };
    Ok((alignment, flag(pr, w, "bidi")?))
}
