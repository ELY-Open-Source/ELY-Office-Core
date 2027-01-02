//! Looks that tables take from their style. `styles.tsv` holds the 60 built-in styles as Microsoft
//! Excel 16.0.20625 lists them, see bench/office/excel_table_styles.py.
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::{Arc, LazyLock, OnceLock};

use super::pivoted::{PivotLook, Pivoted};
use super::{BorderLine, GridTracks, LineStyle, StructuredTable, Table, TableAppearance};
use crate::{CellRange, EMU_PER_LOGICAL_PX, Format, Model, ObjectId};

pub(super) type Rgb = [u8; 3];

/// The scheme that Excel gives a workbook without a theme, in the order of cell colors.
const OFFICE: [Rgb; 12] = [
    [0xff, 0xff, 0xff],
    [0x00, 0x00, 0x00],
    [0xe8, 0xe8, 0xe8],
    [0x0e, 0x28, 0x41],
    [0x15, 0x60, 0x82],
    [0xe9, 0x71, 0x32],
    [0x19, 0x6b, 0x24],
    [0x0f, 0x9e, 0xd5],
    [0xa0, 0x2b, 0x93],
    [0x4e, 0xa7, 0x2e],
    [0x46, 0x78, 0x86],
    [0x96, 0x60, 0x7d],
];

/// The twelve theme colors of a workbook. Cells count each light color before its dark one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SheetPalette(pub [Rgb; 12]);

impl Default for SheetPalette {
    fn default() -> Self {
        Self(OFFICE)
    }
}

/// ECMA-376-1 §18.8.19. Excel counts hue, luminance and saturation in whole steps of 240, as the
/// Windows color functions do. Every step truncates where tests/excel/look/fonts.tsv shows it.
pub fn sheet_tint(base: [u8; 3], tint: f64) -> [u8; 3] {
    // Without a tint nothing is counted in steps.
    if tint == 0. {
        return base;
    }
    const MAX: i32 = 240;
    let [r, g, b] = base.map(i32::from);
    let (high, low) = (r.max(g).max(b), r.min(g).min(b));
    let (sum, range) = (high + low, high - low);
    let mut light = (sum * MAX + 255) / 510;
    let (mut hue, mut full) = (0, 0);
    if range > 0 {
        let room = if light <= MAX / 2 { sum } else { 510 - sum };
        full = (range * MAX + room / 2) / room;
        let [r, g, b] = [r, g, b].map(|v| ((high - v) * (MAX / 6) + range / 2) / range);
        hue = match high {
            v if v == i32::from(base[0]) => b - g,
            v if v == i32::from(base[1]) => MAX / 3 + r - b,
            _ => 2 * MAX / 3 + g - r,
        };
    }
    let share = |value: i32, factor: f64| (f64::from(value) * factor).floor() as i32;
    light = if tint < 0. {
        share(light, 1. + tint)
    } else {
        share(light, 1. - tint) + MAX - share(MAX, 1. - tint)
    };
    if full == 0 {
        return [((light * 255 + MAX / 2) / MAX) as u8; 3];
    }
    let upper = if light <= MAX / 2 {
        (light * (MAX + full) + MAX / 2) / MAX
    } else {
        light + full - (light * full + MAX / 2) / MAX
    };
    let lower = 2 * light - upper;
    [MAX / 3, 0, -MAX / 3].map(|turn| {
        let hue = (hue + turn).rem_euclid(MAX);
        let between = |steps: i32| lower + ((upper - lower) * steps + MAX / 12) / (MAX / 6);
        let value = match hue {
            0..40 => between(hue),
            40..120 => upper,
            120..160 => between(160 - hue),
            _ => lower,
        };
        ((value * 255 + MAX / 2) / MAX).clamp(0, 255) as u8
    })
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Tone {
    slot: usize,
    tint: f64,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Line {
    pub pixels: u32,
    pub style: LineStyle,
    pub tone: Tone,
}

impl Line {
    pub(super) fn border(&self, rgb: Rgb) -> BorderLine {
        BorderLine {
            width_emu: self.pixels * EMU_PER_LOGICAL_PX as u32,
            style: self.style,
            rgb,
        }
    }
}

/// Lines stand in the order left, top, bottom, right, between columns, between rows.
#[derive(Clone, Copy, Debug)]
pub(super) struct Element {
    bold: bool,
    font: Option<Tone>,
    fill: Option<Tone>,
    pub lines: [Option<Line>; 6],
    /// Lines of weaker parts that this one takes away.
    pub cleared: [bool; 6],
}

impl Element {
    pub(super) const LEFT: usize = 0;
    pub(super) const TOP: usize = 1;
    pub(super) const BOTTOM: usize = 2;
    pub(super) const RIGHT: usize = 3;
    pub(super) const COLUMNS: usize = 4;
    pub(super) const ROWS: usize = 5;
}

type Style = [Option<Element>; 9];
/// The elements of each style by the numbers of Excel.
pub(super) type Styles<const COUNT: usize> = BTreeMap<&'static str, [Option<Element>; COUNT]>;

static BUILT_IN: LazyLock<Styles<9>> = LazyLock::new(|| parse_styles(include_str!("styles.tsv")));

pub(super) fn parse_styles<const COUNT: usize>(text: &'static str) -> Styles<COUNT> {
    let tone = |text: &str| {
        let (slot, tint) = text.split_once(':')?;
        Some(Tone {
            slot: slot.parse().ok()?,
            tint: tint.parse().ok()?,
        })
    };
    let line = |text: &str| {
        let (kind, rest) = text.split_once(':')?;
        let (pixels, style) = match kind {
            "thin" => (1, LineStyle::Solid),
            "medium" => (2, LineStyle::Solid),
            "thick" => (3, LineStyle::Solid),
            _ => (3, LineStyle::Double),
        };
        Some(Line {
            pixels,
            style,
            tone: tone(rest)?,
        })
    };
    let mut styles = BTreeMap::new();
    for row in text.lines().skip(1) {
        let fields: Vec<_> = row.split('\t').collect();
        let [name, element, bold, font, fill, lines @ ..] = &fields[..] else {
            continue;
        };
        let style: &mut [Option<Element>; COUNT] = styles.entry(*name).or_insert([None; COUNT]);
        if let Some(slot) = element.parse().ok().and_then(|i: usize| style.get_mut(i)) {
            *slot = Some(Element {
                bold: *bold == "1",
                font: tone(font),
                fill: tone(fill),
                lines: std::array::from_fn(|i| lines.get(i).and_then(|text| line(text))),
                cleared: std::array::from_fn(|i| lines.get(i) == Some(&"none")),
            });
        }
    }
    styles
}

/// Parts of a table from the strongest to the weakest. A part without a property leaves it to the next.
#[derive(Clone, Copy)]
enum Layer {
    Total,
    Header,
    First,
    Last,
    ColumnBand,
    RowBand,
    Whole,
}

const LAYERS: [Layer; 7] = [
    Layer::Total,
    Layer::Header,
    Layer::First,
    Layer::Last,
    Layer::ColumnBand,
    Layer::RowBand,
    Layer::Whole,
];

struct Region<'s> {
    element: Option<&'s Element>,
    rows: Range<u32>,
    columns: Range<u32>,
}

impl Region<'_> {
    fn contains(&self, (row, column): (u32, u32)) -> bool {
        self.rows.contains(&row) && self.columns.contains(&column)
    }
}

/// Hidden tracks as sorted ranges with the number of hidden tracks up to each end.
type Hidden = OnceLock<Vec<(Range<u32>, u32)>>;

fn shown(hidden: &Hidden, tracks: Option<&GridTracks>, first: u32, index: u32) -> u32 {
    let hidden = hidden.get_or_init(|| {
        let Some(tracks) = tracks else {
            return Vec::new();
        };
        let groups = tracks.groups();
        let closed = groups.filter_map(|(range, collapsed)| collapsed.then_some(range));
        let flat = tracks.sizes().filter(|(_, size)| *size == 0);
        let mut ranges: Vec<_> = tracks
            .hidden()
            .chain(tracks.filtered())
            .chain(closed)
            .chain(flat.map(|(range, _)| range))
            .collect();
        ranges.sort_unstable_by_key(|range| range.start);
        let mut merged: Vec<(Range<u32>, u32)> = Vec::new();
        for range in ranges {
            match merged.last_mut() {
                Some((last, _)) if range.start <= last.end => last.end = last.end.max(range.end),
                _ => merged.push((range, 0)),
            }
        }
        let mut sum = 0;
        for (range, total) in &mut merged {
            sum += range.end - range.start;
            *total = sum;
        }
        merged
    });
    let before = |index: u32| {
        let at = hidden.partition_point(|(range, _)| range.end <= index);
        let whole = at.checked_sub(1).map_or(0, |at| hidden[at].1);
        whole
            + hidden
                .get(at)
                .map_or(0, |(r, _)| index.saturating_sub(r.start))
    };
    (index - first) - (before(index) - before(first))
}

struct Styled<'a> {
    table: &'a StructuredTable,
    options: &'a TableAppearance,
    style: &'a Style,
    tracks: [Option<&'a GridTracks>; 2],
    hidden: [Hidden; 2],
}

impl Styled<'_> {
    fn region(&self, layer: Layer, (row, column): (u32, u32)) -> Option<Region<'_>> {
        let (rows, columns) = (self.table.rows.clone(), self.table.column_range());
        if !rows.contains(&row) || !columns.contains(&column) {
            return None;
        }
        let data = self.table.data_rows();
        let band = |axis: usize, first, index| {
            shown(&self.hidden[axis], self.tracks[axis], first, index) as usize % 2
        };
        let (present, element, rows, columns) = match layer {
            Layer::Total => (
                self.table.totals && row + 1 == rows.end,
                2,
                row..row + 1,
                columns,
            ),
            Layer::Header => (
                self.table.header && row == rows.start,
                1,
                row..row + 1,
                columns,
            ),
            Layer::First => (
                self.options.show_first_column && column == columns.start,
                3,
                rows,
                column..column + 1,
            ),
            Layer::Last => (
                self.options.show_last_column && column + 1 == columns.end,
                4,
                rows,
                column..column + 1,
            ),
            Layer::ColumnBand if self.options.show_column_stripes && data.contains(&row) => (
                true,
                7 + band(1, columns.start, column),
                data,
                column..column + 1,
            ),
            Layer::RowBand if self.options.show_row_stripes && data.contains(&row) => {
                (true, 5 + band(0, data.start, row), row..row + 1, columns)
            }
            Layer::ColumnBand | Layer::RowBand => return None,
            Layer::Whole => (true, 0, rows, columns),
        };
        present.then(|| Region {
            element: self.style[element].as_ref(),
            rows,
            columns,
        })
    }

    fn find<T>(&self, at: (u32, u32), property: impl Fn(&Element) -> Option<T>) -> Option<T> {
        let has = |elements: Range<usize>| {
            self.style[elements]
                .iter()
                .flatten()
                .any(|e| property(e).is_some())
        };
        // Counting hidden tracks is only worth it for a band that has the property.
        let bands = [has(5..7), has(7..9)];
        LAYERS.into_iter().find_map(|layer| {
            match layer {
                Layer::RowBand if !bands[0] => return None,
                Layer::ColumnBand if !bands[1] => return None,
                _ => {}
            }
            property(self.region(layer, at)?.element?)
        })
    }
}

/// The styles of all tables on one worksheet. Formats of the cells themselves go before them.
pub struct TableLooks<'a> {
    palette: SheetPalette,
    tables: Vec<Styled<'a>>,
    unknown: Vec<&'a StructuredTable>,
    pivots: Vec<Pivoted<'a>>,
    unknown_pivots: Vec<&'a PivotLook>,
}

impl<'a> TableLooks<'a> {
    fn new(model: &Model, sheet: &'a Table) -> Self {
        let mut looks = Self {
            palette: model.sheet_palette().cloned().unwrap_or_default(),
            tables: Vec::new(),
            unknown: Vec::new(),
            pivots: Vec::new(),
            unknown_pivots: Vec::new(),
        };
        for look in sheet.pivot_looks() {
            match Pivoted::new(look) {
                Some(pivot) => looks.pivots.push(pivot),
                None => looks.unknown_pivots.push(look),
            }
        }
        let grid = sheet.grid();
        for table in sheet.structured_tables() {
            let Some(options) = &table.appearance else {
                continue;
            };
            let Some(name) = &options.name else { continue };
            match BUILT_IN.get(name.as_str()) {
                Some(style) => looks.tables.push(Styled {
                    table,
                    options,
                    style,
                    tracks: [grid.map(|g| &g.rows), grid.map(|g| &g.columns)],
                    hidden: [Hidden::new(), Hidden::new()],
                }),
                None => looks.unknown.push(table),
            }
        }
        looks
    }

    pub fn is_empty(&self) -> bool {
        self.tables.is_empty() && self.pivots.is_empty()
    }

    /// Tables whose style is not built in. They are shown without it.
    pub fn unknown(&self) -> &[&'a StructuredTable] {
        &self.unknown
    }

    /// The same for pivot tables, as ranges of one worksheet.
    pub fn unknown_pivots(&self, sheet: ObjectId) -> impl Iterator<Item = CellRange> + '_ {
        self.unknown_pivots.iter().map(move |look| {
            let (rows, columns) = look.rows_and_columns();
            CellRange {
                table: sheet,
                first_row: rows.start,
                first_column: columns.start,
                row_count: rows.end - rows.start,
                column_count: columns.end - columns.start,
            }
        })
    }

    fn color(&self, tone: Tone) -> Rgb {
        let base = self.palette.0.get(tone.slot).copied().unwrap_or_default();
        sheet_tint(base, tone.tint)
    }

    fn find<T>(&self, at: (u32, u32), property: impl Fn(&Element) -> Option<T>) -> Option<T> {
        let tables = self.tables.iter();
        let found = tables.filter_map(|table| table.find(at, &property)).next();
        found.or_else(|| {
            let mut pivots = self.pivots.iter();
            pivots.find_map(|pivot| pivot.find(at, &property))
        })
    }

    pub fn fill(&self, row: u32, column: u32) -> Option<Rgb> {
        self.find((row, column), |element| element.fill)
            .map(|tone| self.color(tone))
    }

    /// The weight and the color of the text.
    pub fn format(&self, row: u32, column: u32) -> Format {
        let at = (row, column);
        Format {
            bold: self.find(at, |element| element.bold.then_some(true)),
            color_rgb: self
                .find(at, |element| element.font)
                .map(|tone| self.color(tone)),
            ..Format::default()
        }
    }

    /// The line between two cells, of which the second lies below or after the first.
    /// Hidden tracks may lie between them. `level` asks for a line between rows.
    pub fn line(
        &self,
        first: Option<(u32, u32)>,
        second: Option<(u32, u32)>,
        level: bool,
    ) -> Option<BorderLine> {
        let [before, after, between] = if level {
            [Element::TOP, Element::BOTTOM, Element::ROWS]
        } else {
            [Element::LEFT, Element::RIGHT, Element::COLUMNS]
        };
        let line = self.tables.iter().find_map(|table| {
            LAYERS.into_iter().find_map(|layer| {
                let region = |at: Option<(u32, u32)>| table.region(layer, at?);
                let inside = |region: &Region<'_>, at: Option<(u32, u32)>| {
                    at.is_some_and(|at| region.contains(at))
                };
                let own = region(second).and_then(|region| {
                    let edge = if inside(&region, first) {
                        between
                    } else {
                        before
                    };
                    region.element?.lines[edge]
                });
                own.or_else(|| {
                    let region = region(first).filter(|region| !inside(region, second))?;
                    region.element?.lines[after]
                })
            })
        });
        if let Some(line) = line {
            return Some(line.border(self.color(line.tone)));
        }
        let mut pivots = self.pivots.iter();
        pivots.find_map(|pivot| pivot.line(first, second, level, |tone| self.color(tone)))
    }
}

impl Model {
    /// The theme colors of the workbook. None stands for those of a new one.
    pub fn sheet_palette(&self) -> Option<&SheetPalette> {
        self.sheet_palette.as_deref()
    }

    pub fn set_sheet_palette(&mut self, palette: SheetPalette) {
        self.sheet_palette = Some(Arc::new(palette));
    }

    pub fn table_looks<'a>(&self, sheet: &'a Table) -> TableLooks<'a> {
        TableLooks::new(self, sheet)
    }
}
