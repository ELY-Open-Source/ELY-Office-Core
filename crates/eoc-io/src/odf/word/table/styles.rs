use crate::odf::read_rgb as rgb;
use std::collections::BTreeMap;

use eoc_model::{
    Alignment, BorderStyle, CellBorder, CellDirection, CellLayout, EMU_PER_PT, RowLayout,
    VerticalAlign,
};

use roxmltree::Attribute;

use super::super::{
    flow::{self, twips},
    properties::{alignment, checked_text},
};
use super::*;
use crate::odf::{slides::scaled_emu, text::FO};

type Index<'a, 'i> = BTreeMap<(&'a str, &'a str), Option<Node<'a, 'i>>>;

pub(super) struct Catalog<'a, 'i> {
    automatic: Index<'a, 'i>,
    common: Index<'a, 'i>,
    modern: bool,
    /// Leaves out settings that are not known instead of the whole table. It cannot be edited then.
    tolerant: bool,
    /// The table stands on a slide, where the format of the text in the style of a cell counts.
    pub(super) slides: bool,
    /// The model itself holds the protection of the table, so its flags lose nothing.
    pub(super) guarded: bool,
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
            tolerant: false,
            slides: false,
            guarded: false,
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

    pub(super) fn tolerant(mut self) -> Self {
        self.tolerant = true;
        self
    }

    pub(super) fn on_slides(mut self) -> Self {
        self.slides = true;
        self
    }

    /// What was read, or nothing where a tolerant reader leaves out a setting.
    pub(super) fn known<T>(&self, value: Result<T>) -> Result<Option<T>> {
        match value {
            Err(Error::Unsupported) if self.tolerant => Ok(None),
            value => value.map(Some),
        }
    }

    pub(super) fn values(&self, family: &str, name: Option<&str>) -> Result<Values> {
        let mut result = Values::default();
        if family != "paragraph"
            && let Some(default) = self.common.get(&(family, ""))
        {
            self.apply(default.ok_or(Error::InvalidPackage)?, family, &mut result)?;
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
            let Some(record) = self.known(record.ok_or(Error::Unsupported))? else {
                break;
            };
            let node = record.ok_or(Error::InvalidPackage)?;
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
            self.apply(item, family, &mut result)?;
        }
        Ok(result)
    }

    fn apply(&self, style: Node<'_, '_>, family: &str, result: &mut Values) -> Result<()> {
        let plain = style.attributes().all(|a| {
            a.namespace() == Some(STYLE)
                && (matches!(
                    a.name(),
                    "name" | "display-name" | "parent-style-name" | "family"
                ) || (family, a.name()) == ("table", "master-page-name"))
        });
        self.known(plain.then_some(()).ok_or(Error::Unsupported))?;
        let mut seen = None;
        let mut paragraph = false;
        for props in style.children().filter(Node::is_element) {
            let simple = props.tag_name().namespace() == Some(STYLE)
                && props.first_element_child().is_none();
            self.known(simple.then_some(()).ok_or(Error::Unsupported))?;
            let key = props.tag_name().name();
            if key == "paragraph-properties" && matches!(family, "paragraph" | "table-cell") {
                let plain = !paragraph
                    && props.attributes().all(|a| {
                        matches!(
                            (a.namespace(), a.name()),
                            (Some(FO), "text-align" | "line-height")
                                | (Some(STYLE), "line-height-at-least")
                        )
                    });
                self.known(plain.then_some(()).ok_or(Error::Unsupported))?;
                paragraph = true;
                if props.has_attribute((FO, "text-align")) {
                    let align = self.known(alignment(props).ok_or(Error::Unsupported))?;
                    result.cell.horizontal = align.or(result.cell.horizontal);
                }
                let line = self.known(flow::line(props))?.flatten();
                result.cell.line = line.or(result.cell.line);
                continue;
            }
            if self.slides && matches!((family, key), ("table-cell" | "text", "text-properties")) {
                let (format, known) = checked_text(props, true)?;
                self.known(known.then_some(()).ok_or(Error::Unsupported))?;
                result.cell.format.overlay(&format);
                continue;
            }
            let single = seen.replace(key).is_none();
            self.known(single.then_some(()).ok_or(Error::Unsupported))?;
            match (family, key) {
                ("table", "table-properties") => {
                    for attr in props.attributes() {
                        self.known(table_setting(attr, result))?;
                    }
                }
                ("table-column", "table-column-properties") => {
                    for attr in props.attributes() {
                        self.known(column_setting(attr, result))?;
                    }
                }
                ("table-row", "table-row-properties") => self.row(props, &mut result.row)?,
                ("table-cell", "table-cell-properties") => self.cell(props, &mut result.cell)?,
                _ => {
                    self.known::<()>(Err(Error::Unsupported))?;
                }
            }
        }
        Ok(())
    }

    fn cell(&self, props: Node<'_, '_>, cell: &mut CellLayout) -> Result<()> {
        if let Some(line) = props.attribute((FO, "border")) {
            cell.borders = [self.known(border(line.trim_ascii()))?.flatten(); 4];
        }
        if let Some(padding) = props.attribute((FO, "padding"))
            && let Some(padding) = self.known(distance(padding))?
        {
            cell.margins = [Some(padding); 4];
        }
        for attr in props.attributes() {
            self.known(cell_setting(attr, self.modern, cell))?;
        }
        Ok(())
    }

    fn row(&self, props: Node<'_, '_>, row: &mut RowLayout) -> Result<()> {
        let mut height = None;
        let mut optimal = None;
        for attr in props.attributes() {
            let v = attr.value().trim_ascii();
            let read = match (attr.namespace(), attr.name()) {
                (Some(FO), "keep-together") => match v {
                    "always" => {
                        row.keep_together = true;
                        Ok(())
                    }
                    "auto" => {
                        row.keep_together = false;
                        Ok(())
                    }
                    _ => Err(Error::Unsupported),
                },
                (Some(STYLE), key @ ("row-height" | "min-row-height")) => {
                    length(v).and_then(|value| match height {
                        Some(_) => Err(Error::Unsupported),
                        None => {
                            height = Some((value, key == "row-height"));
                            Ok(())
                        }
                    })
                }
                (Some(STYLE), "use-optimal-row-height") => flag(v).map(|v| optimal = Some(v)),
                _ => Err(Error::Unsupported),
            };
            self.known(read)?;
        }
        if let Some((value, exact)) = height {
            row.height = Some(value);
            row.exact = exact;
        }
        if optimal.is_some_and(|auto| auto == row.exact) {
            self.known::<()>(Err(Error::Unsupported))?;
        }
        Ok(())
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

fn cell_setting(attr: Attribute<'_, '_>, modern: bool, cell: &mut CellLayout) -> Result<()> {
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
    Ok(())
}

fn table_setting(attr: Attribute<'_, '_>, result: &mut Values) -> Result<()> {
    match (attr.namespace(), attr.name(), attr.value()) {
        (Some(TABLE), "border-model", "collapsing")
        | (Some(STYLE), "may-break-between-rows", "true" | "1")
        | (Some(TABLE), "align", "left")
        | (Some(STYLE), "writing-mode", "lr-tb" | "lr") => {}
        (Some(STYLE), "writing-mode", "rl-tb" | "rl") => result.right_to_left = true,
        (Some(TABLE), "align", "center") => result.align = Some(Alignment::Center),
        (Some(TABLE), "align", "right") => result.align = Some(Alignment::End),
        (Some(FO), "margin-left", v) if twips(v)? != 0 => {
            result.indent = Some(i32::try_from(twips(v)?).map_err(|_| Error::Limit)?);
        }
        (Some(FO), name, v) if (name == "margin" || MARGINS.contains(&name)) && twips(v)? == 0 => {}
        (Some(STYLE), "width", v) => result.width = Some(length(v)?),
        _ => return Err(Error::Unsupported),
    }
    Ok(())
}

fn column_setting(attr: Attribute<'_, '_>, result: &mut Values) -> Result<()> {
    let v = attr.value().trim_ascii();
    match (attr.namespace(), attr.name()) {
        (Some(STYLE), "column-width") => result.width = Some(length(v)?),
        (Some(STYLE), "use-optimal-column-width") => result.optimal = Some(flag(v)?),
        _ => return Err(Error::Unsupported),
    }
    Ok(())
}
