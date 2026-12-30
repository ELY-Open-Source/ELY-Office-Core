use eoc_model::{EMU_PER_TWIP, GridPanes, WorksheetGrid};
use roxmltree::Node;

use super::{COLUMNS, ROWS, after, child, children, clear, flag, reference, set_attribute};
use crate::xml::{Edits, finite_number};
use crate::{Error, Result};

fn primary<'a, 'i>(list: Node<'a, 'i>) -> Option<Node<'a, 'i>> {
    children(list, "sheetView")
        .find(|n| n.attribute("workbookViewId") == Some("0"))
        .or_else(|| children(list, "sheetView").next())
}

fn split(node: Node<'_, '_>, key: &str, max: u32, frozen: bool) -> Result<u64> {
    let value = node
        .attribute(key)
        .map(finite_number)
        .transpose()?
        .unwrap_or(0.);
    if value < 0. {
        return Err(Error::InvalidXml);
    }
    if frozen {
        if value > f64::from(max) || value.fract() != 0. {
            return Err(Error::InvalidXml);
        }
        Ok(value as u64)
    } else {
        let emu = (value * EMU_PER_TWIP as f64).round();
        if emu > i64::MAX as f64 {
            return Err(Error::InvalidXml);
        }
        Ok(emu as u64)
    }
}

pub(super) fn read(sheet: Node<'_, '_>, grid: &mut WorksheetGrid) -> Result<()> {
    let Some(view) = child(sheet, "sheetViews")?.and_then(primary) else {
        return Ok(());
    };
    grid.rtl = flag(view, "rightToLeft")?.unwrap_or(false);
    let Some(pane) = child(view, "pane")? else {
        return Ok(());
    };
    let frozen = match pane.attribute("state") {
        Some("frozen" | "frozenSplit") => true,
        Some("split") | None => false,
        _ => return Err(Error::InvalidXml),
    };
    let x = split(pane, "xSplit", COLUMNS, frozen)?;
    let y = split(pane, "ySplit", ROWS, frozen)?;
    if frozen {
        grid.freeze(y as u32, x as u32)?;
    } else {
        grid.split(x, y)?;
    }
    Ok(())
}

struct Pane {
    x: String,
    y: String,
    active: &'static str,
    state: &'static str,
    origin: Option<String>,
}

impl Pane {
    fn from(panes: GridPanes) -> Result<Option<Self>> {
        let (x, y, state, origin) = match panes {
            GridPanes::Normal => return Ok(None),
            GridPanes::Frozen { rows, columns } => {
                if rows >= ROWS || columns >= COLUMNS {
                    return Err(Error::Unrepresentable);
                }
                (
                    columns.to_string(),
                    rows.to_string(),
                    "frozen",
                    Some(reference(rows, columns)),
                )
            }
            GridPanes::Split { x_emu, y_emu } => {
                let twips = |v: u64| (v as f64 / EMU_PER_TWIP as f64).to_string();
                (twips(x_emu), twips(y_emu), "split", None)
            }
        };
        let active = match (x.as_str(), y.as_str()) {
            ("0", _) => "bottomLeft",
            (_, "0") => "topRight",
            _ => "bottomRight",
        };
        Ok(Some(Self {
            x,
            y,
            active,
            state,
            origin,
        }))
    }

    fn xml(&self, ns: &str) -> String {
        let origin = self
            .origin
            .as_ref()
            .map(|v| format!(r#" topLeftCell="{v}""#))
            .unwrap_or_default();
        format!(
            r#"<pane xmlns="{ns}" xSplit="{}" ySplit="{}" state="{}" activePane="{}"{origin}/>"#,
            self.x, self.y, self.state, self.active
        )
    }

    fn update(&self, node: Node<'_, '_>, edits: &mut Edits) -> Result<()> {
        for (key, value) in [
            ("xSplit", self.x.as_str()),
            ("ySplit", self.y.as_str()),
            ("state", self.state),
            ("activePane", self.active),
        ] {
            set_attribute(node, key, value, edits)?;
        }
        if let Some(origin) = &self.origin {
            set_attribute(node, "topLeftCell", origin, edits)?;
        }
        Ok(())
    }

    fn has(&self, pane: &str) -> bool {
        match pane {
            "topLeft" => true,
            "topRight" => self.x != "0",
            "bottomLeft" => self.y != "0",
            "bottomRight" => self.x != "0" && self.y != "0",
            _ => false,
        }
    }
}

fn selections(view: Node<'_, '_>, pane: Option<&Pane>, edits: &mut Edits) -> Result<()> {
    for selection in children(view, "selection") {
        let part = selection.attribute("pane").unwrap_or("topLeft");
        if part == "topLeft" || pane.is_some_and(|p| p.has(part)) {
            continue;
        }
        if !selection.attributes().any(|a| a.name() != "pane") && !selection.has_children() {
            edits.replace(selection.range(), String::new());
        } else {
            clear(selection, "pane", edits);
        }
    }
    Ok(())
}

pub(super) fn write(
    sheet: Node<'_, '_>,
    ns: &str,
    before: &WorksheetGrid,
    grid: &WorksheetGrid,
    edits: &mut Edits,
) -> Result<()> {
    let list = child(sheet, "sheetViews")?;
    let pane = Pane::from(grid.panes())?;
    let Some(view) = list.and_then(primary) else {
        let p = pane.map(|p| p.xml(ns)).unwrap_or_default();
        let value = format!(
            r#"<sheetView xmlns="{ns}" workbookViewId="0" rightToLeft="{}">{p}</sheetView>"#,
            u8::from(grid.rtl)
        );
        if let Some(list) = list {
            edits.append(list, value)?;
        } else {
            after(
                sheet,
                &["sheetPr", "dimension"],
                format!(r#"<sheetViews xmlns="{ns}">{value}</sheetViews>"#),
                edits,
            )?;
        }
        return Ok(());
    };
    if before.rtl != grid.rtl {
        set_attribute(view, "rightToLeft", if grid.rtl { "1" } else { "0" }, edits)?;
    }
    if before.panes() == grid.panes() {
        return Ok(());
    }
    selections(view, pane.as_ref(), edits)?;
    match (child(view, "pane")?, pane) {
        (Some(node), Some(p)) => p.update(node, edits)?,
        (Some(node), None) => {
            if node.has_children()
                || node.attributes().any(|a| {
                    a.namespace().is_some()
                        || !matches!(
                            a.name(),
                            "activePane" | "topLeftCell" | "state" | "xSplit" | "ySplit"
                        )
                })
            {
                return Err(Error::Unrepresentable);
            }
            edits.replace(node.range(), String::new());
        }
        (None, Some(p)) => {
            if let Some(first) = view.first_element_child() {
                let at = first.range().start;
                edits.replace(at..at, p.xml(ns));
            } else {
                edits.append(view, p.xml(ns))?;
            }
        }
        (None, None) => {}
    }
    Ok(())
}
