use eoc_model::{
    Alignment, BorderStyle, Cell, CellBorder, CellDirection, CellLayout, RowLayout, Theme,
    VerticalAlign,
};
use roxmltree::Node;

use super::{
    geometry, look,
    styles::{Decoration, Rules},
};
use crate::word::sections::{measure, on, one};
use crate::{Conformance, Error, Result, xml};

const BORDERS: [&str; 6] = ["nil", "none", "single", "dotted", "dashed", "double"];

/// Whether this option is read with the meaning it has in Word.
fn honoured(node: Node<'_, '_>, w: &'static str) -> bool {
    if node.tag_name().namespace() != Some(w) {
        return false;
    }
    let is = |known: &[&str]| {
        node.attribute((w, "val"))
            .is_none_or(|v| known.contains(&v))
    };
    let parent = node.parent_element().map_or("", |n| n.tag_name().name());
    match node.tag_name().name() {
        "tblPr"
        | "trPr"
        | "tcPr"
        | "tblBorders"
        | "tcBorders"
        | "tblCellMar"
        | "tcMar"
        | "tblW"
        | "tcW"
        | "tblLook"
        | "tblLayout"
        | "tblStyleRowBandSize"
        | "tblStyleColBandSize"
        | "tblpPr"
        | "tblOverlap"
        | "bidiVisual"
        | "gridSpan"
        | "vMerge"
        | "hMerge"
        | "trHeight"
        | "cantSplit"
        | "tblHeader"
        | "gridBefore"
        | "gridAfter"
        | "wBefore"
        | "wAfter"
        | "tblStyle"
        | "cnfStyle" => true,
        "top" | "bottom" | "start" | "end" | "left" | "right"
            if matches!(parent, "tblCellMar" | "tcMar") =>
        {
            true
        }
        "top" | "bottom" | "start" | "end" | "left" | "right" | "insideH" | "insideV" => {
            let inside = node.tag_name().name().starts_with("inside");
            let off = |name| {
                matches!(
                    node.attribute((w, name)),
                    None | Some("0" | "false" | "off")
                )
            };
            is(&BORDERS)
                && off("space")
                && off("shadow")
                && off("frame")
                && !(inside && parent == "tcBorders")
        }
        "shd" => is(&["clear", "solid", "nil"]),
        "jc" if parent == "tblPr" => is(&["left", "center", "right", "start", "end"]),
        // Older documents align each row on its own. We read one alignment for the whole table.
        "jc" if parent == "trPr" => {
            is(&["left", "center", "right", "start", "end"]) && rows_agree(node, w)
        }
        // A changed row is listed with the ends of its cells, which Word marks as well.
        "ins" | "del" if parent == "trPr" => crate::word::review::ends_marked(node, w),
        "tblInd" => geometry::indent_type(node, w),
        "vAlign" => is(&["top", "center", "bottom"]),
        "textDirection" => is(&["tb", "rl", "lr", "lrTb", "tbRl", "btLr"]),
        _ => false,
    }
}

fn rows_agree(node: Node<'_, '_>, w: &'static str) -> bool {
    let own = node.attribute((w, "val"));
    let Some(table) = node.ancestors().find(|n| n.has_tag_name((w, "tbl"))) else {
        return false;
    };
    super::rows(table, w).all(|row| {
        let pr = xml::children(row).find(|n| n.has_tag_name((w, "trPr")));
        let jc = pr.and_then(|pr| xml::children(pr).find(|n| n.has_tag_name((w, "jc"))));
        jc.is_some_and(|jc| jc.attribute((w, "val")) == own)
    })
}

/// The first property element of a table that changes its look in a way we do not show.
pub(in crate::word) fn unknown<'a, 'i>(
    table: Node<'a, 'i>,
    w: &'static str,
) -> Option<Node<'a, 'i>> {
    let properties = |node: Node<'a, 'i>, names: &'static [&'static str]| {
        xml::children(node).filter(move |n| {
            names.contains(&n.tag_name().name()) && n.tag_name().namespace().is_some()
        })
    };
    let rows = || super::rows(table, w);
    let cells = rows().flat_map(|row| super::cells(row, w));
    properties(table, &["tblPr"])
        .chain(rows().flat_map(|row| properties(row, &["trPr", "tblPrEx"])))
        .chain(cells.flat_map(|cell| properties(cell, &["tcPr"])))
        .flat_map(|pr| {
            pr.descendants()
                .filter(|n| n.is_element() && xml::selected(*n))
        })
        .find(|n| !honoured(*n, w))
}

fn value<'a>(parent: Node<'a, '_>, w: &str, name: &str) -> Result<Option<&'a str>> {
    one(parent, w, name)?
        .map(|n| n.attribute((w, "val")).ok_or(Error::InvalidPackage))
        .transpose()
}

pub(super) fn flag(parent: Node<'_, '_>, w: &str, name: &str) -> Result<bool> {
    match one(parent, w, name)? {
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
    let (mut layout, mut header) = inherited;
    layout.gaps = [
        geometry::width(pr, w, "wBefore")?,
        geometry::width(pr, w, "wAfter")?,
    ];
    if one(pr, w, "cantSplit")?.is_some() {
        layout.keep_together = flag(pr, w, "cantSplit")?;
    }
    if one(pr, w, "tblHeader")?.is_some() {
        header = flag(pr, w, "tblHeader")?;
    }
    if let Some(height) = one(pr, w, "trHeight")? {
        // Word itself leaves the rule out for a minimum, against ECMA-376-1 §17.4.81.
        let n = measure(height.attribute((w, "val")), 0u32)?;
        match height.attribute((w, "hRule")).unwrap_or("atLeast") {
            "auto" => {}
            "exact" | "atLeast" if n == 0 => {}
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
    // ECMA-376-1 §17.18.38: automatic ink contrasts with the paper.
    if raw == "auto" {
        return Ok([0; 3]);
    }
    if raw.len() != 6 || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::InvalidPackage);
    }
    let value = u32::from_str_radix(raw, 16).map_err(|_| Error::InvalidPackage)?;
    let [_, r, g, b] = value.to_be_bytes();
    Ok([r, g, b])
}

/// The colour of the theme that this attribute names, if the document has it.
pub(in crate::word) fn themed(
    node: Node<'_, '_>,
    w: &str,
    name: &str,
    theme: Option<&Theme>,
) -> Option<[u8; 3]> {
    let slot = crate::word::theme::color(node.attribute((w, name))?)?;
    theme?.colors.get(&slot).copied()
}

pub(in crate::word) fn theme_rgb(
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
    if let Some(rgb) = themed(node, w, slot, theme) {
        return crate::word::theme::colors::word_color(
            rgb,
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
    let Some(node) = one(pr, w, "shd")? else {
        return Ok(inherited);
    };
    let fill = || -> Result<Option<[u8; 3]>> {
        let themed = themed(node, w, "themeFill", theme).is_some();
        match node.attribute((w, "fill")) {
            Some("auto") | None if !themed => Ok(None),
            _ => Ok(Some(theme_rgb(node, w, "fill", theme)?)),
        }
    };
    match node.attribute((w, "val")) {
        Some("clear") => fill(),
        Some("solid") => Ok(Some(theme_rgb(node, w, "color", theme)?)),
        Some("nil") => Ok(None),
        Some(pattern) => {
            let Some(share) = pattern
                .strip_prefix("pct")
                .and_then(|n| n.parse::<u32>().ok())
            else {
                return fill();
            };
            let (ink, paper) = (
                theme_rgb(node, w, "color", theme)?,
                fill()?.unwrap_or([255; 3]),
            );
            let share = share.min(100);
            Ok(Some(std::array::from_fn(|i| {
                ((u32::from(ink[i]) * share + u32::from(paper[i]) * (100 - share) + 50) / 100) as u8
            })))
        }
        None => Err(Error::InvalidPackage),
    }
}

fn border(node: Node<'_, '_>, w: &str, theme: Option<&Theme>) -> Result<Option<CellBorder>> {
    let style = match node.attribute((w, "val")) {
        Some("nil" | "none") => return Ok(None),
        Some("dotted") => BorderStyle::Dotted,
        Some("dashed") => BorderStyle::Dashed,
        Some("double") => BorderStyle::Double,
        // Other kinds are drawn as a plain line of their width and reported.
        Some(_) => BorderStyle::Single,
        None => return Err(Error::InvalidPackage),
    };
    let width = node.attribute((w, "sz")).unwrap_or("4").trim_ascii();
    let width = width.parse::<u16>().map_err(|_| Error::InvalidPackage)?;
    Ok(Some(CellBorder {
        // ECMA-376-1 §17.3.4: Word draws widths between a quarter of a point and twelve points.
        width_eighth_pt: width.clamp(2, 96),
        style,
        color: theme_rgb(node, w, "color", theme)?,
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
            _ => continue,
        };
        if std::mem::replace(&mut seen[index], true) {
            return Err(Error::InvalidPackage);
        }
        if let Some(target) = out.get_mut(index) {
            *target = Some(border(edge, w, theme)?);
        }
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
    let Some(node) = one(pr, w, key)? else {
        return Ok(Merge::Separate);
    };
    match node.attribute((w, "val")) {
        Some("restart") => Ok(Merge::Restart),
        None | Some("continue") => Ok(Merge::Continue),
        _ => Err(Error::InvalidPackage),
    }
}

/// Vertical and horizontal merge state of a cell.
pub(super) fn merges(pr: Option<Node<'_, '_>>, w: &str) -> Result<(Merge, Merge)> {
    let Some(pr) = pr else {
        return Ok(Default::default());
    };
    Ok((merge(pr, w, "vMerge")?, merge(pr, w, "hMerge")?))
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
            (width, _) => width,
        };
        self.cell.column_span = self
            .cell
            .column_span
            .checked_add(next.cell.column_span)
            .ok_or(Error::Limit)?;
        next.absorb(&mut self.style, 1);
        Ok(())
    }

    /// A covered cell only closes the outer edge. Word shows the first cell for everything else.
    pub fn absorb(self, head: &mut CellLayout, edge: usize) {
        head.borders[edge] = self.style.borders[edge];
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
            if let Some(layout) = one(pr, w, "tblLayout")? {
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

    /// Lines of the table itself at the top, the bottom and between rows.
    pub fn lines(&self) -> [Option<CellBorder>; 3] {
        let style = self.rules.lines();
        [0, 2, 4].map(|side| self.direct.borders[side].or(style[side]).flatten())
    }

    pub fn cell(
        &self,
        node: Node<'_, '_>,
        class: Conformance,
        row: u32,
        place: look::Extent,
        (row_mask, row_vertical, row_margins): (u16, VerticalAlign, geometry::Margins),
        theme: Option<&Theme>,
    ) -> Result<Piece> {
        let w = class.word();
        let pr = one(node, w, "tcPr")?;
        let (column, span) = (place.start, place.end - place.start);
        let mask = self.rules.look.cell(row_mask, place, look::mask(pr, w)?);
        let mut style = self.rules.cell(mask, row, place);
        style.vertical = row_vertical;
        style.margins = row_margins;
        self.direct
            .apply(&mut style, self.rules.look.edges(0, row, place));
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
        result.style.preferred_width = geometry::width(pr, w, "tcW")?;
        geometry::margins(pr, class, "tcMar", &mut result.style.margins)?;
        (result.vertical, result.horizontal) = merges(Some(pr), w)?;
        let style = &mut result.style;
        let mut direct = Decoration::default();
        direct.read(pr, class, "tcBorders", theme)?;
        direct.apply(style, [0, 1, 2, 3]);
        style.vertical = vertical(pr, w)?.unwrap_or(style.vertical);
        // ECMA-376-4 §14.11.7 defines aliases for the Strict direction vocabulary.
        style.direction = match value(pr, w, "textDirection")? {
            Some("rl") => CellDirection::TopToBottom,
            Some("lr") => CellDirection::BottomToTop,
            Some("tbRl") if class == Conformance::Transitional => CellDirection::TopToBottom,
            Some("btLr") if class == Conformance::Transitional => CellDirection::BottomToTop,
            _ => CellDirection::LeftToRight,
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
        Some(_) => None,
    })
}

pub(super) fn table_alignment(pr: Node<'_, '_>, class: Conformance) -> Result<Option<Alignment>> {
    let raw = value(pr, class.word(), "jc")?;
    Ok(raw.and_then(|raw| geometry::table_alignment(raw, class)))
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
        Some(_) => None,
    };
    Ok(alignment)
}
