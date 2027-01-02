//! The shape of a slicer, one layout for painting and for clicks.
//!
//! Sizes were measured in the PDF output of Excel 16.0.20625, and for the screen in the pictures of the
//! web pages that it saves. The two buttons beside the caption only exist on the screen.
use eoc_model::{ModelError, Slicer, SlicerFace, SlicerLook, SlicerMarks, Snapshot, Theme};
use eoc_text::{Fonts, TextStyle};

use super::{SlicerItem, items, narrowed};
use crate::look::{Area, Look, PT, Result, Writer, accent, inside, opaque, tinted};

const PAD: f64 = 6.72 * PT;
const HEADER: f64 = 20.3 * PT;
/// The top of the first row below a caption.
const BELOW: f64 = 23.9 * PT;
const GAP: f64 = 2. * PT;
const SCROLL: f64 = 12.75 * PT;
const TRACK: [u8; 4] = [240, 240, 240, 255];
const THUMB: [u8; 4] = [0x85, 0x85, 0x85, 255];
/// The left ends of both buttons and the right end of the second one, from the right edge.
const BUTTONS: [f64; 3] = [51. * PT, 27. * PT, 3. * PT];
const SIGN: [u8; 4] = [0x46, 0x46, 0x46, 255];
/// On a dark header.
const LIGHT: [u8; 4] = [0xd4, 0xda, 0xe2, 255];
const OFF: [u8; 4] = [0xb2, 0xb2, 0xb2, 255];
const CROSS: [u8; 4] = [0xe8, 0x4c, 0x4c, 255];

/// A button beside the caption of a slicer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SlicerButton {
    /// Switches the mode in which a click adds or removes one item. The mode belongs to the view.
    Several,
    /// Brings back all items, as `Pick::Clear` does.
    Clear,
}

/// The button at a place inside the slicer.
pub(crate) fn button_at(
    slicer: &Slicer,
    [width, _]: [f64; 2],
    [x, y]: [f64; 2],
) -> Option<SlicerButton> {
    if !slicer.header || !(0. ..HEADER).contains(&y) {
        return None;
    }
    let [several, clear, end] = BUTTONS.map(|place| width - place);
    if (several..clear).contains(&x) {
        return Some(SlicerButton::Several);
    }
    (clear..end).contains(&x).then_some(SlicerButton::Clear)
}

/// Places are points from the right edge and from the top.
fn buttons(look: &mut Look, width: f64, narrowed: bool, light: bool) {
    let sign = if light { LIGHT } else { SIGN };
    let at = |points: &[[f64; 2]]| -> Vec<_> {
        let place = |[x, y]: &[f64; 2]| [width - x * PT, y * PT];
        points.iter().map(place).collect()
    };
    for row in [0., 3.7, 7.3] {
        let check = [[43.6, 7.3 + row], [42., 8.6 + row], [38.7, 5.5 + row]];
        look.stroke(&at(&check), 0.8, sign);
        look.stroke(&at(&[[38., 8.1 + row], [32.6, 8.1 + row]]), 0.8, sign);
    }
    let (sign, cross) = if narrowed { (sign, CROSS) } else { (OFF, OFF) };
    let funnel = [
        [13.7, 10.5],
        [10.3, 7.1],
        [10.3, 5.5],
        [20.4, 5.5],
        [20.4, 7.1],
        [16.6, 10.8],
        [16.6, 16.],
        [15.6, 16.],
    ];
    look.stroke(&at(&funnel), 0.8, sign);
    for line in [[[14.9, 10.8], [9.3, 16.5]], [[9.3, 10.8], [14.9, 16.5]]] {
        look.stroke(&at(&line), 0.8, cross);
    }
}

struct Plan {
    /// Places of the visible items, from the first one that is scrolled into view.
    places: Vec<Area>,
    first: usize,
    /// The column of the scroll bar.
    scroll: Option<Area>,
}

/// The screen also shows the part of a row that is cut off at the lower edge.
fn plan(slicer: &Slicer, count: usize, [width, height]: [f64; 2], screen: bool) -> Plan {
    let top = if slicer.header { BELOW } else { PAD };
    let row = slicer.row_emu as f64;
    let columns = slicer.columns as usize;
    let space = (height - PAD - top).max(0.);
    let rows = ((space + GAP) / (row + GAP)).floor() as usize;
    let needed = count.div_ceil(columns);
    let mut right = (width - PAD).max(PAD);
    let scroll = (needed > rows).then(|| {
        let left = (right - SCROLL).max(PAD);
        let track = [left, top, right, top + space];
        right = (left - GAP).max(PAD);
        track
    });
    let first = (slicer.first as usize / columns).min(needed.saturating_sub(rows)) * columns;
    let cell = ((right - PAD + GAP) / columns as f64 - GAP).max(0.);
    let whole = rows as f64 * (row + GAP);
    let shown = rows + usize::from(screen && whole < space);
    let places = (0..count
        .saturating_sub(first)
        .min(shown.saturating_mul(columns)))
        .map(|index| {
            let x = PAD + (index % columns) as f64 * (cell + GAP);
            let y = top + (index / columns) as f64 * (row + GAP);
            [x, y, x + cell, (y + row).min(top + space.max(row))]
        })
        .collect();
    Plan {
        places,
        first,
        scroll,
    }
}

/// A built-in style as Excel 16.0.20625 prints it. None for a style of the workbook.
fn built_in(style: &str, theme: Option<&Theme>) -> Option<SlicerLook> {
    // Excel's own copies of its styles all have this look under the pointer.
    let lower = if style == "SlicerStyleOther2" {
        [0xfc, 0xf7, 0xf4]
    } else {
        [0xfc, 0xf7, 0xe0]
    };
    let hovered = SlicerFace {
        fill: Some([[0xf8, 0xe1, 0x62], lower]),
        line: Some(([0x99; 3], PT as u32)),
        text: Some([0; 3]),
        ..SlicerFace::default()
    };
    let painted = |frame, rule, items| SlicerLook {
        whole: SlicerFace {
            fill: Some([[255; 3]; 2]),
            line: Some((frame, PT as u32)),
            ..SlicerFace::default()
        },
        header: SlicerFace {
            line: Some((rule, PT as u32)),
            bold: Some(true),
            ..SlicerFace::default()
        },
        items,
        hovered: [hovered; 4],
    };
    let item = |fill, line, text| SlicerFace {
        fill: Some(fill),
        line: Some((line, PT as u32)),
        text: Some(text),
        ..SlicerFace::default()
    };
    let gray = |v: u8| [v; 3];
    let face = |fill, line, text| item([fill; 2], line, text);
    let (white, black) = (gray(255), gray(0));
    let kind = style.strip_prefix("SlicerStyle")?;
    if let Some(digit) = kind.strip_prefix("Light") {
        let color = accent(theme, digit)?;
        return Some(painted(
            color,
            color,
            [
                face(tinted(color, 60), gray(0x99), black),
                face(tinted(color, 80), gray(0xcc), gray(0x82)),
                face(white, gray(0xcc), black),
                face(white, gray(0xe0), gray(0x82)),
            ],
        ));
    }
    if let Some(digit) = kind.strip_prefix("Dark") {
        let color = accent(theme, digit)?;
        let pale = tinted(color, 60);
        return Some(painted(
            color,
            color,
            [
                face(color, color, white),
                face(pale, pale, tinted(color, -25)),
                face(gray(0xc0), gray(0xc0), black),
                face(gray(0xdf), gray(0xdf), gray(0x95)),
            ],
        ));
    }
    if kind == "Other2" {
        // This style does not follow the theme.
        let blue = [0x4f, 0x81, 0xbd];
        let face = |fill, line, text| item(fill, gray(line), gray(text));
        return Some(painted(
            blue,
            blue,
            [
                face([[0xa3, 0xbb, 0xdf], [0xca, 0xde, 0xf6]], 0x99, 0),
                face([[0xd1, 0xe0, 0xf5], [0xe9, 0xf2, 0xfb]], 0xcc, 0x82),
                face([[0xe8, 0xeb, 0xee], [0xf8, 0xf8, 0xfa]], 0xcc, 0),
                face([[0xf2, 0xf4, 0xf6], [0xfe; 3]], 0xe0, 0x82),
            ],
        ));
    }
    (kind == "Other1").then(|| {
        painted(
            gray(0x80),
            gray(0xa6),
            [
                face(gray(0xbf), gray(0x99), black),
                face(gray(0xd9), gray(0xcc), black),
                face(white, gray(0xcc), black),
                face(white, gray(0xe0), gray(0x95)),
            ],
        )
    })
}

/// Whether this is a built-in style. Slicers in a style of the workbook are drawn like new ones.
pub fn draws_style(style: &str) -> bool {
    built_in(style, None).is_some()
}

/// The item at a place inside the slicer.
pub(crate) fn item_at(
    slicer: &Slicer,
    items: &[SlicerItem],
    size: [f64; 2],
    at: [f64; 2],
) -> Option<usize> {
    let plan = plan(slicer, items.len(), size, true);
    let found = plan.places.iter().position(|&place| inside(place, at))?;
    Some(plan.first + found)
}

fn mixed(a: [u8; 3], b: [u8; 3], share: f64) -> [u8; 3] {
    [0, 1, 2].map(|i| {
        let (a, b) = (f64::from(a[i]), f64::from(b[i]));
        (b - a).mul_add(share, a).round() as u8
    })
}

fn face(look: &SlicerLook, slicer: &Slicer, item: &SlicerItem, hovered: bool) -> SlicerFace {
    let dimmed = !item.has_data && slicer.marks != SlicerMarks::None;
    let state = usize::from(!item.chosen) * 2 + usize::from(dimmed);
    let pointed =
        Some(look.hovered[state]).filter(|face| hovered && *face != SlicerFace::default());
    pointed.unwrap_or(look.items[state]).within(&look.whole)
}

fn written(style: &TextStyle, face: &SlicerFace) -> TextStyle {
    let mut style = style.clone();
    if face.bold == Some(true) {
        style.style.weight = 700;
    }
    style.style.italic |= face.italic == Some(true);
    style
}

/// Whether light signs are easier to see on this color.
fn dark([red, green, blue]: [u8; 3]) -> bool {
    u32::from(red) * 299 + u32::from(green) * 587 + u32::from(blue) * 114 < 128_000
}

pub(crate) fn look(
    snapshot: &Snapshot,
    (slicer, theme): (&Slicer, Option<&Theme>),
    size: [f64; 2],
    fonts: &mut Fonts,
    style: &TextStyle,
    (screen, hovered): (bool, Option<usize>),
) -> Result<Look> {
    let items = items(snapshot, slicer)?;
    let own = snapshot.model().slicer_look(&slicer.style).copied();
    let colors = own
        .or_else(|| built_in(&slicer.style, theme))
        .or_else(|| built_in(Slicer::STYLE, theme))
        .ok_or(ModelError::InvalidLocation)?;
    let paper = colors.whole.fill.map_or([255; 3], |[top, _]| top);
    let ink = |face: &SlicerFace| opaque(face.text.or(colors.whole.text).unwrap_or([0; 3]));
    let wide = |width: u32| f64::from(width) / PT;
    let [width, height] = size;
    let mut look = Look::default();
    look.face([0., 0., width, height], opaque(paper));
    if let Some([top, _]) = colors.header.fill.filter(|_| slicer.header) {
        look.face([0., 0., width, HEADER], opaque(top));
    }
    if let Some((color, line)) = colors.whole.line {
        let half = f64::from(line) / 2.;
        let area = [half, half, width - half, height - half];
        look.outline(area, wide(line), opaque(color));
    }
    // Excel writes 11 points, on paper too.
    let style = TextStyle {
        size_emu: (11. * PT) as i64,
        ..style.clone()
    };
    let mut writer = Writer {
        fonts,
        style: style.clone(),
    };
    if slicer.header {
        if let Some((color, line)) = colors.header.line {
            let area = [PAD, HEADER - f64::from(line), width - PAD, HEADER];
            look.face(area, opaque(color));
        }
        if !slicer.caption.is_empty() {
            writer.style = written(&style, &colors.header.within(&colors.whole));
            let black = ink(&colors.header);
            let middle = HEADER / 2.;
            let label = if screen {
                let area = [PAD, 0., (width - BUTTONS[0]).max(PAD), HEADER];
                writer.short_label(&slicer.caption, PAD, middle, black, area)?
            } else {
                let area = [PAD, 0., width - PAD, HEADER];
                writer.label(&slicer.caption, PAD, middle, black, area)?
            };
            look.labels.push(label);
            writer.style = style.clone();
        }
        if screen {
            let band = colors.header.fill.map_or(paper, |[top, _]| top);
            buttons(&mut look, width, narrowed(&items), dark(band));
        }
    }
    let plan = plan(slicer, items.len(), size, screen);
    let shown = items.iter().enumerate().skip(plan.first);
    for ((index, item), &place) in shown.zip(&plan.places) {
        let face = face(&colors, slicer, item, hovered == Some(index));
        let [x0, y0, x1, y1] = place;
        let half = PT / 2.;
        let area = [x0 + half, y0 + half, x1 - half, y1 - half];
        let line = face.line.map(|(color, line)| (wide(line), opaque(color)));
        let fill = face.fill.map(|[top, _]| opaque(top));
        let gradient = face.fill.filter(|[top, bottom]| top != bottom);
        if y1 - y0 < slicer.row_emu as f64 - 1. {
            // The edge that cuts the row off has no line.
            let [left, upper, right, _] = area;
            if let Some(fill) = fill {
                look.face([left, upper, right, y1], fill);
            }
            if let Some((width, color)) = line {
                let edge = [[left, y1], [left, upper], [right, upper], [right, y1]];
                look.stroke(&edge, width, color);
            }
        } else if let Some([top, bottom]) = gradient {
            look.gradient(area, |share| mixed(top, bottom, share));
            if let Some((width, color)) = line {
                look.outline(area, width, color);
            }
        } else if screen {
            look.chip(area, fill, line);
        } else {
            if let Some(fill) = fill {
                look.face(area, fill);
            }
            if let Some((width, color)) = line {
                look.outline(area, width, color);
            }
        }
        // A row that is cut off keeps its text in the middle of its full height.
        let middle = y0 + slicer.row_emu as f64 / 2.;
        let inner = [x0 + PT, y0 + PT, x1 - 2. * PT, y1 - PT];
        let (left, color) = (x0 + PAD, ink(&face));
        writer.style = written(&style, &face);
        look.labels.push(if screen {
            writer.short_label(&item.text, left, middle, color, inner)?
        } else {
            writer.label(&item.text, left, middle, color, inner)?
        });
    }
    if let Some(track) = plan.scroll {
        look.face(track, TRACK);
        if screen {
            let [x0, top, x1, bottom] = track;
            let (end, size) = (13.4 * PT, 10.6 * PT);
            let way = (bottom - top - 2. * end - size).max(0.);
            let hidden = items.len().saturating_sub(plan.places.len()).max(1);
            let y = top + end + way * (plan.first as f64 / hidden as f64).min(1.);
            let middle = (x0 + x1) / 2.;
            let thumb = [
                middle - 1.4 * PT,
                y,
                middle + 1.4 * PT,
                (y + size).min(bottom),
            ];
            look.face(thumb, THUMB);
        }
    }
    Ok(look)
}
