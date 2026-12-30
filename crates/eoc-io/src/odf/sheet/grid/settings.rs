use super::*;
use crate::odf::{INDEX, MANIFEST, optional_entry};
use crate::xml::escape;

pub(super) const PATH: &str = "settings.xml";
const CONFIG: &str = "urn:oasis:names:tc:opendocument:xmlns:config:1.0";
const OFFICE_SETTINGS: &str = "http://openoffice.org/2004/office";
const ITEM: &str = "config-item";
const ENTRY: &str = "config-item-map-entry";
const H_MODE: &str = "HorizontalSplitMode";
const V_MODE: &str = "VerticalSplitMode";
const H_POS: &str = "HorizontalSplitPosition";
const V_POS: &str = "VerticalSplitPosition";
const RIGHT: &str = "PositionRight";
const BOTTOM: &str = "PositionBottom";
const X_EMU: &str = "EocSplitXEmu";
const Y_EMU: &str = "EocSplitYEmu";
const ROW_EMU: &str = "EocDefaultRowHeightEmu";
const COL_EMU: &str = "EocDefaultColumnWidthEmu";

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(super) struct View {
    pub panes: GridPanes,
    pub rows: Option<u64>,
    pub columns: Option<u64>,
    opaque: bool,
}

pub(super) struct Change {
    pub old: Option<String>,
    pub name: String,
    pub before: View,
    pub after: View,
}

const PATHS: [(&str, &str, Option<&str>); 5] = [
    (OFFICE, "settings", None),
    (CONFIG, "config-item-set", Some("ooo:view-settings")),
    (CONFIG, "config-item-map-indexed", Some("Views")),
    (CONFIG, ENTRY, None),
    (CONFIG, "config-item-map-named", Some("Tables")),
];

fn container<'a, 'i>(root: Node<'a, 'i>, write: bool) -> Result<(Node<'a, 'i>, usize)> {
    if !root.has_tag_name((OFFICE, "document-settings")) {
        return Err(Error::InvalidPackage);
    }
    let mut node = root;
    for (level, (ns, tag, key)) in PATHS.iter().copied().enumerate() {
        let mut matches = node.children().filter(|n| {
            n.has_tag_name((ns, tag))
                && key.is_none_or(|name| n.attribute((CONFIG, "name")) == Some(name))
        });
        let Some(child) = matches.next() else {
            return Ok((node, level));
        };
        if write && matches.next().is_some() {
            return Err(Error::Unrepresentable);
        }
        node = child;
    }
    Ok((node, PATHS.len()))
}

fn entries<'a, 'i>(node: Node<'a, 'i>) -> Result<BTreeMap<&'a str, Node<'a, 'i>>> {
    let mut entries = BTreeMap::new();
    for entry in node.children().filter(|n| n.has_tag_name((CONFIG, ENTRY))) {
        let key = entry.attribute((CONFIG, "name")).ok_or(Error::InvalidXml)?;
        if entries.insert(key, entry).is_some() {
            return Err(Error::InvalidPackage);
        }
    }
    Ok(entries)
}

fn items<'a, 'i>(entry: Node<'a, 'i>) -> Result<BTreeMap<&'a str, Node<'a, 'i>>> {
    let mut result = BTreeMap::new();
    for item in entry.children().filter(|n| n.has_tag_name((CONFIG, ITEM))) {
        if let Some(key) = item.attribute((CONFIG, "name"))
            && matches!(
                key,
                H_MODE
                    | V_MODE
                    | H_POS
                    | V_POS
                    | RIGHT
                    | BOTTOM
                    | X_EMU
                    | Y_EMU
                    | ROW_EMU
                    | COL_EMU
            )
            && result.insert(key, item).is_some()
        {
            return Err(Error::InvalidPackage);
        }
    }
    Ok(result)
}

fn decode(entry: Node<'_, '_>) -> Result<View> {
    let items = items(entry)?;
    let value = |key: &str| -> Result<Option<u64>> {
        items
            .get(key)
            .map(|item| {
                let raw = item.text().ok_or(Error::InvalidXml)?;
                raw.trim().parse::<u64>().map_err(|_| Error::InvalidXml)
            })
            .transpose()
    };
    let mut view = View {
        rows: value(ROW_EMU)?,
        columns: value(COL_EMU)?,
        ..View::default()
    };
    let mode_x = value(H_MODE)?.unwrap_or(0);
    let mode_y = value(V_MODE)?.unwrap_or(0);
    let x_emu = value(X_EMU)?.unwrap_or(0);
    let y_emu = value(Y_EMU)?.unwrap_or(0);
    if mode_x == 0 && mode_y == 0 {
        if x_emu != 0 || y_emu != 0 {
            view.panes = GridPanes::Split { x_emu, y_emu };
        }
    } else if matches!(mode_x, 0 | 2) && matches!(mode_y, 0 | 2) && x_emu == 0 && y_emu == 0 {
        let frozen = |mode, key: &str| -> Result<u32> {
            if mode == 0 {
                return Ok(0);
            }
            u32::try_from(value(key)?.ok_or(Error::InvalidXml)?).map_err(|_| Error::Limit)
        };
        let rows = frozen(mode_y, V_POS)?;
        let columns = frozen(mode_x, H_POS)?;
        if rows != 0 || columns != 0 {
            view.panes = GridPanes::Frozen { rows, columns };
        }
    } else {
        view.opaque = true;
    }
    Ok(view)
}

pub(super) fn read(parts: &Parts) -> Result<BTreeMap<String, View>> {
    let mut views = BTreeMap::new();
    if parts.contains(PATH) {
        let tree = parse(parts.text(PATH)?)?;
        let (tables, steps) = container(tree.root_element(), false)?;
        if steps == PATHS.len() {
            for (key, entry) in entries(tables)? {
                views.insert(key.to_owned(), decode(entry)?);
            }
        }
    }
    Ok(views)
}

type Items = Vec<(&'static str, &'static str, Option<u64>)>;

fn updates(change: &Change) -> Result<Items> {
    let mut items = Vec::new();
    if change.before.panes != change.after.panes {
        if change.before.opaque {
            return Err(Error::Unrepresentable);
        }
        // Frozen panes use column and row counts. A physical split has no portable ODF distance unit.
        let (columns, rows, x, y) = match change.after.panes {
            GridPanes::Normal => (0, 0, None, None),
            GridPanes::Frozen { rows, columns } => {
                (u64::from(columns), u64::from(rows), None, None)
            }
            GridPanes::Split { x_emu, y_emu } => (0, 0, Some(x_emu), Some(y_emu)),
        };
        for (mode, pos, offset, n) in [
            (H_MODE, H_POS, RIGHT, columns),
            (V_MODE, V_POS, BOTTOM, rows),
        ] {
            items.push((mode, "short", Some(if n == 0 { 0 } else { 2 })));
            items.push((pos, "int", Some(n)));
            if n > 0 || matches!(change.before.panes, GridPanes::Frozen { .. }) {
                items.push((offset, "int", Some(n)));
            }
        }
        items.push((X_EMU, "long", x));
        items.push((Y_EMU, "long", y));
    }
    if change.before.rows != change.after.rows {
        items.push((ROW_EMU, "long", change.after.rows));
    }
    if change.before.columns != change.after.columns {
        items.push((COL_EMU, "long", change.after.columns));
    }
    Ok(items)
}

fn patch(change: &Change, entry: Option<Node<'_, '_>>, edits: &mut Edits) -> Result<String> {
    let previous = entry.map(items).transpose()?.unwrap_or_default();
    let mut added = String::new();
    for (name, kind, value) in updates(change)? {
        if let Some(&item) = previous.get(name) {
            if item.children().any(|n| !n.is_text()) {
                return Err(Error::Unrepresentable);
            }
            if let Some(value) = value {
                if !matches!(
                    item.attribute((CONFIG, "type")),
                    Some("int" | "short" | "long")
                ) {
                    return Err(Error::Unrepresentable);
                }
                if item.attribute((CONFIG, "type")) == Some("short") && value > i16::MAX as u64 {
                    let kind = item
                        .attribute_node((CONFIG, "type"))
                        .ok_or(Error::InvalidXml)?;
                    edits.replace(kind.range_value(), "long".to_owned());
                }
                edits.set_inner(item, value.to_string())?;
            } else if item
                .attributes()
                .all(|a| a.namespace() == Some(CONFIG) && matches!(a.name(), "name" | "type"))
            {
                edits.replace(item.range(), String::new());
            } else {
                return Err(Error::Unrepresentable);
            }
        } else if let Some(value) = value {
            append(
                &mut added,
                &format!(
                    r#"<config:config-item xmlns:config="{CONFIG}" config:name="{name}" config:type="{kind}">{value}</config:config-item>"#
                ),
            )?;
        }
    }
    if let Some(entry) = entry {
        let old = entry
            .attribute_node((CONFIG, "name"))
            .ok_or(Error::InvalidPackage)?;
        if old.value() != change.name {
            edits.replace(old.range_value(), escape(&change.name)?);
        }
        if !added.is_empty() {
            edits.append(entry, added)?;
        }
        Ok(String::new())
    } else if added.is_empty() {
        Ok(String::new())
    } else {
        let name = escape(&change.name)?;
        Ok(format!(
            r#"<config:config-item-map-entry xmlns:config="{CONFIG}" config:name="{name}">{added}</config:config-item-map-entry>"#
        ))
    }
}

fn wrap(mut xml: String, steps: usize) -> Result<String> {
    for &(ns, tag, key) in PATHS[steps..].iter().rev() {
        let prefix = if ns == OFFICE { "office" } else { "config" };
        let attr = key
            .map(|name| format!(r#" config:name="{name}""#))
            .unwrap_or_default();
        let extra = if key == Some("ooo:view-settings") {
            format!(r#" xmlns:ooo="{OFFICE_SETTINGS}""#)
        } else {
            String::new()
        };
        xml =
            format!(r#"<{prefix}:{tag} xmlns:{prefix}="{ns}"{attr}{extra}>{xml}</{prefix}:{tag}>"#);
        if xml.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
    }
    Ok(xml)
}

fn add_manifest(parts: &mut Parts) -> Result<()> {
    let index = parts.text(INDEX)?;
    let tree = parse(index)?;
    let root = tree.root_element();
    if optional_entry(root, PATH)?.is_some() {
        return Err(Error::InvalidPackage);
    }
    let mut edits = Edits::default();
    edits.append(root, format!(r#"<manifest:file-entry xmlns:manifest="{MANIFEST}" manifest:full-path="{PATH}" manifest:media-type="text/xml"/>"#))?;
    parts.set(INDEX, edits.apply(index)?)
}

pub(super) fn write(
    before: Option<&Model>,
    model: &Model,
    out: &mut Parts,
    version: &str,
    changes: Vec<Change>,
) -> Result<()> {
    let mut removed = BTreeSet::new();
    if let Some(before) = before {
        for &id in before.order() {
            if model.sheet(id).is_none()
                && let Some(previous) = before.sheet(id)
            {
                removed.insert(previous.name.as_str());
            }
        }
    }
    if changes.is_empty() && (removed.is_empty() || !out.contains(PATH)) {
        return Ok(());
    }
    let fresh = !out.contains(PATH);
    let blank = format!(
        r#"<office:document-settings xmlns:office="{OFFICE}" office:version="{version}"/>"#
    );
    let source = if fresh { &blank } else { out.text(PATH)? };
    let tree = parse(source)?;
    let (container, steps) = container(tree.root_element(), true)?;
    let entries = if steps == PATHS.len() {
        entries(container)?
    } else {
        BTreeMap::new()
    };
    let mut edits = Edits::default();
    let mut extra = String::new();
    for &name in &removed {
        if let Some(node) = entries.get(name) {
            edits.replace(node.range(), String::new());
        }
    }
    let previous_names: BTreeSet<_> = changes.iter().filter_map(|c| c.old.as_deref()).collect();
    for change in &changes {
        let entry = change
            .old
            .as_deref()
            .and_then(|key| entries.get(key))
            .copied();
        if entries.contains_key(change.name.as_str())
            && !removed.contains(change.name.as_str())
            && !previous_names.contains(change.name.as_str())
        {
            return Err(Error::Unrepresentable);
        }
        append(&mut extra, &patch(change, entry, &mut edits)?)?;
    }
    let view = if steps == PATHS.len() {
        container.parent_element()
    } else {
        (steps + 1 == PATHS.len()).then_some(container)
    };
    if let Some(view) = view {
        for item in view.children().filter(|n| {
            n.has_tag_name((CONFIG, ITEM)) && n.attribute((CONFIG, "name")) == Some("ActiveTable")
        }) {
            let Some(old) = item.text() else { continue };
            let name = if removed.contains(old) {
                model
                    .order()
                    .iter()
                    .filter_map(|&id| model.sheet(id))
                    .find(|s| s.visibility == eoc_model::SheetVisibility::Visible)
                    .map(|s| s.name.as_str())
            } else {
                changes
                    .iter()
                    .find(|c| c.old.as_deref() == Some(old))
                    .map(|c| c.name.as_str())
            };
            if let Some(name) = name
                && name != old
            {
                if item.children().any(|n| !n.is_text()) {
                    return Err(Error::Unrepresentable);
                }
                edits.set_inner(item, escape(name)?)?;
            }
        }
    }
    if !extra.is_empty() {
        edits.append(container, wrap(extra, steps)?)?;
    }
    let xml = edits.apply(source)?;
    if xml != source {
        parse(&xml)?;
        if fresh {
            add_manifest(out)?;
            out.add(PATH, xml)?;
        } else {
            out.set(PATH, xml)?;
        }
    }
    Ok(())
}
