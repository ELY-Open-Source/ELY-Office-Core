use crate::odf::read_rgb as rgb;
use std::collections::BTreeMap;

use eoc_model::{
    Alignment, BorderStyle, CellBorder, CellDirection, CellLayout, EMU_PER_PT, RowLayout,
    VerticalAlign,
};

use super::super::{
    flow::{self, twips},
    properties::alignment,
};
use super::*;
use crate::odf::{slides::scaled_emu, text::FO};

type Index<'a, 'i> = BTreeMap<(&'a str, &'a str), Option<Node<'a, 'i>>>;

pub(super) struct Catalog<'a, 'i> {
    automatic: Index<'a, 'i>,
    common: Index<'a, 'i>,
    modern: bool,
}

#[derive(Default)]
pub(super) struct Values {
    pub width: Option<u32>,
    pub align: Option<Alignment>,
    pub indent: Option<i32>,
    pub right_to_left: bool,
    pub optimal: Option<bool>,
    pub row: RowLayout,
    pub cell: CellLayout,
}

impl<'a, 'i> Catalog<'a, 'i> {
    pub(super) fn new(root: Node<'a, 'i>, styles: Option<Node<'a, 'i>>) -> Result<Self> {
        let mut result = Self {
            automatic: Index::new(),
            common: Index::new(),
            modern: version(root)?,
        };
        for (doc, container, records) in [
            (Some(root), "automatic-styles", &mut result.automatic),
            (styles, "styles", &mut result.common),
        ] {
            let Some(doc) = doc else {
                continue;
            };
            for node in doc
                .children()
                .filter(|n| n.has_tag_name((OFFICE, container)))
                .flat_map(|n| n.children())
                .filter(|n| {
                    n.has_tag_name((STYLE, "style")) || n.has_tag_name((STYLE, "default-style"))
                })
            {
                let Some(family) = node.attribute((STYLE, "family")) else {
                    continue;
                };
                let name = if node.has_tag_name((STYLE, "default-style")) {
                    ""
                } else {
                    let Some(name) = node.attribute((STYLE, "name")).filter(|s| !s.is_empty())
                    else {
                        continue;
                    };
                    name
                };
                records
                    .entry((family, name))
                    .and_modify(|item| *item = None)
                    .or_insert(Some(node));
            }
        }
        Ok(result)
    }

    pub(super) fn values(&self, family: &str, name: Option<&str>) -> Result<Values> {
        let mut result = Values::default();
        if family != "paragraph"
            && let Some(default) = self.common.get(&(family, ""))
        {
            apply(
                default.ok_or(Error::InvalidPackage)?,
                family,
                self.modern,
                &mut result,
            )?;
        }
        let mut chain = Vec::new();
        let mut next = name;
        while let Some(key) = next {
            if key.is_empty() {
                return Err(Error::InvalidXml);
            }
            let common = self.common.get(&(family, key));
            let record = if chain.is_empty() {
                self.automatic.get(&(family, key)).or(common)
            } else {
                common
            };
            let node = record
                .ok_or(Error::Unsupported)?
                .ok_or(Error::InvalidPackage)?;
            if chain.contains(&node) {
                return Err(Error::InvalidPackage);
            }
            if chain.len() == 64 {
                return Err(Error::Limit);
            }
            chain.push(node);
            next = node.attribute((STYLE, "parent-style-name"));
        }
        for item in chain.into_iter().rev() {
            apply(item, family, self.modern, &mut result)?;
        }
        Ok(result)
    }
}

fn flag(value: &str) -> Result<bool> {
    match value {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        _ => Err(Error::InvalidXml),
    }
}

fn length(value: &str) -> Result<u32> {
    let n = twips(value)?;
    if n <= 0 {
        return Err(Error::Unsupported);
    }
    u32::try_from(n).map_err(|_| Error::Limit)
}

fn distance(value: &str) -> Result<u32> {
    u32::try_from(twips(value)?).map_err(|_| Error::Unsupported)
}

fn border(raw: &str) -> Result<Option<CellBorder>> {
    if raw == "none" {
        return Ok(None);
    }
    let mut width = None;
    let mut style = None;
    let mut color = None;
    for item in raw.split_ascii_whitespace() {
        let line = match item {
            "solid" => BorderStyle::Single,
            "dotted" => BorderStyle::Dotted,
            "dashed" => BorderStyle::Dashed,
            "double" => BorderStyle::Double,
            _ if item.starts_with('#') && color.is_none() => {
                color = Some(rgb(item)?);
                continue;
            }
            _ if width.is_none() => {
                let emu = scaled_emu(item, 8).map_err(|e| {
                    if e == Error::Limit {
                        e
                    } else {
                        Error::Unsupported
                    }
                })?;
                let pt = i128::from(EMU_PER_PT);
                let n = u16::try_from((emu + pt / 2) / pt).map_err(|_| Error::Unsupported)?;
                if n == 0 {
                    return Err(Error::Unsupported);
                }
                width = Some(n);
                continue;
            }
            _ => return Err(Error::Unsupported),
        };
        if style.replace(line).is_some() {
            return Err(Error::Unsupported);
        }
    }
    Ok(Some(CellBorder {
        width_eighth_pt: width.ok_or(Error::Unsupported)?,
        style: style.ok_or(Error::Unsupported)?,
        color: color.ok_or(Error::Unsupported)?,
    }))
}

fn cell_props(props: Node<'_, '_>, modern: bool, cell: &mut CellLayout) -> Result<()> {
    if let Some(line) = props.attribute((FO, "border")) {
        cell.borders = [border(line.trim_ascii())?; 4];
    }
    if let Some(padding) = props.attribute((FO, "padding")) {
        cell.margins = [Some(distance(padding)?); 4];
    }
    for attr in props.attributes() {
        let v = attr.value().trim_ascii();
        match (attr.namespace(), attr.name()) {
            (Some(FO), "border" | "padding") => {}
            (Some(FO), "background-color") => {
                cell.fill = match v {
                    "transparent" => None,
                    _ => Some(rgb(v)?),
                }
            }
            (Some(FO), key) => {
                if let Some(side) = PADDING.iter().position(|&s| key == s) {
                    cell.margins[side] = Some(distance(v)?);
                } else {
                    let side = SIDES
                        .iter()
                        .position(|&s| key == s)
                        .ok_or(Error::Unsupported)?;
                    cell.borders[side] = border(v)?;
                }
            }
            (Some(STYLE), "vertical-align") => {
                cell.vertical = match v {
                    "top" => VerticalAlign::Top,
                    "middle" => VerticalAlign::Center,
                    "bottom" => VerticalAlign::Bottom,
                    _ => return Err(Error::Unsupported),
                }
            }
            (Some(STYLE), "writing-mode") => {
                cell.direction = match v {
                    "lr-tb" | "lr" => CellDirection::LeftToRight,
                    "rl-tb" | "rl" => CellDirection::RightToLeft,
                    "tb-rl" | "tb" => CellDirection::TopToBottom,
                    "sideways-lr" if modern => CellDirection::BottomToTop,
                    _ => return Err(Error::Unsupported),
                }
            }
            _ => return Err(Error::Unsupported),
        }
    }
    Ok(())
}

fn row_props(props: Node<'_, '_>, row: &mut RowLayout) -> Result<()> {
    let mut height = None;
    let mut optimal = None;
    for attr in props.attributes() {
        let v = attr.value().trim_ascii();
        match (attr.namespace(), attr.name()) {
            (Some(FO), "keep-together") => {
                row.keep_together = match v {
                    "always" => true,
                    "auto" => false,
                    _ => return Err(Error::Unsupported),
                }
            }
            (Some(STYLE), key @ ("row-height" | "min-row-height")) => {
                if height.replace((length(v)?, key == "row-height")).is_some() {
                    return Err(Error::Unsupported);
                }
            }
            (Some(STYLE), "use-optimal-row-height") => optimal = Some(flag(v)?),
            _ => return Err(Error::Unsupported),
        }
    }
    if let Some((value, exact)) = height {
        row.height = Some(value);
        row.exact = exact;
    }
    if optimal.is_some_and(|auto| auto == row.exact) {
        return Err(Error::Unsupported);
    }
    Ok(())
}

fn apply(style: Node<'_, '_>, family: &str, modern: bool, result: &mut Values) -> Result<()> {
    if style.attributes().any(|a| {
        a.namespace() != Some(STYLE)
            || !matches!(
                a.name(),
                "name" | "display-name" | "parent-style-name" | "family"
            ) && (family, a.name()) != ("table", "master-page-name")
    }) {
        return Err(Error::Unsupported);
    }
    let mut seen = None;
    let mut paragraph = false;
    for props in style.children().filter(Node::is_element) {
        if props.tag_name().namespace() != Some(STYLE) || props.first_element_child().is_some() {
            return Err(Error::Unsupported);
        }
        let key = props.tag_name().name();
        if key == "paragraph-properties" && matches!(family, "paragraph" | "table-cell") {
            if paragraph
                || props.attributes().any(|a| {
                    !matches!(
                        (a.namespace(), a.name()),
                        (Some(FO), "text-align" | "line-height")
                            | (Some(STYLE), "line-height-at-least")
                    )
                })
            {
                return Err(Error::Unsupported);
            }
            paragraph = true;
            if props.has_attribute((FO, "text-align")) {
                result.cell.horizontal = Some(alignment(props).ok_or(Error::Unsupported)?);
            }
            result.cell.line = flow::line(props)?.or(result.cell.line);
            continue;
        }
        if seen.replace(key).is_some() {
            return Err(Error::Unsupported);
        }
        match (family, key) {
            ("table", "table-properties") => {
                for attr in props.attributes() {
                    match (attr.namespace(), attr.name(), attr.value()) {
                        (Some(TABLE), "border-model", "collapsing")
                        | (Some(STYLE), "may-break-between-rows", "true" | "1")
                        | (Some(TABLE), "align", "left") => {}
                        (Some(STYLE), "writing-mode", "lr-tb" | "lr") => {}
                        (Some(STYLE), "writing-mode", "rl-tb" | "rl") => {
                            result.right_to_left = true
                        }
                        (Some(TABLE), "align", "center") => result.align = Some(Alignment::Center),
                        (Some(TABLE), "align", "right") => result.align = Some(Alignment::End),
                        (Some(FO), "margin-left", v) if twips(v)? != 0 => {
                            let indent = i32::try_from(twips(v)?).map_err(|_| Error::Limit)?;
                            result.indent = Some(indent);
                        }
                        (Some(FO), name, v)
                            if (name == "margin" || MARGINS.contains(&name)) && twips(v)? == 0 => {}
                        (Some(STYLE), "width", v) => result.width = Some(length(v)?),
                        _ => return Err(Error::Unsupported),
                    }
                }
            }
            ("table-column", "table-column-properties") => {
                for attr in props.attributes() {
                    let v = attr.value().trim_ascii();
                    match (attr.namespace(), attr.name()) {
                        (Some(STYLE), "column-width") => result.width = Some(length(v)?),
                        (Some(STYLE), "use-optimal-column-width") => {
                            result.optimal = Some(flag(v)?)
                        }
                        _ => return Err(Error::Unsupported),
                    }
                }
            }
            ("table-row", "table-row-properties") => row_props(props, &mut result.row)?,
            ("table-cell", "table-cell-properties") => cell_props(props, modern, &mut result.cell)?,
            _ => return Err(Error::Unsupported),
        }
    }
    Ok(())
}
