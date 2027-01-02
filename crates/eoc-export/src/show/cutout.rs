//! Objects of a slide without anything around them, for a place that can only hold a picture.
use eoc_model::{Drawing, Object, Shape, Transaction};

use super::*;

/// The smallest paper a slide can have.
const PAPER_EMU: u64 = 914_400;

/// A PNG with a clear ground.
pub struct Cutout {
    pub png: Vec<u8>,
    /// Its width and height in pixels.
    pub size: (u32, u32),
    /// What it covers on its slide, with strokes and shadows.
    pub bounds: SlideRect,
}

/// Moves everything on a slide. Connectors follow what they join, also when that is not drawn.
fn shift(
    tx: &mut Transaction<'_>,
    slide: SlideId,
    [right, down]: [i64; 2],
) -> std::result::Result<(), ModelError> {
    let moved = |at: i64, by: i64| at.checked_add(by).ok_or(ModelError::InvalidLocation);
    for layer in tx.model().slide_layers(slide)? {
        if layer.parent.is_some() {
            continue;
        }
        if let Some(frame) = tx.model().slide_frame(layer.id)? {
            let frame = SlideRect {
                left_emu: moved(frame.left_emu, right)?,
                top_emu: moved(frame.top_emu, down)?,
                ..frame
            };
            tx.set_slide_frame(layer.id, frame)?;
        } else if let Object::Drawing(drawing) = tx.model().object(layer.id)?
            && !matches!(drawing.shape, Shape::Connector { .. })
        {
            let drawing = Drawing {
                left_emu: moved(drawing.left_emu, right)?,
                top_emu: moved(drawing.top_emu, down)?,
                ..drawing.clone()
            };
            tx.replace(layer.id, Object::Drawing(drawing))?;
        }
    }
    Ok(())
}

/// Draws objects of one slide as they look together.
pub fn cutout(
    snapshot: &Snapshot,
    slide: SlideId,
    objects: &[ObjectId],
    fonts: &mut Fonts,
    dpi: u32,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<Cutout> {
    let resolution = Resolution::dpi(dpi).ok_or(Error::InvalidResolution)?;
    let model = snapshot.model();
    let selection = model.select_objects(slide, objects)?;
    let mut edges = [i64::MAX, i64::MAX, i64::MIN, i64::MIN];
    for &id in selection.objects() {
        let Some(part) = model.slide_geometry(id)?.visible_bounds else {
            continue;
        };
        let right = part.left_emu.saturating_add_unsigned(part.width_emu);
        let bottom = part.top_emu.saturating_add_unsigned(part.height_emu);
        edges = [
            edges[0].min(part.left_emu),
            edges[1].min(part.top_emu),
            edges[2].max(right),
            edges[3].max(bottom),
        ];
    }
    let [left, top, right, bottom] = edges;
    if left >= right || top >= bottom {
        return Err(Error::InvalidRange);
    }
    let bounds = SlideRect {
        left_emu: left,
        top_emu: top,
        width_emu: right.abs_diff(left),
        height_emu: bottom.abs_diff(top),
    };
    // A page of its own, so that nothing is cut where an object leaves its slide.
    let size = SlideSize {
        width_emu: bounds.width_emu.max(PAPER_EMU),
        height_emu: bounds.height_emu.max(PAPER_EMU),
    };
    let alone = snapshot.preview_edit(|tx| {
        tx.set_slide_size(size)?;
        shift(tx, slide, [-left, -top])
    })?;
    let model = alone.model();
    let mut inside = false;
    let layers: Vec<_> = model
        .slide_layers(slide)?
        .into_iter()
        .filter(|layer| {
            // Members follow their group.
            if layer.parent.is_none() {
                inside = selection.objects().contains(&layer.id);
            }
            inside
        })
        .collect();
    let (mut issues, mut remaining) = (Vec::new(), LIMIT);
    let mut scene = scene::read(
        &alone,
        slide,
        scene::Purpose::Finished,
        &layers,
        fonts,
        &mut issues,
        &mut remaining,
        cancelled,
    )?;
    scene.background = None;
    scene.fields.clear();
    let page = Page {
        size,
        slides: vec![Placement {
            slide,
            bounds: SlideRect {
                left_emu: 0,
                top_emu: 0,
                width_emu: size.width_emu,
                height_emu: size.height_emu,
            },
        }],
        continuation: None,
        background: None,
        header: Vec::new(),
        annotations: BTreeMap::new(),
        footer: Vec::new(),
    };
    let mut output = Output {
        snapshot: &alone,
        fonts,
        size,
        scenes: BTreeMap::from([(slide, scene)]),
        pages: vec![page],
        issues,
    };
    let (image, claims) =
        collect(|| output.render(0, resolution, ([0; 4], Medium::PictureFile), cancelled));
    let image = image?;
    let [width, height] = [bounds.width_emu, bounds.height_emu]
        .map(|side| resolution.pixels(side).map(|pixels| pixels.max(1)));
    let (Some(width), Some(height)) = (width, height) else {
        return Err(Error::Limit);
    };
    let (width, height) = (width.min(image.width), height.min(image.height));
    let rows = image.rgba.chunks_exact(image.width as usize * 4);
    let mut pixels = Vec::new();
    pixels
        .try_reserve_exact(width as usize * height as usize * 4)
        .map_err(|_| Error::Limit)?;
    for row in rows.take(height as usize) {
        pixels.extend_from_slice(&row[..width as usize * 4]);
    }
    let image = PageImage {
        width,
        height,
        dpi,
        background: [0; 4],
        layout: PixelLayout::Rgba,
        pixels,
        room: Room::from(claims),
    };
    Ok(Cutout {
        png: png(&image, cancelled)?,
        size: (width, height),
        bounds,
    })
}
