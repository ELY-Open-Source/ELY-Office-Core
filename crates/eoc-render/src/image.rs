use eoc_model::PictureData;
use eoc_model::memory::{Category, MemoryError, Room, claim, collect, recycle};
use eoc_model::quota::{self, Quota};
use std::sync::Arc;

pub use density::picture_density;

mod density;
mod metafile;
mod raster;
pub(crate) mod svg;
mod tiff;

pub const MAX_PIXEL_BYTES: usize = 4 * Quota::ImagePixels.platform_default() as usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageError {
    InvalidData,
    Unsupported,
    ResourceLimit,
    InvalidPage,
    ExternalContent,
    DimensionMismatch,
    Font(eoc_text::LayoutError),
    Memory(MemoryError),
}

impl From<MemoryError> for ImageError {
    fn from(error: MemoryError) -> Self {
        Self::Memory(error)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Jpeg,
    Gif,
    WebP,
    Bmp,
    Tiff,
    Svg,
    Emf,
    Wmf,
}

impl ImageFormat {
    pub fn detect(bytes: &[u8]) -> Result<Self, ImageError> {
        match bytes {
            [137, b'P', b'N', b'G', 13, 10, 26, 10, ..] => Ok(Self::Png),
            [255, 216, 255, ..] => Ok(Self::Jpeg),
            [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Ok(Self::Gif),
            [
                b'R',
                b'I',
                b'F',
                b'F',
                _,
                _,
                _,
                _,
                b'W',
                b'E',
                b'B',
                b'P',
                ..,
            ] => Ok(Self::WebP),
            [b'B', b'M', ..] => Ok(Self::Bmp),
            [b'I', b'I', 42 | 43, 0, ..] | [b'M', b'M', 0, 42 | 43, ..] => Ok(Self::Tiff),
            [1, 0, 0, 0, ..] if bytes.get(40..44) == Some(b" EMF") => Ok(Self::Emf),
            [0xd7, 0xcd, 0xc6, 0x9a, ..] | [1 | 2, 0, 9, 0, ..] => Ok(Self::Wmf),
            [] => Err(ImageError::InvalidData),
            _ => {
                let xml = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
                if xml.trim_ascii_start().starts_with(b"<") {
                    Ok(Self::Svg)
                } else {
                    Err(ImageError::Unsupported)
                }
            }
        }
    }

    pub fn media_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Gif => "image/gif",
            Self::WebP => "image/webp",
            Self::Bmp => "image/bmp",
            Self::Tiff => "image/tiff",
            Self::Svg => "image/svg+xml",
            Self::Emf => "image/emf",
            Self::Wmf => "image/wmf",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Gif => "gif",
            Self::WebP => "webp",
            Self::Bmp => "bmp",
            Self::Tiff => "tif",
            Self::Svg => "svg",
            Self::Emf => "emf",
            Self::Wmf => "wmf",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct ImagePage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageNotice {
    PageSubset { current: u32, total: u32 },
}

#[derive(Debug, PartialEq, Eq)]
pub struct DecodedImage {
    pub format: ImageFormat,
    pub page: ImagePage,
    pub page_index: u32,
    pub page_count: u32,
    room: Room,
}

impl DecodedImage {
    /// The next picture of the same task may decode into this buffer.
    pub(crate) fn recycle(self) {
        recycle(self.page.rgba, self.room.0);
    }

    pub fn notice(&self) -> Option<ImageNotice> {
        (self.page_count > 1).then(|| ImageNotice::PageSubset {
            current: self.page_index + 1,
            total: self.page_count,
        })
    }
}

pub(crate) fn pixel_bytes(width: u32, height: u32) -> Result<usize, ImageError> {
    if width == 0 || height == 0 {
        return Err(ImageError::InvalidData);
    }
    let pixels = u64::from(width) * u64::from(height);
    quota::admit(Quota::ImagePixels, pixels).map_err(|_| ImageError::ResourceLimit)?;
    Ok(pixels as usize * 4)
}

/// Check the dimensions and reserve their RGBA8 pixels for the decode in progress.
fn claim_pixels(width: u32, height: u32) -> Result<usize, ImageError> {
    let len = pixel_bytes(width, height)?;
    claim(Category::Decode, len as u64)?;
    Ok(len)
}

pub fn decode_image(data: &[u8], page_index: u32) -> Result<DecodedImage, ImageError> {
    decode_image_with_fonts(data, page_index, &eoc_text::Fonts::default())
}

pub fn decode_image_with_fonts(
    data: &[u8],
    page_index: u32,
    fonts: &eoc_text::Fonts,
) -> Result<DecodedImage, ImageError> {
    if data.len() > MAX_PIXEL_BYTES {
        return Err(ImageError::ResourceLimit);
    }
    let format = ImageFormat::detect(data)?;
    let (decoded, claims) = collect(|| {
        Ok(match format {
            ImageFormat::Tiff => tiff::decode(data, page_index)?,
            _ if page_index != 0 => return Err(ImageError::InvalidPage),
            ImageFormat::Emf | ImageFormat::Wmf => (metafile::decode(data, format)?, 1),
            ImageFormat::Svg => (svg::decode(data, fonts)?, 1),
            _ => (raster::decode(data, format)?, 1),
        })
    });
    let (page, page_count) = decoded?;
    let mut room = Room::from(claims);
    room.0.shrink(page.rgba.capacity() as u64);
    if page_index >= page_count || page.rgba.len() != pixel_bytes(page.width, page.height)? {
        return Err(ImageError::InvalidData);
    }
    Ok(DecodedImage {
        format,
        page,
        page_index,
        page_count,
        room,
    })
}

fn inspect(bytes: &[u8]) -> Result<(ImageFormat, u32, u32), ImageError> {
    let format = ImageFormat::detect(bytes)?;
    let (width, height) = if format == ImageFormat::Svg {
        svg::dimensions(bytes)?
    } else {
        let image = decode_image(bytes, 0)?;
        let size = (image.page.width, image.page.height);
        image.recycle();
        size
    };
    Ok((format, width, height))
}

pub fn check_picture(data: &PictureData) -> Result<ImageFormat, ImageError> {
    let (format, width, height) = inspect(data.bytes())?;
    if (width, height) != (data.width_px(), data.height_px()) {
        return Err(ImageError::DimensionMismatch);
    }
    Ok(format)
}

pub fn picture_data(bytes: Arc<[u8]>) -> Result<PictureData, ImageError> {
    let (_, width, height) = inspect(&bytes)?;
    PictureData::new(bytes, width, height).map_err(|_| ImageError::InvalidData)
}

/// Picture data of a file being opened. The pixels of a PNG or JPEG are first checked when drawn.
pub fn stored_picture(bytes: Arc<[u8]>) -> Result<PictureData, ImageError> {
    match raster::dimensions(&bytes, ImageFormat::detect(&bytes)?) {
        Ok((width, height)) => {
            PictureData::new(bytes, width, height).map_err(|_| ImageError::InvalidData)
        }
        // The full decoder decides about every other picture and names what is wrong.
        Err(_) => picture_data(bytes),
    }
}

pub fn decode_picture(data: &PictureData) -> Result<DecodedImage, ImageError> {
    let decoded = decode_image(data.bytes(), 0)?;
    if (decoded.page.width, decoded.page.height) != (data.width_px(), data.height_px()) {
        return Err(ImageError::DimensionMismatch);
    }
    Ok(decoded)
}
