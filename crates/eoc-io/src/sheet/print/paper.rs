use eoc_model::{EMU_PER_PT, PrintPaper};
use roxmltree::Node;

use super::{MARGINS, child, direct, insert, number, remove_attr, set_attribute};
use crate::xml::{Edits, finite_number};
use crate::{Error, Result};

const INCH: u64 = 72 * EMU_PER_PT as u64;
const MM: u64 = 36_000;
const EDGES: [&str; 4] = ["top", "right", "bottom", "left"];

const fn mm(width: u64, height: u64) -> PrintPaper {
    PrintPaper {
        width: width * MM,
        height: height * MM,
    }
}

const fn mils(width: u64, height: u64) -> PrintPaper {
    PrintPaper {
        width: width * INCH / 1000,
        height: height * INCH / 1000,
    }
}

// ISO/IEC 29500-1 §18.3.1.63. Preserve the original code when two trays have the same size.
const SIZES: &[(u32, PrintPaper)] = &[
    (1, PrintPaper::LETTER),
    (2, PrintPaper::LETTER),
    (3, mils(11000, 17000)),
    (4, mils(17000, 11000)),
    (5, PrintPaper::LEGAL),
    (6, mils(5500, 8500)),
    (7, mils(7250, 10500)),
    (8, PrintPaper::A3),
    (9, PrintPaper::A4),
    (10, PrintPaper::A4),
    (11, PrintPaper::A5),
    (12, mm(250, 353)),
    (13, mm(176, 250)),
    (14, mils(8500, 13000)),
    (15, mm(215, 275)),
    (16, mils(10000, 14000)),
    (17, mils(11000, 17000)),
    (18, PrintPaper::LETTER),
    (19, mils(3875, 8875)),
    (20, mils(4125, 9500)),
    (21, mils(4500, 10375)),
    (22, mils(4750, 11000)),
    (23, mils(5000, 11500)),
    (24, mils(17000, 22000)),
    (25, mils(22000, 34000)),
    (26, mils(34000, 44000)),
    (27, mm(110, 220)),
    (28, mm(162, 229)),
    (29, mm(324, 458)),
    (30, mm(229, 324)),
    (31, mm(114, 162)),
    (32, mm(114, 229)),
    (33, mm(250, 353)),
    (34, mm(176, 250)),
    (35, mm(176, 125)),
    (36, mm(110, 230)),
    (37, mils(3875, 7500)),
    (38, mils(3625, 6500)),
    (39, mils(14875, 11000)),
    (40, mils(8500, 12000)),
    (41, mils(8500, 13000)),
    (42, mm(250, 353)),
    (43, mm(200, 148)),
    (44, mils(9000, 11000)),
    (45, mils(10000, 11000)),
    (46, mils(15000, 11000)),
    (47, mm(220, 220)),
    (50, mils(9275, 12000)),
    (51, mils(9275, 15000)),
    (52, mils(11690, 18000)),
    (53, mm(236, 322)),
    (54, mils(8275, 11000)),
    (55, PrintPaper::A4),
    (56, mils(9275, 12000)),
    (57, mm(227, 356)),
    (58, mm(305, 487)),
    (59, mils(8500, 12690)),
    (60, mm(210, 330)),
    (61, PrintPaper::A5),
    (62, mm(182, 257)),
    (63, mm(322, 445)),
    (64, mm(174, 235)),
    (65, mm(201, 276)),
    (66, mm(420, 594)),
    (67, PrintPaper::A3),
    (68, mm(322, 445)),
];

fn dimension(value: &str, fallback: Option<&str>) -> Result<u64> {
    let value = value.trim();
    let at = value
        .find(|ch: char| ch.is_ascii_alphabetic())
        .unwrap_or(value.len());
    let units = if at == value.len() {
        fallback.ok_or(Error::InvalidXml)?
    } else {
        &value[at..]
    };
    let multiplier = match units {
        "mm" => MM,
        "cm" => 10 * MM,
        "in" => INCH,
        "pt" => EMU_PER_PT as u64,
        "pi" | "pc" => 12 * EMU_PER_PT as u64,
        _ => return Err(Error::InvalidXml),
    };
    let emu = (finite_number(&value[..at])? * multiplier as f64).round();
    if emu < 1.0 || emu >= i64::MAX as f64 {
        return Err(Error::InvalidXml);
    }
    Ok(emu as u64)
}

pub(super) fn read(page: Node<'_, '_>) -> Result<Option<PrintPaper>> {
    let id = page.attribute("paperSize").map(number).transpose()?;
    match (page.attribute("paperWidth"), page.attribute("paperHeight")) {
        (Some(width), Some(height)) => {
            let units = page.attribute("paperUnits");
            Ok(Some(PrintPaper {
                width: dimension(width, units)?,
                height: dimension(height, units)?,
            }))
        }
        (None, None) => Ok(match id {
            None => Some(PrintPaper::A4),
            Some(code) => SIZES
                .iter()
                .find_map(|&(id, size)| (id == code).then_some(size)),
        }),
        _ => Err(Error::InvalidXml),
    }
}

pub(super) fn write(
    node: Option<Node<'_, '_>>,
    paper: PrintPaper,
    attrs: &mut Vec<(&'static str, String)>,
    edits: &mut Edits,
) -> Result<()> {
    if let Some(node) = node {
        if read(node)?.is_none() {
            return Err(Error::Unrepresentable);
        }
        remove_attr(node, "paperUnits", edits);
    }
    if let Some((id, _)) = SIZES.iter().find(|(_, size)| *size == paper) {
        if let Some(node) = node {
            remove_attr(node, "paperWidth", edits);
            remove_attr(node, "paperHeight", edits);
        }
        attrs.push(("paperSize", id.to_string()));
    } else {
        if let Some(node) = node {
            remove_attr(node, "paperSize", edits);
        }
        for (key, value) in [("paperWidth", paper.width), ("paperHeight", paper.height)] {
            let text = format!("{}mm", value as f64 / MM as f64);
            if dimension(&text, None).ok() != Some(value) {
                return Err(Error::Unrepresentable);
            }
            attrs.push((key, text));
        }
    }
    Ok(())
}

pub(super) fn margins(node: Node<'_, '_>) -> Result<[u64; 4]> {
    let mut values = [0; 4];
    for (i, key) in EDGES.into_iter().chain(["header", "footer"]).enumerate() {
        let inches = finite_number(node.attribute(key).ok_or(Error::InvalidXml)?)?;
        if !(0.0..49.0).contains(&inches) {
            return Err(Error::InvalidXml);
        }
        if let Some(value) = values.get_mut(i) {
            *value = (inches * INCH as f64).round() as u64;
        }
    }
    Ok(values)
}

pub(super) fn write_margins(
    sheet: Node<'_, '_>,
    ns: &str,
    old: [u64; 4],
    new: [u64; 4],
    edits: &mut Edits,
) -> Result<()> {
    let existing = child(sheet, MARGINS)?;
    let mut xml = format!(r#"<pageMargins xmlns="{ns}" header="0.3" footer="0.3""#);
    for (index, key) in EDGES.into_iter().enumerate() {
        if new[index] >= 49 * INCH {
            return Err(Error::Unrepresentable);
        }
        let value = (new[index] as f64 / INCH as f64).to_string();
        if let Some(node) = existing {
            if new[index] != old[index] {
                direct(sheet, node)?;
                set_attribute(node, key, &value, edits)?;
            }
        } else {
            xml.push_str(&format!(r#" {key}="{value}""#));
        }
    }
    if existing.is_none() {
        xml.push_str("/>");
        insert(sheet, MARGINS, xml, edits)?;
    }
    Ok(())
}
