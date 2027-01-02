//! ISO/IEC 29500-1 §18.3.1. Printable worksheet metadata is independent of any installed printer.
mod banner;
mod breaks;
pub(crate) mod names;
mod paper;

use eoc_model::{Orientation, PrintOrder, PrintScale, SheetPrintSettings, Table};
use roxmltree::Node;

use super::styles::Colors;
use super::{child, children, constraints::flag, number};
use crate::opc::picture::set_attribute;
use crate::xml::{self, Edits};
use crate::{Error, MAX_EXPANDED_BYTES, Result};

const SETUP: &str = "pageSetup";
const PROPERTIES: &str = "pageSetUpPr";
const MARGINS: &str = "pageMargins";
const OPTIONS: &str = "printOptions";

fn setup<'a, 'i>(sheet: Node<'a, 'i>) -> Result<Option<Node<'a, 'i>>> {
    child(sheet, "sheetPr")?
        .map(|node| child(node, PROPERTIES))
        .transpose()
        .map(Option::flatten)
}

fn decode(
    sheet: Node<'_, '_>,
    colors: &Colors,
    remaining: &mut usize,
) -> Result<(SheetPrintSettings, bool)> {
    let fit = setup(sheet)?
        .map(|node| flag(node, "fitToPage"))
        .transpose()?
        .flatten()
        .unwrap_or(false);
    let mut result = SheetPrintSettings::default();
    let mut unknown = false;
    if let Some(page) = child(sheet, SETUP)? {
        // Explicit printer defaults replace schema defaults even without a packaged DEVMODE.
        unknown = flag(page, "usePrinterDefaults")?.unwrap_or(false);
        result.orientation = match page.attribute("orientation") {
            Some("landscape") => Orientation::Landscape,
            Some("portrait" | "default") | None => Orientation::Portrait,
            _ => return Err(Error::InvalidXml),
        };
        result.order = match page.attribute("pageOrder") {
            Some("downThenOver") | None => PrintOrder::DownThenOver,
            Some("overThenDown") => PrintOrder::OverThenDown,
            _ => return Err(Error::InvalidXml),
        };
        if let Some(paper) = paper::read(page)? {
            result.paper = paper;
        } else {
            unknown = true;
        }
        let value = |key, fallback| {
            page.attribute(key)
                .map(number)
                .transpose()
                .map(|v| v.unwrap_or(fallback))
        };
        let width = value("fitToWidth", 1)?;
        let height = value("fitToHeight", 1)?;
        let percent = value("scale", 100)?;
        if flag(page, "useFirstPageNumber")? == Some(true) {
            result.first_page = Some(value("firstPageNumber", 1)?);
        }
        if percent != 0 && !(10..=400).contains(&percent) {
            return Err(Error::InvalidXml);
        }
        result.scale = if fit {
            PrintScale::Fit { width, height }
        } else if percent == 0 {
            // MS-OI29500 §2.1.638 allows an automatic scale. Keep it until explicitly changed.
            unknown = true;
            PrintScale::default()
        } else {
            PrintScale::Percent(percent as u16)
        };
    } else if fit {
        result.scale = PrintScale::Fit {
            width: 1,
            height: 1,
        };
    }
    if let Some(margins) = child(sheet, MARGINS)? {
        let [top, right, bottom, left, header, footer] = paper::margins(margins)?;
        result.margins = [top, right, bottom, left];
        result.banners.margins = [header, footer];
    }
    if let Some(options) = child(sheet, OPTIONS)? {
        let on = |key| flag(options, key).map(|value| value.unwrap_or(false));
        // Both attributes must be on, and the second one is on by default.
        result.gridlines = on("gridLines")? && flag(options, "gridLinesSet")? != Some(false);
        result.headings = on("headings")?;
        result.centered = [on("horizontalCentered")?, on("verticalCentered")?];
    }
    let mut banners = result.banners.clone();
    match banner::read(sheet, colors, &mut banners) {
        Ok(()) => result.banners = banners,
        Err(Error::Limit) => return Err(Error::Limit),
        // Codes that cannot be read stay in the file.
        Err(_) => unknown = true,
    }
    result.row_breaks = breaks::read(sheet, true, remaining)?;
    result.column_breaks = breaks::read(sheet, false, remaining)?;
    Ok((result, unknown))
}

/// Whether some setting could not be read, and the part with the settings of a printer and its size.
pub(super) fn read(
    book: &crate::opc::Opc<'_>,
    path: &str,
    sheet: Node<'_, '_>,
    table: &mut Table,
    colors: &Colors,
    remaining: &mut usize,
) -> Result<(bool, Option<(String, usize)>)> {
    let driver = child(sheet, SETUP)?.and_then(|n| n.attribute((book.class.rel(), "id")));
    // Check the package binding without opening a printer or interpreting its driver data.
    let printer = driver
        .map(|id| {
            let part = book.related(path, id, "printerSettings")?;
            let size = book.parts.size(&part)?;
            Ok::<_, Error>((part, size))
        })
        .transpose()?;
    let (settings, unknown) = decode(sheet, colors, remaining)?;
    table
        .set_print_settings(settings)
        .map_err(|_| Error::InvalidXml)?;
    Ok((unknown, printer))
}

fn direct(parent: Node<'_, '_>, node: Node<'_, '_>) -> Result<()> {
    if node.parent() != Some(parent) {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

fn remove_attr(node: Node<'_, '_>, key: &str, edits: &mut Edits) {
    if let Some(attr) = node.attribute_node(key) {
        edits.replace(attr.range(), String::new());
    }
}

// Sheet elements from pageMargins to the end of CT_Worksheet, in schema order.
fn insert(sheet: Node<'_, '_>, name: &str, value: String, edits: &mut Edits) -> Result<()> {
    const TAIL: &[&str] = &[
        OPTIONS,
        MARGINS,
        SETUP,
        "headerFooter",
        "rowBreaks",
        "colBreaks",
        "customProperties",
        "cellWatches",
        "ignoredErrors",
        "smartTags",
        "drawing",
        "legacyDrawing",
        "legacyDrawingHF",
        "drawingHF",
        "picture",
        "oleObjects",
        "controls",
        "webPublishItems",
        "tableParts",
        "extLst",
    ];
    let index = TAIL
        .iter()
        .position(|&v| v == name)
        .ok_or(Error::Unrepresentable)?;
    let later = &TAIL[index + 1..];
    if let Some(next) = xml::children(sheet).find(|n| {
        n.tag_name().namespace() == sheet.tag_name().namespace()
            && later.contains(&n.tag_name().name())
    }) {
        direct(sheet, next)?;
        let at = next.range().start;
        edits.replace(at..at, value);
        Ok(())
    } else {
        edits.append(sheet, value)
    }
}

fn fit_flag(sheet: Node<'_, '_>, ns: &str, fit: bool, edits: &mut Edits) -> Result<()> {
    let xml = format!(r#"<pageSetUpPr xmlns="{ns}" fitToPage="1"/>"#);
    if let Some(properties) = child(sheet, "sheetPr")? {
        direct(sheet, properties)?;
        if let Some(page) = child(properties, PROPERTIES)? {
            direct(properties, page)?;
            set_attribute(page, "fitToPage", if fit { "1" } else { "0" }, edits)?;
        } else if fit {
            edits.append(properties, xml)?;
        }
    } else if fit {
        let at = sheet
            .children()
            .find(Node::is_element)
            .ok_or(Error::InvalidXml)?
            .range()
            .start;
        edits.replace(at..at, format!(r#"<sheetPr xmlns="{ns}">{xml}</sheetPr>"#));
    }
    Ok(())
}

fn write_page(
    sheet: Node<'_, '_>,
    ns: &str,
    old: &SheetPrintSettings,
    new: &SheetPrintSettings,
    edits: &mut Edits,
) -> Result<()> {
    let node = child(sheet, SETUP)?;
    let mut attrs = Vec::new();
    if old.orientation != new.orientation {
        let s = match new.orientation {
            Orientation::Portrait => "portrait",
            Orientation::Landscape => "landscape",
        };
        attrs.push(("orientation", s.to_owned()));
    }
    if old.order != new.order {
        let s = match new.order {
            PrintOrder::DownThenOver => "downThenOver",
            PrintOrder::OverThenDown => "overThenDown",
        };
        attrs.push(("pageOrder", s.to_owned()));
    }
    if old.first_page != new.first_page {
        attrs.push((
            "useFirstPageNumber",
            u8::from(new.first_page.is_some()).to_string(),
        ));
        if let Some(number) = new.first_page {
            attrs.push(("firstPageNumber", number.to_string()));
        }
    }
    if old.scale != new.scale {
        let fit = matches!(new.scale, PrintScale::Fit { .. });
        if fit != matches!(old.scale, PrintScale::Fit { .. }) {
            fit_flag(sheet, ns, fit, edits)?;
        }
        match new.scale {
            PrintScale::Percent(value) => {
                attrs.push(("scale", value.to_string()));
                if let Some(node) = node {
                    remove_attr(node, "fitToWidth", edits);
                    remove_attr(node, "fitToHeight", edits);
                }
            }
            PrintScale::Fit { width, height } if width <= 32767 && height <= 32767 => {
                attrs.push(("fitToWidth", width.to_string()));
                attrs.push(("fitToHeight", height.to_string()));
                if let Some(node) = node {
                    remove_attr(node, "scale", edits);
                }
            }
            _ => return Err(Error::Unrepresentable),
        }
    }
    if old.paper != new.paper || (node.is_none() && !attrs.is_empty()) {
        paper::write(node, new.paper, &mut attrs, edits)?;
    }
    if attrs.is_empty() {
        return Ok(());
    }
    if let Some(node) = node {
        direct(sheet, node)?;
        for (key, value) in attrs {
            set_attribute(node, key, &value, edits)?;
        }
    } else {
        let mut text = format!(r#"<pageSetup xmlns="{ns}""#);
        for (key, value) in attrs {
            text.push_str(&format!(r#" {key}="{value}""#));
        }
        text.push_str("/>");
        insert(sheet, SETUP, text, edits)?;
    }
    Ok(())
}

fn write_options(
    sheet: Node<'_, '_>,
    ns: &str,
    old: &SheetPrintSettings,
    new: &SheetPrintSettings,
    edits: &mut Edits,
) -> Result<()> {
    let mut attrs = Vec::new();
    for (key, before, after) in [
        ("horizontalCentered", old.centered[0], new.centered[0]),
        ("verticalCentered", old.centered[1], new.centered[1]),
        ("headings", old.headings, new.headings),
        ("gridLines", old.gridlines, new.gridlines),
    ] {
        if before != after {
            attrs.push((key, u8::from(after).to_string()));
        }
    }
    if attrs.is_empty() {
        return Ok(());
    }
    if let Some(node) = child(sheet, OPTIONS)? {
        direct(sheet, node)?;
        for (key, value) in attrs {
            set_attribute(node, key, &value, edits)?;
        }
        if new.gridlines && flag(node, "gridLinesSet")? == Some(false) {
            set_attribute(node, "gridLinesSet", "1", edits)?;
        }
        return Ok(());
    }
    let attrs: String = attrs
        .iter()
        .map(|(key, value)| format!(r#" {key}="{value}""#))
        .collect();
    insert(
        sheet,
        OPTIONS,
        format!(r#"<{OPTIONS} xmlns="{ns}"{attrs}/>"#),
        edits,
    )
}

fn page(settings: &SheetPrintSettings) -> Result<SheetPrintSettings> {
    if !settings.print {
        return Err(Error::Unrepresentable);
    }
    let mut result = settings.clone();
    result.areas.clear();
    result.repeat_rows = None;
    result.repeat_columns = None;
    if let PrintScale::Pages(count) = result.scale {
        if count != 1 {
            return Err(Error::Unrepresentable);
        }
        result.scale = PrintScale::Fit {
            width: 1,
            height: 1,
        };
    }
    Ok(result)
}

pub(super) fn write(
    old: Option<&Table>,
    new: &Table,
    ns: &str,
    colors: &Colors,
    xml: String,
) -> Result<String> {
    let old = old
        .map(|t| page(t.print_settings()))
        .transpose()?
        .unwrap_or_default();
    let new = page(new.print_settings())?;
    if old == new {
        return Ok(xml);
    }
    xml::blocks::in_frame(xml, |xml| {
        let doc = xml::parse(&xml)?;
        let sheet = super::root(&doc, ns, "worksheet")?;
        let mut edits = Edits::default();
        write_options(sheet, ns, &old, &new, &mut edits)?;
        let margins = |settings: &SheetPrintSettings| {
            let [top, right, bottom, left] = settings.margins;
            let [header, footer] = settings.banners.margins;
            [top, right, bottom, left, header, footer]
        };
        if margins(&old) != margins(&new) {
            paper::write_margins(sheet, ns, margins(&old), margins(&new), &mut edits)?;
        }
        write_page(sheet, ns, &old, &new, &mut edits)?;
        banner::write(sheet, ns, &old.banners, &new.banners, &mut edits)?;
        if old.row_breaks != new.row_breaks {
            breaks::write(sheet, ns, true, &new.row_breaks, &mut edits)?;
        }
        if old.column_breaks != new.column_breaks {
            breaks::write(sheet, ns, false, &new.column_breaks, &mut edits)?;
        }
        let output = edits.apply(&xml)?;
        let saved = xml::parse(&output)?;
        let mut remaining = MAX_EXPANDED_BYTES;
        let (actual, _) = decode(saved.root_element(), colors, &mut remaining)?;
        if actual != new {
            return Err(Error::Unrepresentable);
        }
        Ok(output)
    })
}
