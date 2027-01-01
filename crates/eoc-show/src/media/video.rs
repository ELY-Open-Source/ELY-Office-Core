use eoc_model::{Crop, ModelError, Object, ObjectId, Shape, SlideId, SlideRect, Snapshot, Version};
use eoc_render::nearest;

/// One decoded picture with square pixels, mapped to its object or to the whole page.
#[derive(Clone, Debug)]
pub struct VideoFrame<'a> {
    version: Version,
    page: SlideId,
    object: ObjectId,
    pixels: &'a [[u8; 4]],
    width: u32,
    height: u32,
    crop: Crop,
    bounds: SlideRect,
    corners: [[f64; 2]; 4],
    opacity: f64,
    full_screen: bool,
}

impl<'a> VideoFrame<'a> {
    /// Pixels are premultiplied RGBA8 rows in display order, without padding.
    pub fn new(
        snapshot: &Snapshot,
        object: ObjectId,
        width: u32,
        height: u32,
        pixels: &'a [u8],
    ) -> Result<Self, ModelError> {
        let model = snapshot.model();
        let page = model.slide_of(object)?.ok_or(ModelError::InvalidLocation)?;
        let crop = match model.object(object)? {
            Object::Drawing(drawing) if model.slide_media(object)?.is_some() => {
                match &drawing.shape {
                    Shape::Picture(picture) => picture.crop,
                    _ => Crop::default(),
                }
            }
            _ => return Err(ModelError::InvalidMedia),
        };
        let (pixels, rest) = pixels.as_chunks::<4>();
        if !rest.is_empty()
            || pixels.is_empty()
            || pixels.len() as u64 != u64::from(width) * u64::from(height)
        {
            return Err(ModelError::InvalidMedia);
        }
        let geometry = model.slide_geometry(object)?;
        Ok(Self {
            version: snapshot.version(),
            page,
            object,
            pixels,
            width,
            height,
            crop,
            bounds: geometry.visible_bounds.unwrap_or(geometry.bounds),
            corners: geometry.corners_emu,
            opacity: model
                .drawing_style(object)?
                .map_or(1., |style| f64::from(style.opacity) / 255.),
            full_screen: false,
        })
    }

    /// Fits the cropped picture inside the page and keeps its proportions.
    pub fn fill_page(mut self, snapshot: &Snapshot) -> Result<Self, ModelError> {
        if snapshot.version() != self.version {
            return Err(ModelError::WrongDocument);
        }
        let size = snapshot
            .model()
            .slide_size()
            .ok_or(ModelError::InvalidLocation)?;
        let (page_width, page_height) = (size.width_emu as f64, size.height_emu as f64);
        let [_, _, across, down] = self.visible();
        let ratio = across * f64::from(self.width) / (down * f64::from(self.height));
        let width = page_width.min(page_height * ratio);
        let height = page_height.min(page_width / ratio);
        let (left, top) = ((page_width - width) / 2., (page_height - height) / 2.);
        self.bounds = SlideRect {
            left_emu: left.floor() as i64,
            top_emu: top.floor() as i64,
            width_emu: width.ceil() as u64 + 1,
            height_emu: height.ceil() as u64 + 1,
        };
        self.corners = [
            [left, top],
            [left + width, top],
            [left + width, top + height],
            [left, top + height],
        ];
        self.opacity = 1.;
        self.full_screen = true;
        Ok(self)
    }

    /// The shown part as left, top, width and height fractions of the picture.
    pub(crate) fn visible(&self) -> [f64; 4] {
        let part = |value: u32| f64::from(value) / f64::from(Crop::SCALE);
        let (left, top) = (part(self.crop.left()), part(self.crop.top()));
        [
            left,
            top,
            1. - left - part(self.crop.right()),
            1. - top - part(self.crop.bottom()),
        ]
    }

    pub(crate) fn sample(&self, point: [f64; 2]) -> Option<[u8; 4]> {
        let [origin, right, _, below] = self.corners;
        let across = [right[0] - origin[0], right[1] - origin[1]];
        let down = [below[0] - origin[0], below[1] - origin[1]];
        let from = [point[0] - origin[0], point[1] - origin[1]];
        let area = across[0] * down[1] - across[1] * down[0];
        let u = (from[0] * down[1] - from[1] * down[0]) / area;
        let v = (across[0] * from[1] - across[1] * from[0]) / area;
        if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
            return None;
        }
        let [left, top, width, height] = self.visible();
        let x = (nearest((left + u * width) * f64::from(self.width)) as u32).min(self.width - 1);
        let y = (nearest((top + v * height) * f64::from(self.height)) as u32).min(self.height - 1);
        self.pixels
            .get(y as usize * self.width as usize + x as usize)
            .copied()
    }

    pub fn version(&self) -> Version {
        self.version
    }
    pub fn page(&self) -> SlideId {
        self.page
    }
    pub fn object(&self) -> ObjectId {
        self.object
    }
    pub(crate) fn size(&self) -> [u32; 2] {
        [self.width, self.height]
    }
    pub(crate) fn corners(&self) -> [[f64; 2]; 4] {
        self.corners
    }
    pub(crate) fn bounds(&self) -> SlideRect {
        self.bounds
    }
    pub(crate) fn opacity(&self) -> f64 {
        self.opacity
    }
    pub(crate) fn full_screen(&self) -> bool {
        self.full_screen
    }
}
