use eoc_model::{
    Alignment, BorderStyle, Cell, CellBorder, CellDirection, CellLayout, RowLayout, Theme,
    VerticalAlign,
};
use roxmltree::Node;

use super::{
    geometry, grid, look,
    styles::{self, Decoration, Rules, Text},
};
use crate::word::sections::{measure, on, one};
use crate::word::{self, whitespace};
use crate::{Conformance, Error, Result, xml};

fn metadata(node: Node<'_, '_>, w: &str) -> bool {
    const W14: &str = "http://schemas.microsoft.com/office/word/2010/wordml";
    node.attributes().all(|a| {
        let allowed = match (node.tag_name().name(), a.namespace()) {
            ("p", Some(W14)) => matches!(a.name(), "paraId" | "textId"),
            ("p", Some(ns)) if ns == w => matches!(
                a.name(),
                "rsidR" | "rsidRPr" | "rsidDel" | "rsidP" | "rsidRDefault"
            ),
            ("tr", Some(ns)) if ns == w => {
                matches!(a.name(), "rsidR" | "rsidRPr" | "rsidDel" | "rsidTr")
            }
            ("r", Some(ns)) if ns == w => matches!(a.name(), "rsidR" | "rsidRPr" | "rsidDel"),
            _ => false,
        };
        allowed && a.value().len() == 8 && a.value().bytes().all(|c| c.is_ascii_hexdigit())
    })
}

pub(super) fn container(node: Node<'_, '_>, w: &str, keys: &[&str]) -> Result<()> {
    if !metadata(node, w)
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

pub(super) fn row(
    node: Node<'_, '_>,
    w: &str,
    inherited: (RowLayout, bool),
) -> Result<(RowLayout, bool)> {
    let Some(pr) = one(node, w, "trPr")? else {
        return Ok(inherited);
    };
    container(pr, w, &["cnfStyle", "tblHeader", "trHeight", "cantSplit"])?;
    let (mut layout, mut header) = inherited;
    if one(pr, w, "cantSplit")?.is_some() {
        layout.keep_together = flag(pr, w, "cantSplit")?;
    }
    if one(pr, w, "tblHeader")?.is_some() {
        header = flag(pr, w, "tblHeader")?;
    }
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
    Ok((layout, header))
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

pub(super) fn theme_rgb(
    node: Node<'_, '_>,
    w: &str,
    key: &str,
    theme: Option<&Theme>,
) -> Result<[u8; 3]> {
    let (slot, tint, shade) = if key == "fill" {
        ("themeFill", "themeFillTint", "themeFillShade")
    } else {
        ("themeColor", "themeTint", "themeShade")
    };
    if let Some(slot) = node.attribute((w, slot))
        && let Some(ink) = crate::word::theme::color(slot)
        && let Some(rgb) = theme.and_then(|t| t.colors.get(&ink))
    {
        return crate::word::theme::colors::word_color(
            *rgb,
            node.attribute((w, tint)),
            node.attribute((w, shade)),
        );
    }
    color(node.attribute((w, key)).unwrap_or("auto"))
}

pub(super) fn shade(
    pr: Node<'_, '_>,
    w: &str,
    inherited: Option<[u8; 3]>,
    theme: Option<&Theme>,
) -> Result<Option<[u8; 3]>> {
    let Some(node) = leaf(
        pr,
        w,
        "shd",
        &[
            "val",
            "color",
            "fill",
            "themeFill",
            "themeFillTint",
            "themeFillShade",
            "themeColor",
            "themeShade",
            "themeTint",
        ],
    )?
    else {
        return Ok(inherited);
    };
    match node.attribute((w, "val")) {
        Some("clear") if node.has_attribute((w, "themeFill")) => {
            Ok(Some(theme_rgb(node, w, "fill", theme)?))
        }
        Some("clear") => match node.attribute((w, "fill")) {
            Some("auto") | None => Ok(None),
            Some(hex) => Ok(Some(color(hex)?)),
        },
        Some("solid") => Ok(Some(theme_rgb(node, w, "color", theme)?)),
        Some("nil") => Ok(None),
        Some(_) => Err(Error::Unsupported),
        None => Err(Error::InvalidPackage),
    }
}

fn border(node: Node<'_, '_>, w: &str, theme: Option<&Theme>) -> Result<Option<CellBorder>> {
    attributes(
        node,
        w,
        &[
            "val",
            "color",
            "sz",
            "space",
            "shadow",
            "frame",
            "themeColor",
            "themeTint",
            "themeShade",
        ],
    )?;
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
    let color = theme_rgb(node, w, "color", theme)?;
    Ok(Some(CellBorder {
        width_eighth_pt,
        style,
        color,
    }))
}

pub(super) fn borders(
    pr: Node<'_, '_>,
    class: Conformance,
    key: &str,
    out: &mut [Option<Option<CellBorder>>],
    theme: Option<&Theme>,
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
        *out.get_mut(index).ok_or(Error::Unsupported)? = Some(border(edge, w, theme)?);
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
    pub mask: u16,
    pub column: u32,
    pub cell: Cell,
    pub style: CellLayout,
    pub horizontal: Merge,
    pub vertical: Merge,
}

impl Piece {
    pub fn extend(&mut self, next: Piece) -> Result<()> {
        use eoc_model::PreferredWidth::*;
        if self.horizontal != Merge::Restart || self.vertical != next.vertical {
            return Err(Error::InvalidPackage);
        }
        self.style.preferred_width = match (self.style.preferred_width, next.style.preferred_width)
        {
            (None, None) => None,
            (Some(Twips(a)), Some(Twips(b))) => Some(Twips(a.checked_add(b).ok_or(Error::Limit)?)),
            (Some(Percent(a)), Some(Percent(b))) => {
                Some(Percent(a.checked_add(b).ok_or(Error::Limit)?))
            }
            (Some(MillionthsOfPercent(a)), Some(MillionthsOfPercent(b))) => {
                Some(MillionthsOfPercent(a.checked_add(b).ok_or(Error::Limit)?))
            }
            (Some(Auto), Some(Auto)) => Some(Auto),
            (Some(Nil), Some(Nil)) => Some(Nil),
            _ => return Err(Error::Unsupported),
        };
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
            || edge == 2
                && style.preferred_width.is_some()
                && style.preferred_width != head.preferred_width
            || style
                .margins
                .iter()
                .zip(head.margins)
                .any(|(side, other)| side.is_some() && *side != other)
            || style.fill.is_some() && style.fill != head.fill
            || style.horizontal.is_some() && style.horizontal != head.horizontal
            || style.line.is_some() && style.line != head.line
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

pub(super) struct Defaults {
    pub fixed: bool,
    pub rules: Rules,
    direct: Decoration,
}

impl Defaults {
    pub fn read(
        pr: Option<Node<'_, '_>>,
        class: Conformance,
        rules: Rules,
        theme: Option<&Theme>,
    ) -> Result<Self> {
        let w = class.word();
        let mut result = Self {
            rules,
            fixed: false,
            direct: Decoration::default(),
        };
        if let Some(pr) = pr {
            container(
                pr,
                w,
                &[
                    "tblStyle",
                    "tblpPr",
                    "tblOverlap",
                    "tblLook",
                    "tblStyleRowBandSize",
                    "tblStyleColBandSize",
                    "tblW",
                    "tblCellMar",
                    "tblLayout",
                    "tblBorders",
                    "shd",
                ],
            )?;
            if let Some(layout) = leaf(pr, w, "tblLayout", &["type"])? {
                result.fixed = match layout.attribute((w, "type")) {
                    Some("fixed") => true,
                    Some("autofit") | None => false,
                    _ => return Err(Error::InvalidPackage),
                };
            }
            result.direct.read(pr, class, "tblBorders", theme)?;
        }
        Ok(result)
    }

    pub fn cell(
        &self,
        node: Node<'_, '_>,
        class: Conformance,
        row: u32,
        column: u32,
        (row_mask, row_vertical, row_margins): (u16, VerticalAlign, geometry::Margins),
        theme: Option<&Theme>,
    ) -> Result<Piece> {
        let w = class.word();
        container(node, w, &["tcPr", "tbl", "p"])?;
        let pr = one(node, w, "tcPr")?;
        let span = grid::span(pr, w)?;
        let end = column.checked_add(span).ok_or(Error::Limit)?;
        let mask = self
            .rules
            .look
            .cell(row_mask, column, end, look::mask(pr, w)?);
        let mut style = self.rules.cell(mask, row, column, end);
        style.vertical = row_vertical;
        style.margins = row_margins;
        self.direct
            .apply(&mut style, self.rules.look.edges(0, row, column, end));
        let mut result = Piece {
            column,
            mask,
            cell: Cell {
                column_span: span,
                ..Cell::default()
            },
            style,
            ..Piece::default()
        };
        let Some(pr) = pr else { return Ok(result) };
        container(
            pr,
            w,
            &[
                "cnfStyle",
                "tcW",
                "tcMar",
                "gridSpan",
                "hMerge",
                "vMerge",
                "tcBorders",
                "shd",
                "textDirection",
                "vAlign",
            ],
        )?;
        result.style.preferred_width = geometry::width(pr, w, "tcW")?;
        geometry::margins(pr, class, "tcMar", &mut result.style.margins)?;
        result.horizontal = merge(pr, w, "hMerge")?;
        if result.horizontal != Merge::Separate && class == Conformance::Strict {
            return Err(Error::Unsupported);
        }
        result.vertical = merge(pr, w, "vMerge")?;
        let style = &mut result.style;
        let mut direct = Decoration::default();
        direct.read(pr, class, "tcBorders", theme)?;
        if direct.borders[4..].iter().flatten().any(Option::is_some) {
            return Err(Error::Unsupported);
        }
        direct.apply(style, [0, 1, 2, 3]);
        style.vertical = vertical(pr, w)?.unwrap_or(style.vertical);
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

pub(super) fn vertical(pr: Node<'_, '_>, w: &str) -> Result<Option<VerticalAlign>> {
    Ok(match value(pr, w, "vAlign")? {
        None => None,
        Some("top") => Some(VerticalAlign::Top),
        Some("center") => Some(VerticalAlign::Center),
        Some("bottom") => Some(VerticalAlign::Bottom),
        Some(_) => return Err(Error::Unsupported),
    })
}

pub(super) fn paragraph(
    node: Node<'_, '_>,
    class: Conformance,
    rules: &Rules,
    mask: u16,
    theme: Option<&Theme>,
    remaining: &mut usize,
) -> Result<Text> {
    let w = class.word();
    container(node, w, &["pPr", "r"])?;
    let pr = one(node, w, "pPr")?;
    let mask = rules.look.paragraph(mask, look::mask(pr, w)?);
    let mut text = rules.text(mask, remaining)?;
    if let Some(pr) = pr {
        container(pr, w, &["cnfStyle", "bidi", "spacing", "jc"])?;
        leaf(pr, w, "spacing", &["line", "lineRule"])?;
        text.paragraph(pr, class)?;
    }
    let mut current = None;
    for run in xml::children(node).filter(|n| n.has_tag_name((w, "r"))) {
        if !metadata(run, w)
            || !run
                .children()
                .all(|n| n.has_tag_name((w, "rPr")) || word::simple_content(n, w))
            || xml::children(run)
                .any(|child| child.has_tag_name((w, "br")) || child.has_tag_name((w, "cr")))
        {
            return Err(Error::Unsupported);
        }
        *remaining = remaining
            .checked_sub(word::properties::format_bytes(&text.format))
            .ok_or(Error::Limit)?;
        let mut format = text.format.clone();
        if let Some(pr) = one(run, w, "rPr")? {
            container(
                pr,
                w,
                &[
                    "rFonts",
                    "b",
                    "bCs",
                    "i",
                    "iCs",
                    "color",
                    "sz",
                    "szCs",
                    "spacing",
                    "w",
                    "position",
                    "kern",
                    "snapToGrid",
                    "vanish",
                    "highlight",
                    "shd",
                    "vertAlign",
                    "lang",
                ],
            )?;
            leaf(pr, w, "vanish", &["val"])?;
            leaf(pr, w, "lang", &["val"])?;
            for (primary, complex) in [("b", "bCs"), ("i", "iCs")] {
                if one(pr, w, complex)?.is_some()
                    && (one(pr, w, primary)?.is_none()
                        || flag(pr, w, primary)? != flag(pr, w, complex)?)
                {
                    return Err(Error::Unsupported);
                }
            }
            if let Some(size) = value(pr, w, "szCs")?
                && value(pr, w, "sz")? != Some(size)
            {
                return Err(Error::Unsupported);
            }
            format.overlay(&styles::run(pr, w, theme)?);
        }
        if current.as_ref().is_some_and(|old| old != &format) {
            return Err(Error::Unsupported);
        }
        current = Some(format);
    }
    if let Some(format) = current {
        text.format = format;
    }
    Ok(text)
}

pub(super) fn alignment(pr: Node<'_, '_>, class: Conformance) -> Result<Option<Alignment>> {
    let w = class.word();
    let alignment = match value(pr, w, "jc")? {
        None => None,
        Some("center") => Some(Alignment::Center),
        Some("start") => Some(Alignment::Start),
        Some("end") => Some(Alignment::End),
        Some("both") => Some(Alignment::Justify),
        Some("distribute") => Some(Alignment::Distribute),
        Some("left") if class == Conformance::Transitional => Some(Alignment::Start),
        Some("right") if class == Conformance::Transitional => Some(Alignment::End),
        Some(_) => return Err(Error::Unsupported),
    };
    Ok(alignment)
}
