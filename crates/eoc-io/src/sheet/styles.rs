mod columns;
mod numbers;
pub(super) use numbers::Numbers;
pub(crate) use numbers::builtin;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{CellDirection, Model, Object, Table, WorksheetGrid};
use roxmltree::Node;

use super::constraints::{Formats, formats};
use super::{COLUMNS, ROWS, cells, child, children, number, rows, tracks, update, worksheets};
use crate::opc::{Opc, attach_part, picture::set_attribute};
use crate::xml::{Edits, parse};
use crate::{Error, MAX_EXPANDED_BYTES, Parts, Result};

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
    Ok(keys)
}

fn fresh(ns: &str) -> String {
    format!(
        r#"<styleSheet xmlns="{ns}"><fonts count="1"><font/></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border/></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/></cellXfs></styleSheet>"#
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct Format {
    index: u32,
    wrap: bool,
    bold: bool,
    reading: u8,
    rotation: u8,
    locked: bool,
    number: u32,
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
        }
    }

    fn encode(self, xf: Node<'_, '_>, old: Self, ns: &str, face: Option<u32>) -> Result<String> {
        let mut edits = Edits::default();
        let mut extra = String::new();
        let protection = child(xf, "protection")?;
        if let Some(face) = face {
            set_attribute(xf, "applyFont", "1", &mut edits)?;
            set_attribute(xf, "fontId", &face.to_string(), &mut edits)?;
        }
        if self.number != old.number {
            set_attribute(xf, "applyNumberFormat", "1", &mut edits)?;
            set_attribute(xf, "numFmtId", &self.number.to_string(), &mut edits)?;
        }
        if old.wrap != self.wrap || (old.reading, old.rotation) != (self.reading, self.rotation) {
            set_attribute(xf, "applyAlignment", "1", &mut edits)?;
            let wrap = u8::from(self.wrap);
            if let Some(align) = child(xf, "alignment")? {
                if align.parent() != Some(xf) {
                    return Err(Error::Unrepresentable);
                }
                if old.wrap != self.wrap {
                    set_attribute(align, "wrapText", &wrap.to_string(), &mut edits)?;
                }
                if (old.reading, old.rotation) != (self.reading, self.rotation) {
                    set_attribute(align, "readingOrder", &self.reading.to_string(), &mut edits)?;
                    set_attribute(
                        align,
                        "textRotation",
                        &self.rotation.to_string(),
                        &mut edits,
                    )?;
                }
            } else {
                let node = format!(
                    r#"<alignment xmlns="{ns}" wrapText="{wrap}" readingOrder="{}" textRotation="{}"/>"#,
                    self.reading, self.rotation
                );
                if let Some(at) = protection {
                    let pos = at.range().start;
                    edits.replace(pos..pos, node);
                } else {
                    extra.push_str(&node);
                }
            }
        }
        if old.locked != self.locked {
            set_attribute(xf, "applyProtection", "1", &mut edits)?;
            let locked = u8::from(self.locked);
            if let Some(n) = protection {
                if n.parent() != Some(xf) {
                    return Err(Error::Unrepresentable);
                }
                set_attribute(n, "locked", &locked.to_string(), &mut edits)?;
            } else {
                extra.push_str(&format!(r#"<protection xmlns="{ns}" locked="{locked}"/>"#));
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
        let face = if base.bold != format.bold {
            let id = self.formats.faces[format.index as usize];
            Some(self.fonts.index(id, format.bold, self.ns)?)
        } else {
            None
        };
        let data = format.encode(*xf, base, self.ns, face)?;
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
        edits.apply(list.document().input_text())
    }
}

fn current(node: Node<'_, '_>, formats: &mut Formats<'_>) -> Result<Table> {
    formats.load(node)?;
    let mut table = Table::new(ROWS, COLUMNS)?;
    tracks::read(node, &mut table, formats)?;
    Ok(table)
}

fn patch(
    source: &str,
    old: Option<&Table>,
    target: &Table,
    styles: &mut StyleList<'_, '_>,
) -> Result<Option<String>> {
    let empty = WorksheetGrid::default();
    let expected = target.grid().unwrap_or(&empty);
    let doc = parse(source)?;
    let sheet = doc.root_element();
    let mut observed = current(sheet, &mut styles.formats)?;
    let columns = columns::changes(sheet, observed.grid().unwrap_or(&empty), expected, styles)?;
    if !columns.is_empty() {
        let preview = tracks::style_columns(sheet, styles.ns, &columns)?;
        let xf = styles.apply()?;
        let tree = parse(&xf)?;
        let mut projected = formats(Some(tree.root_element()))?;
        observed = current(parse(&preview)?.root_element(), &mut projected)?;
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
        || sheet.descendants().any(|node| {
            node.has_tag_name((styles.ns, "row")) && node.has_attribute("customFormat")
        });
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
            Ok(Some(tracks::style_columns(sheet, styles.ns, &columns)?))
        };
    }
    let text = update::blanks(sheet, styles.ns, &required)?;
    let doc = parse(&text)?;
    let sheet = doc.root_element();
    let data = child(sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
    let mut edits = Edits::default();
    for row in rows(data) {
        let (r, node) = row?;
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
                set_attribute(cell, "s", &resolved.to_string(), &mut edits)?;
            }
        }
    }
    if !required.is_empty() {
        return Err(Error::Unrepresentable);
    }
    let mut text = edits.apply(&text)?;
    if !columns.is_empty() {
        text = tracks::style_columns(parse(&text)?.root_element(), styles.ns, &columns)?;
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
        ns,
    };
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
        if let Some(content) = patch(baseline.text(&file)?, old, t, &mut styles)? {
            out.set(&file, content)?;
            modified.push((file, t));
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
        let empty = WorksheetGrid::default();
        for (file, table) in modified {
            let xml = parse(out.text(&file)?)?;
            let check = current(xml.root_element(), &mut formats)?;
            let grid = check.grid().unwrap_or(&empty);
            if !check.same_number_formats(table, MAX_EXPANDED_BYTES)? {
                return Err(Error::Unrepresentable);
            }
            if !changed(grid, table.grid().unwrap_or(&empty))?.is_empty() {
                return Err(Error::Unrepresentable);
            }
        }
    }
    Ok(())
}
