use super::*;
use eoc_model::CellLook;
use std::sync::Arc;
use styles::{CellStyle, Writer};

const DIRECT: u64 = 255;
const NEW: u32 = 32;

/// Packed old formats in the low half and new formats in the high half, with the look above bit 8.
fn half(bits: u64, shift: u32) -> CellStyle {
    let n = (bits >> shift) as u32;
    CellStyle {
        wrap: n & 1 != 0,
        bold: n & 16 != 0,
        unlocked: n & 2 != 0,
        concealed: n & 32 != 0,
        direction: CellReading::new(
            match n & 12 {
                4 => Some(CellDirection::TopToBottom),
                8 => Some(CellDirection::BottomToTop),
                _ => None,
            },
            (n & 192 != 0).then_some(n & 128 != 0),
        ),
        look: n >> 8,
    }
}

fn same(bits: u64) -> bool {
    bits as u32 == (bits >> NEW) as u32
}

#[derive(Default)]
pub(super) struct Cells<'a> {
    events: BTreeMap<u32, BTreeMap<u32, u64>>,
    active: BTreeMap<u32, u64>,
    changes: BTreeMap<u32, (u32, u64)>,
    looks: Vec<Arc<CellLook>>,
    breaks: BTreeSet<u32>,
    defaults: BTreeMap<u32, Option<&'a str>>,
    formats: numbers::Formats,
    bindings: rules::Bindings,
    current: u32,
    remaining: usize,
}

fn toggle(index: &mut BTreeMap<u32, u64>, edge: u32, value: u64) {
    let current = index.entry(edge).or_default();
    *current ^= value;
    if *current == 0 {
        index.remove(&edge);
    }
}

impl<'a> Cells<'a> {
    pub(super) fn new(
        sheet: Node<'a, '_>,
        old: &WorksheetGrid,
        new: &WorksheetGrid,
        formats: numbers::Formats,
        bindings: rules::Bindings,
    ) -> Result<Self> {
        let mut out = Self {
            formats,
            bindings,
            remaining: MAX_EXPANDED_BYTES / size_of::<(u32, u32)>(),
            ..Self::default()
        };
        let unchanged = old.wrapped().eq(new.wrapped())
            && old.bold_ranges().eq(new.bold_ranges())
            && old.unlocked().eq(new.unlocked())
            && old.concealed().eq(new.concealed())
            && old.directions().eq(new.directions())
            && old.looks().eq(new.looks());
        if unchanged && out.formats.is_empty() && out.bindings.is_empty() {
            return Ok(out);
        }
        for row in out.bindings.rows() {
            out.events.entry(row).or_default();
        }
        for (step, row) in out.formats.rows().enumerate() {
            checkpoint(step + 1)?;
            out.events.entry(row).or_default();
        }
        // Each property is a set of non-overlapping rectangles, so corners suffice for a row sweep.
        let mut known = BTreeMap::<Arc<CellLook>, u32>::new();
        for (grid, shift) in [(old, 0), (new, NEW)] {
            if unchanged {
                break;
            }
            let mut mark = |rows: Range<u32>, cols: Range<u32>, n: u64| -> Result<()> {
                out.remaining = out.remaining.checked_sub(4).ok_or(Error::Limit)?;
                for row in [rows.start, rows.end] {
                    let edges = out.events.entry(row).or_default();
                    toggle(edges, cols.start, n << shift);
                    toggle(edges, cols.end, n << shift);
                }
                Ok(())
            };
            for (rows, cols) in grid.bold_ranges() {
                mark(rows, cols, 16)?;
            }
            for (rows, cols) in grid.wrapped() {
                mark(rows, cols, 1)?;
            }
            for (rows, cols) in grid.unlocked() {
                mark(rows, cols, 2)?;
            }
            for (rows, cols) in grid.concealed() {
                mark(rows, cols, 32)?;
            }
            for (rows, cols, reading) in grid.directions() {
                let turn = match reading.direction() {
                    CellDirection::TopToBottom => 4,
                    CellDirection::BottomToTop => 8,
                    _ => 0,
                };
                let order = match reading.leftward() {
                    None => 0,
                    Some(false) => 64,
                    Some(true) => 128,
                };
                mark(rows, cols, turn | order)?;
            }
            for (rows, cols, look) in grid.looks() {
                let id = match known.get(look) {
                    Some(&id) => id,
                    None => {
                        out.looks.push(look.clone());
                        let id = out.looks.len() as u32;
                        if id >= 1 << 24 {
                            return Err(Error::Limit);
                        }
                        known.insert(look.clone(), id);
                        id
                    }
                };
                mark(rows, cols, u64::from(id) * (DIRECT + 1))?;
            }
        }
        let mut next = 0;
        let mut previous = None;
        for (step, column) in axis(sheet, COLUMN, COLUMN_GROUPS).enumerate() {
            checkpoint(step + 1)?;
            let span = extent(column, COLUMN_REPEAT, &mut next, COLUMNS)?;
            let name = column.attribute((TABLE, DEFAULT));
            if name != previous {
                out.defaults.insert(span.start, name);
                previous = name;
            }
        }
        if previous.is_some() {
            out.defaults.insert(next, None);
        }
        Ok(out)
    }

    pub(super) fn rows(&self) -> impl Iterator<Item = u32> + '_ {
        self.events.keys().copied()
    }

    pub(super) fn equivalent(&self) -> bool {
        self.events
            .values()
            .all(|edges| edges.values().all(|&bits| same(bits)))
    }

    pub(super) fn width(&self) -> u32 {
        self.events
            .values()
            .filter_map(|edges| edges.keys().next_back())
            .copied()
            .chain([self.bindings.width(), self.formats.width()])
            .max()
            .unwrap_or(0)
    }

    fn activate(&mut self, row: u32) -> Result<()> {
        self.current = row;
        let Some(edges) = self.events.remove(&row) else {
            return Ok(());
        };
        for (col, bits) in edges {
            toggle(&mut self.active, col, bits);
        }
        self.changes.clear();
        self.breaks.clear();
        let mut start = None;
        for col in self.bindings.activate(row, &mut self.remaining)? {
            if let Some(lower) = start {
                self.breaks
                    .extend(self.defaults.range(lower..col).map(|(&key, _)| key));
            }
            self.breaks.insert(col);
            start = Some(col);
        }
        for (span, _) in self.formats.active(row) {
            self.breaks.extend([span.start, span.end]);
            self.breaks
                .extend(self.defaults.range(span.clone()).map(|(&key, _)| key));
        }
        let mut previous = 0;
        let mut value = 0u64;
        self.remaining = self
            .remaining
            .checked_sub(self.active.len())
            .ok_or(Error::Limit)?;
        for (&col, &bits) in &self.active {
            if !same(value) {
                self.changes.insert(previous, (col, value));
                self.breaks.extend([previous, col]);
                self.breaks
                    .extend(self.defaults.range(previous..col).map(|(&key, _)| key));
            }
            previous = col;
            value ^= bits;
        }
        Ok(())
    }

    fn style(
        &self,
        row: Option<Node<'_, '_>>,
        cell: Option<Node<'_, '_>>,
        at: u32,
        styles: &mut Writer<'_, '_, '_>,
    ) -> Result<Option<String>> {
        let delta = self
            .changes
            .range(..=at)
            .next_back()
            .and_then(|(_, &(end, delta))| (at < end).then_some(delta));
        let code = self.formats.code(self.current, at);
        let maps = self.bindings.maps(at);
        if delta.is_none() && code.is_none() && maps.is_none() {
            return Ok(None);
        }
        let delta = delta.unwrap_or(0);
        let (before, after) = (half(delta, 0), half(delta, NEW));
        let plain = CellLook::default();
        let looks = [before.look, after.look].map(|id| {
            id.checked_sub(1)
                .and_then(|index| self.looks.get(index as usize))
                .map_or(&plain, |look| &**look)
        });
        let base = cell
            .and_then(|c| c.attribute((TABLE, "style-name")))
            .or_else(|| row.and_then(|node| node.attribute((TABLE, DEFAULT))))
            .or_else(|| {
                self.defaults
                    .range(..=at)
                    .next_back()
                    .and_then(|(_, name)| *name)
            });
        styles
            .cell(base, before, after, looks, code, maps)
            .map(Some)
    }

    pub(super) fn emit(
        &mut self,
        row: Option<Node<'_, '_>>,
        at: u32,
        styles: &mut Writer<'_, '_, '_>,
        edits: &mut Edits,
    ) -> Result<String> {
        self.activate(at)?;
        let Some(&end) = self.breaks.last() else {
            return Ok(String::new());
        };
        let mut next = 0;
        if let Some(row) = row {
            for (step, cell) in cells(row).enumerate() {
                checkpoint(step + 1)?;
                let span = extent(cell, COLUMN_REPEAT, &mut next, COLUMNS)?;
                if span.start >= end {
                    break;
                }
                let mut xml = String::new();
                let mut changed = false;
                for segment in segments(span.clone(), &self.breaks) {
                    let mut local = Edits::default();
                    if segment != span {
                        repeat(cell, COLUMN_REPEAT, &segment, &mut local)?;
                        changed = true;
                    }
                    if let Some(name) = self.bindings.validation(segment.start) {
                        styles::attr(cell, TABLE, "content-validation-name", name, &mut local)?;
                        changed = true;
                    }
                    if let Some(name) = self.style(Some(row), Some(cell), segment.start, styles)? {
                        styles::attr(cell, TABLE, "style-name", Some(&name), &mut local)?;
                        changed = true;
                    }
                    if changed {
                        append(&mut xml, &local.apply_node(cell)?)?;
                    }
                }
                if changed {
                    edits.replace(cell.range(), xml);
                }
            }
        }
        let mut tail = String::new();
        for (step, segment) in segments(next..end, &self.breaks).enumerate() {
            checkpoint(step + 1)?;
            let name = self.style(row, None, segment.start, styles)?;
            let mut attr = name
                .map(|s| format!(r#" table:style-name="{s}""#))
                .unwrap_or_default();
            if let Some(Some(name)) = self.bindings.validation(segment.start) {
                attr.push_str(&format!(r#" table:content-validation-name="{name}""#));
            }
            let count = count(COLUMN_REPEAT, &segment);
            append(
                &mut tail,
                &format!(r#"<table:table-cell xmlns:table="{TABLE}"{count}{attr}/>"#),
            )?;
        }
        Ok(tail)
    }
}
