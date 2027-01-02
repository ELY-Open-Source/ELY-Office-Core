//! Sheet sides for a device described entirely by the host. Nothing here asks for a printer.
use std::num::NonZeroU32;

use eoc_model::memory::{Category, Room, collect, on_behalf, vector};
use eoc_render::{DeviceRect, ImagePage, MAX_EMU};

use crate::image::{
    ColorMode, LIMIT, Luminance, PageError, PageImage, PageSet, PixelLayout, Resolution, checkpoint,
};

/// Named papers and driver forms differ by up to two millimeters from the nominal size.
const TOLERANCE: u64 = 72_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Medium {
    /// Width and height in EMUs as the paper is fed.
    pub size: [u64; 2],
    /// Top, right, bottom and left strips the device cannot mark.
    pub unprintable: [u64; 4],
    /// The host's own name for the tray, returned with each side that uses it.
    pub tray: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scaling {
    /// Physical size, centered on the paper.
    #[default]
    Actual,
    Percent(u16),
    /// Reduce a page larger than the printable area, and never enlarge.
    Shrink,
    /// Fill the printable area while keeping the proportions.
    Fit,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Duplex {
    #[default]
    Simplex,
    LongEdge,
    ShortEdge,
}

/// How a page is turned to match paper of the other orientation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Turn {
    Clockwise,
    #[default]
    Counterclockwise,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ticket {
    /// Each page takes the first medium of its own size, or the first of all.
    pub media: Vec<Medium>,
    pub scaling: Scaling,
    pub duplex: Duplex,
    pub turn: Turn,
    pub color: ColorMode,
    /// Copies laid out as separate sheets. Use one when the device repeats the job itself.
    pub copies: NonZeroU32,
    pub collate: bool,
}

impl Ticket {
    pub fn new(medium: Medium) -> Self {
        Self {
            media: vec![medium],
            scaling: Scaling::default(),
            duplex: Duplex::default(),
            turn: Turn::default(),
            color: ColorMode::default(),
            copies: NonZeroU32::MIN,
            collate: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrintError {
    NoMedium,
    /// Zero-based index into the ticket's media.
    InvalidMedium(usize),
    InvalidScale,
    EmptySelection,
    /// The pages are not the ones this plan was made from.
    StalePages,
    InvalidSide,
}

/// The turned page on the medium in EMUs. Negative offsets run off the paper.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub turned: bool,
    pub scale: f64,
    pub x: i64,
    pub y: i64,
    pub width: u64,
    pub height: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Side {
    /// Zero-based sheet of paper through the whole job, copies included.
    pub sheet: u64,
    pub back: bool,
    /// Zero-based.
    pub copy: u32,
    pub medium: usize,
    /// Position in the page set and its placement. None is a blank side.
    pub page: Option<(usize, Placement)>,
}

/// One sheet side in feed orientation, as it reads after turning the sheet at the bound edge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SideImage {
    pub image: PageImage,
    /// Everything outside this area is white.
    pub printable: DeviceRect,
    /// Page content fell outside the printable area and is missing.
    pub clipped: bool,
}

#[derive(Clone, Copy, Debug)]
struct Leaf {
    medium: usize,
    front: usize,
    back: Option<usize>,
}

/// The same plan serves the preview at screen resolution and the job at device resolution.
#[derive(Clone, Debug)]
pub struct PrintPlan {
    pages: u64,
    ticket: Ticket,
    placements: Vec<Placement>,
    leaves: Vec<Leaf>,
}

fn printable(medium: &Medium) -> Option<[u64; 4]> {
    let [width, height] = medium.size;
    let [top, right, bottom, left] = medium.unprintable;
    let w = width.checked_sub(left.checked_add(right)?)?;
    let h = height.checked_sub(top.checked_add(bottom)?)?;
    (w > 0 && h > 0 && width.max(height) <= MAX_EMU).then_some([left, top, w, h])
}

fn same_size(page: [u64; 2], [width, height]: [u64; 2]) -> bool {
    let near = |a: u64, b: u64| a.abs_diff(b) <= TOLERANCE;
    near(page[0], width) && near(page[1], height) || near(page[0], height) && near(page[1], width)
}

fn place(
    page: [u64; 2],
    [w, h]: [u64; 2],
    area: [u64; 4],
    scaling: Scaling,
) -> Result<Placement, PrintError> {
    let turned = page[0] > page[1] && w < h || page[0] < page[1] && w > h;
    let [width, height] = if turned { [page[1], page[0]] } else { page };
    let fit = (area[2] as f64 / width as f64).min(area[3] as f64 / height as f64);
    let (scale, area) = match scaling {
        Scaling::Actual => (1., [0, 0, w, h]),
        Scaling::Percent(p) if (1..=1000).contains(&p) => (f64::from(p) / 100., [0, 0, w, h]),
        Scaling::Percent(_) => return Err(PrintError::InvalidScale),
        Scaling::Shrink if fit >= 1. => {
            // A page that already fits stays where it would be at its physical size.
            let centered = [(w - width) / 2, (h - height) / 2];
            let inside = (0..2).all(|i| {
                centered[i] >= area[i] && centered[i] + [width, height][i] <= area[i] + area[i + 2]
            });
            (1., if inside { [0, 0, w, h] } else { area })
        }
        Scaling::Shrink | Scaling::Fit => (fit, area),
    };
    let extent = [width, height].map(|v| (v as f64 * scale).round() as u64);
    let offset: [i64; 2] =
        std::array::from_fn(|i| area[i] as i64 + (area[i + 2] as i64 - extent[i] as i64) / 2);
    Ok(Placement {
        turned,
        scale,
        x: offset[0],
        y: offset[1],
        width: extent[0],
        height: extent[1],
    })
}

impl PrintPlan {
    pub fn new(pages: &PageSet<'_>, ticket: Ticket) -> Result<Self, PrintError> {
        if ticket.media.is_empty() {
            return Err(PrintError::NoMedium);
        }
        let areas = ticket
            .media
            .iter()
            .enumerate()
            .map(|(i, m)| printable(m).ok_or(PrintError::InvalidMedium(i)))
            .collect::<Result<Vec<_>, _>>()?;
        let mut placements = Vec::new();
        let mut leaves: Vec<Leaf> = Vec::new();
        for (index, info) in pages.pages().into_iter().enumerate() {
            let size = [info.width_emu, info.height_emu];
            let medium = ticket
                .media
                .iter()
                .position(|m| same_size(size, m.size))
                .unwrap_or(0);
            placements.push(place(
                size,
                ticket.media[medium].size,
                areas[medium],
                ticket.scaling,
            )?);
            match leaves.last_mut() {
                Some(leaf)
                    if ticket.duplex != Duplex::Simplex
                        && leaf.back.is_none()
                        && leaf.medium == medium =>
                {
                    leaf.back = Some(index);
                }
                _ => leaves.push(Leaf {
                    medium,
                    front: index,
                    back: None,
                }),
            }
        }
        if leaves.is_empty() {
            return Err(PrintError::EmptySelection);
        }
        Ok(Self {
            pages: pages.id(),
            ticket,
            placements,
            leaves,
        })
    }

    pub fn ticket(&self) -> &Ticket {
        &self.ticket
    }

    /// Sheets of paper, copies included.
    pub fn sheet_count(&self) -> u64 {
        self.leaves.len() as u64 * u64::from(self.ticket.copies.get())
    }

    /// Two-sided jobs include every blank back, so the next copy or paper starts on a front.
    pub fn sides(&self) -> impl Iterator<Item = Side> + '_ {
        let leaves = self.leaves.len() as u64;
        let copies = u64::from(self.ticket.copies.get());
        let two_sided = self.ticket.duplex != Duplex::Simplex;
        (0..leaves * copies).flat_map(move |sheet| {
            let (copy, leaf) = if self.ticket.collate {
                (sheet / leaves, sheet % leaves)
            } else {
                (sheet % copies, sheet / copies)
            };
            let leaf = self.leaves[leaf as usize];
            let side = move |back, page: Option<usize>| Side {
                sheet,
                back,
                copy: copy as u32,
                medium: leaf.medium,
                page: page.map(|index| (index, self.placements[index])),
            };
            std::iter::once(side(false, Some(leaf.front)))
                .chain(two_sided.then(|| side(true, leaf.back)))
        })
    }

    pub fn render(
        &self,
        pages: &mut PageSet<'_>,
        side: &Side,
        dpi: u32,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<SideImage, PageError> {
        let scope = pages.scope();
        on_behalf(scope.as_ref(), || self.side(pages, side, dpi, cancelled))
    }

    fn side(
        &self,
        pages: &mut PageSet<'_>,
        side: &Side,
        dpi: u32,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<SideImage, PageError> {
        checkpoint(cancelled)?;
        if pages.id() != self.pages {
            return Err(PrintError::StalePages.into());
        }
        let medium = self
            .ticket
            .media
            .get(side.medium)
            .ok_or(PrintError::InvalidSide)?;
        let resolution = Resolution::dpi(dpi).ok_or(PageError::InvalidResolution)?;
        let (width, height) = resolution.page(medium.size)?;
        let [left, top, w, h] = printable(medium).ok_or(PrintError::InvalidSide)?;
        // Whole device pixels inside the area, never a partly unprintable one.
        let inside = |start: u64, span: u64, limit: u32| {
            let first = (start as f64 * resolution.scale()).ceil() as u32;
            let last = ((start + span) as f64 * resolution.scale()).floor() as u32;
            let first = first.min(limit);
            (first, last.clamp(first, limit) - first)
        };
        let (x, printable_width) = inside(left, w, width);
        let (y, printable_height) = inside(top, h, height);
        let printable = DeviceRect {
            x,
            y,
            width: printable_width,
            height: printable_height,
        };
        if printable.width == 0 || printable.height == 0 {
            return Err(PageError::InvalidResolution);
        }
        let layout = match self.ticket.color {
            ColorMode::Color => PixelLayout::Rgb,
            ColorMode::Grayscale => PixelLayout::Gray,
        };
        let bytes = width as usize * height as usize * layout.channels();
        if bytes > LIMIT {
            return Err(PageError::Limit);
        }
        let (mut pixels, room) = vector(Category::Tiles, bytes)?;
        pixels.resize(bytes, 255);
        let mut image = PageImage {
            width,
            height,
            dpi,
            background: [255; 4],
            layout,
            pixels,
            room: Room(room),
        };
        let mut clipped = false;
        if let Some((index, placement)) = side.page {
            let scaled = resolution
                .scaled(placement.scale)
                .ok_or(PageError::InvalidResolution)?;
            // The page is only needed until it lies on the paper.
            let (page, _room) = collect(|| pages.rgba(index, scaled, [255; 4], true, cancelled));
            let page = page?;
            let origin =
                [placement.x, placement.y].map(|v| (v as f64 * resolution.scale()).round() as i64);
            let turn = placement.turned.then_some(self.ticket.turn);
            clipped = lay(&page, &mut image, origin, turn, printable, cancelled)?;
            if clipped {
                eprintln!(
                    "stage=print version={:?} page={index} sheet={} code=Clipped",
                    pages.version(),
                    side.sheet
                );
            }
        }
        Ok(SideImage {
            image,
            printable,
            clipped,
        })
    }
}

impl From<PrintError> for PageError {
    fn from(error: PrintError) -> Self {
        Self::Print(error)
    }
}

fn lay(
    page: &ImagePage,
    paper: &mut PageImage,
    [left, top]: [i64; 2],
    turn: Option<Turn>,
    printable: DeviceRect,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<bool, PageError> {
    let gray = (paper.layout == PixelLayout::Gray).then(Luminance::new);
    let channels = paper.layout.channels();
    let columns = i64::from(printable.x)..i64::from(printable.x + printable.width);
    let rows = i64::from(printable.y)..i64::from(printable.y + printable.height);
    let (width, height) = (i64::from(page.width), i64::from(page.height));
    let mut clipped = false;
    for (y, row) in (0..height).zip(page.rgba.chunks_exact(page.width as usize * 4)) {
        if y % 64 == 0 {
            checkpoint(cancelled)?;
        }
        for (x, &[r, g, b, _]) in (0..width).zip(row.as_chunks::<4>().0) {
            if [r, g, b] == [255; 3] {
                continue;
            }
            let (u, v) = match turn {
                None => (x, y),
                Some(Turn::Clockwise) => (height - 1 - y, x),
                Some(Turn::Counterclockwise) => (y, width - 1 - x),
            };
            let (u, v) = (left + u, top + v);
            if !columns.contains(&u) || !rows.contains(&v) {
                clipped = true;
                continue;
            }
            let at = (v as usize * paper.width as usize + u as usize) * channels;
            match &gray {
                Some(gray) => paper.pixels[at] = gray.of([r, g, b]),
                None => paper.pixels[at..at + 3].copy_from_slice(&[r, g, b]),
            }
        }
    }
    Ok(clipped)
}
