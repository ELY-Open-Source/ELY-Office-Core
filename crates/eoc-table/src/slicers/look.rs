//! The shape of a slicer, one layout for painting and for clicks.
//!
//! Sizes were measured in the PDF output of Excel 16.0.20625. The two buttons beside the caption only
//! exist on its screen, whose picture was not compared, so they are not drawn.
use eoc_model::{ModelError, Slicer, SlicerMarks, Snapshot, Theme};
use eoc_text::{Fonts, TextStyle};

use super::{SlicerItem, items};
use crate::look::{Area, BLACK, Look, PT, Result, Writer, accent, inside, opaque, tinted};

const PAD: f64 = 6.72 * PT;
const HEADER: f64 = 20.3 * PT;
/// The top of the first row below a caption.
const BELOW: f64 = 23.9 * PT;
const GAP: f64 = 2. * PT;
const SCROLL: f64 = 12.75 * PT;
const TRACK: [u8; 4] = [240, 240, 240, 255];

struct Plan {
    /// Places of the visible items, from the first one that is scrolled into view.
    places: Vec<Area>,
    first: usize,
    /// The column of the scroll bar.
    scroll: Option<Area>,
}

fn plan(slicer: &Slicer, count: usize, [width, height]: [f64; 2]) -> Plan {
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
    let places = (0..count
        .saturating_sub(first)
        .min(rows.saturating_mul(columns)))
        .map(|index| {
            let x = PAD + (index % columns) as f64 * (cell + GAP);
            let y = top + (index / columns) as f64 * (row + GAP);
            [x, y, x + cell, y + row]
        })
        .collect();
    Plan {
        places,
        first,
        scroll,
    }
}

#[derive(Clone, Copy)]
struct Face {
    /// At the top and at the bottom.
    fill: [[u8; 3]; 2],
    line: [u8; 3],
    text: [u8; 3],
}

struct Colors {
    frame: [u8; 3],
    /// The line under the caption.
    rule: [u8; 3],
    /// Chosen items with data and without, then other items with data and without.
    items: [Face; 4],
}

/// The colors of a built-in style as Excel 16.0.20625 prints them. None for a style of the workbook.
fn colors(style: &str, theme: Option<&Theme>) -> Option<Colors> {
    let gray = |v: u8| [v; 3];
    let face = |fill, line, text| Face {
        fill: [fill; 2],
        line,
        text,
    };
    let (white, black) = (gray(255), gray(0));
    let kind = style.strip_prefix("SlicerStyle")?;
    if let Some(digit) = kind.strip_prefix("Light") {
        let color = accent(theme, digit)?;
        return Some(Colors {
            frame: color,
            rule: color,
            items: [
                face(tinted(color, 60), gray(0x99), black),
                face(tinted(color, 80), gray(0xcc), gray(0x82)),
                face(white, gray(0xcc), black),
                face(white, gray(0xe0), gray(0x82)),
            ],
        });
    }
    if let Some(digit) = kind.strip_prefix("Dark") {
        let color = accent(theme, digit)?;
        let pale = tinted(color, 60);
        return Some(Colors {
            frame: color,
            rule: color,
            items: [
                face(color, color, white),
                face(pale, pale, tinted(color, -25)),
                face(gray(0xc0), gray(0xc0), black),
                face(gray(0xdf), gray(0xdf), gray(0x95)),
            ],
        });
    }
    if kind == "Other2" {
        // This style does not follow the theme.
        let blue = [0x4f, 0x81, 0xbd];
        let face = |fill, line, text| Face {
            fill,
            line: gray(line),
            text: gray(text),
        };
        return Some(Colors {
            frame: blue,
            rule: blue,
            items: [
                face([[0xa3, 0xbb, 0xdf], [0xca, 0xde, 0xf6]], 0x99, 0),
                face([[0xd1, 0xe0, 0xf5], [0xe9, 0xf2, 0xfb]], 0xcc, 0x82),
                face([[0xe8, 0xeb, 0xee], [0xf8, 0xf8, 0xfa]], 0xcc, 0),
                face([[0xf2, 0xf4, 0xf6], [0xfe; 3]], 0xe0, 0x82),
            ],
        });
    }
    (kind == "Other1").then(|| Colors {
        frame: gray(0x80),
        rule: gray(0xa6),
        items: [
            face(gray(0xbf), gray(0x99), black),
            face(gray(0xd9), gray(0xcc), black),
            face(white, gray(0xcc), black),
            face(white, gray(0xe0), gray(0x95)),
        ],
    })
}

/// Whether this is a built-in style. Slicers in a style of the workbook are drawn like new ones.
pub fn draws_style(style: &str) -> bool {
    colors(style, None).is_some()
}

/// The item at a place inside the slicer.
pub(crate) fn item_at(
    slicer: &Slicer,
    items: &[SlicerItem],
    size: [f64; 2],
    at: [f64; 2],
) -> Option<usize> {
    let plan = plan(slicer, items.len(), size);
    let found = plan.places.iter().position(|&place| inside(place, at))?;
    Some(plan.first + found)
}

fn mixed(a: [u8; 3], b: [u8; 3], share: f64) -> [u8; 3] {
    [0, 1, 2].map(|i| {
        let (a, b) = (f64::from(a[i]), f64::from(b[i]));
        (b - a).mul_add(share, a).round() as u8
    })
}

fn face(colors: &Colors, slicer: &Slicer, item: &SlicerItem) -> Face {
    let dimmed = !item.has_data && slicer.marks != SlicerMarks::None;
    colors.items[usize::from(!item.chosen) * 2 + usize::from(dimmed)]
}

pub(crate) fn look(
    snapshot: &Snapshot,
    (slicer, theme): (&Slicer, Option<&Theme>),
    size: [f64; 2],
    fonts: &mut Fonts,
    style: &TextStyle,
) -> Result<Look> {
    let items = items(snapshot, slicer)?;
    let colors = colors(&slicer.style, theme)
        .or_else(|| colors(Slicer::STYLE, theme))
        .ok_or(ModelError::InvalidLocation)?;
    let [width, height] = size;
    let mut look = Look::default();
    look.frame(
        [PT / 2., PT / 2., width - PT / 2., height - PT / 2.],
        [255; 4],
        1.,
        opaque(colors.frame),
    );
    let mut writer = Writer {
        fonts,
        style: style.clone(),
    };
    if slicer.header {
        look.face([PAD, HEADER - PT, width - PAD, HEADER], opaque(colors.rule));
        if !slicer.caption.is_empty() {
            writer.style.style.weight = 700;
            let area = [PAD, 0., width - PAD, HEADER];
            let label = writer.label(&slicer.caption, PAD, HEADER / 2., BLACK, area)?;
            look.labels.push(label);
            writer.style = style.clone();
        }
    }
    let plan = plan(slicer, items.len(), size);
    for (item, &place) in items[plan.first..].iter().zip(&plan.places) {
        let face = face(&colors, slicer, item);
        let [x0, y0, x1, y1] = place;
        let half = PT / 2.;
        let area = [x0 + half, y0 + half, x1 - half, y1 - half];
        let [top, bottom] = face.fill;
        if top == bottom {
            look.frame(area, opaque(top), 1., opaque(face.line));
        } else {
            look.gradient(area, |share| mixed(top, bottom, share));
            look.outline(area, 1., opaque(face.line));
        }
        let middle = (y0 + y1) / 2.;
        let inner = [x0 + PT, y0 + PT, x1 - 2. * PT, y1 - PT];
        look.labels
            .push(writer.label(&item.text, x0 + PAD, middle, opaque(face.text), inner)?);
    }
    if let Some(track) = plan.scroll {
        look.face(track, TRACK);
    }
    Ok(look)
}
