//! The shape of form controls, one layout for painting and for clicks.
//!
//! Sizes were measured in the PDF output of Excel 16.0.20625. Its picture on screen was not compared.
use eoc_model::{BarKind, CheckState, Control, ControlKind, Shape, Snapshot};
use eoc_render::{RenderError, text_style};
use eoc_text::{Fonts, TextStyle};

use super::Press;
use crate::grid::shown_value;
use crate::look::{Area, BLACK, Look, PT, Result, Writer, advance, inside};
use crate::workbook::table;

const WHITE: [u8; 4] = [255; 4];
const FACE: [u8; 4] = [240, 240, 240, 255];
const TRACK: [u8; 4] = [204, 204, 204, 255];
const FRAME: [u8; 4] = [171, 171, 171, 255];
const CHOSEN: [u8; 4] = [0, 120, 215, 255];
/// Side of a check box or option button, its distance to the left edge, and the start of its caption.
const MARK: f64 = 6. * PT;
const MARK_LEFT: f64 = 2.6 * PT;
const CAPTION_LEFT: f64 = 12.6 * PT;
const TEXT_LEFT: f64 = 2.4 * PT;
const GROUP_LEFT: f64 = 10.3 * PT;
/// Row height of a list as a multiple of its font size.
const ROW: f64 = 1.3;
const SCROLL: f64 = 15.2 * PT;
const DROP: f64 = 19.1 * PT;
const ARROW: [f64; 2] = [9.4 * PT, 5.6 * PT];
/// Captions of a control whose file names no font.
const SIZE: i64 = 8 * 12_700;
const FAMILY: &str = "Segoe UI";

fn middle([a, b]: [f64; 2]) -> f64 {
    (a + b) / 2.
}

fn square(size: [f64; 2]) -> Area {
    let top = (size[1] - MARK) / 2.;
    [MARK_LEFT, top, MARK_LEFT + MARK, top + MARK]
}

/// The list above its scroll bar, and the scroll bar. A list shows one even when every entry fits.
fn list_parts([width, height]: [f64; 2]) -> [Area; 2] {
    let split = (width - SCROLL).max(0.);
    [[0., 0., split, height], [split, 0., width, height]]
}

fn row_height(size_emu: i64) -> f64 {
    size_emu as f64 * ROW
}

/// The arrows at both ends of a bar and the track between them.
fn bar_parts([x0, y0, x1, y1]: Area, kind: BarKind) -> [Area; 3] {
    if kind == BarKind::Horizontal {
        let arrow = (y1 - y0).min((x1 - x0) / 2.);
        [
            [x0, y0, x0 + arrow, y1],
            [x0 + arrow, y0, x1 - arrow, y1],
            [x1 - arrow, y0, x1, y1],
        ]
    } else {
        let half = (y1 - y0) / 2.;
        let arrow = if kind == BarKind::Spinner {
            half
        } else {
            (x1 - x0).min(half)
        };
        [
            [x0, y0, x1, y0 + arrow],
            [x0, y0 + arrow, x1, y1 - arrow],
            [x0, y1 - arrow, x1, y1],
        ]
    }
}

/// The thumb inside the track of a scroll bar.
fn thumb(track: Area, kind: BarKind, value: i32, [min, max]: [i32; 2]) -> Area {
    let level = usize::from(kind != BarKind::Horizontal);
    let (start, end) = (track[level], track[level + 2]);
    let side = (track[3 - level] - track[1 - level]).min((end - start) / 2.);
    let span = (f64::from(max) - f64::from(min)).max(1.);
    let from = start + (end - start - side) * (f64::from(value) - f64::from(min)) / span;
    let mut area = track;
    (area[level], area[level + 2]) = (from, from + side);
    area
}

/// The font size of the entries and the caption.
fn font_size(control: &Control) -> i64 {
    text_style(
        &TextStyle {
            size_emu: SIZE,
            ..TextStyle::default()
        },
        &control.font,
    )
    .size_emu
}

/// What a click at this place does. `kind` is the state that is shown, `size` the whole control.
pub(crate) fn press_at(
    control: &Control,
    kind: &ControlKind,
    size: [f64; 2],
    at: [f64; 2],
) -> Option<Press> {
    let whole = [0., 0., size[0], size[1]];
    if !inside(whole, at) {
        return None;
    }
    match kind {
        ControlKind::Button | ControlKind::CheckBox(_) | ControlKind::OptionButton { .. } => {
            Some(Press::Click)
        }
        ControlKind::List {
            items,
            top,
            drop: None,
            ..
        } => {
            let [list, _] = list_parts(size);
            let row = (at[1] / row_height(font_size(control))) as u32;
            let entry = top.checked_add(row)?.checked_add(1)?;
            let count = items.map_or(0, |range| range.row_count);
            (inside(list, at) && entry <= count).then_some(Press::Entry(entry))
        }
        ControlKind::Bar {
            kind,
            value,
            min,
            max,
            ..
        } => {
            let [up, track, down] = bar_parts(whole, *kind);
            if inside(up, at) {
                return Some(Press::Steps(-1));
            }
            if inside(down, at) {
                return Some(Press::Steps(1));
            }
            if *kind == BarKind::Spinner {
                return None;
            }
            let level = usize::from(*kind != BarKind::Horizontal);
            let thumb = thumb(track, *kind, *value, [*min, *max]);
            if at[level] < thumb[level] {
                Some(Press::Pages(-1))
            } else if at[level] >= thumb[level + 2] {
                Some(Press::Pages(1))
            } else {
                None
            }
        }
        _ => None,
    }
}

impl Look {
    /// A triangle in the middle of an area, pointing along an axis.
    fn arrow(&mut self, area: Area, level: bool, forward: bool) {
        self.face(area, FACE);
        let center = [middle([area[0], area[2]]), middle([area[1], area[3]])];
        let fit = ((area[2] - area[0]).min(area[3] - area[1]) * 0.6 / ARROW[0]).min(1.);
        let [across, along] = ARROW.map(|v| v * fit / 2.);
        let tip = if forward { along } else { -along };
        let point = |a: f64, b: f64| {
            if level {
                [center[0] + b, center[1] + a]
            } else {
                [center[0] + a, center[1] + b]
            }
        };
        self.lines(
            &[point(-across, -tip), point(across, -tip), point(0., tip)],
            true,
            0.,
        );
    }

    fn bar(&mut self, area: Area, kind: BarKind, thumb: Option<Area>) {
        let level = kind == BarKind::Horizontal;
        let [up, track, down] = bar_parts(area, kind);
        if kind != BarKind::Spinner {
            self.face(track, TRACK);
        }
        self.arrow(up, level, false);
        self.arrow(down, level, true);
        if let Some(thumb) = thumb {
            self.frame(thumb, FACE, 0.35, FRAME);
        }
        if kind == BarKind::Spinner {
            self.lines(&[[area[0], up[3]], [area[2], up[3]]], false, 0.35);
        }
    }
}

/// The displayed texts of the entries that fit, from the first one that is scrolled into view.
fn entries(snapshot: &Snapshot, control: &Control, from: u32, count: u32) -> Result<Vec<String>> {
    let Some(range) = control.items() else {
        return Ok(Vec::new());
    };
    let model = snapshot.model();
    let sheet = table(model, range.table)?;
    let system = model.calculation_settings().date_system;
    (from..range.row_count.min(from.saturating_add(count)))
        .map(|index| {
            let at = eoc_model::CellAddress {
                table: range.table,
                row: range.first_row + index,
                column: range.first_column,
            };
            Ok(shown_value(snapshot, sheet, at, Default::default(), system)?.text)
        })
        .collect()
}

/// `kind` is the state that the control shows, which a linked cell may decide.
pub(crate) fn look(
    snapshot: &Snapshot,
    control: &Control,
    kind: &ControlKind,
    size: [f64; 2],
    fonts: &mut Fonts,
    style: &TextStyle,
) -> Result<Look> {
    let [width, height] = size;
    let whole = [0., 0., width, height];
    let mut base = TextStyle {
        size_emu: SIZE,
        ..style.clone()
    };
    base.families.insert(0, FAMILY.to_owned());
    let style = text_style(&base, &control.font);
    let size_emu = style.size_emu;
    let ink = control
        .font
        .color_rgb
        .map_or(BLACK, |[red, green, blue]| [red, green, blue, 255]);
    let mut writer = Writer { fonts, style };
    let mut look = Look::default();
    let caption = control.caption.as_str();
    match kind {
        ControlKind::Button => {
            look.frame(whole, FACE, 0.75, FRAME);
            if !caption.is_empty() {
                let mut label = writer.label(caption, 0., height / 2., ink, whole)?;
                label.at[0] = (width - advance(&label)) / 2.;
                look.labels.push(label);
            }
        }
        ControlKind::Label => {
            if !caption.is_empty() {
                let middle = TEXT_LEFT + size_emu as f64 * 0.6;
                look.labels
                    .push(writer.label(caption, TEXT_LEFT, middle, ink, whole)?);
            }
        }
        ControlKind::GroupBox => {
            let label = (!caption.is_empty())
                .then(|| -> Result<_> {
                    let mut label = writer.label(caption, GROUP_LEFT, 0., ink, whole)?;
                    // Excel sets the baseline by the size alone, so that the frame runs through the text.
                    label.at[1] = size_emu as f64 * 0.765;
                    Ok(label)
                })
                .transpose()?;
            let gap = label.as_ref().map_or([width / 2.; 2], |label| {
                let pad = 3.5 * PT;
                let left = (GROUP_LEFT - pad).clamp(0., width);
                [left, (GROUP_LEFT + advance(label) + pad).clamp(left, width)]
            });
            let corners = [
                [gap[1], 0.],
                [width, 0.],
                [width, height],
                [0., height],
                [0., 0.],
                [gap[0], 0.],
            ];
            look.lines(&corners, false, 1.);
            look.labels.extend(label);
        }
        ControlKind::CheckBox(_) | ControlKind::OptionButton { .. } => {
            let area = square(size);
            let [x, y, ..] = area;
            match kind {
                ControlKind::CheckBox(state) => {
                    let fill = if *state == CheckState::Mixed {
                        FRAME
                    } else {
                        WHITE
                    };
                    look.frame(area, fill, 0.5, BLACK);
                    if *state == CheckState::On {
                        let corner = |[a, b]: [f64; 2]| [x + a * MARK, y + b * MARK];
                        let mark = [[0.25, 0.5], [0.43, 0.7], [0.77, 0.3]].map(corner);
                        look.lines(&mark, false, 0.6);
                    }
                }
                ControlKind::OptionButton { on, .. } => {
                    look.add(Shape::Ellipse, area, Some(WHITE), 0.5, BLACK);
                    if *on {
                        let inset = MARK * 0.22;
                        let dot = [x + inset, y + inset, x + MARK - inset, y + MARK - inset];
                        look.add(Shape::Ellipse, dot, Some(BLACK), 0., BLACK);
                    }
                }
                _ => {}
            }
            if !caption.is_empty() {
                let label = writer.label(caption, CAPTION_LEFT, height / 2., ink, whole)?;
                look.labels.push(label);
            }
        }
        ControlKind::List {
            chosen, top, drop, ..
        } => {
            look.frame(whole, WHITE, 0.35, FRAME);
            if drop.is_some() {
                let split = (width - DROP).max(0.);
                look.arrow([split, 0., width, height], false, true);
                if let Some(&entry) = chosen.first()
                    && let Some(text) = entries(snapshot, control, entry - 1, 1)?.first()
                    && !text.is_empty()
                {
                    look.labels.push(writer.label(
                        text,
                        TEXT_LEFT,
                        height / 2.,
                        ink,
                        [0., 0., split, height],
                    )?);
                }
                return Ok(look);
            }
            let [list, bar] = list_parts(size);
            look.bar(bar, BarKind::Vertical, None);
            let row = row_height(size_emu);
            let rows = (height / row) as u32;
            for (index, text) in entries(snapshot, control, *top, rows)?.iter().enumerate() {
                let y = index as f64 * row;
                let picked = chosen.contains(&(top + index as u32 + 1));
                if picked {
                    look.face([0., y, list[2], y + row], CHOSEN);
                }
                if !text.is_empty() {
                    let rgba = if picked { WHITE } else { ink };
                    look.labels
                        .push(writer.label(text, TEXT_LEFT, y + row / 2., rgba, list)?);
                }
            }
        }
        ControlKind::Bar {
            kind,
            value,
            min,
            max,
            ..
        } => {
            let [_, track, _] = bar_parts(whole, *kind);
            let handle =
                (*kind != BarKind::Spinner).then(|| thumb(track, *kind, *value, [*min, *max]));
            look.bar(whole, *kind, handle);
        }
        ControlKind::Embedded { .. } | ControlKind::Unknown { .. } => {
            return Err(RenderError::InvalidGrid);
        }
    }
    Ok(look)
}
