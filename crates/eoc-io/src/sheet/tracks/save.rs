use eoc_model::{EMU_PER_PT, GridTracks, WorksheetGrid, digits_from_width};
use roxmltree::Node;

use super::outline::{Bands, Track, summary_after};
use super::{
    BEFORE_FORMAT, COLUMNS, ROWS, after, child, children, clear, column, column_emu, data, flag,
    set_attribute,
};
use crate::sheet::rows_from;
use crate::xml::Edits;
use crate::xml::blocks::{Blocks, List};
use crate::{Error, MAX_PACKAGE_BYTES, Result};

fn width(size: u64) -> Result<String> {
    const PARTS: u64 = 256;
    let parts = digits_from_width(size)
        .filter(|parts| (1..=PARTS * PARTS).contains(parts))
        .ok_or(Error::Unrepresentable)?;
    let value = parts as f64 / PARTS as f64;
    if column_emu(value)? != size {
        return Err(Error::Unrepresentable);
    }
    Ok(value.to_string())
}

fn height(size: u64) -> Result<String> {
    let value = (size as f64 / EMU_PER_PT as f64).to_string();
    if data::height(&value)? != size {
        return Err(Error::Unrepresentable);
    }
    Ok(value)
}

fn push(target: &mut String, text: &str) -> Result<()> {
    if text.len() > MAX_PACKAGE_BYTES - target.len() {
        return Err(Error::Limit);
    }
    target.try_reserve(text.len()).map_err(|_| Error::Limit)?;
    target.push_str(text);
    Ok(())
}

const LINES: [&str; 2] = ["thickTop", "thickBot"];

fn measure(size: u64, row: bool) -> Result<String> {
    if row { height(size) } else { width(size) }
}

fn keys(row: bool) -> (&'static str, &'static str) {
    if row {
        ("ht", "customHeight")
    } else {
        ("width", "customWidth")
    }
}

/// Excel gives a column that has settings but no width no room at all.
pub(super) fn standard(sheet: Node<'_, '_>) -> Result<String> {
    let standard = data::Standard::new(sheet)?;
    for node in children(sheet, "cols").flat_map(|list| children(list, "col")) {
        if let Some(width) = node.attribute("width")
            && standard.names(node)?
        {
            return Ok(width.to_owned());
        }
    }
    Ok(standard.text().to_owned())
}

/// `standard` is the width of a column without one of its own.
fn attributes(track: Track, standard: Option<&str>) -> Result<String> {
    let row = standard.is_none();
    let (key, custom) = keys(row);
    let mut out = String::new();
    if let Some(size) = track.size {
        let value = measure(size, row)?;
        out.push_str(&format!(r#" {key}="{value}""#));
        if !track.fitted {
            out.push_str(&format!(r#" {custom}="1""#));
        }
    } else if let Some(width) = standard {
        out.push_str(&format!(r#" {key}="{width}""#));
    }
    if track.hidden {
        out.push_str(r#" hidden="1""#);
    }
    if track.level > 0 {
        out.push_str(&format!(r#" outlineLevel="{}""#, track.level));
    }
    if track.collapsed {
        out.push_str(r#" collapsed="1""#);
    }
    for (key, _) in LINES.iter().zip(track.lines).filter(|(_, line)| *line) {
        out.push_str(&format!(r#" {key}="1""#));
    }
    Ok(out)
}

fn update(
    node: Node<'_, '_>,
    standard: Option<&str>,
    old: Track,
    new: Track,
    edits: &mut Edits,
) -> Result<()> {
    let row = standard.is_none();
    let (key, custom) = keys(row);
    let reveal_zero = old.hidden && !new.hidden && old.size.is_none() && node.has_attribute(key);
    if (old.size, old.fitted) != (new.size, new.fitted) || reveal_zero {
        if let Some(size) = new.size {
            set_attribute(node, key, &measure(size, row)?, edits)?;
            if new.fitted {
                clear(node, custom, edits);
            } else {
                set_attribute(node, custom, "1", edits)?;
            }
        } else {
            match standard {
                Some(width) => set_attribute(node, key, width, edits)?,
                None => clear(node, key, edits),
            }
            clear(node, custom, edits);
        }
        if !row {
            clear(node, "bestFit", edits);
        }
    } else if let Some(width) = standard
        && new.size.is_none()
        && !node.has_attribute(key)
    {
        set_attribute(node, key, width, edits)?;
    }
    for (key, a, b) in [
        ("hidden", old.hidden, new.hidden),
        ("collapsed", old.collapsed, new.collapsed),
    ] {
        if a != b {
            set_attribute(node, key, if b { "1" } else { "0" }, edits)?;
        }
    }
    for (key, (a, b)) in LINES.iter().zip(old.lines.into_iter().zip(new.lines)) {
        if a != b && b {
            set_attribute(node, key, "1", edits)?;
        } else if a != b {
            clear(node, key, edits);
        }
    }
    if old.level != new.level {
        if new.level == 0 {
            clear(node, "outlineLevel", edits);
        } else {
            set_attribute(node, "outlineLevel", &new.level.to_string(), edits)?;
        }
    }
    Ok(())
}

fn write_rows(
    (body, sheet): (&Blocks<'_>, Node<'_, '_>),
    ns: &str,
    old: &Bands,
    new: &Bands,
    zero: bool,
    edits: &mut Edits,
) -> Result<()> {
    let edges = new.boundaries().collect::<Vec<_>>();
    let mut pending = edges
        .windows(2)
        .filter_map(|pair| {
            let track = new.get(pair[0]);
            let default = Track {
                hidden: zero,
                ..Track::default()
            };
            (track != default).then_some(pair[0]..pair[1])
        })
        .flatten()
        .peekable();
    // Rows of a block that is skipped keep their markup, so none of them is missing.
    let mut emit = |start: u32, stop: u32| -> Result<String> {
        let mut value = String::new();
        while let Some(&r) = pending.peek()
            && r <= stop
        {
            pending.next();
            if r == stop {
                break;
            }
            if r < start {
                continue;
            }
            let track = new.get(r);
            let attrs = attributes(track, None)?;
            let visible = if zero && !track.hidden {
                r#" hidden="0""#
            } else {
                ""
            };
            push(
                &mut value,
                &format!(r#"<row xmlns="{ns}" r="{}"{attrs}{visible}/>"#, r + 1),
            )?;
        }
        Ok(value)
    };
    let mut edges = old.boundaries().chain(new.boundaries()).collect::<Vec<_>>();
    edges.sort_unstable();
    edges.dedup();
    let changed = edges
        .windows(2)
        .filter(|pair| old.get(pair[0]) != new.get(pair[0]))
        .map(|pair| pair[0]..pair[1])
        .collect::<Vec<_>>();
    let touched = |block: std::ops::Range<u32>| {
        let index = changed.partition_point(|rows| rows.end <= block.start);
        changed
            .get(index)
            .is_some_and(|rows| rows.start < block.end)
    };
    body.edit(sheet, edits, touched, |block, edits| {
        let data = child(block.sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
        let mut next = block.first;
        for item in rows_from(data, block.first) {
            let (r, node) = item?;
            next = r + 1;
            let value = emit(block.first, r)?;
            if !value.is_empty() {
                if node.parent() != Some(data) {
                    return Err(Error::Unrepresentable);
                }
                let pos = node.range().start;
                edits.replace(pos..pos, value);
            }
            let a = old.get(r);
            let b = new.get(r);
            if a != b {
                update(node, None, a, b, edits)?;
            }
        }
        if block.end > 0 {
            let rest = emit(block.first, block.end)?;
            if !rest.is_empty() {
                edits.append(data, rest)?;
            }
        }
        Ok(next)
    })
}

pub(in crate::sheet) fn style_columns(
    source: &str,
    ns: &str,
    styles: &[(u32, Option<u32>)],
) -> Result<String> {
    let body = Blocks::split(source, List::Rows)?;
    let frame = body.frame();
    let doc = body.parse(&frame)?;
    let sheet = doc.root_element();
    let mut edits = Edits::default();
    let bands = Bands::new(&GridTracks::default(), &Default::default(), true, COLUMNS)?;
    let standard = standard(sheet)?;
    write_columns((sheet, &standard), ns, &bands, &bands, styles, &mut edits)?;
    body.frame_edits(edits).apply(source)
}

fn write_columns(
    (sheet, standard): (Node<'_, '_>, &str),
    ns: &str,
    old: &Bands,
    new: &Bands,
    styles: &[(u32, Option<u32>)],
    edits: &mut Edits,
) -> Result<()> {
    let mut input = children(sheet, "cols")
        .flat_map(|list| children(list, "col"))
        .peekable();
    let mut edges = old.boundaries().chain(new.boundaries()).collect::<Vec<_>>();
    edges.extend(styles.iter().map(|item| item.0));
    for list in children(sheet, "cols") {
        for node in children(list, "col") {
            let range = column(node)?;
            edges.extend([range.start, range.end]);
        }
    }
    edges.sort_unstable();
    edges.dedup();
    // Nothing is left to say about a column that lost its width and had no other settings.
    let idle = |node: Node<'_, '_>, old: Track, new: Track, style: Option<u32>| {
        old != new && new.is_empty() && style.is_none() && !node.has_attribute("style")
    };
    let mut pending = String::new();
    let mut parts = String::new();
    for pair in edges.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        let a = old.get(start);
        let b = new.get(start);
        let style = styles
            .partition_point(|(col, _)| *col <= start)
            .checked_sub(1)
            .and_then(|i| styles[i].1);
        let node = input.peek().copied();
        let span = node.map(column).transpose()?;
        let Some((node, span)) = node.zip(span).filter(|(_, range)| range.contains(&start)) else {
            if !b.is_empty() || style.is_some() {
                let mut attrs = attributes(b, Some(standard))?;
                if let Some(id) = style {
                    attrs.push_str(&format!(r#" style="{id}""#));
                }
                push(
                    &mut pending,
                    &format!(
                        r#"<col xmlns="{ns}" min="{}" max="{end}"{attrs}/>"#,
                        start + 1
                    ),
                )?;
            }
            continue;
        };
        if !pending.is_empty() {
            let at = node.range().start;
            edits.replace(at..at, std::mem::take(&mut pending));
        }
        if span.start == start && span.end == end && idle(node, a, b, style) {
            edits.replace(node.range(), String::new());
        } else if span.start == start && span.end == end {
            if let Some(id) = style {
                set_attribute(node, "style", &id.to_string(), edits)?;
            }
            if a != b {
                update(node, Some(standard), a, b, edits)?;
            }
        } else {
            if node.has_children()
                || node.attributes().any(|a| {
                    a.namespace().is_some()
                        || !matches!(
                            a.name(),
                            "min"
                                | "max"
                                | "width"
                                | "style"
                                | "hidden"
                                | "bestFit"
                                | "customWidth"
                                | "phonetic"
                                | "outlineLevel"
                                | "collapsed"
                        )
                })
            {
                return Err(Error::Unrepresentable);
            }
            let mut local = Edits::default();
            set_attribute(node, "min", &(start + 1).to_string(), &mut local)?;
            set_attribute(node, "max", &end.to_string(), &mut local)?;
            if let Some(id) = style {
                set_attribute(node, "style", &id.to_string(), &mut local)?;
            }
            update(node, Some(standard), a, b, &mut local)?;
            if !idle(node, a, b, style) {
                push(&mut parts, &local.apply_node(node)?)?;
            }
            if span.end == end {
                edits.replace(node.range(), std::mem::take(&mut parts));
            }
        }
        if span.end == end {
            input.next();
        }
    }
    if !pending.is_empty() {
        if let Some(last) = children(sheet, "cols").last() {
            edits.append(last, pending)?;
        } else {
            after(
                sheet,
                &["sheetPr", "dimension", "sheetViews", "sheetFormatPr"],
                format!(r#"<cols xmlns="{ns}">{pending}</cols>"#),
                edits,
            )?;
        }
    }
    Ok(())
}

#[derive(Default)]
struct Defaults {
    rows: Option<Option<u64>>,
    cols: Option<Option<u64>>,
    row_depth: Option<u32>,
    col_depth: Option<u32>,
    zero: Option<bool>,
}

impl Defaults {
    fn write(self, sheet: Node<'_, '_>, ns: &str, edits: &mut Edits) -> Result<()> {
        let node = child(sheet, "sheetFormatPr")?;
        let mut attrs = String::new();
        let mut set = |key: &str, value: String| -> Result<()> {
            if let Some(node) = node {
                set_attribute(node, key, &value, edits)?;
            } else {
                attrs.push_str(&format!(r#" {key}="{value}""#));
            }
            Ok(())
        };
        if let Some(size) = self.rows {
            set(
                "defaultRowHeight",
                height(size.unwrap_or(15 * EMU_PER_PT as u64))?,
            )?;
            set("customHeight", u8::from(size.is_some()).to_string())?;
        }
        if let Some(Some(size)) = self.cols {
            set("defaultColWidth", width(size)?)?;
        }
        if let Some(n) = self.row_depth {
            set("outlineLevelRow", n.to_string())?;
        }
        if let Some(n) = self.col_depth {
            set("outlineLevelCol", n.to_string())?;
        }
        if let Some(zero) = self.zero {
            set("zeroHeight", u8::from(zero).to_string())?;
        }
        if let Some(node) = node {
            if self.cols == Some(None) {
                clear(node, "defaultColWidth", edits);
                clear(node, "baseColWidth", edits);
            }
        } else if !attrs.is_empty() {
            if self.rows.is_none() {
                attrs.push_str(r#" defaultRowHeight="15""#);
            }
            after(
                sheet,
                BEFORE_FORMAT,
                format!(r#"<sheetFormatPr xmlns="{ns}"{attrs}/>"#),
                edits,
            )?;
        }
        Ok(())
    }
}

/// Frame edits and row edits have different origins and are returned apart.
pub(super) fn write(
    (body, sheet): (&Blocks<'_>, Node<'_, '_>),
    ns: &str,
    before: &WorksheetGrid,
    grid: &WorksheetGrid,
    edits: &mut Edits,
    rows: &mut Edits,
) -> Result<()> {
    let mut defaults = Defaults::default();
    let mut axes = Vec::new();
    for (row, a, b, limit) in [
        (true, &before.rows, &grid.rows, ROWS),
        (false, &before.columns, &grid.columns, COLUMNS),
    ] {
        let lines = if row {
            [before, grid].map(WorksheetGrid::line_sides)
        } else {
            Default::default()
        };
        if a == b && lines[0] == lines[1] {
            continue;
        }
        let after = summary_after(sheet, row)?;
        let old = Bands::new(a, &lines[0], after, limit)?;
        let new = Bands::new(b, &lines[1], after, limit)?;
        let size = (a.default_size() != b.default_size()).then_some(b.default_size());
        let depth = (old.depth != new.depth).then_some(new.depth);
        if row {
            defaults.rows = size;
            defaults.row_depth = depth;
            let old_zero = child(sheet, "sheetFormatPr")?
                .map(|n| flag(n, "zeroHeight"))
                .transpose()?
                .flatten()
                .unwrap_or(false);
            let zero = b.hidden().map(|r| r.len()).sum::<usize>() > ROWS as usize / 2;
            defaults.zero = (zero != old_zero).then_some(zero);
        } else {
            defaults.cols = size;
            defaults.col_depth = depth;
        }
        axes.push((row, old, new));
    }
    let zero = defaults
        .zero
        .unwrap_or(grid.rows.hidden().map(|r| r.len()).sum::<usize>() > ROWS as usize / 2);
    let default = defaults.cols.flatten();
    defaults.write(sheet, ns, edits)?;
    for (row, old, new) in axes {
        if row {
            write_rows((body, sheet), ns, &old, &new, zero, rows)?;
        } else {
            let standard = match default {
                Some(size) => width(size)?,
                None => standard(sheet)?,
            };
            write_columns((sheet, &standard), ns, &old, &new, &[], edits)?;
        }
    }
    Ok(())
}
