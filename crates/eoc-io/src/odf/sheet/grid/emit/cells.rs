use super::*;
use styles::{CellStyle, Writer};

#[derive(Clone, Copy)]
struct Delta {
    before: CellStyle,
    after: CellStyle,
}

impl Delta {
    fn new(bits: u16) -> Self {
        let style = |n: u16| CellStyle {
            wrap: n & 1 != 0,
            bold: n & 16 != 0,
            unlocked: n & 2 != 0,
            direction: match (n >> 2) & 3 {
                1 => CellDirection::RightToLeft,
                2 => CellDirection::TopToBottom,
                3 => CellDirection::BottomToTop,
                _ => CellDirection::LeftToRight,
            },
        };
        Self {
            before: style(bits),
            after: style(bits >> 5),
        }
    }
}

#[derive(Default)]
pub(super) struct Cells<'a> {
    events: BTreeMap<u32, BTreeMap<u32, u16>>,
    active: BTreeMap<u32, u16>,
    changes: BTreeMap<u32, (u32, Delta)>,
    breaks: BTreeSet<u32>,
    defaults: BTreeMap<u32, Option<&'a str>>,
    formats: numbers::Formats,
    bindings: rules::Bindings,
    current: u32,
    remaining: usize,
}

fn toggle(index: &mut BTreeMap<u32, u16>, edge: u32, value: u16) {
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
            && old.directions().eq(new.directions());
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
        for (grid, shift) in [(old, 0), (new, 5)] {
            if unchanged {
                break;
            }
            let mut mark = |rows: Range<u32>, cols: Range<u32>, n: u16| -> Result<()> {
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
            for (rows, cols, direction) in grid.directions() {
                let code = match direction {
                    CellDirection::LeftToRight => 0,
                    CellDirection::RightToLeft => 4,
                    CellDirection::TopToBottom => 8,
                    CellDirection::BottomToTop => 12,
                };
                mark(rows, cols, code)?;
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
            .all(|edges| edges.values().all(|&bits| bits & 31 == bits >> 5))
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
        let mut value = 0u16;
        self.remaining = self
            .remaining
            .checked_sub(self.active.len())
            .ok_or(Error::Limit)?;
        for (&col, &bits) in &self.active {
            if value & 31 != value >> 5 {
                self.changes.insert(previous, (col, Delta::new(value)));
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
        let delta = delta.unwrap_or_else(|| Delta::new(0));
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
            .cell(base, delta.before, delta.after, code, maps)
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
