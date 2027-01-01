mod columns;
mod look;
mod numbers;
pub(super) use look::{Colors, INDENT, Looks};
pub(super) use numbers::Numbers;
pub(crate) use numbers::builtin;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    CellAlignment, CellBorders, CellDirection, CellLook, Model, Object, Table, WorksheetGrid,
};
use roxmltree::Node;

use super::constraints::{Formats, formats};
use super::{
    COLUMNS, ROWS, cells, child, children, number, rows_from, touches, tracks, update, worksheets,
};
use crate::opc::{Opc, attach_part, picture::set_attribute};
use crate::xml::blocks::{Blocks, List};
use crate::xml::{Edits, parse};
use crate::{Conformance, Error, MAX_EXPANDED_BYTES, Parts, Result};

const MEDIA_TYPE: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml";
type Address = (u32, u32);

// The parity of the two sets of non-overlapping rectangles gives just the changed cells.
fn differences(
    ranges: impl Iterator<Item = (Range<u32>, Range<u32>)>,
    changes: &mut BTreeSet<Address>,
) -> Result<()> {
    let mut events = BTreeMap::<u32, Vec<Range<u32>>>::new();
    for (r, c) in ranges {
        events.entry(r.start).or_default().push(c.clone());
        events.entry(r.end).or_default().push(c);
    }
    let mut edges = BTreeSet::<u32>::new();
    let mut start = 0;
    for (end, cols) in events {
        let mut points = edges.iter();
        while let Some(&left) = points.next() {
            let &right = points.next().ok_or(Error::InvalidRange)?;
            if u64::from(end - start) * u64::from(right - left) > (MAX_EXPANDED_BYTES / 96) as u64 {
                return Err(Error::Limit);
            }
            for r in start..end {
                for c in left..right {
                    changes.insert((r, c));
                    if changes.len() > MAX_EXPANDED_BYTES / 96 {
                        return Err(Error::Limit);
                    }
                }
            }
        }
        for c in cols {
            for point in [c.start, c.end] {
                if !edges.insert(point) {
                    edges.remove(&point);
                }
            }
        }
        start = end;
    }
    Ok(())
}

fn changed(actual: &WorksheetGrid, wanted: &WorksheetGrid) -> Result<BTreeSet<Address>> {
    let mut keys = BTreeSet::new();
    differences(actual.bold_ranges().chain(wanted.bold_ranges()), &mut keys)?;
    differences(actual.wrapped().chain(wanted.wrapped()), &mut keys)?;
    differences(actual.unlocked().chain(wanted.unlocked()), &mut keys)?;
    differences(actual.concealed().chain(wanted.concealed()), &mut keys)?;
    for direction in [
        CellDirection::RightToLeft,
        CellDirection::TopToBottom,
        CellDirection::BottomToTop,
    ] {
        differences(
            actual
                .directions()
                .chain(wanted.directions())
                .filter_map(|(r, c, v)| (v == direction).then_some((r, c))),
            &mut keys,
        )?;
    }
    let mut looks = BTreeMap::<&CellLook, Vec<_>>::new();
    for (rows, columns, look) in actual.looks().chain(wanted.looks()) {
        looks.entry(look).or_default().push((rows, columns));
    }
    for ranges in looks.into_values() {
        differences(ranges.into_iter(), &mut keys)?;
    }
    Ok(keys)
}

fn fresh(ns: &str) -> String {
    format!(
        r#"<styleSheet xmlns="{ns}"><fonts count="1"><font/></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border/></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/></cellXfs></styleSheet>"#
    )
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct Format {
    index: u32,
    wrap: bool,
    bold: bool,
    reading: u8,
    rotation: u8,
    locked: bool,
    concealed: bool,
    number: u32,
    look: Option<Arc<CellLook>>,
}

/// Records already chosen for the lists of a changed cell format.
#[derive(Default)]
struct Records {
    font: Option<u32>,
    fill: Option<u32>,
    borders: Option<u32>,
}

fn direction(value: CellDirection) -> (u8, u8) {
    match value {
        CellDirection::LeftToRight => (0, 0),
        CellDirection::RightToLeft => (2, 0),
        CellDirection::BottomToTop => (0, 90),
        CellDirection::TopToBottom => (0, 180),
    }
}

impl Format {
    fn for_cell(index: u32, grid: &WorksheetGrid, r: u32, c: u32) -> Self {
        let (reading, rotation) = direction(grid.direction(r, c));
        Self {
            index,
            number: 0,
            wrap: grid.is_wrapped(r, c),
            bold: grid.is_bold(r, c),
            reading,
            rotation,
            locked: grid.is_locked(r, c),
            concealed: grid.is_concealed(r, c),
            look: grid.look(r, c).cloned().map(Arc::new),
        }
    }

    fn existing(index: u32, formats: &Formats<'_>) -> Self {
        let (reading, rotation) =
            direction(formats.directions.get(&index).copied().unwrap_or_default());
        Self {
            index,
            number: formats.numbers.id(index),
            wrap: formats.wrapped.contains(&index),
            bold: formats.bold.contains(&index),
            reading,
            rotation,
            locked: !formats.unlocked.contains(&index),
            concealed: formats.concealed.contains(&index),
            look: formats.looks.get(index).cloned(),
        }
    }

    fn borders(&self) -> CellBorders {
        self.look
            .as_ref()
            .map(|look| look.borders)
            .unwrap_or_default()
    }

    fn alignment(&self) -> CellAlignment {
        self.look
            .as_ref()
            .map(|look| look.alignment)
            .unwrap_or_default()
    }

    fn turn(&self) -> Result<u8> {
        look::rotation(self.rotation, &self.alignment())
    }

    fn encode(&self, xf: Node<'_, '_>, old: &Self, ns: &str, records: Records) -> Result<String> {
        let mut edits = Edits::default();
        let mut extra = String::new();
        let protection = child(xf, "protection")?;
        for (id, apply, key) in [
            (records.font, "applyFont", "fontId"),
            (records.fill, "applyFill", "fillId"),
            (records.borders, "applyBorder", "borderId"),
        ] {
            if let Some(id) = id {
                set_attribute(xf, apply, "1", &mut edits)?;
                set_attribute(xf, key, &id.to_string(), &mut edits)?;
            }
        }
        if self.number != old.number {
            set_attribute(xf, "applyNumberFormat", "1", &mut edits)?;
            set_attribute(xf, "numFmtId", &self.number.to_string(), &mut edits)?;
        }
        let aligned = look::attributes(&old.alignment(), &self.alignment())?;
        let (before, after) = (old.turn()?, self.turn()?);
        let turned = (old.reading, before) != (self.reading, after);
        if old.wrap != self.wrap || turned || !aligned.is_empty() {
            set_attribute(xf, "applyAlignment", "1", &mut edits)?;
            let wrap = u8::from(self.wrap);
            if let Some(align) = child(xf, "alignment")? {
                if align.parent() != Some(xf) {
                    return Err(Error::Unrepresentable);
                }
                if old.wrap != self.wrap {
                    set_attribute(align, "wrapText", &wrap.to_string(), &mut edits)?;
                }
                for (key, value) in &aligned {
                    set_attribute(align, key, value, &mut edits)?;
                }
                if turned {
                    set_attribute(align, "readingOrder", &self.reading.to_string(), &mut edits)?;
                    set_attribute(align, "textRotation", &after.to_string(), &mut edits)?;
                }
            } else {
                let aligned: String = aligned
                    .iter()
                    .map(|(key, value)| format!(r#" {key}="{value}""#))
                    .collect();
                let node = format!(
                    r#"<alignment xmlns="{ns}"{aligned} wrapText="{wrap}" readingOrder="{}" textRotation="{after}"/>"#,
                    self.reading
                );
                if let Some(at) = protection {
                    let pos = at.range().start;
                    edits.replace(pos..pos, node);
                } else {
                    extra.push_str(&node);
                }
            }
        }
        if (old.locked, old.concealed) != (self.locked, self.concealed) {
            set_attribute(xf, "applyProtection", "1", &mut edits)?;
            let (locked, hidden) = (u8::from(self.locked), u8::from(self.concealed));
            if let Some(n) = protection {
                if n.parent() != Some(xf) {
                    return Err(Error::Unrepresentable);
                }
                set_attribute(n, "locked", &locked.to_string(), &mut edits)?;
                // It may say something that did not apply until now.
                if self.concealed || n.has_attribute("hidden") {
                    set_attribute(n, "hidden", &hidden.to_string(), &mut edits)?;
                }
            } else {
                let hidden = if self.concealed { r#" hidden="1""# } else { "" };
                extra.push_str(&format!(
                    r#"<protection xmlns="{ns}" locked="{locked}"{hidden}/>"#
                ));
            }
        }
        if !extra.is_empty() {
            if let Some(ext) = child(xf, "extLst")? {
                let pos = ext.range().start;
                edits.replace(pos..pos, extra);
            } else {
                edits.append(xf, extra)?;
            }
        }
        edits.apply_node(xf)
    }
}

struct FontList<'a, 'i> {
    container: Option<Node<'a, 'i>>,
    fonts: Vec<Node<'a, 'i>>,
    added: BTreeMap<(u32, bool), u32>,
    extra: String,
}

impl<'a, 'i> FontList<'a, 'i> {
    fn read(root: Node<'a, 'i>) -> Result<Self> {
        let container = child(root, "fonts")?;
        let fonts = container
            .into_iter()
            .flat_map(|list| children(list, "font"))
            .collect();
        Ok(Self {
            container,
            fonts,
            added: BTreeMap::new(),
            extra: String::new(),
        })
    }

    fn index(&mut self, source: u32, bold: bool, ns: &str) -> Result<u32> {
        if let Some(&id) = self.added.get(&(source, bold)) {
            return Ok(id);
        }
        let index = self.fonts.len().max(1) + self.added.len();
        if index >= u16::MAX as usize {
            return Err(Error::Limit);
        }
        let value = u8::from(bold);
        let property = format!(r#"<b xmlns="{ns}" val="{value}"/>"#);
        let xml = if let Some(&font) = self.fonts.get(source as usize) {
            if font.parent() != self.container {
                return Err(Error::Unrepresentable);
            }
            let mut edits = Edits::default();
            if let Some(weight) = child(font, "b")? {
                if weight.parent() != Some(font) {
                    return Err(Error::Unrepresentable);
                }
                set_attribute(weight, "val", &value.to_string(), &mut edits)?;
            } else {
                edits.append(font, property)?;
            }
            edits.apply_node(font)?
        } else if source == 0 && self.fonts.is_empty() {
            if self.added.is_empty() {
                self.extra = format!(r#"<font xmlns="{ns}"/>"#);
            }
            format!(r#"<font xmlns="{ns}">{property}</font>"#)
        } else {
            return Err(Error::Unrepresentable);
        };
        if xml.len() > MAX_EXPANDED_BYTES - self.extra.len() {
            return Err(Error::Limit);
        }
        self.extra.push_str(&xml);
        self.added.insert((source, bold), index as u32);
        Ok(index as u32)
    }

    fn append(&self, root: Node<'_, '_>, ns: &str, edits: &mut Edits) -> Result<()> {
        if self.added.is_empty() {
            return Ok(());
        }
        let count = self.fonts.len().max(1) + self.added.len();
        if let Some(list) = self.container {
            if list.parent() != Some(root) {
                return Err(Error::Unrepresentable);
            }
            set_attribute(list, "count", &count.to_string(), edits)?;
            edits.append(list, self.extra.clone())?;
        } else {
            let pos = root
                .children()
                .find(|n| n.is_element() && !n.has_tag_name((ns, "numFmts")))
                .ok_or(Error::InvalidXml)?
                .range()
                .start;
            edits.replace(
                pos..pos,
                format!(
                    r#"<fonts xmlns="{ns}" count="{count}">{}</fonts>"#,
                    self.extra
                ),
            );
        }
        Ok(())
    }
}

struct StyleList<'a, 'i> {
    container: Option<Node<'a, 'i>>,
    nodes: Vec<Node<'a, 'i>>,
    added: BTreeMap<Format, u32>,
    extra: String,
    formats: Formats<'a>,
    numbers: numbers::Added,
    fonts: FontList<'a, 'i>,
    lists: look::Lists<'a, 'i>,
    ns: &'a str,
}

impl StyleList<'_, '_> {
    fn index(&mut self, format: Format) -> Result<u32> {
        let base = Format::existing(format.index, &self.formats);
        if format == base {
            return Ok(base.index);
        }
        if let Some(&index) = self.added.get(&format) {
            return Ok(index);
        }
        let xf = self
            .nodes
            .get(format.index as usize)
            .ok_or(Error::Unrepresentable)?;
        if xf.parent() != self.container {
            return Err(Error::Unrepresentable);
        }
        let index = self.nodes.len() + self.added.len();
        if index >= 65_490 {
            return Err(Error::Limit);
        }
        let mut records = Records::default();
        if base.bold != format.bold {
            let id = self.formats.faces[format.index as usize];
            records.font = Some(self.fonts.index(id, format.bold, self.ns)?);
        }
        let looks = &self.formats.looks;
        let fill = |format: &Format| format.look.as_ref().and_then(|look| look.fill.clone());
        let filled = fill(&format);
        if fill(&base) != filled {
            records.fill = Some(self.lists.fill(looks, filled.as_ref(), self.ns)?);
        }
        let (old, new) = (base.borders(), format.borders());
        if old != new {
            let source = looks.border(format.index);
            records.borders = Some(self.lists.borders(looks, source, &old, &new, self.ns)?);
        }
        let data = format.encode(*xf, &base, self.ns, records)?;
        if data.len() > MAX_EXPANDED_BYTES - self.extra.len() {
            return Err(Error::Limit);
        }
        self.extra.push_str(&data);
        self.added.insert(format, index as u32);
        Ok(index as u32)
    }

    fn apply(&self) -> Result<String> {
        let list = self.container.ok_or(Error::Unrepresentable)?;
        let mut edits = Edits::default();
        set_attribute(
            list,
            "count",
            &(self.nodes.len() + self.added.len()).to_string(),
            &mut edits,
        )?;
        edits.append(list, self.extra.clone())?;
        self.numbers
            .append(list.document().root_element(), self.ns, &mut edits)?;
        self.fonts
            .append(list.document().root_element(), self.ns, &mut edits)?;
        self.lists
            .append(list.document().root_element(), self.ns, &mut edits)?;
        edits.apply(list.document().input_text())
    }
}

/// Whether the source cells already carry every format of the target.
fn same_formats(source: &str, old: &Table, target: &Table) -> bool {
    let empty = WorksheetGrid::default();
    let grid = target.grid().unwrap_or(&empty);
    if old.grid().unwrap_or(&empty) != grid {
        return false;
    }
    // A new cell under a styled track needs the style on the cell itself.
    let styled = source.contains("customFormat") || source.contains("style=");
    old.changed_cells(target).all(|(r, c)| {
        old.number_format(r, c) == target.number_format(r, c)
            && (target.cell(r, c).is_none() || old.cell(r, c).is_some() || {
                let plain = Format::for_cell(0, grid, r, c)
                    == Format {
                        index: 0,
                        number: 0,
                        wrap: false,
                        bold: false,
                        reading: 0,
                        rotation: 0,
                        locked: true,
                        concealed: false,
                        look: None,
                    };
                !styled && plain && target.number_format(r, c).is_none()
            })
    })
}

fn patch(
    source: &str,
    old: Option<&Table>,
    target: &Table,
    styles: &mut StyleList<'_, '_>,
) -> Result<Option<String>> {
    if old.is_some_and(|old| same_formats(source, old, target)) {
        return Ok(None);
    }
    let empty = WorksheetGrid::default();
    let expected = target.grid().unwrap_or(&empty);
    let body = Blocks::split(source, List::Rows)?;
    let frame = body.frame();
    let doc = body.parse(&frame)?;
    let sheet = doc.root_element();
    let mut observed = tracks::formats(source, &mut styles.formats)?;
    let columns = columns::changes(sheet, observed.grid().unwrap_or(&empty), expected, styles)?;
    if !columns.is_empty() {
        let preview = tracks::style_columns(source, styles.ns, &columns)?;
        let xf = styles.apply()?;
        let tree = parse(&xf)?;
        let mut projected = formats(Some(tree.root_element()))?;
        projected.looks.set_colors(styles.formats.looks.colors());
        observed = tracks::formats(&preview, &mut projected)?;
    }
    let actual = observed.grid().unwrap_or(&empty);
    let mut required = changed(actual, expected)?;
    observed
        .number_format_changes(target, MAX_EXPANDED_BYTES, |rs, cs, _| {
            let max = MAX_EXPANDED_BYTES / 96;
            if rs.len().saturating_mul(cs.len()) > max.saturating_sub(required.len()) {
                return Err(eoc_model::TableError::ResourceLimit);
            }
            for row in rs {
                required.extend(cs.clone().map(|c| (row, c)));
            }
            Ok(())
        })
        .map_err(|e| match e {
            eoc_model::TableError::ResourceLimit => Error::Limit,
            _ => Error::Table(e),
        })?;
    let inherited = children(sheet, "cols")
        .any(|list| children(list, "col").any(|col| col.has_attribute("style")))
        || source.contains("customFormat");
    if inherited {
        for ((r, c), _) in target.cells() {
            if old.is_none_or(|t| t.cell(r, c).is_none()) {
                required.insert((r, c));
            }
        }
    }
    if required.is_empty() {
        return if columns.is_empty() {
            Ok(None)
        } else {
            Ok(Some(tracks::style_columns(source, styles.ns, &columns)?))
        };
    }
    let text = update::blanks(source, styles.ns, &required)?;
    let body = Blocks::split(&text, List::Rows)?;
    let frame = body.frame();
    let doc = body.parse(&frame)?;
    let mut edits = Edits::default();
    let mut touched = required.iter().map(|key| key.0).collect::<Vec<_>>();
    touched.dedup();
    body.edit(
        doc.root_element(),
        &mut edits,
        touches(&touched),
        |block, edits| {
            let sheet = block.sheet;
            let data = child(sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
            let mut next = block.first;
            for row in rows_from(data, block.first) {
                let (r, node) = row?;
                next = r + 1;
                for cell in cells(node, r) {
                    let (c, cell) = cell?;
                    if !required.remove(&(r, c)) {
                        continue;
                    }
                    let own = cell.attribute("s").map(number).transpose()?;
                    let index = if let Some(index) = own {
                        index
                    } else if old.is_none_or(|t| t.cell(r, c).is_none()) {
                        tracks::inherited_style(sheet, node, c)?.unwrap_or(0)
                    } else {
                        0
                    };
                    let mut wanted = Format::for_cell(index, expected, r, c);
                    let code = target.number_format(r, c);
                    wanted.number = if code
                        == styles
                            .formats
                            .numbers
                            .code(styles.formats.numbers.id(index))
                    {
                        styles.formats.numbers.id(index)
                    } else {
                        styles.numbers.resolve(&styles.formats.numbers, code)?
                    };
                    if !wanted.locked && !actual.is_locked(r, c) {
                        wanted.locked = !styles.formats.unlocked.contains(&index);
                    }
                    let resolved = styles.index(wanted)?;
                    if resolved != own.unwrap_or(0) {
                        set_attribute(cell, "s", &resolved.to_string(), edits)?;
                    }
                }
            }
            Ok(next)
        },
    )?;
    if !required.is_empty() {
        return Err(Error::Unrepresentable);
    }
    let mut text = edits.apply(&text)?;
    if !columns.is_empty() {
        text = tracks::style_columns(&text, styles.ns, &columns)?;
    }
    Ok(Some(text))
}

pub(crate) fn write(before: &Model, after: &Model, out: &mut Parts) -> Result<()> {
    let baseline = out.clone();
    let book = Opc::open(&baseline)?;
    let ns = book.class.sheet();
    let (_, paths) = worksheets(&book)?;
    if paths.len() != after.order().len() {
        return Err(Error::InvalidPackage);
    }
    let path = book.single_related(book.main, "styles")?;
    let default = fresh(ns);
    let raw = match path.as_deref() {
        Some(file) => baseline.text(file)?,
        None => &default,
    };
    let tree = parse(raw)?;
    let root = tree.root_element();
    let container = child(root, "cellXfs")?;
    let nodes = container
        .into_iter()
        .flat_map(|list| children(list, "xf"))
        .collect();
    let mut styles = StyleList {
        container,
        nodes,
        added: BTreeMap::new(),
        extra: String::new(),
        formats: formats(Some(root))?,
        numbers: numbers::Added::default(),
        fonts: FontList::read(root)?,
        lists: look::Lists::read(root, ns, book.class == Conformance::Strict)?,
        ns,
    };
    let colors = Colors::read(&book, Some(root))?;
    styles.formats.looks.set_colors(colors.clone());
    let mut modified = Vec::new();
    for (&id, file) in after.order().iter().zip(paths) {
        let Object::Table(t) = after.object(id)? else {
            return Err(Error::Unrepresentable);
        };
        let source = after.copy_source(id).unwrap_or(id);
        let old = match before.object(source) {
            Ok(Object::Table(t)) => Some(t),
            Err(eoc_model::ModelError::MissingObject(_)) => None,
            _ => return Err(Error::Unrepresentable),
        };
        if old == Some(t) {
            continue;
        }
        // Merged outlines belong to the outer cells in this format.
        let mut wanted = std::borrow::Cow::Borrowed(t);
        if t.grid().is_some_and(|grid| grid.anchor_borders) {
            *wanted.to_mut().grid_mut() = t.with_anchor_borders(false)?.0;
        }
        if let Some(content) = patch(baseline.text(&file)?, old, &wanted, &mut styles)? {
            out.set(&file, content)?;
            modified.push((file, wanted));
        }
    }
    let dxfs = super::annotations::Differentials::output(Some(root), ns, after)?;
    if !styles.added.is_empty() || dxfs.changed() {
        let raw = if styles.added.is_empty() {
            raw.to_owned()
        } else {
            styles.apply()?
        };
        let xml = dxfs.apply(raw)?;
        if let Some(path) = path {
            out.set(&path, xml)?;
        } else {
            attach_part(
                &book,
                out,
                book.main,
                "styles",
                "xml",
                MEDIA_TYPE,
                xml.into_bytes(),
            )?;
        }
    }
    if !modified.is_empty() {
        let check = Opc::open(out)?;
        let tree = check.styles()?;
        let mut formats = formats(tree.as_ref().map(roxmltree::Document::root_element))?;
        formats.looks.set_colors(colors);
        let empty = WorksheetGrid::default();
        for (file, table) in modified {
            let check = tracks::formats(out.text(&file)?, &mut formats)?;
            let grid = check.grid().unwrap_or(&empty);
            if !check.same_number_formats(&table, MAX_EXPANDED_BYTES)? {
                return Err(Error::Unrepresentable);
            }
            if !changed(grid, table.grid().unwrap_or(&empty))?.is_empty() {
                return Err(Error::Unrepresentable);
            }
        }
    }
    Ok(())
}
